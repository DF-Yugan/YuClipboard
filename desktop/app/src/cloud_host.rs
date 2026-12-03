//! Cloud relay wiring for the desktop app: enrollment commands and the
//! long-lived WebSocket that receives phone notifications and mail pushes.

use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use syncboard_core::cloud::{self, CloudClient};
use syncboard_core::crypto;
use syncboard_core::snippets::Snippet;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::{log, notify, App as St};

static CONNECTED: AtomicBool = AtomicBool::new(false);
static LAST_SYNC: AtomicI64 = AtomicI64::new(0);
static LAST_ERROR: Mutex<Option<String>> = Mutex::new(None);

fn set_connected(v: bool) {
    CONNECTED.store(v, Ordering::Relaxed);
}

fn set_error(msg: Option<String>) {
    if let Ok(mut e) = LAST_ERROR.lock() {
        *e = msg;
    }
}

pub fn is_connected() -> bool {
    CONNECTED.load(Ordering::Relaxed)
}

pub fn last_error() -> Option<String> {
    LAST_ERROR.lock().ok().and_then(|e| e.clone())
}

fn client_for(st: &St) -> Result<CloudClient, String> {
    let (device, secret) = st.engine.with_store(|s| {
        (
            s.config.settings.cloud_device.clone(),
            s.config.settings.cloud_secret.clone(),
        )
    });
    match (device, secret) {
        (Some(d), Some(k)) if !d.is_empty() && !k.is_empty() => {
            CloudClient::new(&d, &k).map_err(|e| e.to_string())
        }
        _ => Err("尚未绑定设备".into()),
    }
}

fn mask_device(d: &str) -> String {
    if d.len() <= 12 {
        return d.to_string();
    }
    format!("{}…{}", &d[..8], &d[d.len() - 4..])
}

fn status_json(st: &St) -> Value {
    let s = st.engine.with_store(|s| s.config.settings.clone());
    json!({
        "enabled": s.cloud_enabled,
        "device": s.cloud_device.clone().map(|d| mask_device(&d)),
        "bound": s.cloud_device.is_some() && s.cloud_secret.is_some(),
        "notifications": s.cloud_notifications,
        "retention": s.cloud_retention,
        "mail": s.cloud_mail,
        "connected": is_connected(),
        "lastError": last_error(),
        "lastSync": LAST_SYNC.load(Ordering::Relaxed),
        "channel": if LAST_SYNC.load(Ordering::Relaxed) > 0 { "cloud" } else { "" },
        "api": cloud::API_BASE,
        "statusUrl": cloud::STATUS_URL,
    })
}

#[tauri::command]
pub fn cloud_status(st: State<'_, St>) -> Value {
    status_json(&st)
}

#[tauri::command]
pub fn cloud_enroll(app: AppHandle, st: State<'_, St>, code: String, name: Option<String>) -> Result<Value, String> {
    let code = code.trim().to_string();
    if code.len() != 6 || !code.chars().all(|c| c.is_ascii_digit()) {
        return Err("请输入 6 位数字绑定码（在 status.df-yugan.online 上查看）".into());
    }
    let name = name
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| st.engine.device_name());
    log(&format!("[cloud] enroll requested as {name}"));
    // Reuse the existing key when re-binding; otherwise mint a fresh one.
    let secret = st.engine.with_store(|s| s.config.settings.cloud_secret.clone());
    let secret = match secret.filter(|k| cloud::pubkey_of(k).is_some()) {
        Some(k) => k,
        None => {
            let (secret, _) = cloud::generate_key();
            st.engine.with_store(|s| {
                s.config.settings.cloud_secret = Some(secret.clone());
                let _ = s.save();
            });
            secret
        }
    };
    let temp = CloudClient::new("dev_pending", &secret).map_err(|e| e.to_string())?;
    let device = temp
        .enroll(&code, &name, "windows")
        .map_err(|e| {
            log(&format!("[cloud] enroll failed: {e:#}"));
            e.to_string()
        })?;
    st.engine.with_store(|s| {
        s.config.settings.cloud_device = Some(device.clone());
        s.config.settings.cloud_secret = Some(secret.clone());
        s.config.settings.cloud_enabled = true;
        let _ = s.save();
    });
    log(&format!("[cloud] enrolled as {device}"));
    start_ws(app.clone());
    Ok(json!({"device": mask_device(&device), "name": name}))
}

