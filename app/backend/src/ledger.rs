use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use tokio::sync::mpsc;

use crate::recorder::RecMsg;
use crate::state::{GameMap, GameState, LiveTrigger, Shared};

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct LedgerEvent {
    pub ts: u64,
    pub event_type: String,
    pub event: Value,
}

/// 记账本 tail 的附加跟踪信息（不进入状态树）
#[derive(Default, Debug, Clone)]
pub struct GameTrack {
    pub attempt_room: Option<String>,
}

fn ev_str(ev: &Value, key: &str) -> Option<String> {
    ev.get(key).and_then(|v| v.as_str()).map(|s| s.to_string())
}

fn ev_i64(ev: &Value, key: &str) -> Option<i64> {
    ev.get(key).and_then(|v| v.as_i64())
}

/// 把一条账本事件应用到 `game` 状态。返回需要通知录制状态机的事件（map_enter/hub_enter/back_to_overworld）。
pub fn apply_event(game: &mut GameState, track: &mut GameTrack, ev: &Value) -> Option<LedgerEvent> {
    let ty = ev.get("type").and_then(|v| v.as_str())?;
    let ts = ev.get("ts").and_then(|v| v.as_u64()).unwrap_or(0);
    match ty {
        "game_start" => {
            // 新一次游戏启动：整体状态清零（上一局可能异常退出留下 in_map 残留）
            *game = GameState { in_map: false, in_hub: false, room: None, map: None, attempt: 0, deaths: 0 };
            *track = GameTrack::default();
            None
        }
        "map_enter" => {
            let map = GameMap {
                area_sid: ev_str(ev, "area_sid").unwrap_or_default(),
                title: ev_str(ev, "title").unwrap_or_default(),
                mode: ev_i64(ev, "mode").unwrap_or(0),
                area_id: ev_i64(ev, "area_id").unwrap_or(0),
            };
            game.in_map = true;
            game.in_hub = false;
            game.map = Some(map);
            game.room = ev_str(ev, "room");
            game.attempt = 1;
            game.deaths = 0;
            track.attempt_room = None;
            Some(LedgerEvent { ts, event_type: ty.to_string(), event: ev.clone() })
        }
        "room_enter" => {
            let room = ev_str(ev, "room");
            let hub_flag = ev.get("hub").and_then(|v| v.as_bool()).unwrap_or(false);
            game.room = room;
            if !(hub_flag || game.in_hub) {
                // 非大厅换房：尝试次数/死亡重置
                if game.in_map {
                    game.attempt = 1;
                    game.deaths = 0;
                }
                track.attempt_room = None;
            }
            None
        }
        "attempt_start" => {
            let room = ev_str(ev, "room").or_else(|| game.room.clone());
            let kind = ev_str(ev, "kind").unwrap_or_default();
            let same = room.is_some() && track.attempt_room == room && room == game.room;
            match kind.as_str() {
                // respawn 必 +1
                "respawn" => {
                    if same {
                        game.attempt += 1;
                    } else if game.attempt == 0 {
                        game.attempt = 2;
                    } else {
                        game.attempt += 1;
                    }
                }
                // SL 读档：同房新尝试 +1，异房重置为 1
                "restore" => {
                    if same {
                        game.attempt += 1;
                    } else {
                        game.attempt = 1;
                    }
                }
                // enter：与 room_enter 成对，不重复加
                _ => {
                    if !same {
                        game.attempt = 1;
                    } else if game.attempt == 0 {
                        game.attempt = 1;
                    }
                }
            }
            track.attempt_room = room;
            None
        }
        "room_teleport" => {
            if let Some(to) = ev_str(ev, "to") {
                if !to.is_empty() {
                    game.room = Some(to);
                }
            }
            game.attempt = 1;
            game.deaths = 0;
            track.attempt_room = None;
            None
        }
        "death" => {
            game.deaths += 1;
            None
        }
        "hub_enter" => {
            game.in_hub = true;
            game.in_map = false;
            game.map = None;
            game.room = ev_str(ev, "room");
            game.attempt = 0;
            game.deaths = 0;
            track.attempt_room = None;
            Some(LedgerEvent { ts, event_type: ty.to_string(), event: ev.clone() })
        }
        "back_to_overworld" => {
            game.in_hub = false;
            game.in_map = false;
            game.map = None;
            game.room = None;
            game.attempt = 0;
            game.deaths = 0;
            track.attempt_room = None;
            Some(LedgerEvent { ts, event_type: ty.to_string(), event: ev.clone() })
        }
        // map_complete / room_clear / warp / map_exit / state_restore / heartbeat / mark / game_start
        _ => None,
    }
}

