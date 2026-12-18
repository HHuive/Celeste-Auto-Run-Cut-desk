use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message as TMsg;

use crate::state::Shared;

/// 订阅的事件类别位掩码：General(1) | Outputs(64)。
/// RecordStateChanged 属于 Outputs 类，必须包含 64 才能收到。
pub const EVENT_SUBSCRIPTIONS: u64 = 1 | 64;

/// 发往 OBS 连接任务的请求（由 Shared::obs_request 封装）。
pub struct ObsReq {
    pub request_type: String,
    pub data: Value,
    pub resp: oneshot::Sender<Result<Value, String>>,
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub enum ObsEvent {
    /// 握手（Hello→Identify→Identified）完成
    Connected,
    /// 连接断开
    Disconnected,
    /// RecordStateChanged
    RecordStateChanged {
        active: bool,
        output_path: Option<String>,
        state: Option<String>,
    },
}

/// obs-websocket v5 鉴权：
/// auth = base64( sha256( base64(sha256(password + salt)) + challenge ) )
pub fn obs_auth(password: &str, salt: &str, challenge: &str) -> String {
    let mut h1 = Sha256::new();
    h1.update(password.as_bytes());
    h1.update(salt.as_bytes());
    let s1 = B64.encode(h1.finalize());

    let mut h2 = Sha256::new();
    h2.update(s1.as_bytes());
    h2.update(challenge.as_bytes());
    B64.encode(h2.finalize())
}

/// 构造 op1 Identify 消息（纯函数，便于测试）。
/// hello 为 op0 Hello 的完整 JSON。
pub fn build_identify(password: &str, hello: &Value) -> Value {
    let mut d = json!({
        "rpcVersion": 1,
        "eventSubscriptions": EVENT_SUBSCRIPTIONS,
    });
    if let Some(auth) = hello.pointer("/d/authentication") {
        let salt = auth.get("salt").and_then(|v| v.as_str());
        let challenge = auth.get("challenge").and_then(|v| v.as_str());
        if let (Some(salt), Some(challenge)) = (salt, challenge) {
            if !password.is_empty() {
                d["authentication"] = Value::String(obs_auth(password, salt, challenge));
            }
        }
    }
    json!({"op": 1, "d": d})
}

async fn set_obs_status(shared: &Shared, connected: bool, error: Option<String>) {
    shared.set_obs_connected(connected);
    let need = {
        let s = shared.state.read().await;
        s.recorder.obs.connected != connected || s.recorder.obs.error != error
    };
    if need {
        shared
            .with_state(|s| {
                s.recorder.obs.connected = connected;
                s.recorder.obs.error = error;
            })
            .await;
    }
}

type ObsWs = tokio_tungstenite::WebSocketStream<
    tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
>;

/// OBS 客户端后台任务：自动连接 / 重连，处理请求与事件。
pub async fn run_obs(shared: Arc<Shared>, mut req_rx: mpsc::UnboundedReceiver<ObsReq>) {
    let url = shared.cfg.obs_ws.clone();
    loop {
        match tokio_tungstenite::connect_async(url.as_str()).await {
            Ok((ws, _)) => {
                let _ = session(ws, &shared, &mut req_rx).await;
                // 会话结束：pending 已由 session 清理，这里标记断开
                shared.set_obs_connected(false);
                let _ = shared.obs_events.send(ObsEvent::Disconnected);
                set_obs_status(&shared, false, Some("OBS 连接已断开，重连中…".to_string())).await;
            }
            Err(e) => {
                let msg = format!(
                    "OBS 未连接 ({url}): {}",
                    crate::util::tail_chars(&e.to_string(), 120)
                );
                set_obs_status(&shared, false, Some(msg)).await;
            }
        }
        tokio::time::sleep(Duration::from_millis(2000)).await;
    }
}

async fn session(ws: ObsWs, shared: &Arc<Shared>, req_rx: &mut mpsc::UnboundedReceiver<ObsReq>) -> Result<(), String> {
    let (mut write, mut read) = ws.split();

    // 1. 等 Hello (op 0)
    let hello = match timeout(Duration::from_secs(5), read.next()).await {
        Ok(Some(Ok(TMsg::Text(t)))) => serde_json::from_str::<Value>(t.as_ref())
            .map_err(|e| format!("Hello 解析失败: {e}"))?,
        Ok(Some(Ok(other))) => {
            return Err(format!("握手期望 Hello 文本帧，实际: {}", frame_kind(&other)))
        }
        Ok(Some(Err(e))) => return Err(format!("读取 Hello 失败: {e}")),
        Ok(None) => return Err("OBS 在 Hello 前关闭连接".to_string()),
        Err(_) => return Err("等待 OBS Hello 超时".to_string()),
    };
    if hello.get("op").and_then(|v| v.as_u64()) != Some(0) {
        return Err(format!(
            "OBS 首帧不是 Hello: {}",
            crate::util::tail_chars(&hello.to_string(), 120)
        ));
    }

    // 2. 发 Identify (op 1)
    let identify = build_identify(&shared.cfg.obs_password, &hello);
    write
        .send(TMsg::Text(identify.to_string().into()))
        .await
        .map_err(|e| format!("发送 Identify 失败: {e}"))?;

    // 3. 等 Identified (op 2)
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        match tokio::time::timeout_at(deadline, read.next()).await {
            Ok(Some(Ok(TMsg::Text(t)))) => {
                if let Ok(v) = serde_json::from_str::<Value>(t.as_ref()) {
                    match v.get("op").and_then(|x| x.as_u64()) {
                        Some(2) => break,
                        Some(0) => {
                            return Err("OBS 鉴权失败或协议异常（收到二次 Hello）".to_string())
                        }
                        Some(7) => return Err("OBS 拒绝了 Identify（RequestResponse）".to_string()),
                        _ => {}
                    }
                }
            }
            Ok(Some(Ok(TMsg::Close(_)))) | Ok(None) => {
                return Err("OBS 在 Identified 前关闭连接".to_string())
            }
            Ok(Some(Ok(_))) => {}
            Ok(Some(Err(e))) => return Err(format!("等待 Identified 失败: {e}")),
            Err(_) => return Err("等待 OBS Identified 超时（密码错误？）".to_string()),
        }
    }

