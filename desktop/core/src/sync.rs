//! Glue between the OS clipboard and the engine, with echo suppression and pause.

use crate::clipboard::{self, ClipboardWriter};
use crate::engine::{ClipContent, Engine, Event};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedReceiver;

/// Recent clipboard entries, newest first.
const HISTORY: usize = 30;
const HISTORY_CHARS: usize = 20_000;
const HISTORY_TTL_MS: u64 = 24 * 60 * 60 * 1000;
const HISTORY_SCHEMA: u32 = 1;
const THUMB_MAX_SIDE: u32 = 160;

#[derive(Clone, Serialize, Deserialize)]
pub struct HistoryItem {
    pub id: u64,
    #[serde(default = "default_kind")]
    pub kind: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub from: String,
    /// Unix milliseconds.
    pub at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumb: Option<String>,
    #[serde(default)]
    hash: String,
    #[serde(skip)]
    image_path: Option<PathBuf>,
}

#[derive(Default, Serialize, Deserialize)]
struct HistoryFile {
    #[serde(default)]
    schema: u32,
    #[serde(default)]
    items: Vec<HistoryItem>,
}

pub struct ClipSync {
    engine: Arc<Engine>,
    history: Mutex<std::collections::VecDeque<HistoryItem>>,
    history_dir: PathBuf,
    history_file: PathBuf,
    writer: Mutex<Option<ClipboardWriter>>,
    /// Hash of the clipboard content both sides currently agree on.
    last: Mutex<String>,
    paused_until: Mutex<Option<Instant>>,
    history_changed: Box<dyn Fn() + Send + Sync>,
}

fn default_kind() -> String {
    "text".into()
}

impl ClipSync {
    pub fn pause(&self, dur: Option<Duration>) {
        // None = until resumed; represented as far future.
        let until = Instant::now() + dur.unwrap_or(Duration::from_secs(100 * 365 * 24 * 3600));
        *self.paused_until.lock().unwrap() = Some(until);
    }

    pub fn resume(&self) {
        *self.paused_until.lock().unwrap() = None;
    }

    pub fn paused(&self) -> bool {
        matches!(*self.paused_until.lock().unwrap(), Some(t) if Instant::now() < t)
    }

    fn allowed(&self, c: &ClipContent) -> bool {
        if self.paused() {
            return false;
        }
        let s = self.engine.with_store(|s| s.config.settings.clone());
        match c {
            ClipContent::Text(_) => s.sync_text,
            ClipContent::Image(b) => s.sync_images && (b.len() as u64) <= crate::engine::MAX_IMAGE,
        }
    }

    /// Whether this PC's own clipboard goes to the phone (not in one-way mode).
    fn sends(&self, c: &ClipContent) -> bool {
        self.allowed(c) && self.engine.with_store(|s| s.config.settings.send_to_phone)
    }

    fn remember(&self, c: &ClipContent, from: &'static str) {
        let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
        let hash = c.hash();
        let (kind, text, thumb, path) = match c {
            ClipContent::Text(t) => {
                if t.trim().is_empty() || t.chars().count() > HISTORY_CHARS {
                    return;
                }
                ("text".to_string(), t.clone(), None, None)
            }
            ClipContent::Image(png) => {
                let Some(thumb) = image_thumbnail(png) else { return };
                (String::from("image"), String::new(), Some(thumb), None)
            }
        };

        let mut h = self.history.lock().unwrap();
        let cutoff = at.saturating_sub(HISTORY_TTL_MS);
        h.retain(|item| {
            if item.at >= cutoff {
                return true;
            }
            remove_history_file(item);
            false
        });
        h.retain(|item| {
            let duplicate = if kind == "text" {
                item.kind == "text" && item.text == text
            } else {
                item.kind == "image" && item.hash == hash
            };
            if duplicate {
                remove_history_file(item);
            }
            !duplicate
        });
        let id = h.iter().map(|item| item.id).max().unwrap_or(0).saturating_add(1).max(at);
        let image_path = if kind == "image" {
            let ClipContent::Image(png) = c else { unreachable!() };
            let path = self.history_dir.join(format!("image-{id}.png"));
            if std::fs::write(&path, png).is_err() {
                return;
            }
            Some(path)
        } else {
            path
        };
        h.push_front(HistoryItem {
            id,
            kind,
            text,
            from: from.to_string(),
            at,
            thumb,
            hash,
            image_path,
        });
        while h.len() > HISTORY {
            if let Some(item) = h.pop_back() {
                remove_history_file(&item);
            }
        }
        drop(h);
        self.save_history();
        (self.history_changed)();
    }

    pub fn history(&self) -> Vec<HistoryItem> {
        self.history.lock().unwrap().iter().cloned().collect()
    }

    pub fn clear_history(&self) {
        {
            let mut h = self.history.lock().unwrap();
            for item in h.iter() {
                remove_history_file(item);
            }
            h.clear();
        }
        self.save_history();
        (self.history_changed)();
    }

