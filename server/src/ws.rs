use std::time::Duration;

use anyhow::Result;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::response::Response;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::auth;
use crate::store::now_ms;
use crate::AppState;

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
            .send(Message::Text(json!({"t":"error","code":"auth_required"}).to_string().into()))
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
    tx.send(Message::Text(
        json!({"t":"ready","device":device,"account":"home","ts":now_ms()})
            .to_string()
            .into(),
    ))
    .await?;
    tracing::info!(device = %device, "ws connected");

    while let Some(msg) = rx.next().await {
        match msg {
            Ok(Message::Text(text)) => {
                let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
                match v["t"].as_str() {
                    Some("ping") => {
                        tx.send(Message::Text(json!({"t":"pong"}).to_string().into())).await?;
                    }
                    Some("pong") | Some("ack") => {}
                    Some(t) if t.starts_with("clip.image")
                        || t.starts_with("file.")
                        || t.starts_with("fs")
                        || t.starts_with("pair") =>
                    {
                        tx.send(Message::Text(
                            json!({"t":"error","code":"text_only",
                                   "message":"中继仅支持文字，图片与文件请在局域网内传输"})
                            .to_string()
                            .into(),
                        ))
                        .await?;
                    }
                    _ => {
                        // Relay routing lands in P2; until then say so explicitly.
                        tx.send(Message::Text(
                            json!({"t":"error","code":"not_ready"}).to_string().into(),
                        ))
                        .await?;
                    }
                }
            }
            Ok(Message::Ping(payload)) => {
                tx.send(Message::Pong(payload)).await?;
            }
            Ok(Message::Close(_)) => break,
            Ok(_) => {}
            Err(e) => {
                return Err(e.into());
            }
        }
    }
    Ok(())
}

async fn reject<S>(tx: &mut S, code: &str) -> Result<()>
where
    S: futures_util::Sink<Message> + Unpin,
    S::Error: std::error::Error + Send + Sync + 'static,
{
    let _ = tx
        .send(Message::Text(json!({"t":"error","code":code}).to_string().into()))
        .await;
    Ok(())
}