    // 握手成功
    set_obs_status(shared, true, None).await;
    let _ = shared.obs_events.send(ObsEvent::Connected);
    println!("[obs] 已连接 {} (rpc v1)", shared.cfg.obs_ws);

    // 主循环
    let mut pending: HashMap<String, oneshot::Sender<Result<Value, String>>> = HashMap::new();
    let mut counter: u64 = 0;
    let result: Result<(), String> = loop {
        tokio::select! {
            msg = read.next() => {
                match msg {
                    None => break Ok(()),
                    Some(Err(e)) => break Err(format!("OBS 连接错误: {e}")),
                    Some(Ok(TMsg::Close(_))) => break Ok(()),
                    Some(Ok(TMsg::Ping(p))) => {
                        let _ = write.send(TMsg::Pong(p)).await;
                    }
                    Some(Ok(TMsg::Text(t))) => {
                        if let Ok(v) = serde_json::from_str::<Value>(t.as_ref()) {
                            handle_server_message(&v, shared, &mut pending);
                        }
                    }
                    Some(Ok(_)) => {}
                }
            }
            req = req_rx.recv() => {
                match req {
                    None => break Ok(()),
                    Some(r) => {
                        counter += 1;
                        let id = format!("cc-{}", counter);
                        pending.insert(id.clone(), r.resp);
                        let data = if r.data.is_null() { json!({}) } else { r.data };
                        let msg = json!({
                            "op": 6,
                            "d": {
                                "requestType": r.request_type,
                                "requestId": id,
                                "requestData": data,
                            }
                        });
                        if let Err(e) = write.send(TMsg::Text(msg.to_string().into())).await {
                            // 把当前请求放回 pending 统一失败处理
                            break Err(format!("发送 OBS 请求失败: {e}"));
                        }
                    }
                }
            }
        }
    };

    for (_, tx) in pending.drain() {
        let _ = tx.send(Err("OBS 连接断开".to_string()));
    }
    result
}