#[tauri::command]
pub fn cloud_set_enabled(app: AppHandle, st: State<'_, St>, enabled: bool) -> Value {
    st.engine.with_store(|s| {
        s.config.settings.cloud_enabled = enabled;
        let _ = s.save();
    });
    if enabled {
        start_ws(app);
    } else {
        set_connected(false);
    }
    status_json(&st)
}

#[tauri::command]
pub fn cloud_update_prefs(
    app: AppHandle,
    st: State<'_, St>,
    notifications: Option<bool>,
    retention: Option<i64>,
    mail: Option<bool>,
    deepseek_key: Option<String>,
) -> Result<Value, String> {
    let mut server_body = serde_json::Map::new();
    if let Some(n) = notifications {
        st.engine.with_store(|s| {
            s.config.settings.cloud_notifications = n;
            let _ = s.save();
        });
    }
    if let Some(days) = retention {
        if ![0, 1, 3, 7, 30, 90].contains(&days) {
            return Err("留存天数只能是 0/1/3/7/30/90".into());
        }
        st.engine.with_store(|s| {
            s.config.settings.cloud_retention = days;
            let _ = s.save();
        });
        server_body.insert("retention_days".into(), json!(days));
    }
    if let Some(m) = mail {
        st.engine.with_store(|s| {
            s.config.settings.cloud_mail = m;
            let _ = s.save();
        });
        server_body.insert("mail_enabled".into(), json!(m));
    }
    if let Some(key) = deepseek_key {
        server_body.insert("deepseek_key".into(), json!(key.trim()));
    }
    if !server_body.is_empty() {
        if let Ok(c) = client_for(&st) {
            let _ = c.set_settings(&Value::Object(server_body));
        }
    }
    let _ = app; // settings changes need no restart of the socket
    Ok(status_json(&st))
}

