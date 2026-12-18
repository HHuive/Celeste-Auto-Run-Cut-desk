mod commands;
mod config;
mod ledger;
mod live;
mod obs;
mod plugins;
mod recorder;
mod sessions;
mod state;
mod util;

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::rejection::JsonRejection;
use axum::extract::ws::{Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use serde_json::{json, Value};
use tokio::sync::{broadcast, Notify, RwLock};
use tower_http::cors::CorsLayer;
use tower_http::services::{ServeDir, ServeFile};

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cli = match config::parse_cli(&args) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("参数错误: {e}");
            std::process::exit(2);
        }
    };
    if cli.show_help {
        print!("{}", config::help_text());
        return;
    }
    let cfg = config::load_config(&cli);

    println!("Celeste Auto Run Cut desk console backend v{}", env!("CARGO_PKG_VERSION"));
    println!("  out_root    = {}", cfg.out_root.display());
    println!("  ledger_root = {}", cfg.ledger_root.display());
    println!(
        "  cut.py      = {} ({})",
        cfg.cut_py.display(),
        if cfg.cut_py.is_file() { "found" } else { "缺失" }
    );
    println!("  obs ws      = {}", cfg.obs_ws);
    println!("  python      = {}", cfg.python);
    println!(
        "  frontend    = {} ({})",
        cfg.frontend_dist.display(),
        if cfg.frontend_dist.join("index.html").is_file() { "found" } else { "未构建" }
    );
    println!("  token       = {} (app/backend/token.txt)", cfg.token);

    let (ws_tx, _) = broadcast::channel::<String>(256);
    let (obs_req_tx, obs_req_rx) = tokio::sync::mpsc::unbounded_channel();
    let (obs_events, _) = broadcast::channel::<obs::ObsEvent>(64);
    let (rec_tx, rec_rx) = tokio::sync::mpsc::unbounded_channel();
    let (live_tx, live_rx) = tokio::sync::mpsc::unbounded_channel::<state::LiveTrigger>();

    let mut st = state::AppState::default();
    st.app.version = env!("CARGO_PKG_VERSION").to_string();
    st.app.out_root = cfg.out_root.to_string_lossy().to_string();
    st.app.port = cfg.port;

    let shared = Arc::new(state::Shared {
        cfg: cfg.clone(),
        state: RwLock::new(st),
        dirty: AtomicBool::new(false),
        state_notify: Notify::new(),
        ws_tx,
        obs_req_tx,
        obs_events,
        rec_tx,
        obs_connected: AtomicBool::new(false),
        analyze: Default::default(),
        paths: std::sync::RwLock::new(state::PathsState {
            out_root: cfg.out_root.clone(),
            ledger_root: cfg.ledger_root.clone(),
        }),
        live: std::sync::RwLock::new(None),
        live_clip_gate: tokio::sync::Mutex::new(()),
        live_tx,
    });

    shared.sync_settings_view().await;
    shared.log(&format!(
        "backend start v{} out_root={} ledger_root={} software_root={}",
        env!("CARGO_PKG_VERSION"),
        cfg.out_root.display(),
        cfg.ledger_root.display(),
        cfg.software_root.display()
    ));

    // 初始扫描：历史场次 / 插件；并从磁盘恢复最近场次的完整项目（clips/visits）
    sessions::refresh_sessions(&shared).await;
    sessions::load_latest_project(&shared).await;
    sessions::spawn_startup_recovery(shared.clone());
    plugins::refresh_plugins(&shared).await;

    // 后台任务
    tokio::spawn(run_publisher(shared.clone()));
    tokio::spawn(obs::run_obs(shared.clone(), obs_req_rx));
    tokio::spawn(recorder::run_recorder(shared.clone(), rec_rx));
    tokio::spawn(recorder::run_process_watcher(shared.clone()));
    tokio::spawn(ledger::run_tailer(shared.clone(), shared.rec_tx.clone()));
    tokio::spawn(sessions::live_clip_loop(shared.clone(), live_rx));
    tokio::spawn(plugins::run_plugin_watcher(shared.clone()));

    let app = build_router(shared.clone());
    let addr = SocketAddr::from(([127, 0, 0, 1], cfg.port));
    let listener = match tokio::net::TcpListener::bind(addr).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("监听 {addr} 失败: {e}");
            std::process::exit(1);
        }
    };
    println!("控制台已启动: http://127.0.0.1:{}", cfg.port);
    println!("Agent token 见 app/backend/token.txt（请求头 X-CC-Token）");
    if let Err(e) = axum::serve(listener, app).await {
        eprintln!("服务异常退出: {e}");
        std::process::exit(1);
    }
}

