use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use tokio::sync::{broadcast, mpsc, oneshot};

use crate::ledger::{collect_ledger_lines, LedgerEvent};
use crate::obs::{self, ObsEvent};
use crate::sessions::{self, SessionFile};
use crate::state::{CurrentRecording, GameMap, LiveSession, Shared};
use crate::util::{local_session_stamp, map_key, move_file, now_ms};

/// 发给录制状态机任务的消息。
pub enum RecMsg {
    Ledger(LedgerEvent),
    Arm(oneshot::Sender<Result<Value, String>>),
    Disarm(oneshot::Sender<Result<Value, String>>),
    /// Celeste 进程运行状态变化（仅变化时发送）
    GameRunning(bool),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Idle,
    Armed,
    Recording,
    Error,
}

struct ActiveRec {
    session_id: String,
    map_key: String,
    session_dir: PathBuf,
    map: GameMap,
    start_wall_ms: u64,
}

fn join_note(parts: &[&str]) -> String {
    parts
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("; ")
}

fn str_field(v: &Value, k: &str) -> String {
    v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string()
}

fn i64_field(v: &Value, k: &str) -> i64 {
    v.get(k).and_then(|x| x.as_i64()).unwrap_or(0)
}

/// 录制状态机后台任务：唯一修改 recorder 状态的地方。
pub async fn run_recorder(shared: Arc<Shared>, mut rx: mpsc::UnboundedReceiver<RecMsg>) {
    let mut phase = Phase::Idle;
    let mut active: Option<ActiveRec> = None;
    let mut obs_rx = shared.obs_events.subscribe();
    let mut crash_deadline: Option<tokio::time::Instant> = None;
    let mut disk_tick = tokio::time::interval(Duration::from_secs(5));
    disk_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        let dl = crash_deadline;
        let deadline_fut = async move {
            match dl {
                Some(d) => tokio::time::sleep_until(d).await,
                None => std::future::pending::<()>().await,
            }
        };

        tokio::select! {
            msg = rx.recv() => {
                match msg {
                    None => break,
                    Some(RecMsg::Arm(reply)) => {
                        let r = handle_arm(&shared, &mut phase, &mut active).await;
                        let value = recorder_snapshot(&shared).await;
                        let _ = reply.send(r.map(|_| value));
                    }
                    Some(RecMsg::Disarm(reply)) => {
                        let r = handle_disarm(&shared, &mut phase, &mut active).await;
                        let value = recorder_snapshot(&shared).await;
                        let _ = reply.send(r.map(|_| value));
                    }
                    Some(RecMsg::GameRunning(running)) => {
                        if running {
                            crash_deadline = None;
                        } else if phase == Phase::Recording && active.is_some() {
                            crash_deadline = Some(tokio::time::Instant::now() + Duration::from_secs(2));
                            println!("[rec] 检测到 Celeste 退出，2 秒后停录");
                        }
                    }
                    Some(RecMsg::Ledger(ev)) => {
                        match ev.event_type.as_str() {
                            "map_enter" => {
                                let e = &ev.event;
                                let map = GameMap {
                                    area_sid: str_field(e, "area_sid"),
                                    title: str_field(e, "title"),
                                    mode: i64_field(e, "mode"),
                                    area_id: i64_field(e, "area_id"),
                                };
                                if phase == Phase::Armed {
                                    crash_deadline = None;
                                    if let Err(err) = start_session(&shared, &mut phase, &mut active, map).await {
                                        eprintln!("[rec] 开录失败: {err}");
                                    }
                                } else if phase == Phase::Recording {
                                    let _ = stop_session(&shared, &mut phase, &mut active, "stopped").await;
                                    if phase == Phase::Armed {
                                        crash_deadline = None;
                                        if let Err(err) = start_session(&shared, &mut phase, &mut active, map).await {
                                            eprintln!("[rec] 换图开录失败: {err}");
                                        }
                                    }
                                }
                            }
                            "hub_enter" | "back_to_overworld" => {
                                crash_deadline = None;
                                if phase == Phase::Recording {
                                    let _ = stop_session(&shared, &mut phase, &mut active, "stopped").await;
                                    phase = Phase::Armed;
                                    shared.with_state(|s| s.recorder.state = "armed".to_string()).await;
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            ev = obs_rx.recv() => {
                match ev {
                    Ok(ObsEvent::Connected) => {
                        // 重连后：error → armed
                        if phase == Phase::Error {
                            phase = Phase::Armed;
                            shared.with_state(|s| s.recorder.state = "armed".to_string()).await;
                        }
                    }
                    Ok(ObsEvent::Disconnected) => {
                        if phase == Phase::Recording && active.is_some() {
                            crash_deadline = None;
                            let _ = stop_session(&shared, &mut phase, &mut active, "error").await;
                            phase = Phase::Error;
                            shared.with_state(|s| s.recorder.state = "error".to_string()).await;
                        }
                    }
                    Ok(ObsEvent::RecordStateChanged { .. }) => {}
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
            _ = deadline_fut => {
                crash_deadline = None;
                if phase == Phase::Recording && active.is_some() {
                    let _ = stop_session(&shared, &mut phase, &mut active, "crashed").await;
                    phase = Phase::Armed;
                    shared.with_state(|s| s.recorder.state = "armed".to_string()).await;
                }
            }
            _ = disk_tick.tick() => {
                let out_root = shared.out_root();
                if let Some(free) = crate::util::disk_free_bytes(&out_root) {
                    let low = free < 2 * 1024 * 1024 * 1024;
                    let (prev_free, prev_low) = {
                        let s = shared.state.read().await;
                        (s.recorder.disk_free_bytes, s.recorder.disk_low)
                    };
                    if prev_free != free || prev_low != low {
                        shared
                            .with_state(|s| {
                                s.recorder.disk_free_bytes = free;
                                s.recorder.disk_low = low;
                            })
                            .await;
                        if low && !prev_low {
                            shared.log(&format!(
                                "磁盘剩余空间不足（<2 GiB，剩余 {} 字节）",
                                free
                            ));
                        }
                    }
                    if low && phase == Phase::Recording && active.is_some() {
                        let stopped_dir = active.as_ref().map(|a| a.session_dir.clone());
                        shared.log(&format!(
                            "磁盘剩余空间不足（<2 GiB，剩余 {} 字节），自动停止录制",
                            free
                        ));
                        let _ = stop_session(&shared, &mut phase, &mut active, "stopped").await;
                        phase = Phase::Armed;
                        shared
                            .with_state(|s| {
                                s.recorder.disk_low = true;
                                s.recorder.state = "armed".to_string();
                            })
                            .await;
                        if let Some(dir) = stopped_dir {
                            append_session_note(
                                &dir,
                                "磁盘剩余空间不足（<2 GiB），已自动停止录制",
                            );
                        }
                    }
                }
            }
        }
    }
}

fn append_session_note(dir: &std::path::Path, extra: &str) {
    let path = dir.join("session.json");
    let Ok(text) = std::fs::read_to_string(&path) else {
        return;
    };
    let Ok(mut v) = serde_json::from_str::<Value>(&text) else {
        return;
    };
    let Some(obj) = v.as_object_mut() else {
        return;
    };
    let old = obj
        .get("note")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let new_note = if old.is_empty() {
        extra.to_string()
    } else if old.contains(extra) {
        old
    } else {
        format!("{old}; {extra}")
    };
    obj.insert("note".into(), Value::String(new_note));
    if let Ok(bytes) = serde_json::to_vec_pretty(&v) {
        let _ = crate::util::write_file_atomic(&path, &bytes);
    }
}

async fn recorder_snapshot(shared: &Arc<Shared>) -> Value {
    let mut rec = shared.state.read().await.recorder.clone();
    if let Some(cur) = rec.current.as_mut() {
        cur.elapsed_s = ((now_ms().saturating_sub(cur.started_ms)) as f64) / 1000.0;
    }
    serde_json::to_value(rec).unwrap_or(Value::Null)
}

async fn handle_arm(
    shared: &Arc<Shared>,
    phase: &mut Phase,
    active: &mut Option<ActiveRec>,
) -> Result<(), String> {
    if *phase == Phase::Recording {
        return Ok(());
    }
    if let Some(free) = crate::util::disk_free_bytes(&shared.out_root()) {
        if free < 4 * 1024 * 1024 * 1024 {
            let msg = "磁盘剩余空间不足（<4 GiB），无法开始录制".to_string();
            shared.log(&format!("拒绝开录：{msg}（剩余 {} 字节）", free));
            return Err(msg);
        }
    }
    let (connected, obs_err) = {
        let s = shared.state.read().await;
        (s.recorder.obs.connected, s.recorder.obs.error.clone())
    };
    if !connected {
        let msg = format!(
            "OBS 未连接，无法开始录制{}",
            obs_err.map(|e| format!(": {e}")).unwrap_or_default()
        );
        shared.log(&format!("拒绝开录：{msg}"));
        *phase = Phase::Error;
        shared
            .with_state(|s| {
                s.recorder.state = "error".to_string();
                s.recorder.current = None;
                s.recorder.obs.error = Some(msg.clone());
            })
            .await;
        return Err(msg);
    }
    *phase = Phase::Armed;
    shared
        .with_state(|s| {
            s.recorder.state = "armed".to_string();
            s.recorder.current = None;
        })
        .await;
    // 若当前已在非大厅图内，立即开录
    let map_now = {
        let s = shared.state.read().await;
        if s.game.in_map && !s.game.in_hub {
            s.game.map.clone()
        } else {
            None
        }
    };
    if let Some(map) = map_now {
        start_session(shared, phase, active, map).await?;
    }
    Ok(())
}

async fn handle_disarm(
    shared: &Arc<Shared>,
    phase: &mut Phase,
    active: &mut Option<ActiveRec>,
) -> Result<(), String> {
    if *phase == Phase::Recording || active.is_some() {
        let _ = stop_session(shared, phase, active, "stopped").await;
    }
    *phase = Phase::Idle;
    shared
        .with_state(|s| {
            s.recorder.state = "idle".to_string();
            s.recorder.current = None;
        })
        .await;
    Ok(())
}

async fn set_start_error(shared: &Arc<Shared>, phase: &mut Phase, msg: String) {
    *phase = Phase::Error;
    *shared.live.write().unwrap_or_else(|e| e.into_inner()) = None;
    shared.log(&format!("开录/OBS 错误: {msg}"));
    let m2 = msg.clone();
    shared
        .with_state(|s| {
            s.recorder.state = "error".to_string();
            s.recorder.current = None;
            s.recorder.obs.error = Some(m2);
        })
        .await;
}

async fn start_session(
    shared: &Arc<Shared>,
    phase: &mut Phase,
    active: &mut Option<ActiveRec>,
    map: GameMap,
) -> Result<(), String> {
    if !shared.is_obs_connected() {
        let msg = "OBS 未连接，无法开录".to_string();
        set_start_error(shared, phase, msg.clone()).await;
        return Err(msg);
    }
    if active.is_some() {
        // 不应发生；先收尾旧场次
        let _ = stop_session(shared, phase, active, "stopped").await;
    }

    let mk = map_key(&map.area_sid, map.mode);
    let base_id = local_session_stamp(now_ms());
    let out_root = shared.out_root();
    let map_dir = out_root.join(&mk);
    let mut session_id = base_id.clone();
    let mut n = 1u32;
    while map_dir.join(&session_id).exists() {
        n += 1;
        session_id = format!("{}-{}", base_id, n);
        if n > 9999 {
            break;
        }
    }
    let session_dir = map_dir.join(&session_id);
    if let Err(e) = std::fs::create_dir_all(&session_dir) {
        let msg = format!("创建场次目录失败 ({}): {e}", session_dir.display());
        set_start_error(shared, phase, msg.clone()).await;
        return Err(msg);
    }

    // 若配置了专用场景，开录前切过去（失败不影响录制，只记日志）
    if let Some(scene) = shared.cfg.obs_scene.clone() {
        match shared
            .obs_request("SetCurrentProgramScene", json!({ "sceneName": scene }), Duration::from_secs(3))
            .await
        {
            Ok(_) => println!("[recorder] 已切到 OBS 场景: {scene}"),
            Err(e) => {
                eprintln!("[recorder] 切换 OBS 场景 '{scene}' 失败（忽略）: {e}");
                shared.log(&format!("切换 OBS 场景 '{scene}' 失败（忽略）: {e}"));
            }
        }
    }

    // 先订阅事件，避免错过 RecordStateChanged。
    // OBS 刚启动/刚连上时输出可能尚未就绪（code 207 "not ready"），短暂重试。
    let mut ev_rx = shared.obs_events.subscribe();
    let mut start_res: Result<serde_json::Value, String>;
    let mut attempt = 0u32;
    loop {
        attempt += 1;
        start_res = shared.obs_request("StartRecord", json!({}), Duration::from_secs(10)).await;
        match &start_res {
            Err(e) if attempt < 15 && (e.contains("not ready") || e.contains("207") || e.contains("未就绪")) => {
                tokio::time::sleep(std::time::Duration::from_millis(400)).await;
            }
            _ => break,
        }
    }
    if let Err(e) = start_res {
        let msg = format!("OBS StartRecord 失败: {e}");
        let _ = std::fs::remove_dir_all(&session_dir);
        *shared.live.write().unwrap_or_else(|e| e.into_inner()) = None;
        set_start_error(shared, phase, msg.clone()).await;
        return Err(msg);
    }
    let mut start_wall_ms = now_ms();
    let mut raw_path: Option<String> = None;
    if let Some(ObsEvent::RecordStateChanged { output_path, .. }) =
        obs::wait_record_state(&mut ev_rx, true, Duration::from_secs(5)).await
    {
        raw_path = output_path;
        start_wall_ms = now_ms();
    }

    let sf = SessionFile {
        v: 1,
        id: session_id.clone(),
        map_key: mk.clone(),
        area_sid: map.area_sid.clone(),
        area_id: map.area_id,
        mode: map.mode,
        title: map.title.clone(),
        status: "recording".to_string(),
        start_wall_ms,
        stop_wall_ms: None,
        offset_ms: 0,
        master: "master.mkv".to_string(),
        partial: false,
        room_count: 0,
        has_film: false,
        note: String::new(),
        raw_path: raw_path.clone(),
    };
    if let Err(e) = sessions::write_session_file(&session_dir, &sf) {
        eprintln!("[rec] 写 session.json 失败: {e}");
        shared.log(&format!(
            "写 session.json 失败 {}: {e}",
            session_dir.display()
        ));
    }

    // 开录即复制一份 map.json，断电后不依赖账本目录
    let ledger_root = shared.ledger_root();
    let map_src = ledger_root
        .join("maps")
        .join(format!("{mk}.json"));
    if map_src.is_file() {
        if let Err(e) = std::fs::copy(&map_src, session_dir.join("map.json")) {
            shared.log(&format!(
                "开录复制 map.json 失败 {}: {e}",
                session_dir.display()
            ));
        }
    }

    // 实时账本/即时切片用：写 session.json 成功后登记当前 live 场次（state 置 recording 前）
    *shared.live.write().unwrap_or_else(|e| e.into_inner()) = Some(LiveSession {
        session_dir: session_dir.clone(),
        map_key: mk.clone(),
        start_wall_ms,
        raw_path: raw_path.clone(),
    });

    *active = Some(ActiveRec {
        session_id: session_id.clone(),
        map_key: mk.clone(),
        session_dir,
        map: map.clone(),
        start_wall_ms,
    });
    *phase = Phase::Recording;
    let cur = CurrentRecording {
        session_id: session_id.clone(),
        map_key: mk.clone(),
        title: map.title.clone(),
        area_sid: map.area_sid.clone(),
        started_ms: start_wall_ms,
        elapsed_s: 0.0,
    };
    shared
        .with_state(|s| {
            s.recorder.state = "recording".to_string();
            s.recorder.current = Some(cur);
            s.recorder.obs.error = None;
        })
        .await;
    shared.log(&format!(
        "录制开始 session={} map={} ({}) start_wall_ms={} raw_path={}",
        session_id,
        map.title,
        mk,
        start_wall_ms,
        raw_path.as_deref().unwrap_or("")
    ));
    println!(
        "[rec] 开始录制 session={} map={} ({}) start_wall_ms={}",
        session_id, map.title, mk, start_wall_ms
    );
    Ok(())
}

async fn stop_session(
    shared: &Arc<Shared>,
    phase: &mut Phase,
    active: &mut Option<ActiveRec>,
    status: &str,
) -> Result<(), String> {
    let Some(rec) = active.take() else {
        *shared.live.write().unwrap_or_else(|e| e.into_inner()) = None;
        *phase = Phase::Armed;
        shared
            .with_state(|s| {
                s.recorder.state = "armed".to_string();
                s.recorder.current = None;
            })
            .await;
        return Ok(());
    };
    // 停录一开始即清空 live（任何 OBS 停录等待之前），避免实时账本/触发继续写入或调度
    *shared.live.write().unwrap_or_else(|e| e.into_inner()) = None;

    let mut note = String::new();
    let mut output_path: Option<String> = None;

    if shared.is_obs_connected() {
        let mut ev_rx = shared.obs_events.subscribe();
        match shared.obs_request("StopRecord", json!({}), Duration::from_secs(10)).await {
            Err(e) => note = format!("OBS StopRecord 失败: {e}"),
            Ok(_) => match obs::wait_record_state(&mut ev_rx, false, Duration::from_secs(10)).await {
                Some(ObsEvent::RecordStateChanged { output_path: Some(p), .. }) => {
                    output_path = Some(p);
                }
                _ => {
                    note = "未收到 OBS 停录事件或缺少 outputPath".to_string();
                }
            },
        }
    } else {
        note = "OBS 未连接，无法停录并取回录像".to_string();
    }

    let stop_wall_ms = now_ms();

    // 1. 移动 master.mkv
    let mut master_ok = false;
    if let Some(p) = &output_path {
        let src = PathBuf::from(p);
        let dst = rec.session_dir.join("master.mkv");
        if src.is_file() {
            match move_file(&src, &dst) {
                Ok(()) => master_ok = true,
                Err(e) => {
                    note = join_note(&[&note, &format!("移动录像失败: {e}")]);
                }
            }
        } else {
            note = join_note(&[&note, &format!("OBS 输出文件不存在: {p}")]);
        }
    }

    // 2. 复制时间窗内事件 → events.jsonl
    let ledger_root = shared.ledger_root();
    let (src_name, lines) =
        collect_ledger_lines(&ledger_root, rec.start_wall_ms, stop_wall_ms);
    let mut events_text = String::new();
    for l in &lines {
        events_text.push_str(l);
        events_text.push('\n');
    }
    if let Err(e) = std::fs::write(rec.session_dir.join("events.jsonl"), &events_text) {
        eprintln!("[rec] 写 events.jsonl 失败: {e}");
    }

    // 3. 统计 room_count / partial
    let mut cleared_rooms: HashSet<String> = HashSet::new();
    let mut has_closing_evt = false;
    for l in &lines {
        if let Ok(v) = serde_json::from_str::<Value>(l) {
            let ty = v.get("type").and_then(|x| x.as_str()).unwrap_or("");
            if ty == "room_clear" {
                if let Some(f) = v.get("from").and_then(|x| x.as_str()) {
                    cleared_rooms.insert(f.to_string());
                }
            }
            if matches!(ty, "map_complete" | "hub_enter" | "back_to_overworld") {
                has_closing_evt = true;
            }
        }
    }

    // 4. 复制 map.json
    let map_src = ledger_root
        .join("maps")
        .join(format!("{}.json", rec.map_key));
    if map_src.is_file() {
        if let Err(e) = std::fs::copy(&map_src, rec.session_dir.join("map.json")) {
            note = join_note(&[&note, &format!("复制 map.json 失败: {e}")]);
        }
    } else {
        note = join_note(&[&note, &format!("缺 map.json ({})", rec.map_key)]);
    }

    // 5. 写 session.json
    let sf = SessionFile {
        v: 1,
        id: rec.session_id.clone(),
        map_key: rec.map_key.clone(),
        area_sid: rec.map.area_sid.clone(),
        area_id: rec.map.area_id,
        mode: rec.map.mode,
        title: rec.map.title.clone(),
        status: status.to_string(),
        start_wall_ms: rec.start_wall_ms,
        stop_wall_ms: Some(stop_wall_ms),
        offset_ms: 0,
        master: "master.mkv".to_string(),
        partial: !has_closing_evt,
        room_count: cleared_rooms.len() as u32,
        has_film: rec.session_dir.join("film.mp4").is_file(),
        note: note.clone(),
        raw_path: None,
    };
    if let Err(e) = sessions::write_session_file(&rec.session_dir, &sf) {
        eprintln!("[rec] 写 session.json 失败: {e}");
        shared.log(&format!(
            "停止录制写 session.json 失败 {}: {e}",
            rec.session_dir.display()
        ));
    }

    *phase = Phase::Armed;
    shared
        .with_state(|s| {
            s.recorder.state = "armed".to_string();
            s.recorder.current = None;
            s.recorder.obs.error = None;
        })
        .await;
    shared.log(&format!(
        "停止录制 session={} status={} master_ok={} ledger={:?} events={} note={}",
        rec.session_id,
        status,
        master_ok,
        src_name,
        lines.len(),
        note
    ));
    println!(
        "[rec] 停止录制 session={} status={} master_ok={} ledger={:?} events={}",
        rec.session_id,
        status,
        master_ok,
        src_name,
        lines.len()
    );

    // 6. 异步 analyze（不阻塞状态机）；无 master 时跳过并记录 analyze_error
    let master_exist = rec.session_dir.join("master.mkv").is_file();
    if !master_exist {
        let err = format!("未找到 master 录像，无法分析：{note}");
        shared.set_analyze_error(&rec.session_dir, Some(err.clone()));
        shared.log(&format!(
            "停止录制后跳过分析 {}: {err}",
            rec.session_dir.display()
        ));
        sessions::refresh_sessions(shared).await;
        return Ok(());
    }
    sessions::spawn_analyze(shared.clone(), rec.session_dir.clone(), rec.map_key.clone());
    sessions::refresh_sessions(shared).await;
    Ok(())
}

// ---------------------------------------------------------------------------
// 进程监视（tasklist 每 2 秒）
// ---------------------------------------------------------------------------

#[cfg(windows)]
async fn check_celeste_running() -> Option<bool> {
    let tasklist = std::env::var("SystemRoot")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(|root| {
            PathBuf::from(root)
                .join("System32")
                .join("tasklist.exe")
        })
        .filter(|p| p.is_file())
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| "tasklist".to_string());
    let mut cmd = tokio::process::Command::new(tasklist);
    cmd.args(["/FI", "IMAGENAME eq Celeste.exe", "/NH", "/FO", "CSV"]);
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    cmd.stdin(std::process::Stdio::null());
    let out = tokio::time::timeout(Duration::from_secs(5), cmd.output())
        .await
        .ok()?
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout).to_ascii_lowercase();
    Some(text.contains("celeste.exe"))
}

#[cfg(not(windows))]
async fn check_celeste_running() -> Option<bool> {
    Some(false)
}

/// 监视 Celeste.exe 进程，写入 state.recorder.celeste.running 并通知录制状态机。
/// true 立即生效；false 需要连续 3 次采样确认，避免瞬时误判触发停录。
pub async fn run_process_watcher(shared: Arc<Shared>) {
    let mut last_reported: Option<bool> = None;
    let mut pending: Option<(bool, u32)> = None;
    loop {
        if let Some(running) = check_celeste_running().await {
            if last_reported == Some(running) {
                pending = None;
            } else {
                let count = match pending {
                    Some((v, c)) if v == running => c + 1,
                    _ => 1,
                };
                pending = Some((running, count));
                let fire = if running { true } else { count >= 3 };
                if fire {
                    pending = None;
                    last_reported = Some(running);
                    shared
                        .with_state(|s| s.recorder.celeste.running = running)
                        .await;
                    if running {
                        shared.log("Celeste 进程启动");
                    } else {
                        shared.log("Celeste 进程退出");
                    }
                    let _ = shared.rec_tx.send(RecMsg::GameRunning(running));
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(2000)).await;
    }
}
