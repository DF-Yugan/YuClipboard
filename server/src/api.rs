use std::net::SocketAddr;

use axum::extract::{ConnectInfo, OriginalUri, Query, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::Next;
use axum::response::{Html, IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::auth;
use crate::store::{now_ms, now_s};
use crate::AppState;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

fn ok(data: Value) -> Response {
    Json(json!({"ok": true, "data": data})).into_response()
}

pub fn api_error(status: StatusCode, code: &str, message: &str) -> Response {
    (
        status,
        Json(json!({"ok": false, "error": {"code": code, "message": message}})),
    )
        .into_response()
}

fn header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

fn client_ip(headers: &HeaderMap, peer: Option<SocketAddr>) -> String {
    header(headers, "x-real-ip")
        .or_else(|| {
            header(headers, "x-forwarded-for").map(|v| v.split(',').next().unwrap_or(v).trim())
        })
        .map(|s| s.to_string())
        .or_else(|| peer.map(|p| p.ip().to_string()))
        .unwrap_or_else(|| "unknown".into())
}

pub async fn healthz(State(state): State<AppState>) -> Response {
    let queue = state.store.offline_count().unwrap_or(0);
    let devices = state.store.device_count().unwrap_or(0);
    ok(json!({
        "version": VERSION,
        "uptime_s": state.started.elapsed().as_secs(),
        "devices": devices,
        "queue": queue,
        "db_bytes": state.store.db_bytes(),
    }))
}

#[derive(Deserialize)]
pub struct StatusQuery {
    token: Option<String>,
}

pub async fn status_page(
    State(state): State<AppState>,
    Query(q): Query<StatusQuery>,
) -> Response {
    if let Some(expected) = &state.cfg.status_token {
        let given = q.token.as_deref().unwrap_or("");
        if !constant_time_eq(given.as_bytes(), expected.as_bytes()) {
            return api_error(
                StatusCode::UNAUTHORIZED,
                "unauthorized",
                "status page token required",
            );
        }
    }

    let now = now_s();
    let code = auth::enroll_code(
        &state.cfg.clip_secret,
        state.cfg.enroll_code.as_deref(),
        now,
    );
    let rotates = state.cfg.enroll_code.is_none();
    let expires_at = (now.div_euclid(600) + 1) * 600;
    let devices = state.store.device_count().unwrap_or(0);
    let notifications = state.store.notify_count().unwrap_or(0);
    let queue = state.store.offline_count().unwrap_or(0);
    let db_kb = state.store.db_bytes() / 1024;
    let mail_user = state
        .store
        .setting("mail_user")
        .ok()
        .flatten()
        .or_else(|| state.cfg.mail_user.clone())
        .unwrap_or_default();
    let mail_ok = state
        .store
        .setting("mail_status")
        .ok()
        .flatten()
        .unwrap_or_else(|| "off".into());
    let ai = if state.cfg.deepseek_key.is_some() { "on" } else { "off (no key)" };
    let uptime = state.started.elapsed().as_secs();
    let code_note = if rotates {
        "每 10 分钟轮换，绑定码页面不要分享"
    } else {
        "固定绑定码（运维设置）"
    };

    let html = format!(
        r#"<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>YuClipboard 服务器</title>
<style>
:root {{ color-scheme: dark; }}
* {{ box-sizing: border-box; }}
body {{ margin: 0; min-height: 100vh; display: flex; align-items: center; justify-content: center;
  background: #0d1117; color: #e6edf3;
  font: 15px/1.6 -apple-system, "Segoe UI", "PingFang SC", "Microsoft YaHei", sans-serif; }}
main {{ width: min(560px, 92vw); padding: 32px 0 48px; }}
h1 {{ margin: 0; font-size: 22px; letter-spacing: .5px; }}
.sub {{ margin: 4px 0 24px; color: #7d8590; font-size: 13px; }}
.code-card {{ background: #161b22; border: 1px solid #30363d; border-radius: 14px;
  padding: 22px; text-align: center; }}
.label {{ color: #7d8590; font-size: 12px; letter-spacing: 2px; }}
.code {{ font: 700 44px/1.2 ui-monospace, "Cascadia Mono", Consolas, monospace;
  letter-spacing: 10px; margin: 10px 0 6px; color: #58a6ff; }}
.hint {{ color: #7d8590; font-size: 12px; }}
.grid {{ display: grid; grid-template-columns: 1fr 1fr; gap: 10px; margin-top: 18px; }}
.cell {{ background: #161b22; border: 1px solid #21262d; border-radius: 10px; padding: 12px 14px; }}
.cell .k {{ color: #7d8590; font-size: 11px; letter-spacing: 1px; }}
.cell .v {{ font-size: 15px; margin-top: 2px; }}
.ok {{ color: #3fb950; }}
.warn {{ color: #d29922; }}
footer {{ margin-top: 22px; color: #484f58; font-size: 12px; text-align: center; }}
a {{ color: #58a6ff; text-decoration: none; }}
</style>
</head>
<body>
<main>
  <h1>YuClipboard 服务器</h1>
  <p class="sub">云端中继 · 通知摘要 · QQ 邮件桥</p>
  <section class="code-card">
    <div class="label">设备绑定码</div>
    <div class="code">{code}</div>
    <div class="hint"><span id="left">--</span> 秒后轮换 · {code_note}</div>
  </section>
  <section class="grid">
    <div class="cell"><div class="k">服务</div><div class="v ok">运行中 {uptime}s</div></div>
    <div class="cell"><div class="k">版本</div><div class="v">{version}</div></div>
    <div class="cell"><div class="k">已绑定设备</div><div class="v">{devices}</div></div>
    <div class="cell"><div class="k">历史条数</div><div class="v">{notifications}</div></div>
    <div class="cell"><div class="k">离线队列</div><div class="v">{queue}</div></div>
    <div class="cell"><div class="k">数据库</div><div class="v">{db_kb} KB</div></div>
    <div class="cell"><div class="k">AI 摘要</div><div class="v">{ai}</div></div>
    <div class="cell"><div class="k">QQ 邮件</div><div class="v">{mail_status}</div></div>
  </section>
  <footer>{mail_user_line}API 健康检查：<a href="/healthz">/healthz</a></footer>
</main>
<script>
  const expires = {expires_at};
  const tick = () => {{
    const left = Math.max(0, Math.round(expires - Date.now() / 1000));
    document.getElementById('left').textContent = left;
    if (left <= 0) location.reload();
  }};
  tick(); setInterval(tick, 1000);
</script>
</body>
</html>"#,
        code = code,
        code_note = code_note,
        uptime = uptime,
        version = VERSION,
        devices = devices,
        notifications = notifications,
        queue = queue,
        db_kb = db_kb,
        ai = ai,
        mail_status = mail_ok,
        mail_user_line = if mail_user.is_empty() {
            String::new()
        } else {
            format!("{mail_user} · ")
        },
        expires_at = expires_at,
    );

    Html(html).into_response()
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[derive(Deserialize)]
pub struct EnrollBody {
    pub pubkey: String,
    #[serde(default)]
    pub platform: String,
    #[serde(default)]
    pub name: String,
}

pub async fn enroll(State(state): State<AppState>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    let peer = parts
        .extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0);
    let ip = client_ip(&parts.headers, peer);
    let allowed = {
        let mut limiter = state.enroll_limiter.lock().await;
        limiter.allow(&ip, now_ms())
    };
    if !allowed {
        return api_error(StatusCode::TOO_MANY_REQUESTS, "rate_limited", "slow down");
    }

    let code = match header(&parts.headers, "x-enroll-code") {
        Some(c) => c.to_string(),
        None => {
            return api_error(
                StatusCode::BAD_REQUEST,
                "enroll_code_required",
                "X-Enroll-Code is required",
            )
        }
    };
    if !auth::enroll_code_matches(
        &state.cfg.clip_secret,
        state.cfg.enroll_code.as_deref(),
        &code,
        now_s(),
    ) {
        return api_error(StatusCode::FORBIDDEN, "bad_enroll_code", "绑定码不正确或已过期");
    }

    let bytes = match axum::body::to_bytes(body, 1 << 20).await {
        Ok(b) => b,
        Err(_) => return api_error(StatusCode::BAD_REQUEST, "bad_body", "body too large"),
    };
    let body: EnrollBody = match serde_json::from_slice(&bytes) {
        Ok(b) => b,
        Err(e) => return api_error(StatusCode::BAD_REQUEST, "bad_json", &e.to_string()),
    };

    let pubkey = match auth::parse_pubkey(&body.pubkey) {
        Ok(p) => p,
        Err(e) => return api_error(StatusCode::BAD_REQUEST, "bad_pubkey", &e.to_string()),
    };
    let platform = match body.platform.trim() {
        "android" | "windows" | "linux" | "macos" => body.platform.trim().to_string(),
        _ => {
            return api_error(
                StatusCode::BAD_REQUEST,
                "bad_platform",
                "platform must be android|windows|linux|macos",
            )
        }
    };
    let mut name = body.name.trim().to_string();
    name.truncate(48);
    if name.is_empty() {
        name = "device".into();
    }

    let device = auth::random_id("dev_", 8);
    if let Err(e) = state.store.insert_device(&device, &pubkey, &platform, &name) {
        tracing::error!(error = %e, "insert device failed");
        return api_error(StatusCode::INTERNAL_SERVER_ERROR, "db_error", "database error");
    }
    tracing::info!(device = %device, platform = %platform, "device enrolled");

    ok(json!({"device": device, "account": "home"}))
}

/// Any signed GET used to prove the client's signing implementation works.
pub async fn ping(State(state): State<AppState>, req: Request) -> Response {
    let device = req
        .extensions()
        .get::<DeviceId>()
        .map(|d| d.0.clone())
        .unwrap_or_default();
    let _ = state.store.touch_device(&device);
    ok(json!({"device": device, "ts": now_ms()}))
}

#[derive(Clone, Debug)]
pub struct DeviceId(pub String);

/// Verifies `X-Device/X-Ts/X-Nonce/X-Sig` on `GET \\n path \\n ts \\n nonce \\n sha256(body)`.
pub async fn require_signed(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Response {
    let (mut parts, body) = req.into_parts();
    let bytes = match axum::body::to_bytes(body, 1 << 20).await {
        Ok(b) => b,
        Err(_) => return api_error(StatusCode::PAYLOAD_TOO_LARGE, "too_large", "body too large"),
    };

    let Some(device) = header(&parts.headers, "x-device").map(str::to_string) else {
        return api_error(StatusCode::UNAUTHORIZED, "unsigned", "X-Device is required");
    };
    let ts = header(&parts.headers, "x-ts").unwrap_or("").to_string();
    let nonce = header(&parts.headers, "x-nonce").unwrap_or("").to_string();
    let sig = header(&parts.headers, "x-sig").unwrap_or("").to_string();
    if ts.is_empty() || nonce.is_empty() || sig.is_empty() {
        return api_error(
            StatusCode::UNAUTHORIZED,
            "unsigned",
            "X-Ts, X-Nonce and X-Sig are required",
        );
    }
    if let Err(e) = auth::check_ts(&ts, now_ms()) {
        return api_error(StatusCode::UNAUTHORIZED, "bad_ts", &e.to_string());
    }

    let pubkey = match state.store.device_pubkey(&device) {
        Ok(Some(k)) => k,
        Ok(None) => return api_error(StatusCode::UNAUTHORIZED, "unknown_device", "device not enrolled"),
        Err(e) => {
            tracing::error!(error = %e, "device lookup failed");
            return api_error(StatusCode::INTERNAL_SERVER_ERROR, "db_error", "database error");
        }
    };

    // Nested routers rewrite `req.uri()` to the stripped path, so prefer the
    // original URI the client signed.
    let path = parts
        .extensions
        .get::<OriginalUri>()
        .and_then(|u| u.0.path_and_query().map(|p| p.as_str().to_string()))
        .or_else(|| {
            parts
                .uri
                .path_and_query()
                .map(|p| p.as_str().to_string())
        })
        .unwrap_or_else(|| "/".to_string());
    let method = parts.method.as_str();
    let message = auth::signing_base(method, &path, &ts, &nonce, &bytes);
    if let Err(e) = auth::verify_ed25519(&pubkey, message.as_bytes(), &sig) {
        return api_error(StatusCode::UNAUTHORIZED, "bad_signature", &e.to_string());
    }

    let fresh = {
        let mut nonces = state.nonces.lock().await;
        nonces.check_and_insert(&nonce, now_ms())
    };
    if !fresh {
        return api_error(StatusCode::UNAUTHORIZED, "replay", "nonce already used");
    }

    parts.extensions.insert(DeviceId(device));
    let req = Request::from_parts(parts, axum::body::Body::from(bytes));
    next.run(req).await
}

