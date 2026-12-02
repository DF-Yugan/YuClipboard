use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use rusqlite::{params, Connection, OptionalExtension};

/// Single SQLite connection behind a mutex. The server is for one household on a
/// 2 vCPU box, so serialising the (tiny) queries is cheaper than a pool.
pub struct Store {
    conn: Mutex<Connection>,
    pub path: PathBuf,
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

pub fn now_s() -> i64 {
    now_ms() / 1000
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .with_context(|| format!("creating {}", dir.display()))?;
        }
        let conn = Connection::open(path).with_context(|| format!("opening {}", path.display()))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "busy_timeout", 5_000)?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        let store = Self {
            conn: Mutex::new(conn),
            path: path.to_path_buf(),
        };
        store.migrate()?;
        store.seed_settings()?;
        Ok(store)
    }

    fn migrate(&self) -> Result<()> {
        let conn = self.conn.lock().expect("store poisoned");
        conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS devices (
              id TEXT PRIMARY KEY,
              name TEXT,
              platform TEXT,
              pubkey TEXT,
              account TEXT NOT NULL DEFAULT 'home',
              created_at INTEGER,
              last_seen INTEGER
            );
            CREATE TABLE IF NOT EXISTS notifications (
              id INTEGER PRIMARY KEY AUTOINCREMENT,
              device TEXT,
              kind TEXT,
              app TEXT,
              package TEXT,
              category TEXT,
              summary TEXT,
              code TEXT,
              ts INTEGER,
              created_at INTEGER
            );
            CREATE INDEX IF NOT EXISTS idx_notifications_created
              ON notifications(created_at);
            CREATE TABLE IF NOT EXISTS ai_cache (
              hash TEXT PRIMARY KEY,
              result TEXT,
              created_at INTEGER
            );
            CREATE TABLE IF NOT EXISTS mail_seen (
              message_id TEXT PRIMARY KEY,
              ts INTEGER
            );
            CREATE TABLE IF NOT EXISTS offline (
              id INTEGER PRIMARY KEY AUTOINCREMENT,
              device TEXT,
              payload TEXT,
              created_at INTEGER,
              tries INTEGER DEFAULT 0
            );
            CREATE INDEX IF NOT EXISTS idx_offline_device ON offline(device);
            CREATE TABLE IF NOT EXISTS settings (
              k TEXT PRIMARY KEY,
              v TEXT
            );
            "#,
        )?;
        Ok(())
    }

    fn seed_settings(&self) -> Result<()> {
        let conn = self.conn.lock().expect("store poisoned");
        for (k, v) in [
            ("retention_days", "30"),
            ("ai_enabled", "1"),
            ("mail_enabled", "0"),
        ] {
            conn.execute(
                "INSERT INTO settings(k, v) VALUES (?1, ?2) ON CONFLICT(k) DO NOTHING",
                params![k, v],
            )?;
        }
        Ok(())
    }

    pub fn insert_device(
        &self,
        id: &str,
        pubkey: &str,
        platform: &str,
        name: &str,
    ) -> Result<()> {
        let now = now_ms();
        let conn = self.conn.lock().expect("store poisoned");
        conn.execute(
            "INSERT INTO devices(id, name, platform, pubkey, account, created_at, last_seen)
             VALUES (?1, ?2, ?3, ?4, 'home', ?5, ?5)
             ON CONFLICT(id) DO UPDATE SET pubkey = excluded.pubkey,
               platform = excluded.platform, name = excluded.name, last_seen = excluded.last_seen",
            params![id, name, platform, pubkey, now],
        )?;
        Ok(())
    }

    pub fn device_pubkey(&self, id: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().expect("store poisoned");
        Ok(conn
            .query_row("SELECT pubkey FROM devices WHERE id = ?1", params![id], |r| {
                r.get(0)
            })
            .optional()?)
    }

    pub fn touch_device(&self, id: &str) -> Result<()> {
        let conn = self.conn.lock().expect("store poisoned");
        conn.execute(
            "UPDATE devices SET last_seen = ?2 WHERE id = ?1",
            params![id, now_ms()],
        )?;
        Ok(())
    }

    pub fn device_count(&self) -> Result<i64> {
        let conn = self.conn.lock().expect("store poisoned");
        Ok(conn.query_row("SELECT count(*) FROM devices", [], |r| r.get(0))?)
    }

    pub fn setting(&self, key: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().expect("store poisoned");
        Ok(conn
            .query_row("SELECT v FROM settings WHERE k = ?1", params![key], |r| r.get(0))
            .optional()?)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        let conn = self.conn.lock().expect("store poisoned");
        conn.execute(
            "INSERT INTO settings(k, v) VALUES (?1, ?2)
             ON CONFLICT(k) DO UPDATE SET v = excluded.v",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn notify_count(&self) -> Result<i64> {
        let conn = self.conn.lock().expect("store poisoned");
        Ok(conn.query_row("SELECT count(*) FROM notifications", [], |r| r.get(0))?)
    }

    pub fn offline_count(&self) -> Result<i64> {
        let conn = self.conn.lock().expect("store poisoned");
        Ok(conn.query_row("SELECT count(*) FROM offline", [], |r| r.get(0))?)
    }

    /// Drops history older than the configured retention window.
    /// `0` means "keep forever". Returns the number of deleted rows.
    pub fn prune_notifications(&self) -> Result<usize> {
        let days: i64 = self
            .setting("retention_days")?
            .and_then(|v| v.parse().ok())
            .unwrap_or(30);
        if days <= 0 {
            return Ok(0);
        }
        let cutoff = now_s() - days * 86_400;
        let conn = self.conn.lock().expect("store poisoned");
        Ok(conn.execute(
            "DELETE FROM notifications WHERE created_at < ?1",
            params![cutoff * 1000],
        )?)
    }

    pub fn clear_notifications(&self) -> Result<usize> {
        let conn = self.conn.lock().expect("store poisoned");
        Ok(conn.execute("DELETE FROM notifications", [])?)
    }

    pub fn db_bytes(&self) -> u64 {
        std::fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0)
    }
}

/// Small in-memory cache of used nonces, pruned after the signature window.
pub struct NonceCache {
    seen: std::collections::HashMap<String, i64>,
}

impl NonceCache {
    pub fn new() -> Self {
        Self {
            seen: std::collections::HashMap::new(),
        }
    }

    /// Returns false when the nonce was already used inside the window.
    pub fn check_and_insert(&mut self, nonce: &str, now_ms: i64) -> bool {
        let window = 10 * 60 * 1000;
        if self.seen.len() > 4096 {
            self.seen.retain(|_, ts| now_ms - *ts < window);
        }
        if self.seen.contains_key(nonce) {
            return false;
        }
        self.seen.insert(nonce.to_string(), now_ms);
        true
    }
}

/// Sliding-window limiter keyed by client address.
pub struct RateLimiter {
    hits: std::collections::HashMap<String, Vec<i64>>,
    limit: usize,
    window: Duration,
}

impl RateLimiter {
    pub fn new(limit: usize, window: Duration) -> Self {
        Self {
            hits: std::collections::HashMap::new(),
            limit,
            window,
        }
    }

    pub fn allow(&mut self, key: &str, now_ms: i64) -> bool {
        let window_ms = self.window.as_millis() as i64;
        if self.hits.len() > 10_000 {
            self.hits.clear();
        }
        let entry = self.hits.entry(key.to_string()).or_default();
        entry.retain(|ts| now_ms - *ts < window_ms);
        if entry.len() >= self.limit {
            return false;
        }
        entry.push(now_ms);
        true
    }
}
