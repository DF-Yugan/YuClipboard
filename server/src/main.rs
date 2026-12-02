mod api;
mod auth;
mod config;
mod store;
mod ws;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::routing::{get, post};
use axum::{middleware, Router};

#[derive(Clone)]
pub struct AppState {
    pub cfg: Arc<config::Config>,
    pub store: Arc<store::Store>,
    pub nonces: Arc<tokio::sync::Mutex<store::NonceCache>>,
    pub enroll_limiter: Arc<tokio::sync::Mutex<store::RateLimiter>>,
    pub started: Instant,
}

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
        nonces: Arc::new(tokio::sync::Mutex::new(store::NonceCache::new())),
        enroll_limiter: Arc::new(tokio::sync::Mutex::new(store::RateLimiter::new(
            5,
            Duration::from_secs(60),
        ))),
        started: Instant::now(),
    };

    // Hourly retention sweep (spec §8). `retention_days = 0` keeps everything.
    {
        let store = state.store.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(3600));
            tick.tick().await; // the first tick fires immediately; skip it
            loop {
                tick.tick().await;
                match store.prune_notifications() {
                    Ok(0) => {}
                    Ok(n) => tracing::info!(removed = n, "retention sweep"),
                    Err(e) => tracing::warn!(error = %e, "retention sweep failed"),
                }
            }
        });
    }

    let signed = Router::new()
        .route("/ping", get(api::ping))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            api::require_signed,
        ));

    let app = Router::new()
        .route("/healthz", get(api::healthz))
        .route("/", get(api::status_page))
        .route("/v1/enroll", post(api::enroll))
        .nest("/v1", signed)
        .route("/ws", get(ws::handler))
        .fallback(|| async {
            api::api_error(
                axum::http::StatusCode::NOT_FOUND,
                "not_found",
                "no such endpoint",
            )
        })
        .with_state(state);

    let listener = tokio::net::TcpListener::bind(&bind).await?;
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await?;
    Ok(())
}

async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
}