fn build_router(shared: Arc<state::Shared>) -> Router {
    let dist = shared.cfg.frontend_dist.clone();
    let index = dist.join("index.html");
    let spa = ServeDir::new(&dist).fallback(ServeFile::new(&index));

    Router::new()
        .route("/api/health", get(health))
        .route("/api/state", get(get_state))
        .route("/api/agent/state", get(get_state))
        .route("/api/call", post(call_public))
        .route("/api/agent/call", post(call_agent))
        .route("/api/agent/tools", get(agent_tools))
        .route("/api/plugins", get(list_plugins))
        .route("/api/ws", get(ws_handler))
        .route("/api/agent/events", get(ws_handler))
        .route("/plugins/{id}/{*path}", get(plugin_file))
        .route("/plugins/{id}", get(plugin_entry_file))
        .route("/files/{*path}", get(files_handler))
        .fallback_service(spa)
        .layer(CorsLayer::permissive())
        .with_state(shared)
}

/// `/files/*` 按运行期 out_root 动态提供（settings.set 改目录后立即生效）。
async fn files_handler(
    State(shared): State<Arc<state::Shared>>,
    req: axum::extract::Request,
) -> Response {
    let root = shared.out_root();
    let mut svc = ServeDir::new(root).append_index_html_on_directories(false);
    let (mut parts, body) = req.into_parts();
    let orig = parts
        .uri
        .path_and_query()
        .map(|pq| pq.as_str().to_string())
        .unwrap_or_else(|| "/".to_string());
    let stripped = orig.strip_prefix("/files").unwrap_or(&orig);
    let new_pq = if stripped.is_empty() || stripped == "/" { "/" } else { stripped };
    if let Ok(pq) = new_pq.parse::<axum::http::uri::PathAndQuery>() {
        let mut uri_parts = parts.uri.clone().into_parts();
        uri_parts.path_and_query = Some(pq);
        if let Ok(uri) = axum::http::Uri::from_parts(uri_parts) {
            parts.uri = uri;
        }
    }
    let req = axum::extract::Request::from_parts(parts, body);
    match svc.try_call(req).await {
        Ok(resp) => resp.map(axum::body::Body::new),
        Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, "file serve error").into_response(),
    }
}

// ---------------------------------------------------------------------------
// 状态合并 / WS 广播
// ---------------------------------------------------------------------------

