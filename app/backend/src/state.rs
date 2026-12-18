use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{broadcast, mpsc, oneshot, Notify, RwLock};

use crate::config::Config;
use crate::obs::{ObsEvent, ObsReq};
use crate::recorder::RecMsg;

/// 控制台状态树的根（字段与 docs/契约.md §5 对应）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AppState {
    pub app: AppInfo,
    pub recorder: RecorderState,
    pub game: GameState,
    pub project: ProjectView,
    pub session_list: Vec<SessionSummary>,
    pub selection: Selection,
    pub player: PlayerState,
    pub export: ExportState,
    pub plugins: Vec<PluginState>,
    /// 画布视图（view.set / view.fit 回写；前端执行渲染）
    #[serde(default)]
    pub view: ViewState,
    /// 设置视图（保存位置 / 默认值 / 是否录制中）
    #[serde(default)]
    pub settings: SettingsView,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct SettingsView {
    #[serde(default)]
    pub software_root: String,
    #[serde(default)]
    pub out_root: String,
    #[serde(default)]
    pub ledger_root: String,
    #[serde(default)]
    pub out_root_default: String,
    #[serde(default)]
    pub ledger_root_default: String,
    #[serde(default)]
    pub recording: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AppInfo {
    pub version: String,
    pub out_root: String,
    pub port: u16,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RecorderState {
    /// idle | armed | recording | error
    pub state: String,
    pub obs: ObsStatus,
    pub celeste: CelesteStatus,
    /// null | {...}
    pub current: Option<CurrentRecording>,
    /// 输出盘（out_root 所在卷）剩余字节；每 5 秒刷新
    #[serde(default)]
    pub disk_free_bytes: u64,
    /// 剩余空间低于 2 GiB
    #[serde(default)]
    pub disk_low: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ObsStatus {
    pub connected: bool,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CelesteStatus {
    pub running: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CurrentRecording {
    pub session_id: String,
    pub map_key: String,
    pub title: String,
    pub area_sid: String,
    pub started_ms: u64,
    pub elapsed_s: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GameState {
    pub in_map: bool,
    pub in_hub: bool,
    pub room: Option<String>,
    pub map: Option<GameMap>,
    pub attempt: i64,
    pub deaths: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct GameMap {
    pub area_sid: String,
    pub title: String,
    pub mode: i64,
    pub area_id: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct ProjectView {
    pub map_key: Option<String>,
    pub title: Option<String>,
    pub area_sid: Option<String>,
    pub mode: Option<i64>,
    pub map: Option<ProjectMap>,
    pub rooms: Vec<ProjectRoom>,
    pub chain: Vec<String>,
    /// 成片片段对应的到访序列（按 chain 顺序，录制中末尾可多一条 live）
    #[serde(default)]
    pub visits: Vec<Visit>,
    pub sessions: Vec<String>,
    pub warnings: Vec<String>,
    /// 玩家前进方向（按首次出现去重后的房间序列，loop 标记单出口折返）
    #[serde(default)]
    pub forward_path: Vec<ForwardNode>,
    /// 是否存在自定义渲染顺序（render_order.json）
    #[serde(default)]
    pub render_custom: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct VisitNode {
    pub kind: String,
    #[serde(default)]
    pub idx: Option<i64>,
    #[serde(default)]
    pub x: Option<f64>,
    #[serde(default)]
    pub y: Option<f64>,
    #[serde(default)]
    pub rx: f64,
    #[serde(default)]
    pub ry: f64,
    #[serde(default)]
    pub t: Option<f64>,
}

fn default_status() -> String {
    "done".to_string()
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Visit {
    pub room: String,
    #[serde(default)]
    pub order: Option<i64>,
    #[serde(default = "default_status")]
    pub status: String,
    #[serde(default)]
    pub nodes: Vec<VisitNode>,
    #[serde(default)]
    pub spliced: bool,
    #[serde(default)]
    pub pieces: i64,
}

impl Default for Visit {
    fn default() -> Self {
        Self {
            room: String::new(),
            order: None,
            status: default_status(),
            nodes: Vec::new(),
            spliced: false,
            pieces: 0,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq)]
pub struct SpawnPoint {
    #[serde(default)]
    pub rx: f64,
    #[serde(default)]
    pub ry: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq)]
pub struct ClipPiece {
    #[serde(default)]
    pub start: f64,
    #[serde(default)]
    pub end: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq)]
pub struct ForwardNode {
    pub room: String,
    #[serde(rename = "loop")]
    pub loop_node: bool,
}

/// 由成片渲染顺序 chain 计算 forward_path：按首次出现去重；
/// 某房在 chain 里处于 `X, room, X` 形态（X != room）时标记 loop=true。
pub fn forward_path_from_chain(chain: &[String]) -> Vec<ForwardNode> {
    let mut seen: Vec<String> = Vec::new();
    for room in chain {
        if !seen.contains(room) {
            seen.push(room.clone());
        }
    }
    seen.into_iter()
        .map(|room| {
            let mut loop_node = false;
            for i in 1..chain.len().saturating_sub(1) {
                if chain[i] == room
                    && chain[i - 1] == chain[i + 1]
                    && chain[i - 1] != room
                {
                    loop_node = true;
                    break;
                }
            }
            ForwardNode { room, loop_node }
        })
        .collect()
}

#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq, Copy)]
pub struct Bounds {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct ProjectMap {
    pub bounds: Bounds,
    pub start: String,
    #[serde(default)]
    pub strawberries_total: Option<i64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq)]
pub struct RoomClip {
    pub id: String,
    pub kind: String,
    pub label: String,
    pub url: Option<String>,
    pub start: f64,
    pub end: f64,
    pub order: Option<i64>,
    pub in_film: bool,
    pub berry: bool,
    pub entry: Option<String>,
    pub exit: Option<String>,
    #[serde(default)]
    pub route: Vec<VisitNode>,
    #[serde(default)]
    pub pieces: Vec<ClipPiece>,
    #[serde(default)]
    pub spliced: bool,
    #[serde(default)]
    pub checkpoint_count: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct ProjectRoom {
    pub name: String,
    pub bounds: Bounds,
    /// cleared | tried | unvisited
    pub state: String,
    pub attempts: i64,
    pub deaths: i64,
    pub order: Option<i64>,
    pub heart: bool,
    pub clip_url: Option<String>,
    #[serde(default)]
    pub berry: bool,
    #[serde(default)]
    pub clips: Vec<RoomClip>,
    #[serde(default)]
    pub spawns: Vec<SpawnPoint>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionSummary {
    pub id: String,
    pub map_key: String,
    pub title: String,
    pub started_iso: String,
    pub status: String,
    pub complete: bool,
    pub has_film: bool,
    pub rooms: usize,
    #[serde(default)]
    pub has_cutlist: bool,
    #[serde(default)]
    pub analyzing: bool,
    #[serde(default)]
    pub analyze_error: Option<String>,
    /// 该场次在 merge.json.extra_sessions 中（已合并为补录）
    #[serde(default)]
    pub merged: bool,
    /// 该场次不属于 base 且不在 extras（默认被隔离）
    #[serde(default)]
    pub isolated: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct Selection {
    pub room: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PlayerState {
    pub room: Option<String>,
    pub url: Option<String>,
    pub playing: bool,
    pub duration: f64,
    pub time: f64,
}

impl Default for PlayerState {
    fn default() -> Self {
        Self { room: None, url: None, playing: false, duration: 0.0, time: 0.0 }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ExportState {
    /// idle | running | done | error
    pub status: String,
    pub progress: f64,
    pub message: String,
    pub output: Option<String>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PluginState {
    pub id: String,
    pub name: String,
    pub version: String,
    pub enabled: bool,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ViewState {
    pub zoom: f64,
    pub pan_x: f64,
    pub pan_y: f64,
    /// 每次 view.fit 自增，前端可据此触发适配整图
    pub fit_nonce: u64,
}

impl Default for ViewState {
    fn default() -> Self {
        Self { zoom: 1.0, pan_x: 0.0, pan_y: 0.0, fit_nonce: 0 }
    }
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            app: AppInfo { version: env!("CARGO_PKG_VERSION").to_string(), out_root: String::new(), port: 8765 },
            recorder: RecorderState {
                state: "idle".to_string(),
                obs: ObsStatus { connected: false, error: None },
                celeste: CelesteStatus { running: false },
                current: None,
                disk_free_bytes: 0,
                disk_low: false,
            },
            game: GameState { in_map: false, in_hub: false, room: None, map: None, attempt: 0, deaths: 0 },
            project: ProjectView::default(),
            session_list: Vec::new(),
            selection: Selection::default(),
            player: PlayerState::default(),
            export: ExportState {
                status: "idle".to_string(),
                progress: 0.0,
                message: String::new(),
                output: None,
                error: None,
            },
            plugins: Vec::new(),
            view: ViewState::default(),
            settings: SettingsView::default(),
        }
    }
}

/// 分析任务注册表：正在分析的场次目录与最近一次失败原因。
#[derive(Default)]
pub struct AnalyzeRegistry {
    pub analyzing: std::collections::HashSet<String>,
    pub errors: std::collections::HashMap<String, String>,
}

/// 运行期可变路径状态（settings.set 后更新）。
#[derive(Clone, Debug)]
pub struct PathsState {
    pub out_root: PathBuf,
    pub ledger_root: PathBuf,
}

/// 录制中的实时场次（实时账本追加 + 即时切片触发用）。
#[derive(Clone, Debug)]
pub struct LiveSession {
    pub session_dir: PathBuf,
    pub map_key: String,
    pub start_wall_ms: u64,
    pub raw_path: Option<String>,
}

/// 即时切片触发（tailer -> live_clip_loop）。
#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct LiveTrigger {
    pub session_dir: PathBuf,
    pub map_key: String,
    pub room: Option<String>,
    pub ts: u64,
}

/// 进程级共享上下文。
pub struct Shared {
    pub cfg: Config,
    pub state: RwLock<AppState>,
    pub dirty: AtomicBool,
    pub state_notify: Notify,
    /// 推送给所有 WebSocket 订阅者的已序列化消息
    pub ws_tx: broadcast::Sender<String>,
    pub obs_req_tx: mpsc::UnboundedSender<ObsReq>,
    pub obs_events: broadcast::Sender<ObsEvent>,
    pub rec_tx: mpsc::UnboundedSender<RecMsg>,
    pub obs_connected: AtomicBool,
    pub analyze: std::sync::Mutex<AnalyzeRegistry>,
    /// 运行期可变路径（out_root / ledger_root）
    pub paths: std::sync::RwLock<PathsState>,
    /// 当前正在录制的场次（无则 None）
    pub live: std::sync::RwLock<Option<LiveSession>>,
    /// 即时切片与停录后全量 analyze 互斥
    pub live_clip_gate: tokio::sync::Mutex<()>,
    /// 即时切片触发通道
    pub live_tx: mpsc::UnboundedSender<LiveTrigger>,
}

impl Shared {
    /// 标记状态已变化，由 publisher 合并节流后广播。
    pub fn touch(&self) {
        self.dirty.store(true, Ordering::SeqCst);
        self.state_notify.notify_one();
    }

    pub fn set_obs_connected(&self, v: bool) {
        self.obs_connected.store(v, Ordering::SeqCst);
    }

    pub fn is_obs_connected(&self) -> bool {
        self.obs_connected.load(Ordering::SeqCst)
    }

    pub fn out_root(&self) -> PathBuf {
        self.paths
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .out_root
            .clone()
    }

    pub fn ledger_root(&self) -> PathBuf {
        self.paths
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .ledger_root
            .clone()
    }

    /// 更新运行期路径（None = 不改该项）。
    pub fn set_paths(&self, out_root: Option<PathBuf>, ledger_root: Option<PathBuf>) {
        let mut p = self.paths.write().unwrap_or_else(|e| e.into_inner());
        if let Some(v) = out_root {
            p.out_root = v;
        }
        if let Some(v) = ledger_root {
            p.ledger_root = v;
        }
    }

    /// 构造当前 SettingsView（读运行期路径 + 默认值 + 录制状态）。
    pub async fn settings_view(&self) -> SettingsView {
        let recording = self.state.read().await.recorder.state == "recording";
        let (out_root, ledger_root) = {
            let p = self.paths.read().unwrap_or_else(|e| e.into_inner());
            (p.out_root.clone(), p.ledger_root.clone())
        };
        SettingsView {
            software_root: self.cfg.software_root.to_string_lossy().to_string(),
            out_root: out_root.to_string_lossy().to_string(),
            ledger_root: ledger_root.to_string_lossy().to_string(),
            out_root_default: self.cfg.out_root_default.to_string_lossy().to_string(),
            ledger_root_default: self.cfg.ledger_root_default.to_string_lossy().to_string(),
            recording,
        }
    }

    /// 刷新 state.settings 并返回最新 SettingsView。
    pub async fn sync_settings_view(&self) -> SettingsView {
        let sv = self.settings_view().await;
        let sv2 = sv.clone();
        self.with_state(|s| s.settings = sv2).await;
        sv
    }

    fn analyze_key(dir: &std::path::Path) -> String {
        dir.to_string_lossy().to_string()
    }

    fn analyze_lock(&self) -> std::sync::MutexGuard<'_, AnalyzeRegistry> {
        self.analyze.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 尝试开始分析；同一目录已在分析中返回 false。
    pub fn begin_analyze(&self, dir: &std::path::Path) -> bool {
        let key = Self::analyze_key(dir);
        let mut reg = self.analyze_lock();
        reg.analyzing.insert(key)
    }

    pub fn end_analyze(&self, dir: &std::path::Path) {
        let key = Self::analyze_key(dir);
        let mut reg = self.analyze_lock();
        reg.analyzing.remove(&key);
    }

    pub fn set_analyze_error(&self, dir: &std::path::Path, err: Option<String>) {
        let key = Self::analyze_key(dir);
        let mut reg = self.analyze_lock();
        match err {
            Some(e) => {
                reg.errors.insert(key, e);
            }
            None => {
                reg.errors.remove(&key);
            }
        }
    }

    pub fn analyze_error(&self, dir: &std::path::Path) -> Option<String> {
        let key = Self::analyze_key(dir);
        self.analyze_lock().errors.get(&key).cloned()
    }

    pub fn is_analyzing(&self, dir: &std::path::Path) -> bool {
        let key = Self::analyze_key(dir);
        let reg = self.analyze_lock();
        reg.analyzing.contains(&key)
    }

    /// 追加写 `<out_root>/_logs/backend.log`；失败静默。
    pub fn log(&self, msg: &str) {
        use std::io::Write;
        let log_dir = self.out_root().join("_logs");
        if std::fs::create_dir_all(&log_dir).is_err() {
            return;
        }
        let path = log_dir.join("backend.log");
        let line = format!(
            "[{}] {}\n",
            crate::util::ms_to_local_iso(crate::util::now_ms()),
            msg
        );
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
        {
            let _ = f.write_all(line.as_bytes());
        }
    }

    /// 短临界区修改状态并标记广播（不要在闭包内 await）。
    pub async fn with_state<R>(&self, f: impl FnOnce(&mut AppState) -> R) -> R {
        let r = {
            let mut g = self.state.write().await;
            let out = f(&mut g);
            g.settings.recording = g.recorder.state == "recording";
            out
        };
        self.touch();
        r
    }

    /// 向 OBS 发请求并等待响应。
    pub async fn obs_request(&self, request_type: &str, data: Value, timeout: Duration) -> Result<Value, String> {
        let (tx, rx) = oneshot::channel();
        self.obs_req_tx
            .send(ObsReq { request_type: request_type.to_string(), data, resp: tx })
            .map_err(|_| "OBS 客户端任务未运行".to_string())?;
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(r)) => r,
            Ok(Err(_)) => Err(format!("OBS 请求 {request_type} 被取消")),
            Err(_) => Err(format!("OBS 请求 {request_type} 超时")),
        }
    }

    /// 向所有 WS 订阅者立即广播一条原始 JSON 文本消息。
    pub fn broadcast_raw(&self, msg: String) {
        let _ = self.ws_tx.send(msg);
    }

    /// 立即构造当前 state 的 WS 消息（与 publisher 的格式一致）。
    pub async fn state_message(&self) -> Option<String> {
        let s = self.state.read().await;
        let mut clone = s.clone();
        drop(s);
        if let Some(cur) = clone.recorder.current.as_mut() {
            cur.elapsed_s = ((crate::util::now_ms().saturating_sub(cur.started_ms)) as f64) / 1000.0;
        }
        serde_json::to_string(&clone)
            .ok()
            .map(|j| format!("{{\"type\":\"state\",\"state\":{}}}", j))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::AtomicBool;

    fn test_shared() -> Shared {
        let (ws_tx, _) = broadcast::channel::<String>(4);
        let (obs_req_tx, _) = mpsc::unbounded_channel();
        let (obs_events, _) = broadcast::channel::<ObsEvent>(4);
        let (rec_tx, _) = mpsc::unbounded_channel();
        let (live_tx, _) = mpsc::unbounded_channel();
        let tmp = std::env::temp_dir();
        let cfg = Config {
            project_root: tmp.clone(),
            software_root: tmp.clone(),
            out_root: tmp.clone(),
            ledger_root: tmp.clone(),
            out_root_default: tmp.clone(),
            ledger_root_default: tmp.clone(),
            obs_ws: "ws://127.0.0.1:4455".to_string(),
            obs_password: String::new(),
            obs_scene: None,
            port: 0,
            token: String::new(),
            python: "python".to_string(),
            cut_py: tmp.join("cut.py"),
            plugins_root: tmp.clone(),
            frontend_dist: tmp,
        };
        let paths = std::sync::RwLock::new(PathsState {
            out_root: cfg.out_root.clone(),
            ledger_root: cfg.ledger_root.clone(),
        });
        Shared {
            cfg,
            state: RwLock::new(AppState::default()),
            dirty: AtomicBool::new(false),
            state_notify: Notify::new(),
            ws_tx,
            obs_req_tx,
            obs_events,
            rec_tx,
            obs_connected: AtomicBool::new(false),
            analyze: std::sync::Mutex::new(AnalyzeRegistry::default()),
            paths,
            live: std::sync::RwLock::new(None),
            live_clip_gate: tokio::sync::Mutex::new(()),
            live_tx,
        }
    }

    #[test]
    fn analyze_registry_begin_end_and_errors() {
        let shared = test_shared();
        let dir = PathBuf::from("C:/tmp/session_a");
        let p: &Path = dir.as_path();
        assert!(shared.begin_analyze(p));
        assert!(shared.is_analyzing(p));
        assert!(!shared.begin_analyze(p));
        shared.end_analyze(p);
        assert!(!shared.is_analyzing(p));
        assert!(shared.begin_analyze(p));
        shared.end_analyze(p);

        assert!(shared.analyze_error(p).is_none());
        shared.set_analyze_error(p, Some("boom".to_string()));
        assert_eq!(shared.analyze_error(p).as_deref(), Some("boom"));
        shared.set_analyze_error(p, None);
        assert!(shared.analyze_error(p).is_none());
    }
}