fn handle_server_message(
    v: &Value,
    shared: &Arc<Shared>,
    pending: &mut HashMap<String, oneshot::Sender<Result<Value, String>>>,
) {
    let op = v.get("op").and_then(|x| x.as_u64());
    let d = match v.get("d") {
        Some(d) => d,
        None => return,
    };
    match op {
        Some(7) => {
            let id = d.get("requestId").and_then(|x| x.as_str()).unwrap_or("");
            if let Some(tx) = pending.remove(id) {
                let ok = d
                    .pointer("/requestStatus/result")
                    .and_then(|x| x.as_bool())
                    .unwrap_or(false);
                if ok {
                    let data = d.get("responseData").cloned().unwrap_or(Value::Null);
                    let _ = tx.send(Ok(data));
                } else {
                    let comment = d
                        .pointer("/requestStatus/comment")
                        .and_then(|x| x.as_str())
                        .unwrap_or("");
                    let code = d
                        .pointer("/requestStatus/code")
                        .and_then(|x| x.as_i64())
                        .unwrap_or(0);
                    let rt = d.get("requestType").and_then(|x| x.as_str()).unwrap_or("?");
                    let _ = tx.send(Err(format!("{} 失败 (code {}): {}", rt, code, comment)));
                }
            }
        }
        Some(5) => {
            let et = d.get("eventType").and_then(|x| x.as_str()).unwrap_or("");
            if et == "RecordStateChanged" {
                let ed = match d.get("eventData") {
                    Some(x) => x,
                    None => return,
                };
                let active = ed.get("outputActive").and_then(|x| x.as_bool()).unwrap_or(false);
                let output_path = ed
                    .get("outputPath")
                    .and_then(|x| x.as_str())
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string());
                let state = ed.get("outputState").and_then(|x| x.as_str()).map(|s| s.to_string());
                let _ = shared.obs_events.send(ObsEvent::RecordStateChanged { active, output_path, state });
            }
        }
        Some(2) => {
            // 重复 Identified，忽略
        }
        _ => {}
    }
}

fn frame_kind(m: &TMsg) -> &'static str {
    match m {
        TMsg::Text(_) => "text",
        TMsg::Binary(_) => "binary",
        TMsg::Ping(_) => "ping",
        TMsg::Pong(_) => "pong",
        TMsg::Close(_) => "close",
        TMsg::Frame(_) => "frame",
    }
}

/// 等待 RecordStateChanged 中 outputActive == want 的事件。
/// 订阅需在发请求之前完成，避免丢事件。
pub async fn wait_record_state(
    rx: &mut broadcast::Receiver<ObsEvent>,
    want_active: bool,
    dur: Duration,
) -> Option<ObsEvent> {
    let deadline = tokio::time::Instant::now() + dur;
    loop {
        match tokio::time::timeout_at(deadline, rx.recv()).await {
            Ok(Ok(ev)) => {
                if let ObsEvent::RecordStateChanged { active, state, .. } = &ev {
                    // OBS 会先发 STARTING/STOPPING（outputActive=false 且无 outputPath），
                    // 必须等到 STARTED/STOPPED 才是最终状态；STOPPED 才带 outputPath。
                    let st = state.as_deref().unwrap_or("");
                    let final_state = if want_active {
                        st.is_empty() || st.ends_with("STARTED")
                    } else {
                        st.is_empty() || st.ends_with("STOPPED")
                    };
                    if *active == want_active && final_state {
                        return Some(ev);
                    }
                }
            }
            Ok(Err(broadcast::error::RecvError::Lagged(_))) => continue,
            Ok(Err(broadcast::error::RecvError::Closed)) | Err(_) => return None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn obs_auth_doc_example() {
        // obs-websocket 协议文档示例：password "supersecretpassword"，
        // salt/challenge 均为 "lM1GncleQOaCu9lT1yeUZhFY"。
        let got = obs_auth(
            "supersecretpassword",
            "lM1GncleQOaCu9lT1yeUZhFY",
            "lM1GncleQOaCu9lT1yeUZhFY",
        );
        assert_eq!(got, "X1vmXUg4o4n3iZxbM+jyj6p/dTcx5oF0PAUNpAFD+oo=");
    }

    #[test]
    fn obs_auth_second_vector() {
        assert_eq!(
            obs_auth("testpass", "testsalt", "testchallenge"),
            "DH8rJzw8w3csbWfcnTbO18+zOu0c+LSevHghwA2BbW0="
        );
    }

    #[test]
    fn identify_without_auth() {
        let hello = json!({"op":0,"d":{"obsWebSocketVersion":"5.5.0","rpcVersion":1}});
        let id = build_identify("pw", &hello);
        assert_eq!(id["op"], 1);
        assert_eq!(id["d"]["rpcVersion"], 1);
        assert_eq!(id["d"]["eventSubscriptions"], EVENT_SUBSCRIPTIONS);
        assert!(id["d"].get("authentication").is_none());
        assert_ne!(EVENT_SUBSCRIPTIONS & 64, 0);
    }

    #[test]
    fn identify_with_auth() {
        let hello = json!({"op":0,"d":{"rpcVersion":1,"authentication":{"challenge":"lM1GncleQOaCu9lT1yeUZhFY","salt":"lM1GncleQOaCu9lT1yeUZhFY"}}});
        let id = build_identify("supersecretpassword", &hello);
        assert_eq!(id["d"]["authentication"], "X1vmXUg4o4n3iZxbM+jyj6p/dTcx5oF0PAUNpAFD+oo=");
    }
}