/// 行缓冲：处理 BOM、半行（等换行才产出）。
#[derive(Default, Debug)]
pub struct LineBuffer {
    pending: Vec<u8>,
    bom_checked: bool,
}

impl LineBuffer {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn reset(&mut self) {
        self.pending.clear();
        self.bom_checked = false;
    }
    pub fn push(&mut self, data: &[u8]) {
        self.pending.extend_from_slice(data);
    }
    pub fn take_lines(&mut self) -> Vec<String> {
        if !self.bom_checked && !self.pending.is_empty() {
            const BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];
            if self.pending.len() >= 3 {
                if self.pending.starts_with(&BOM) {
                    self.pending.drain(..3);
                }
                self.bom_checked = true;
            } else if !BOM.starts_with(&self.pending[..]) {
                // 开头已足够判断不是 BOM
                self.bom_checked = true;
            }
        }
        let Some(pos) = self.pending.iter().rposition(|b| *b == b'\n') else {
            return Vec::new();
        };
        let complete: Vec<u8> = self.pending[..=pos].to_vec();
        self.pending.drain(..=pos);
        let text = String::from_utf8_lossy(&complete);
        text.lines()
            .map(|l| l.trim().trim_start_matches('\u{feff}').to_string())
            .filter(|l| !l.is_empty())
            .collect()
    }
}

fn read_from(path: &Path, offset: u64) -> std::io::Result<Vec<u8>> {
    let mut f = File::open(path)?;
    f.seek(SeekFrom::Start(offset))?;
    let mut data = Vec::new();
    f.read_to_end(&mut data)?;
    Ok(data)
}

/// 在 `<ledger_root>/events/` 里找修改时间最新的 `*.jsonl`（并列时按文件名更大者）。
pub fn latest_events_file(events_dir: &Path) -> Option<PathBuf> {
    let rd = std::fs::read_dir(events_dir).ok()?;
    let mut best: Option<(u64, String, PathBuf)> = None;
    for ent in rd.flatten() {
        let p = ent.path();
        if !p.is_file() {
            continue;
        }
        let name = match p.file_name().and_then(|n| n.to_str()) {
            Some(n) => n.to_string(),
            None => continue,
        };
        if !name.ends_with(".jsonl") {
            continue;
        }
        let mtime = ent
            .metadata()
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let better = match &best {
            None => true,
            Some((bm, bn, _)) => (mtime, &name) > (*bm, bn),
        };
        if better {
            best = Some((mtime, name, p));
        }
    }
    best.map(|(_, _, p)| p)
}

/// 启动时定位最新账本及其当前字节长度（从末尾续读，跳过已有历史事件）。
fn initial_tail_state(events_dir: &Path) -> Option<(PathBuf, u64)> {
    let path = latest_events_file(events_dir)?;
    let len = std::fs::metadata(&path).ok()?.len();
    Some((path, len))
}

static LAST_LIVE_WRITE_ERR_MS: AtomicU64 = AtomicU64::new(0);

/// 录制中实时追加一行事件到 `<session_dir>/events.jsonl`；失败限频记录。
fn append_live_event_line(shared: &Shared, session_dir: &Path, line: &str) {
    use std::io::Write;
    let path = session_dir.join("events.jsonl");
    let res = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .and_then(|mut f| f.write_all(format!("{line}\n").as_bytes()));
    if let Err(e) = res {
        let now = crate::util::now_ms();
        let prev = LAST_LIVE_WRITE_ERR_MS.load(Ordering::Relaxed);
        if now.saturating_sub(prev) >= 5000 {
            LAST_LIVE_WRITE_ERR_MS.store(now, Ordering::Relaxed);
            eprintln!("[ledger] 实时写 events.jsonl 失败 {}: {e}", path.display());
            shared.log(&format!("实时写 events.jsonl 失败 {}: {e}", path.display()));
        }
    }
}