async fn run_publisher(shared: Arc<state::Shared>) {
    let mut last_force = tokio::time::Instant::now();
    loop {
        let notified = shared.state_notify.notified();
        tokio::select! {
            _ = notified => {
                // 小延迟合并同一批状态修改
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            _ = tokio::time::sleep(Duration::from_millis(100)) => {}
        }
        // 录制中每秒刷新一次 elapsed_s
        let recording = { shared.state.read().await.recorder.state == "recording" };
        if recording && last_force.elapsed() >= Duration::from_millis(1000) {
            last_force = tokio::time::Instant::now();
            shared.dirty.store(true, Ordering::SeqCst);
        }
        if shared.dirty.swap(false, Ordering::SeqCst) {
            if let Some(msg) = shared.state_message().await {
                let _ = shared.ws_tx.send(msg);
            }
        }
    }
}

async fn ws_handler(ws: WebSocketUpgrade, State(shared): State<Arc<state::Shared>>) -> Response {
    ws.on_upgrade(move |socket| ws_loop(socket, shared))
}

async fn ws_loop(mut socket: WebSocket, shared: Arc<state::Shared>) {
    let mut rx = shared.ws_tx.subscribe();
    // 升级后立即推一次当前 state
    if let Some(msg) = shared.state_message().await {
        if socket.send(WsMessage::Text(msg.into())).await.is_err() {
            return;
        }
    }
    loop {
        tokio::select! {
            incoming = socket.recv() => {
                match incoming {
                    None => break,
                    Some(Ok(WsMessage::Close(_))) => break,
                    Some(Ok(WsMessage::Ping(p))) => {
                        if socket.send(WsMessage::Pong(p)).await.is_err() { break; }
                    }
                    Some(Ok(_)) => {} // 忽略客户端消息
                    Some(Err(_)) => break,
                }
            }
            msg = rx.recv() => {
                match msg {
                    Ok(m) => {
                        if socket.send(WsMessage::Text(m.into())).await.is_err() { break; }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        if let Some(m) = shared.state_message().await {
                            if socket.send(WsMessage::Text(m.into())).await.is_err() { break; }
                        }
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// HTTP handlers
// ---------------------------------------------------------------------------

async fn health() -> axum::Json<Value> {
    axum::Json(json!({"ok": true}))
}

async fn get_state(State(shared): State<Arc<state::Shared>>) -> axum::Json<Value> {
    let mut clone = shared.state.read().await.clone();
    if let Some(cur) = clone.recorder.current.as_mut() {
        cur.elapsed_s = ((util::now_ms().saturating_sub(cur.started_ms)) as f64) / 1000.0;
    }
    axum::Json(serde_json::to_value(clone).unwrap_or(Value::Null))
}

fn token_ok(shared: &state::Shared, headers: &HeaderMap) -> bool {
    if let Some(t) = headers.get("x-cc-token").and_then(|v| v.to_str().ok()) {
        if t.trim() == shared.cfg.token {
            return true;
        }
    }
    if let Some(a) = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) {
        if let Some(t) = a.strip_prefix("Bearer ") {
            if t.trim() == shared.cfg.token {
                return true;
            }
        }
    }
    false
}

fn unauthorized() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        axum::Json(json!({"ok": false, "error": "unauthorized"})),
    )
        .into_response()
}

async fn handle_call(
    shared: &Arc<state::Shared>,
    body: Result<axum::Json<Value>, JsonRejection>,
) -> Response {
    let v = match body {
        Ok(axum::Json(v)) => v,
        Err(e) => {
            return axum::Json(json!({"ok": false, "error": format!("请求体解析失败: {e}")}))
                .into_response();
        }
    };
    let name = v.get("name").and_then(|x| x.as_str()).unwrap_or("");
    if name.is_empty() {
        return axum::Json(json!({"ok": false, "error": "缺少 name"})).into_response();
    }
    let args = v.get("args").cloned().unwrap_or_else(|| json!({}));
    match commands::call(shared, name, args).await {
        Ok(result) => axum::Json(json!({"ok": true, "result": result})).into_response(),
        Err(error) => axum::Json(json!({"ok": false, "error": error})).into_response(),
    }
}

async fn call_public(
    State(shared): State<Arc<state::Shared>>,
    body: Result<axum::Json<Value>, JsonRejection>,
) -> Response {
    handle_call(&shared, body).await
}

async fn call_agent(
    State(shared): State<Arc<state::Shared>>,
    headers: HeaderMap,
    body: Result<axum::Json<Value>, JsonRejection>,
) -> Response {
    if !token_ok(&shared, &headers) {
        return unauthorized();
    }
    handle_call(&shared, body).await
}

async fn agent_tools(
    State(shared): State<Arc<state::Shared>>,
    headers: HeaderMap,
) -> Response {
    if !token_ok(&shared, &headers) {
        return unauthorized();
    }
    axum::Json(commands::tools()).into_response()
}

async fn list_plugins(State(shared): State<Arc<state::Shared>>) -> axum::Json<Value> {
    let entries = plugins::scan_plugins(&shared.cfg.plugins_root);
    axum::Json(serde_json::to_value(entries).unwrap_or_else(|_| Value::Array(vec![])))
}

// ---------------------------------------------------------------------------
// 插件静态文件（读盘实时返回，no-store 便于热更新）
// ---------------------------------------------------------------------------

async fn serve_plugin_path(file: &std::path::Path) -> Response {
    if !file.is_file() {
        return (StatusCode::NOT_FOUND, "plugin file not found").into_response();
    }
    match tokio::fs::read(file).await {
        Ok(bytes) => {
            let mime = util::mime_for(file);
            (
                [
                    (header::CONTENT_TYPE, mime),
                    (header::CACHE_CONTROL, "no-store"),
                ],
                bytes,
            )
                .into_response()
        }
        Err(_) => (StatusCode::NOT_FOUND, "plugin file not found").into_response(),
    }
}

async fn plugin_file(
    State(shared): State<Arc<state::Shared>>,
    Path((id, path)): Path<(String, String)>,
) -> Response {
    if !util::safe_segment(&id) {
        return (StatusCode::BAD_REQUEST, "bad plugin id").into_response();
    }
    let base = shared.cfg.plugins_root.join(&id);
    let Some(file) = util::safe_join(&base, &path) else {
        return (StatusCode::BAD_REQUEST, "bad path").into_response();
    };
    serve_plugin_path(&file).await
}

async fn plugin_entry_file(
    State(shared): State<Arc<state::Shared>>,
    Path(id): Path<String>,
) -> Response {
    if !util::safe_segment(&id) {
        return (StatusCode::BAD_REQUEST, "bad plugin id").into_response();
    }
    let dir = shared.cfg.plugins_root.join(&id);
    let entry = std::fs::read_to_string(dir.join("plugin.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.get("entry").and_then(|x| x.as_str()).map(|s| s.to_string()))
        .unwrap_or_else(|| "index.js".to_string());
    let Some(file) = util::safe_join(&dir, &entry) else {
        return (StatusCode::BAD_REQUEST, "bad entry path").into_response();
    };
    serve_plugin_path(&file).await
}

#[cfg(test)]
mod tests {
    use crate::state::AppState;

    #[test]
    fn state_shape_matches_contract() {
        let mut st = AppState::default();
        st.app.out_root = "C:/Videos/Celeste".to_string();
        st.app.port = 8765;
        let v = serde_json::to_value(&st).unwrap();
        for k in [
            "app",
            "recorder",
            "game",
            "project",
            "session_list",
            "selection",
            "player",
            "export",
            "plugins",
        ] {
            assert!(v.get(k).is_some(), "missing top-level key {k}");
        }
        assert_eq!(v["app"]["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(v["app"]["port"], 8765);
        assert_eq!(v["recorder"]["state"], "idle");
        assert_eq!(v["recorder"]["obs"]["connected"], false);
        assert!(v["recorder"]["obs"]["error"].is_null());
        assert_eq!(v["recorder"]["celeste"]["running"], false);
        assert!(v["recorder"]["current"].is_null());
        assert_eq!(v["game"]["in_map"], false);
        assert_eq!(v["game"]["in_hub"], false);
        assert!(v["game"]["room"].is_null());
        assert!(v["game"]["map"].is_null());
        assert_eq!(v["game"]["attempt"], 0);
        assert_eq!(v["game"]["deaths"], 0);
        assert!(v["project"]["map_key"].is_null());
        assert!(v["project"]["title"].is_null());
        assert!(v["project"]["area_sid"].is_null());
        assert!(v["project"]["mode"].is_null());
        assert!(v["project"]["map"].is_null());
        assert_eq!(v["project"]["rooms"], serde_json::json!([]));
        assert_eq!(v["project"]["chain"], serde_json::json!([]));
        assert_eq!(v["project"]["visits"], serde_json::json!([]));
        assert_eq!(v["project"]["sessions"], serde_json::json!([]));
        assert_eq!(v["project"]["warnings"], serde_json::json!([]));
        assert!(v["selection"]["room"].is_null());
        assert!(v["player"]["room"].is_null());
        assert!(v["player"]["url"].is_null());
        assert_eq!(v["player"]["playing"], false);
        assert_eq!(v["player"]["duration"], 0.0);
        assert_eq!(v["player"]["time"], 0.0);
        assert_eq!(v["export"]["status"], "idle");
        assert_eq!(v["export"]["progress"], 0.0);
        assert!(v["export"]["output"].is_null());
        assert!(v["export"]["error"].is_null());
        assert!(v["session_list"].is_array());
        assert!(v["plugins"].is_array());
    }
}
