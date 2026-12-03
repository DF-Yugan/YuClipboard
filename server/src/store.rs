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
            CREATE TABLE IF NOT EXISTS schema_meta (k TEXT PRIMARY KEY, v TEXT);
            CREATE TABLE IF NOT EXISTS settings (
              k TEXT PRIMARY KEY,
              v TEXT
            );
            CREATE TABLE IF NOT EXISTS snippet_envelopes (
              recipient TEXT NOT NULL,
              sender_peer TEXT NOT NULL,
              sender_device TEXT NOT NULL,
              nonce TEXT NOT NULL,
              ciphertext TEXT NOT NULL,
              updated_at INTEGER NOT NULL,
              PRIMARY KEY (recipient, sender_peer)
            );
            CREATE INDEX IF NOT EXISTS idx_snippet_recipient ON snippet_envelopes(recipient);
            "#,
        )?;
        let has_qid: bool = conn
            .query_row(
                "SELECT count(*) FROM pragma_table_info('offline') WHERE name = 'qid'",
                [],
                |r| r.get::<_, i64>(0),
            )
            .map(|n| n > 0)
            .unwrap_or(false);
        if !has_qid {
            conn.execute_batch("ALTER TABLE offline ADD COLUMN qid TEXT")?;
        }
        conn.execute_batch("CREATE UNIQUE INDEX IF NOT EXISTS idx_offline_qid ON offline(qid)")?;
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

    pub fn put_snippet_envelope(
        &self,
        recipient: &str,
        sender_peer: &str,
        sender_device: &str,
        nonce: &str,
        ciphertext: &str,
    ) -> Result<()> {
        let conn = self.conn.lock().expect("store poisoned");
        conn.execute(
            "INSERT INTO snippet_envelopes(recipient,sender_peer,sender_device,nonce,ciphertext,updated_at)
             VALUES (?1,?2,?3,?4,?5,?6)
             ON CONFLICT(recipient,sender_peer) DO UPDATE SET
               sender_device=excluded.sender_device,
               nonce=excluded.nonce,
               ciphertext=excluded.ciphertext,
               updated_at=excluded.updated_at",
            params![recipient, sender_peer, sender_device, nonce, ciphertext, now_ms()],
        )?;
        Ok(())
    }

    pub fn snippet_envelopes(&self, recipient: &str) -> Result<Vec<serde_json::Value>> {
        let conn = self.conn.lock().expect("store poisoned");
        let mut stmt = conn.prepare(
            "SELECT sender_peer,sender_device,nonce,ciphertext,updated_at
             FROM snippet_envelopes WHERE recipient=?1 ORDER BY sender_peer",
        )?;
        let rows = stmt.query_map(params![recipient], |r| {
            Ok(serde_json::json!({
                "senderPeer": r.get::<_, String>(0)?,
                "senderDevice": r.get::<_, String>(1)?,
                "nonce": r.get::<_, String>(2)?,
                "ciphertext": r.get::<_, String>(3)?,
                "updatedAt": r.get::<_, i64>(4)?,
            }))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(Into::into)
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

    #[allow(clippy::too_many_arguments)]
    pub fn insert_notification(
        &self,
        device: &str,
        kind: &str,
        app: &str,
        package: &str,
        category: &str,
        summary: &str,
        code: Option<&str>,
        ts: i64,
    ) -> Result<i64> {
        let conn = self.conn.lock().expect("store poisoned");
        conn.execute(
            "INSERT INTO notifications(device, kind, app, package, category, summary, code, ts, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![device, kind, app, package, category, summary, code, ts, now_ms()],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// Newest-first history page, `before` is the exclusive upper id bound.
    pub fn history(&self, before: Option<i64>, limit: usize) -> Result<Vec<serde_json::Value>> {
        let conn = self.conn.lock().expect("store poisoned");
        let mut stmt = conn.prepare(
            "SELECT id, device, kind, app, package, category, summary, code, ts, created_at
             FROM notifications
             WHERE (?1 IS NULL OR id < ?1)
             ORDER BY id DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![before, limit as i64], |r| {
            Ok(serde_json::json!({
                "id": r.get::<_, i64>(0)?,
                "device": r.get::<_, Option<String>>(1)?,
                "kind": r.get::<_, Option<String>>(2)?,
                "app": r.get::<_, Option<String>>(3)?,
                "package": r.get::<_, Option<String>>(4)?,
                "category": r.get::<_, Option<String>>(5)?,
                "summary": r.get::<_, Option<String>>(6)?,
                "code": r.get::<_, Option<String>>(7)?,
                "ts": r.get::<_, Option<i64>>(8)?,
                "created_at": r.get::<_, Option<i64>>(9)?,
            }))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn ai_cache_get(&self, hash: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().expect("store poisoned");
        Ok(conn
            .query_row(
                "SELECT result FROM ai_cache WHERE hash = ?1 AND created_at > ?2",
                params![hash, now_ms() - 7 * 86_400_000],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn ai_cache_put(&self, hash: &str, result: &str, ts: i64) -> Result<()> {
        let conn = self.conn.lock().expect("store poisoned");
        conn.execute(
            "INSERT INTO ai_cache(hash, result, created_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(hash) DO UPDATE SET result = excluded.result, created_at = excluded.created_at",
            params![hash, result, ts],
        )?;
        conn.execute(
            "DELETE FROM ai_cache WHERE created_at < ?1",
            params![now_ms() - 7 * 86_400_000],
        )?;
        Ok(())
    }

    pub fn devices_list(&self) -> Result<Vec<serde_json::Value>> {
        let conn = self.conn.lock().expect("store poisoned");
        let mut stmt = conn.prepare(
            "SELECT id, name, platform, created_at, last_seen FROM devices ORDER BY created_at",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(serde_json::json!({
                "id": r.get::<_, String>(0)?,
                "name": r.get::<_, Option<String>>(1)?,
                "platform": r.get::<_, Option<String>>(2)?,
                "created_at": r.get::<_, Option<i64>>(3)?,
                "last_seen": r.get::<_, Option<i64>>(4)?,
            }))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Devices that receive phone notifications (everything but Android).
    pub fn pc_devices(&self) -> Result<Vec<String>> {
        let conn = self.conn.lock().expect("store poisoned");
        let mut stmt =
            conn.prepare("SELECT id FROM devices WHERE platform IS NULL OR platform != 'android'")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn all_devices(&self) -> Result<Vec<String>> {
        let conn = self.conn.lock().expect("store poisoned");
        let mut stmt = conn.prepare("SELECT id FROM devices")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn mail_seen(&self, message_id: &str) -> Result<bool> {
        let conn = self.conn.lock().expect("store poisoned");
        Ok(conn
            .query_row(
                "SELECT 1 FROM mail_seen WHERE message_id = ?1",
                params![message_id],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    pub fn mark_mail(&self, message_id: &str) -> Result<()> {
        let conn = self.conn.lock().expect("store poisoned");
        conn.execute(
            "INSERT OR IGNORE INTO mail_seen(message_id, ts) VALUES (?1, ?2)",
            params![message_id, now_ms()],
        )?;
        Ok(())
    }

    /// Queues a raw frame for an offline device (max 500 rows / 7 days).
    pub fn offline_enqueue(&self, device: &str, payload: &str, qid: &str) -> Result<()> {
        let conn = self.conn.lock().expect("store poisoned");
        conn.execute(
            "INSERT INTO offline(device, payload, created_at, tries, qid) VALUES (?1, ?2, ?3, 0, ?4)",
            params![device, payload, now_ms(), qid],
        )?;
        let keep_from: i64 = conn.query_row(
            "SELECT id FROM offline WHERE device = ?1 ORDER BY id DESC LIMIT 1 OFFSET 500",
            params![device],
            |r| r.get(0),
        ).unwrap_or(0);
        if keep_from > 0 {
            conn.execute("DELETE FROM offline WHERE device = ?1 AND id <= ?2", params![device, keep_from])?;
        }
        conn.execute(
            "DELETE FROM offline WHERE created_at < ?1",
            params![now_ms() - 7 * 86_400_000],
        )?;
        Ok(())
    }

    /// Next unsent frames for a device; each returned row counts as one try.
    pub fn offline_take(&self, device: &str, limit: usize) -> Result<Vec<(String, String)>> {
        let conn = self.conn.lock().expect("store poisoned");
        conn.execute(
            "DELETE FROM offline WHERE tries >= 3 AND device = ?1",
            params![device],
        )?;
        let mut stmt = conn.prepare(
            "SELECT qid, payload FROM offline WHERE device = ?1 AND tries < 3 ORDER BY id LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![device, limit as i64], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        for (qid, _) in &out {
            conn.execute("UPDATE offline SET tries = tries + 1 WHERE qid = ?1", params![qid])?;
        }
        Ok(out)
    }

    pub fn offline_ack(&self, qid: &str) -> Result<usize> {
        let conn = self.conn.lock().expect("store poisoned");
        Ok(conn.execute("DELETE FROM offline WHERE qid = ?1", params![qid])?)
    }

    pub fn db_bytes(&self) -> u64 {
        std::fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0)
    }

    /** Consistent SQLite snapshot using VACUUM INTO; safe with WAL enabled. */
    pub fn backup_to(&self, path: &Path) -> Result<()> {
        if path.exists() {
            std::fs::remove_file(path)
                .with_context(|| format!("removing old backup {}", path.display()))?;
        }
        let conn = self.conn.lock().expect("store poisoned");
        conn.execute("VACUUM INTO ?1", params![path.to_string_lossy()])?;
        Ok(())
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