/// 后台账本 tail：每 200ms 轮询最新账本文件，按字节偏移续读，解析完整行。
/// 录制中同步把事件实时追加到 live 场次 events.jsonl，并在过房/通关时触发即时切片。
pub async fn run_tailer(shared: Arc<Shared>, rec_tx: mpsc::UnboundedSender<RecMsg>) {
    let mut current_ledger_root: Option<PathBuf> = None;
    let mut file: Option<PathBuf> = None;
    let mut offset: u64 = 0;
    let mut buf = LineBuffer::new();
    let mut track = GameTrack::default();
    loop {
        tokio::time::sleep(Duration::from_millis(200)).await;
        // 运行期 ledger_root 可变（settings.set）；每次轮询读取，目录变化时重置定位。
        let ledger_root = shared.ledger_root();
        if current_ledger_root.as_deref() != Some(ledger_root.as_path()) {
            let switched = current_ledger_root.is_some();
            current_ledger_root = Some(ledger_root.clone());
            file = None;
            offset = 0;
            buf.reset();
            track = GameTrack::default();
            if switched {
                {
                    let mut st = shared.state.write().await;
                    st.game = GameState {
                        in_map: false,
                        in_hub: false,
                        room: None,
                        map: None,
                        attempt: 0,
                        deaths: 0,
                    };
                }
                shared.touch();
            }
            // 启动或切换账本目录时，若已有历史账本，从当前末尾开始续读：
            // 不重放旧 map_enter/room_clear 把磁盘恢复的 project 覆盖成 live 快照。
            let events_dir = ledger_root.join("events");
            if let Some((path, len)) = initial_tail_state(&events_dir) {
                println!(
                    "[ledger] tail {}（跳过已有 {} 字节历史事件）",
                    path.display(),
                    len
                );
                file = Some(path);
                offset = len;
            }
        }
        let events_dir = ledger_root.join("events");
        let Some(path) = latest_events_file(&events_dir) else {
            continue;
        };
        if file.as_deref() != Some(path.as_path()) {
            file = Some(path.clone());
            offset = 0;
            buf.reset();
            // 切换到新一次游戏启动的账本：清掉旧一局残留的 game 状态。
            track = GameTrack::default();
            {
                let mut st = shared.state.write().await;
                st.game = GameState { in_map: false, in_hub: false, room: None, map: None, attempt: 0, deaths: 0 };
            }
            shared.touch();
            println!("[ledger] tail {}", path.display());
        }
        let len = match std::fs::metadata(&path) {
            Ok(m) => m.len(),
            Err(_) => continue,
        };
        if len < offset {
            // 文件被截断/重写
            offset = 0;
            buf.reset();
        }
        if len == offset {
            continue;
        }
        let data = match read_from(&path, offset) {
            Ok(d) => d,
            Err(_) => continue,
        };
        if data.is_empty() {
            continue;
        }
        offset += data.len() as u64;
        buf.push(&data);
        let lines = buf.take_lines();
        if lines.is_empty() {
            continue;
        }
        let live_snapshot = shared
            .live
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let mut rec_events = Vec::new();
        let mut live_triggers: Vec<LiveTrigger> = Vec::new();
        {
            let mut st = shared.state.write().await;
            for line in lines {
                let ev: Value = match serde_json::from_str(&line) {
                    Ok(v) => v,
                    Err(e) => {
                        eprintln!("[ledger] 跳过无法解析的行: {e}");
                        continue;
                    }
                };
                let ty = ev.get("type").and_then(|v| v.as_str()).unwrap_or("");
                let ev_ts = ev.get("ts").and_then(|v| v.as_u64()).unwrap_or(0);
                if let Some(live) = &live_snapshot {
                    if ev_ts >= live.start_wall_ms.saturating_sub(500) {
                        if let Ok(js) = serde_json::to_string(&ev) {
                            append_live_event_line(&shared, &live.session_dir, &js);
                        }
                        match ty {
                            "room_clear" | "room_teleport" => {
                                let room = ev
                                    .get("from")
                                    .and_then(|v| v.as_str())
                                    .map(|s| s.to_string());
                                live_triggers.push(LiveTrigger {
                                    session_dir: live.session_dir.clone(),
                                    map_key: live.map_key.clone(),
                                    room,
                                    ts: ev_ts,
                                });
                            }
                            "map_complete" => {
                                let room = ev
                                    .get("room")
                                    .and_then(|v| v.as_str())
                                    .map(|s| s.to_string());
                                live_triggers.push(LiveTrigger {
                                    session_dir: live.session_dir.clone(),
                                    map_key: live.map_key.clone(),
                                    room,
                                    ts: ev_ts,
                                });
                            }
                            _ => {}
                        }
                    }
                }
                // 进入（非大厅）地图：立刻用 mod 导出的 map.json 摆出整张图的房间卡片，
                // 录制中也实时点亮，不必等停录分析。
                if ty == "map_enter" {
                    if let Some(newp) = crate::live::build_live_project(&ledger_root, &ev) {
                        st.project = newp;
                        st.selection.room = None;
                        st.player = crate::state::PlayerState::default();
                        println!("[live] 载入地图视图 {}", st.project.map_key.as_deref().unwrap_or("?"));
                    }
                }
                if let Some(le) = apply_event(&mut st.game, &mut track, &ev) {
                    rec_events.push(le);
                }
                if ty != "map_enter" {
                    crate::live::apply_live_event(&mut st.project, &ev);
                }
            }
        }
        shared.touch();
        for le in rec_events {
            let _ = rec_tx.send(RecMsg::Ledger(le));
        }
        for tr in live_triggers {
            let _ = shared.live_tx.send(tr);
        }
    }
}