    pub fn recopy_id(&self, id: u64) -> bool {
        let item = self.history.lock().unwrap().iter().find(|item| item.id == id).cloned();
        let Some(mut item) = item else { return false };
        let content = match item.kind.as_str() {
            "image" => {
                let Some(path) = item.image_path.as_ref() else { return false };
                let Ok(png) = std::fs::read(path) else { return false };
                ClipContent::Image(png)
            }
            _ => ClipContent::Text(item.text.clone()),
        };
        *self.last.lock().unwrap() = content.hash();
        if let Some(w) = self.writer.lock().unwrap().as_ref() {
            w.write(content.clone());
        }
        if self.sends(&content) {
            self.engine.send_clip(content);
        }
        item.at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(item.at);
        {
            let mut h = self.history.lock().unwrap();
            h.retain(|entry| entry.id != id);
            h.push_front(item);
        }
        self.save_history();
        (self.history_changed)();
        true
    }

    fn save_history(&self) {
        let snapshot = self.history.lock().unwrap().iter().cloned().collect::<Vec<_>>();
        save_history_file(&self.history_dir, &self.history_file, &snapshot);
    }

    /// Puts a history entry back on this PC's clipboard, and the phone's.
    pub fn recopy(&self, text: String) {
        let c = ClipContent::Text(text);
        *self.last.lock().unwrap() = c.hash();
        if let Some(w) = self.writer.lock().unwrap().as_ref() {
            w.write(c.clone());
        }
        self.remember(&c, "pc");
        if self.sends(&c) {
            self.engine.send_clip(c);
        }
    }

    /// Shows text on this PC's clipboard without echoing it back to the phone
    /// (used for verification codes that arrived through the cloud relay).
    pub fn write_local(&self, text: String) {
        let c = ClipContent::Text(text);
        if c.hash() == *self.last.lock().unwrap() {
            return;
        }
        *self.last.lock().unwrap() = c.hash();
        if let Some(w) = self.writer.lock().unwrap().as_ref() {
            w.write(c.clone());
        }
        self.remember(&c, "phone");
    }

    /// Puts a generated result on this PC only; AI output does not enter sync history.
    pub fn write_output(&self, text: String) {
        let c = ClipContent::Text(text);
        *self.last.lock().unwrap() = c.hash();
        if let Some(w) = self.writer.lock().unwrap().as_ref() {
            w.write(c);
        }
    }

    fn on_local(&self, c: ClipContent) {
        let h = c.hash();
        #[cfg(debug_assertions)]
        eprintln!("[sync] local change {}", describe(&c));
        {
            let mut last = self.last.lock().unwrap();
            if *last == h {
                return;
            }
            *last = h;
        }
        self.remember(&c, "pc");
        if self.sends(&c) {
            self.engine.send_clip(c);
        }
    }

    fn on_remote(&self, c: ClipContent) {
        #[cfg(debug_assertions)]
        eprintln!("[sync] remote change {}", describe(&c));
        if !self.allowed(&c) {
            return;
        }
        *self.last.lock().unwrap() = c.hash();
        self.remember(&c, "phone");
        let fit = self.engine.with_store(|s| s.config.settings.fit_clipboard_history);
        let c = match c {
            ClipContent::Image(png) if fit => {
                ClipContent::Image(clipboard::fit_pixels(&png, clipboard::HISTORY_MAX_PIXELS).unwrap_or(png))
            }
            c => c,
        };
        if let Some(w) = self.writer.lock().unwrap().as_ref() {
            w.write(c);
        }
    }
}

fn image_thumbnail(png: &[u8]) -> Option<String> {
    let img = image::load_from_memory_with_format(png, image::ImageFormat::Png).ok()?;
    let thumb = img.thumbnail(THUMB_MAX_SIDE, THUMB_MAX_SIDE);
    let mut out = std::io::Cursor::new(Vec::new());
    thumb.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(out.into_inner())
    ))
}

fn remove_history_file(item: &HistoryItem) {
    if let Some(path) = item.image_path.as_ref() {
        let _ = std::fs::remove_file(path);
    }
}

fn load_history(dir: &Path, file: &Path) -> std::collections::VecDeque<HistoryItem> {
    let mut items = std::fs::read(file)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<HistoryFile>(&bytes).ok())
        .filter(|file| file.schema == HISTORY_SCHEMA)
        .map(|file| file.items)
        .unwrap_or_default();
    let cutoff = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
        .saturating_sub(HISTORY_TTL_MS);
    let image_dir = dir.to_path_buf();
    items.retain_mut(|item| {
        item.at >= cutoff
            && match item.kind.as_str() {
                "image" => {
                    let path = image_dir.join(format!("image-{}.png", item.id));
                    item.image_path = Some(path.clone());
                    path.is_file()
                }
                _ => true,
            }
    });
    items.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| b.id.cmp(&a.id)));
    items.truncate(HISTORY);
    prune_history_images(dir, &items);
    items.into()
}

