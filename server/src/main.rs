mod ai;
mod api;
mod auth;
mod config;
mod deliver;
mod hub;
mod mail;
mod state;
mod store;
mod ws;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::routing::{get, post};
use axum::{middleware, Router};
use serde_json::{json, Value};

use crate::state::AppState;

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_target(false)
        .init();

    if let Err(e) = run().await {
        tracing::error!(error = %format!("{e:#}"), "clip-server failed to start");
        std::process::exit(1);
    }
}

async fn run() -> anyhow::Result<()> {
    let cfg = config::Config::from_env()?;
    let bind = cfg.bind.clone();
    let store = store::Store::open(&cfg.db_path)?;
    tracing::info!(
        bind = %cfg.bind,
        db = %cfg.db_path.display(),
        rotating_code = cfg.enroll_code.is_none(),
        ai = cfg.deepseek_key.is_some(),
        "clip-server starting"
    );

    let state = AppState {
        cfg: Arc::new(cfg),
        store: Arc::new(store),
        hub: hub::Hub::new(),
        nonces: Arc::new(tokio::sync::Mutex::new(store::NonceCache::new())),
        enroll_limiter: Arc::new(tokio::sync::Mutex::new(store::RateLimiter::new(
            5,
            Duration::from_secs(60),
        ))),
        notif_limiter: Arc::new(tokio::sync::Mutex::new(store::RateLimiter::new(
            30,
            Duration::from_secs(60),
        ))),
        mail_limiter: Arc::new(tokio::sync::Mutex::new(store::RateLimiter::new(
            3,
            Duration::from_secs(60),
        ))),
        dedupe: Arc::new(tokio::sync::Mutex::new(std::collections::HashMap::<String, (i64, u64)>::new())),
        rt: tokio::runtime::Handle::current(),
        started: Instant::now(),
    };
    start_backups(state.clone());

    // Hourly retention sweep (spec §8). `retention_days = 0` keeps everything.
    {
        let store = state.store.clone();
        tokio::spawn(async move {
            let sweep = |store: &std::sync::Arc<store::Store>| {
                match store.prune_notifications() {
                    Ok(0) => {}
                    Ok(n) => tracing::info!(removed = n, "retention sweep"),
                    Err(e) => tracing::warn!(error = %e, "retention sweep failed"),
                }
            };
            // Sweep once at startup so a shorter retention takes effect promptly.
            sweep(&store);
            let mut tick = tokio::time::interval(Duration::from_secs(3600));
            tick.tick().await; // the first tick fires immediately; skip it
            loop {
                tick.tick().await;
                sweep(&store);
            }
        });
    }

    // Mail watcher (P3): a blocking IMAP thread that pushes notifications.
    {
        let store = state.store.clone();
        let state_for_mail = state.clone();
        std::thread::Builder::new()
            .name("mail-idle".into())
            .spawn(move || {
                let processor: Arc<dyn Fn(&str, &str, &str) + Send + Sync> = {
                    let st = state_for_mail.clone();
                    Arc::new(move |subject: &str, from: &str, text: &str| {
                        on_mail(&st, subject, from, text);
                    })
                };
                let store_for_pass = store.clone();
                mail::run(
                    store,
                    processor,
                    move || {
                        store_for_pass
                            .setting("mail_pass")
                            .ok()
                            .flatten()
                            .or_else(|| std::env::var("MAIL_PASS").ok())
                            .unwrap_or_default()
                    },
                );
            })
            .ok();
    }

    let signed = Router::new()
        .route("/ping", get(api::ping))
        .route("/notif", post(api::notif))
        .route("/history", get(api::history))
        .route("/history/clear", post(api::history_clear))
        .route("/settings", get(api::settings_get).post(api::settings_set))
        .route("/devices", get(api::devices))
        .route("/snippet-envelopes", get(api::snippet_envelope_get).post(api::snippet_envelope_put))
        .route("/mail/test", post(api::mail_test))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            api::require_signed,
        ));

    let app = Router::new()
        .route("/", get(api::status_page))
        .route("/healthz", get(api::healthz))
        .route("/ws", get(ws::handler))
        .route("/v1/enroll", post(api::enroll))
        .route("/v1/update", get(api::update))
        .nest("/v1", signed)
        .fallback(|| async {
            (
                axum::http::StatusCode::NOT_FOUND,
                axum::Json(json!({"ok": false, "error": {"code": "not_found", "message": "not found"}})),
            )
        })
        .with_state(state);

    let addr: SocketAddr = bind.parse()?;
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!("listening on http://{addr}");
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await?;
    Ok(())
}