#[tauri::command]
pub async fn cloud_server_settings(app: AppHandle) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let st = app.state::<St>();
        client_for(&st)?.settings().map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn cloud_server_devices(st: State<'_, St>) -> Result<Value, String> {
    client_for(&st)?.devices().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn cloud_history(st: State<'_, St>, before: Option<i64>, limit: Option<usize>) -> Result<Value, String> {
    client_for(&st)?
        .history(before, limit.unwrap_or(50))
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn cloud_history_clear(st: State<'_, St>) -> Result<Value, String> {
    client_for(&st)?.clear_history().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn cloud_mail_test(st: State<'_, St>, user: String, pass: String) -> Result<Value, String> {
    client_for(&st)?
        .mail_test(user.trim(), pass.trim())
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn cloud_unbind(st: State<'_, St>) -> Value {
    st.engine.with_store(|s| {
        s.config.settings.cloud_enabled = false;
        s.config.settings.cloud_device = None;
        s.config.settings.cloud_secret = None;
        let _ = s.save();
    });
    set_connected(false);
    status_json(&st)
}

/// Background socket: reconnects 2s → 60s, pushes notifications to Windows,
/// puts verification codes on the clipboard.
pub fn start_ws(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut backoff = 2u64;
        loop {
            let (enabled, client) = {
                let st = app.state::<St>();
                let enabled = st.engine.with_store(|s| s.config.settings.cloud_enabled);
                (enabled, client_for(&st).ok())
            };
            if !enabled || client.is_none() {
                set_connected(false);
                tokio::time::sleep(Duration::from_secs(2)).await;
                continue;
            }
            let client = client.unwrap();
            let url = format!("{}/ws?device={}", cloud::RELAY_BASE, client.device);
            match tokio_tungstenite::connect_async(url.as_str()).await {
                Ok((mut ws, _)) => {
                    if ws
                        .send(tokio_tungstenite::tungstenite::Message::Text(
                            client.ws_auth().to_string().into(),
                        ))
                        .await
                        .is_err()
                    {
                        continue;
                    }
                    backoff = 2;
                    set_error(None);
                    let mut heartbeat = tokio::time::interval(Duration::from_secs(30));
                    let mut snippet_poll = tokio::time::interval(Duration::from_secs(300));
                    snippet_poll.tick().await;
                    loop {
                        tokio::select! {
                            _ = heartbeat.tick() => {
                                if ws.send(tokio_tungstenite::tungstenite::Message::Text("{\"t\":\"ping\"}".into())).await.is_err() {
                                    break;
                                }
                            }
                            _ = snippet_poll.tick() => pull_snippets(app.clone()),
                            msg = ws.next() => match msg {
                                Some(Ok(tokio_tungstenite::tungstenite::Message::Text(t))) => {
                                    handle_frame(&app, &client, &mut ws, &t).await;
                                }
                                Some(Ok(tokio_tungstenite::tungstenite::Message::Close(_))) | None => break,
                                Some(Ok(_)) => {}
                                Some(Err(e)) => {
                                    set_error(Some(format!("连接中断：{e}")));
                                    break;
                                }
                            }
                        }
                    }
                    set_connected(false);
                    log("[cloud] ws closed");
                }
                Err(e) => {
                    set_error(Some(format!("无法连接中继：{e}")));
                }
            }
            tokio::time::sleep(Duration::from_secs(backoff)).await;
            backoff = (backoff * 2).min(60);
        }
    });
}

/// Uploads an encrypted full snippet snapshot for each paired Windows PC.
pub fn push_snippets(app: AppHandle) {
    std::thread::spawn(move || {
        let st = app.state::<St>();
        let client = match client_for(&st) {
            Ok(client) if st.engine.with_store(|s| s.config.settings.cloud_enabled) => client,
            _ => return,
        };
        let local_id = st.engine.device_id();
        let snapshot = match serde_json::to_vec(&st.snippets.sync_snapshot()) {
            Ok(snapshot) if snapshot.len() <= 6 * 1024 * 1024 => snapshot,
            _ => {
                log("[snippet-cloud] snapshot too large or invalid");
                return;
            }
        };
        for peer in st.engine.peers().into_iter().filter(|peer| peer.platform == "windows") {
            let Ok(psk) = base64::engine::general_purpose::STANDARD.decode(&peer.psk) else {
                continue;
            };
            let Ok(key) = <[u8; 32]>::try_from(psk.as_slice()) else {
                continue;
            };
            let aad = format!("ysync/snippets/{}/{}", peer.id, local_id);
            let sealed = crypto::seal_blob(&key, aad.as_bytes(), &snapshot);
            let nonce = base64::engine::general_purpose::STANDARD.encode(&sealed[..12]);
            let ciphertext = base64::engine::general_purpose::STANDARD.encode(sealed);
            if let Err(error) = client.put_snippet_envelope(&peer.id, &local_id, &nonce, &ciphertext) {
                log(&format!("[snippet-cloud] upload to {} failed: {error:#}", peer.id));
                return;
            }
        }
    });
}

/// Fetches encrypted envelopes addressed to this PC and merges decryptable snapshots.
pub fn pull_snippets(app: AppHandle) {
    std::thread::spawn(move || {
        let st = app.state::<St>();
        let client = match client_for(&st) {
            Ok(client) if st.engine.with_store(|s| s.config.settings.cloud_enabled) => client,
            _ => return,
        };
        let own_id = st.engine.device_id();
        let value = match client.snippet_envelopes(&own_id) {
            Ok(value) => value,
            Err(error) => {
                log(&format!("[snippet-cloud] fetch failed: {error:#}"));
                return;
            }
        };
        let peers = st.engine.peers();
        let mut changed = false;
        for item in value["items"].as_array().into_iter().flatten() {
            let sender_peer = item["senderPeer"].as_str().unwrap_or_default();
            let ciphertext = item["ciphertext"].as_str().unwrap_or_default();
            let Some(peer) = peers.iter().find(|peer| peer.id == sender_peer && peer.platform == "windows") else {
                continue;
            };
            let Ok(psk) = base64::engine::general_purpose::STANDARD.decode(&peer.psk) else {
                continue;
            };
            let Ok(key) = <[u8; 32]>::try_from(psk.as_slice()) else {
                continue;
            };
            let Ok(sealed) = base64::engine::general_purpose::STANDARD.decode(ciphertext) else {
                continue;
            };
            let aad = format!("ysync/snippets/{own_id}/{sender_peer}");
            let Ok(plain) = crypto::open_blob(&key, aad.as_bytes(), &sealed) else {
                log(&format!("[snippet-cloud] decrypt from {sender_peer} failed"));
                continue;
            };
            let Ok(items) = serde_json::from_slice::<Vec<Snippet>>(&plain) else {
                continue;
            };
            for snippet in items {
                if st.snippets.merge(snippet).unwrap_or(false) {
                    changed = true;
                }
            }
        }
        if changed {
            let _ = app.emit("snippetsChanged", json!({}));
            let _ = app.emit("clipHistory", json!({}));
        }
    });
}

async fn handle_frame(
    app: &AppHandle,
    client: &CloudClient,
    ws: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    text: &str,
) {
    let Ok(v) = serde_json::from_str::<Value>(text) else {
        return;
    };
    let qid = v["qid"].as_str().map(str::to_string);
    match v["t"].as_str() {
        Some("ready") => {
            set_connected(true);
            set_error(None);
            log("[cloud] relay connected");
            let _ = app.emit("cloud", json!({"connected": true}));
            pull_snippets(app.clone());
        }
        Some("push") => {
            let data = v["data"].clone();
            on_push(app, &data);
        }
        Some("route") => {
            if let Some(frame) = v.get("frame") {
                if frame["t"].as_str() == Some("clip.text") {
                    if let Some(t) = frame["text"].as_str() {
                        let st = app.state::<St>();
                        st.sync.write_local(t.to_string());
                        let _ = app.emit("cloud-clip", json!({"text": t}));
                    }
                }
            }
        }
        Some("error") => {
            let code = v["code"].as_str().unwrap_or("");
            let msg = v["message"].as_str().unwrap_or("中继返回了错误");
            set_error(Some(if code == "text_only" {
                "中继只支持文字，图片和文件请在同一 Wi-Fi 下用局域网同步".into()
            } else {
                format!("{msg}（{code}）")
            }));
        }
        _ => {}
    }
    // Acknowledgements are best-effort; queued items survive a lost ack.
    if let Some(id) = qid {
        let ack = json!({"t": "ack", "id": id}).to_string();
        let _ = ws
            .send(tokio_tungstenite::tungstenite::Message::Text(ack.into()))
            .await;
        let _ = client; // client is kept for future authenticated sends
    }
}

fn on_push(app: &AppHandle, data: &Value) {
    let st = app.state::<St>();
    let settings = st.engine.with_store(|s| s.config.settings.clone());
    if !settings.cloud_notifications {
        return;
    }
    let category = data["category"].as_str().unwrap_or("notification");
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as i64;
    LAST_SYNC.store(now, Ordering::Relaxed);
    let app_name = data["app"].as_str().unwrap_or("通知");
    let summary = data["summary"].as_str().unwrap_or("").to_string();
    log(&format!("[cloud] push app={app_name} category={category}"));
    if category == "verification" {
        if let Some(code) = data["code"].as_str() {
            st.sync.write_local(code.to_string());
            log("[cloud] code copied to clipboard");
            let _ = app.emit("cloud-clip", json!({"text": code}));
        }
    }
    // Toasts must not block the socket; Windows draws them on our behalf.
    let title = if category == "verification" {
        format!("{app_name} · 验证码")
    } else {
        app_name.to_string()
    };
    let body = if summary.is_empty() {
        "新通知".to_string()
    } else {
        summary
    };
    std::thread::spawn(move || {
        if let Err(e) = notify::try_show(&title, &[&body]) {
            log(&format!("[cloud] notify failed: {e}"));
        }
    });
    let _ = app.emit("cloud", json!({"push": true, "category": category}));
}