fn save_history_file(dir: &Path, file: &Path, items: &[HistoryItem]) {
    let history = HistoryFile {
        schema: HISTORY_SCHEMA,
        items: items.to_vec(),
    };
    let Ok(bytes) = serde_json::to_vec_pretty(&history) else {
        return;
    };
    let _ = std::fs::create_dir_all(dir);
    let tmp = file.with_extension("json.tmp");
    if std::fs::write(&tmp, bytes).is_err() {
        return;
    }
    if std::fs::rename(&tmp, file).is_err() {
        // Windows does not replace an existing destination with rename(2).
        let _ = std::fs::copy(&tmp, file);
        let _ = std::fs::remove_file(tmp);
    }
}

fn prune_history_images(dir: &Path, items: &[HistoryItem]) {
    let keep = items
        .iter()
        .filter_map(|item| item.image_path.as_ref())
        .filter_map(|path| path.file_name())
        .collect::<std::collections::HashSet<_>>();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let text = name.to_string_lossy();
        if text.starts_with("image-") && text.ends_with(".png") && !keep.contains(name.as_os_str()) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Starts clipboard sync. Non-clipboard events are passed to `forward`.
pub fn start(
    engine: Arc<Engine>,
    history_dir: PathBuf,
    mut events: UnboundedReceiver<Event>,
    forward: impl Fn(Event) + Send + 'static,
    history_changed: impl Fn() + Send + Sync + 'static,
) -> Arc<ClipSync> {
    let _ = std::fs::create_dir_all(&history_dir);
    let history_file = history_dir.join("history.json");
    let history = load_history(&history_dir, &history_file);
    let sync = Arc::new(ClipSync {
        engine,
        history_dir,
        history_file,
        writer: Mutex::new(None),
        history: Mutex::new(history),
        last: Mutex::new(String::new()),
        paused_until: Mutex::new(None),
        history_changed: Box::new(history_changed),
    });
    let rt = tokio::runtime::Handle::current();
    let s = sync.clone();
    let writer = clipboard::start(Box::new(move |c| {
        let _guard = rt.enter();
        s.on_local(c);
    }));
    *sync.writer.lock().unwrap() = Some(writer);

    let s = sync.clone();
    tokio::spawn(async move {
        while let Some(e) = events.recv().await {
            match e {
                Event::Clip { content, .. } => s.on_remote(content),
                other => forward(other),
            }
        }
    });
    sync
}

#[cfg(debug_assertions)]
fn describe(c: &ClipContent) -> String {
    match c {
        ClipContent::Text(t) => format!("text ({} chars)", t.chars().count()),
        ClipContent::Image(b) => format!("image ({} bytes)", b.len()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_DIR: AtomicU64 = AtomicU64::new(1);

    fn test_dir() -> PathBuf {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("history-tests");
        let dir = root.join(format!(
            "{}-{}",
            std::process::id(),
            NEXT_DIR.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn now_ms() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64
    }

    fn text_item(id: u64, at: u64, text: &str) -> HistoryItem {
        HistoryItem {
            id,
            kind: "text".into(),
            text: text.into(),
            from: "pc".into(),
            at,
            thumb: None,
            hash: format!("hash-{id}"),
            image_path: None,
        }
    }

    #[test]
    fn history_file_round_trips_and_replaces_existing_contents() {
        let dir = test_dir();
        let file = dir.join("history.json");
        let at = now_ms();
        save_history_file(&dir, &file, &[text_item(1, at, "first")]);
        save_history_file(&dir, &file, &[text_item(2, at + 1, "second")]);

        let loaded = load_history(&dir, &file);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].id, 2);
        assert_eq!(loaded[0].text, "second");
        assert!(!dir.join("history.json.tmp").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn history_load_drops_expired_missing_and_orphaned_images() {
        let dir = test_dir();
        let file = dir.join("history.json");
        let now = now_ms();
        let live_image = dir.join("image-3.png");
        std::fs::write(&live_image, b"not decoded during index load").unwrap();
        let orphan = dir.join("image-99.png");
        std::fs::write(&orphan, b"orphan").unwrap();
        let expired_image = dir.join("image-1.png");
        std::fs::write(&expired_image, b"expired").unwrap();
        let missing_image = dir.join("image-2.png");
        let mut image = text_item(3, now, "");
        image.kind = "image".into();
        image.hash = "image-hash".into();
        image.image_path = Some(live_image.clone());
        let mut missing = text_item(2, now.saturating_sub(100), "");
        missing.kind = "image".into();
        missing.image_path = Some(missing_image);
        let mut expired = text_item(1, now.saturating_sub(HISTORY_TTL_MS + 1), "");
        expired.kind = "image".into();
        expired.image_path = Some(expired_image.clone());
        save_history_file(
            &dir,
            &file,
            &[expired, missing, text_item(4, now - 50, "keep"), image],
        );

        let loaded = load_history(&dir, &file);
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].id, 3);
        assert_eq!(loaded[1].id, 4);
        assert!(live_image.exists());
        assert!(!orphan.exists());
        assert!(!expired_image.exists());
        let _ = std::fs::remove_dir_all(dir);
    }
}
