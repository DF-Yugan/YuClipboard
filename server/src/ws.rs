use std::time::Duration;

use anyhow::Result;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::response::Response;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::mpsc::{self, UnboundedSender};

use crate::auth;
use crate::deliver::deliver;
use crate::state::AppState;
use crate::store::now_ms;

#[derive(Deserialize)]
pub struct WsQuery {
    device: Option<String>,
}

pub async fn handler(
    State(state): State<AppState>,
    ws: WebSocketUpgrade,
    Query(q): Query<WsQuery>,
) -> Response {
    ws.on_upgrade(move |socket| async move {
        if let Err(e) = serve(state, socket, q.device).await {
            // Never log frame bodies or secrets.
            tracing::info!(error = %e, "ws session ended");
        }
    })
}

async fn serve(state: AppState, socket: WebSocket, device: Option<String>) -> Result<()> {
    let (mut tx, mut rx) = socket.split();

    let first = tokio::time::timeout(Duration::from_secs(10), rx.next()).await;
    let auth_frame = match first {
        Ok(Some(Ok(Message::Text(text)))) => serde_json::from_str::<Value>(&text).ok(),
        _ => None,
    };
    let Some(frame) = auth_frame.filter(|f| f["t"].as_str() == Some("auth")) else {
        let _ = tx
            .send(Message::Text(
                json!({"t":"error","code":"auth_required"}).to_string().into(),
            ))
            .await;
        return Ok(());
    };

    let device = device
        .or_else(|| frame["device"].as_str().map(str::to_string))
        .unwrap_or_default();
    let ts = frame["ts"].as_str().unwrap_or("");
    let nonce = frame["nonce"].as_str().unwrap_or("");
    let sig = frame["sig"].as_str().unwrap_or("");
    if device.is_empty() || ts.is_empty() || nonce.is_empty() || sig.is_empty() {
        return reject(&mut tx, "auth_required").await;
    }
    if auth::check_ts(ts, now_ms()).is_err() {
        return reject(&mut tx, "bad_ts").await;
    }
    let pubkey = match state.store.device_pubkey(&device)? {
        Some(k) => k,
        None => return reject(&mut tx, "unknown_device").await,
    };
    // A websocket handshake signs GET /ws with an empty body.
    let message = auth::signing_base("GET", "/ws", ts, nonce, b"");
    if auth::verify_ed25519(&pubkey, message.as_bytes(), sig).is_err() {
        return reject(&mut tx, "bad_signature").await;
    }
    let fresh = {
        let mut nonces = state.nonces.lock().await;
        nonces.check_and_insert(nonce, now_ms())
    };
    if !fresh {
        return reject(&mut tx, "replay").await;
    }

    state.store.touch_device(&device)?;
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<String>();
    state.hub.register(&device, out_tx.clone());

    tracing::info!(device = %device, "ws connected");
    let _ = out_tx.send(
        json!({"t":"ready","device":device,"account":"home","ts":now_ms()}).to_string(),
    );

    // Replay anything queued while the device was away (max 3 tries each),
    // after "ready" so clients treat the session as live first.
    if let Ok(frames) = state.store.offline_take(&device, 500) {
        for (qid, payload) in frames {
            let mut v: Value = serde_json::from_str(&payload).unwrap_or(Value::Null);
            if v.is_object() {
                v["qid"] = json!(qid);
            }
            let _ = out_tx.send(v.to_string());
        }
    }

    let result = loop {
        tokio::select! {
            outgoing = out_rx.recv() => match outgoing {
                Some(text) => {
                    if let Err(e) = tx.send(Message::Text(text.into())).await {
                        break Err(e.into());
                    }
                }
                None => break Ok(()),
            },
            incoming = rx.next() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        if let Err(e) = on_frame(&state, &device, &out_tx, &text) {
                            tracing::warn!(device = %device, error = %e, "ws frame error");
                        }
                    }
                    Some(Ok(Message::Ping(payload))) => {
                        let _ = tx.send(Message::Pong(payload)).await;
                    }
                    Some(Ok(Message::Close(_))) | None => break Ok(()),
                    Some(Ok(_)) => {}
                    Some(Err(e)) => break Err(e.into()),
                }
            }
        }
    };
    state.hub.unregister(&device, &out_tx);
    tracing::info!(device = %device, "ws closed");
    result
}

fn blocked(t: &str) -> bool {
    t == "clip.image" || t.starts_with("file.") || t.starts_with("fs.") || t.starts_with("pair")
}

fn err(out: &UnboundedSender<String>, code: &str) {
    let _ = out.send(json!({"t":"error","code":code}).to_string());
}

fn text_only(out: &UnboundedSender<String>) {
    let _ = out.send(
        json!({"t":"error","code":"text_only",
               "message":"中继仅支持文字，图片与文件请在局域网内传输"})
        .to_string(),
    );
}

fn on_frame(state: &AppState, device: &str, out: &UnboundedSender<String>, text: &str) -> Result<()> {
    let v: Value = serde_json::from_str(text).unwrap_or(Value::Null);
    match v["t"].as_str() {
        Some("ping") => {
            let _ = out.send(json!({"t": "pong"}).to_string());
        }
        Some("pong") => {}
        Some("ack") => {
            let id = v["id"].as_str().or_else(|| v["qid"].as_str());
            if let Some(id) = id {
                let _ = state.store.offline_ack(id);
            }
        }
        Some("route") => {
            let Some(frame) = v.get("frame") else {
                err(out, "bad_frame");
                return Ok(());
            };
            let t = frame["t"].as_str().unwrap_or("");
            if blocked(t) {
                text_only(out);
                return Ok(());
            }
            if !matches!(t, "clip.text" | "ping" | "pong" | "ack") {
                err(out, "unsupported_frame");
                return Ok(());
            }
            if let Some(to) = v["to"].as_array() {
                for target in to.iter().filter_map(|x| x.as_str()) {
                    if target == device {
                        continue;
                    }
                    deliver(
                        state,
                        target,
                        json!({"t": "route", "from": device, "frame": frame}),
                    );
                }
            }
        }
        Some(t) if blocked(t) => text_only(out),
        Some(_) => err(out, "bad_frame"),
        None => err(out, "bad_frame"),
    }
    Ok(())
}

async fn reject<S>(tx: &mut S, code: &str) -> Result<()>
where
    S: futures_util::Sink<Message> + Unpin,
    S::Error: std::error::Error + Send + Sync + 'static,
{
    let _ = tx
        .send(Message::Text(
            json!({"t":"error","code":code}).to_string().into(),
        ))
        .await;
    Ok(())
}