fn start_backups(state: AppState) {
    std::thread::Builder::new()
        .name("sqlite-backup".into())
        .spawn(move || loop {
            let dir = std::path::Path::new("/var/lib/clip-server/backups");
            if let Err(e) = std::fs::create_dir_all(dir) {
                tracing::warn!(error = %e, "backup directory create failed");
            } else {
                let path = dir.join(format!("state-{}.db", store::now_s()));
                match state.store.backup_to(&path) {
                    Ok(()) => tracing::info!(path = %path.display(), "database backup created"),
                    Err(e) => tracing::warn!(error = %e, "database backup failed"),
                }
                if let Ok(files) = std::fs::read_dir(dir) {
                    let mut backups: Vec<_> = files
                        .flatten()
                        .map(|f| f.path())
                        .filter(|p| p.extension().and_then(|x| x.to_str()) == Some("db"))
                        .collect();
                    backups.sort();
                    for old in backups.iter().rev().skip(7) {
                        let _ = std::fs::remove_file(old);
                    }
                }
            }
            std::thread::sleep(Duration::from_secs(24 * 3600));
        })
        .ok();
}

/// Mail -> AI summary -> history -> push to every device, clipboard only for
/// verification codes.
fn on_mail(state: &AppState, subject: &str, from: &str, text: &str) {
    let body: String = format!("{from}：{subject}\n{text}");
    let hash = auth::sha256_hex(body.as_bytes());
    if state.is_duplicate(&hash, 300_000) {
        return;
    }
    let display_app = if from.is_empty() {
        "QQ邮箱".to_string()
    } else {
        format!("邮箱·{}", from.chars().take(16).collect::<String>())
    };

    let summary = state.rt.block_on(async {
        ai::summarize(
            &state.cfg,
            &state.store,
            true,
            "QQ邮箱",
            subject,
            &text.chars().take(2000).collect::<String>(),
        )
        .await
    });

    let id = match state.store.insert_notification(
        "",
        "mail",
        &display_app,
        "",
        &summary.category,
        &summary.summary,
        summary.code.as_deref(),
        store::now_ms(),
    ) {
        Ok(id) => id,
        Err(e) => {
            tracing::warn!(error = %e, "insert mail notification failed");
            return;
        }
    };
    if mail_quiet_now(state) {
        tracing::info!(id, "mail notification stored during quiet hours");
        return;
    }
    let devices = state.store.all_devices().unwrap_or_default();
    if devices.is_empty() {
        tracing::info!(id, "mail notification stored (no devices)");
        return;
    }
    let data: Value = json!({
        "id": id,
        "app": display_app,
        "category": summary.category,
        "summary": summary.summary,
        "code": summary.code,
        "ts": store::now_ms(),
    });
    deliver::deliver_push(state, &devices, data);
    if summary.category == "verification" {
        if let Some(code) = summary.code.as_deref() {
            deliver::deliver_clip(state, &devices, code);
        }
    }
    tracing::info!(id, devices = devices.len(), "mail notification pushed");
}

/// Quiet hours use China Standard Time (UTC+8), independent of the VPS timezone.
fn mail_quiet_now(state: &AppState) -> bool {
    let enabled = state
        .store
        .setting("mail_quiet")
        .ok()
        .flatten()
        .map(|v| v == "1")
        .unwrap_or(false);
    if !enabled {
        return false;
    }
    let hour = |key: &str, fallback: i64| {
        state
            .store
            .setting(key)
            .ok()
            .flatten()
            .and_then(|v| v.parse::<i64>().ok())
            .unwrap_or(fallback)
            .clamp(0, 23)
    };
    let start = hour("mail_quiet_start", 22);
    let end = hour("mail_quiet_end", 8);
    if start == end {
        return false;
    }
    let local_hour = ((store::now_ms() + 8 * 3_600_000) / 3_600_000).rem_euclid(24);
    if start < end {
        local_hour >= start && local_hour < end
    } else {
        local_hour >= start || local_hour < end
    }
}

async fn shutdown_signal() {
    let ctrl_c = async {
        tokio::signal::ctrl_c().await.ok();
    };
    let term = async {
        let mut sig = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).ok();
        if let Some(sig) = sig.as_mut() {
            sig.recv().await;
        }
    };
    tokio::select! {
        _ = ctrl_c => {},
        _ = term => {},
    }
    tracing::info!("shutting down");
}
