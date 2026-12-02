use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use tokio::sync::Mutex;

use crate::config::Config;
use crate::hub::Hub;
use crate::store::{NonceCache, RateLimiter, Store};

/// Shared state handed to every handler.
#[derive(Clone)]
pub struct AppState {
    pub cfg: Arc<Config>,
    pub store: Arc<Store>,
    pub hub: Arc<Hub>,
    pub nonces: Arc<Mutex<NonceCache>>,
    pub enroll_limiter: Arc<Mutex<RateLimiter>>,
    pub notif_limiter: Arc<Mutex<RateLimiter>>,
    pub mail_limiter: Arc<Mutex<RateLimiter>>,
    /// `hash -> (first_seen_ms, hits)` for HTTP notification dedupe.
    pub dedupe: Arc<Mutex<HashMap<String, (i64, u64)>>>,
    pub rt: tokio::runtime::Handle,
    pub started: Instant,
}

impl AppState {
    pub fn is_duplicate(&self, key: &str, window_ms: i64) -> bool {
        let now = crate::store::now_ms();
        // `try_lock` keeps this sync-friendly inside blocking mail threads.
        let Ok(mut map) = self.dedupe.try_lock() else {
            return false;
        };
        if map.len() > 5000 {
            map.retain(|_, (t, _)| now - *t < window_ms);
        }
        match map.get_mut(key) {
            Some((t, hits)) if now - *t < window_ms => {
                *hits += 1;
                true
            }
            Some(entry) => {
                *entry = (now, 1);
                false
            }
            None => {
                map.insert(key.to_string(), (now, 1));
                false
            }
        }
    }
}