/// 从账本文件里取 [start_ms-5000, stop_ms+5000] 时间窗内的原始事件行。
/// 返回 (来源账本文件名, 行列表)。优先取窗口内有内容的最新账本文件。
pub fn collect_ledger_lines(
    ledger_root: &Path,
    start_ms: u64,
    stop_ms: u64,
) -> (Option<String>, Vec<String>) {
    let dir = ledger_root.join("events");
    let mut files: Vec<(u64, String, PathBuf)> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for ent in rd.flatten() {
            let p = ent.path();
            if !p.is_file() {
                continue;
            }
            let name = match p.file_name().and_then(|n| n.to_str()) {
                Some(n) => n.to_string(),
                None => continue,
            };
            if !name.ends_with(".jsonl") {
                continue;
            }
            let mtime = ent
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            files.push((mtime, name, p));
        }
    }
    files.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
    let latest_name = files.first().map(|f| f.1.clone());
    let lo = start_ms.saturating_sub(15000) as i64;
    let hi = stop_ms.saturating_add(3000) as i64;
    for (_, name, path) in &files {
        let content = match std::fs::read_to_string(path) {
            Ok(c) => c,
            Err(_) => continue,
        };
        // (ts, type, raw line) within the loose window
        let mut evs: Vec<(i64, String, String)> = Vec::new();
        for line in content.lines() {
            let l = line.trim().trim_start_matches('\u{feff}');
            if l.is_empty() {
                continue;
            }
            if let Ok(v) = serde_json::from_str::<Value>(l) {
                if let Some(ts) = v.get("ts").and_then(|x| x.as_i64()) {
                    if ts >= lo && ts <= hi {
                        let ty = v.get("type").and_then(|x| x.as_str()).unwrap_or("").to_string();
                        evs.push((ts, ty, l.to_string()));
                    }
                }
            }
        }
        if evs.is_empty() {
            continue;
        }
        // 本场的 map_enter 发生在开录前一点点：取「不晚于 start+2s 的最后一个 map_enter」为起点。
        let anchor = evs
            .iter()
            .rposition(|(ts, ty, _)| ty == "map_enter" && *ts <= start_ms as i64 + 2000)
            .or_else(|| evs.iter().position(|(_, ty, _)| ty == "map_enter"));
        let Some(a) = anchor else {
            return (Some(name.clone()), evs.into_iter().map(|x| x.2).collect());
        };
        // 从本场 map_enter 起截取，遇到下一场的 map_enter 立即停（换图时旧场不能把新图事件带进来）；
        // 回到大厅/选关（hub_enter/back_to_overworld）即收尾，后续大厅内事件不要。
        let mut out: Vec<String> = Vec::new();
        for (i, (_, ty, l)) in evs.iter().enumerate().skip(a) {
            if i > a && ty == "map_enter" {
                break;
            }
            out.push(l.clone());
            if ty == "hub_enter" || ty == "back_to_overworld" {
                break;
            }
        }
        return (Some(name.clone()), out);
    }
    (latest_name, Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn game() -> GameState {
        GameState { in_map: false, in_hub: false, room: None, map: None, attempt: 0, deaths: 0 }
    }

    #[test]
    fn ledger_flow_attempts_and_game_state() {
        let mut g = game();
        let mut t = GameTrack::default();

        // 进图
        let enter = json!({"v":1,"ts":1000,"type":"map_enter","area_sid":"Celeste/1-ForsakenCity","area_id":1,"mode":0,"title":"Forsaken City","room":"1-A","kind":"enter"});
        let trig = apply_event(&mut g, &mut t, &enter);
        assert!(trig.is_some());
        assert_eq!(trig.unwrap().event_type, "map_enter");
        assert!(g.in_map && !g.in_hub);
        assert_eq!(g.map.as_ref().unwrap().area_sid, "Celeste/1-ForsakenCity");
        assert_eq!(g.map.as_ref().unwrap().title, "Forsaken City");
        assert_eq!(g.room.as_deref(), Some("1-A"));
        assert_eq!((g.attempt, g.deaths), (1, 0));

        // room_enter + attempt_start(enter) 成对：attempt 仍为 1
        apply_event(&mut g, &mut t, &json!({"ts":1001,"type":"room_enter","room":"1-A","hub":false,"kind":"normal"}));
        apply_event(&mut g, &mut t, &json!({"ts":1002,"type":"attempt_start","room":"1-A","kind":"enter"}));
        assert_eq!((g.attempt, g.deaths), (1, 0));

        // 死亡 respawn → attempt=2 deaths=1
        apply_event(&mut g, &mut t, &json!({"ts":1100,"type":"death","room":"1-A"}));
        apply_event(&mut g, &mut t, &json!({"ts":1200,"type":"attempt_start","room":"1-A","kind":"respawn"}));
        assert_eq!((g.attempt, g.deaths), (2, 1));

        // 再一次死亡 respawn → attempt=3 deaths=2
        apply_event(&mut g, &mut t, &json!({"ts":1300,"type":"death","room":"1-A"}));
        apply_event(&mut g, &mut t, &json!({"ts":1400,"type":"attempt_start","room":"1-A","kind":"respawn"}));
        assert_eq!((g.attempt, g.deaths), (3, 2));

        // SL 读档 restore → attempt=4
        apply_event(&mut g, &mut t, &json!({"ts":1450,"type":"attempt_start","room":"1-A","kind":"restore"}));
        assert_eq!(g.attempt, 4);

        // 换房：attempt/deaths 重置
        apply_event(&mut g, &mut t, &json!({"ts":2000,"type":"room_clear","from":"1-A","to":"2-B","dir":[1,0]}));
        apply_event(&mut g, &mut t, &json!({"ts":2001,"type":"room_enter","room":"2-B","hub":false,"kind":"normal"}));
        apply_event(&mut g, &mut t, &json!({"ts":2002,"type":"attempt_start","room":"2-B","kind":"enter"}));
        assert_eq!(g.room.as_deref(), Some("2-B"));
        assert_eq!((g.attempt, g.deaths), (1, 0));

        // 吃心 → 回大厅
        apply_event(&mut g, &mut t, &json!({"ts":3000,"type":"map_complete","area_sid":"Celeste/1-ForsakenCity","room":"2-B"}));
        apply_event(&mut g, &mut t, &json!({"ts":3100,"type":"map_exit","area_sid":"Celeste/1-ForsakenCity","room":"2-B","reason":"complete"}));
        // map_exit 不触发停录（由 hub_enter/back_to_overworld 触发）
        assert!(apply_event(&mut g, &mut t, &json!({"ts":3150,"type":"map_exit","reason":"complete"})).is_none());
        let hub = apply_event(&mut g, &mut t, &json!({"ts":3200,"type":"hub_enter","room":"lobby","hub_kind":"after_complete"}));
        assert_eq!(hub.unwrap().event_type, "hub_enter");
        assert!(g.in_hub && !g.in_map);
        assert!(g.map.is_none());
        assert_eq!((g.attempt, g.deaths), (0, 0));
        // 大厅内 room_enter 不重置 attempt
        apply_event(&mut g, &mut t, &json!({"ts":3300,"type":"room_enter","room":"lobby2","hub":true,"kind":"normal"}));
        assert_eq!(g.room.as_deref(), Some("lobby2"));
        assert_eq!((g.attempt, g.deaths), (0, 0));

        // back_to_overworld
        apply_event(&mut g, &mut t, &json!({"ts":3400,"type":"back_to_overworld"}));
        assert!(!g.in_hub && !g.in_map && g.room.is_none() && g.map.is_none());
    }

    #[test]
    fn ledger_room_teleport_updates_room_without_trigger() {
        let mut g = game();
        let mut t = GameTrack::default();

        let enter = json!({"ts":1000,"type":"map_enter","area_sid":"Celeste/1-ForsakenCity","area_id":1,"mode":0,"title":"Forsaken City","room":"1-A","kind":"enter"});
        assert!(apply_event(&mut g, &mut t, &enter).is_some());
        apply_event(&mut g, &mut t, &json!({"ts":1100,"type":"death","room":"1-A"}));
        assert_eq!((g.attempt, g.deaths), (1, 1));

        let tele = json!({"ts":1200,"type":"room_teleport","area_sid":"Celeste/1-ForsakenCity","from":"1-A","to":"2-B","reason":"teleport"});
        assert!(apply_event(&mut g, &mut t, &tele).is_none());
        assert_eq!(g.room.as_deref(), Some("2-B"));
        assert_eq!((g.attempt, g.deaths), (1, 0));
        assert!(t.attempt_room.is_none());

        // 空 to 保留原 room
        let tele_empty = json!({"ts":1300,"type":"room_teleport","from":"2-B","to":""});
        assert!(apply_event(&mut g, &mut t, &tele_empty).is_none());
        assert_eq!(g.room.as_deref(), Some("2-B"));
    }

    #[test]
    fn line_buffer_handles_partial_and_bom() {
        let mut lb = LineBuffer::new();
        lb.push(&[0xEF, 0xBB, 0xBF]);
        lb.push(b"{\"a\":1}\n{\"b\":");
        let l1 = lb.take_lines();
        assert_eq!(l1, vec!["{\"a\":1}".to_string()]);
        lb.push(b"2}\r\n\n{\"c\":3}\n");
        let l2 = lb.take_lines();
        assert_eq!(l2, vec!["{\"b\":2}".to_string(), "{\"c\":3}".to_string()]);
        assert!(lb.take_lines().is_empty());
        // 无 BOM 且首个字符非 BOM
        let mut lb2 = LineBuffer::new();
        lb2.push(b"{\"x\":1}\n");
        assert_eq!(lb2.take_lines(), vec!["{\"x\":1}".to_string()]);
        lb2.reset();
        lb2.push(&[0xEF]);
        assert!(lb2.take_lines().is_empty());
        lb2.push(&[0xBB, 0xBF]);
        lb2.push(b"{\"y\":2}\n");
        assert_eq!(lb2.take_lines(), vec!["{\"y\":2}".to_string()]);
    }

    #[test]
    fn initial_tail_skips_existing_history() {
        let dir = std::env::temp_dir().join(format!("cc_ledger_init_{}", std::process::id()));
        let events = dir.join("events");
        std::fs::create_dir_all(&events).unwrap();
        let f = events.join("events_20261217-000000.jsonl");
        let old = "{\"ts\":1,\"type\":\"map_enter\"}\n{\"ts\":2,\"type\":\"room_clear\"}\n";
        std::fs::write(&f, old).unwrap();
        let (path, offset) = initial_tail_state(&events).expect("state");
        assert_eq!(path, f);
        assert_eq!(offset, old.len() as u64);
        // 追加新事件后从旧长度续读只会读到新增内容（历史事件不会重放覆盖 project）
        let new_line = "{\"ts\":3,\"type\":\"attempt_start\"}\n";
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new().append(true).open(&f).unwrap();
        file.write_all(new_line.as_bytes()).unwrap();
        assert_eq!(read_from(&f, offset).unwrap(), new_line.as_bytes());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn collect_window_filters_by_ts() {
        let dir = std::env::temp_dir().join(format!("cc_ledger_test_{}", std::process::id()));
        let events = dir.join("events");
        std::fs::create_dir_all(&events).unwrap();
        let f = events.join("events_20261216-213000.jsonl");
        let content = [
            r#"{"ts":1000,"type":"map_enter"}"#,
            r#"{"ts":5000,"type":"room_enter"}"#,
            r#"{"ts":9000,"type":"death"}"#,
            r#"{"ts":999999,"type":"hub_enter"}"#,
        ]
        .join("\n");
        std::fs::write(&f, content + "\n").unwrap();
        let (name, lines) = collect_ledger_lines(&dir, 6000, 7000);
        assert_eq!(name.as_deref(), Some("events_20261216-213000.jsonl"));
        // 窗口 [1000, 12000] → 前三条
        assert_eq!(lines.len(), 3);
        assert!(lines[0].contains("map_enter"));
        assert!(!lines.iter().any(|l| l.contains("hub_enter")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
