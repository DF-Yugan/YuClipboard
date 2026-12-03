//! Durable outgoing-file queue for drag/Send-to and the main send button.
//!
//! Entries stay here until the engine reports `FileDone`. A dropped session or
//! app restart moves in-flight entries back to `queued`, and the next
//! `PeerConnected` event drains them.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Pending {
    pub id: u64,
    pub peer: String,
    pub peer_name: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album: Option<String>,
    pub created_ms: u64,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transfer: Option<String>,
}

pub struct SendQueue {
    path: PathBuf,
    items: Mutex<Vec<Pending>>,
    next: AtomicU64,
}

impl SendQueue {
    pub fn open(path: PathBuf) -> Self {
        let mut items = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Vec<Pending>>(&bytes).ok())
            .unwrap_or_default();
        for item in &mut items {
            item.status = "queued".into();
            item.transfer = None;
        }
        items.retain(|p| Path::new(&p.path).is_file());
        let next = items.iter().map(|p| p.id).max().unwrap_or(0) + 1;
        let q = Self { path, items: Mutex::new(items), next: AtomicU64::new(next) };
        q.save();
        q
    }

    pub fn enqueue(&self, targets: &[(String, String)], paths: &[PathBuf], album: Option<&str>) -> usize {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
        let mut added = 0;
        {
            let mut items = self.items.lock().unwrap();
            for (peer, peer_name) in targets {
                for path in paths {
                    let path_text = path.to_string_lossy().into_owned();
                    if items.iter().any(|p| p.peer == *peer && p.path == path_text && p.status != "done") {
                        continue;
                    }
                    items.push(Pending {
                        id: self.next.fetch_add(1, Ordering::Relaxed),
                        peer: peer.clone(),
                        peer_name: peer_name.clone(),
                        path: path_text,
                        album: album.map(str::to_owned),
                        created_ms: now,
                        status: "queued".into(),
                        transfer: None,
                    });
                    added += 1;
                }
            }
            items.sort_by_key(|p| p.id);
            if items.len() > 2000 {
                let excess = items.len() - 2000;
                items.drain(..excess);
            }
        }
        if added > 0 {
            self.save();
        }
        added
    }

    /// Atomically claims queued entries for one peer so duplicate PeerConnected
    /// events cannot send the same file twice.
    pub fn claim_ready(&self, peer: &str) -> Vec<Pending> {
        let claimed = {
            let mut items = self.items.lock().unwrap();
            let mut claimed = Vec::new();
            for item in items.iter_mut().filter(|p| p.peer == peer && p.status == "queued") {
                if !Path::new(&item.path).is_file() {
                    item.status = "missing".into();
                    continue;
                }
                item.status = "sending".into();
                claimed.push(item.clone());
            }
            claimed
        };
        if !claimed.is_empty() {
            self.save();
        }
        claimed
    }

    pub fn mark_transfer(&self, id: u64, transfer: &str) {
        {
            let mut items = self.items.lock().unwrap();
            if let Some(item) = items.iter_mut().find(|p| p.id == id) {
                item.transfer = Some(transfer.to_string());
            }
        }
        self.save();
    }

    pub fn requeue(&self, id: u64) {
        {
            let mut items = self.items.lock().unwrap();
            if let Some(item) = items.iter_mut().find(|p| p.id == id) {
                item.status = "queued".into();
                item.transfer = None;
            }
        }
        self.save();
    }

    pub fn complete_transfer(&self, transfer: &str) -> bool {
        let removed = {
            let mut items = self.items.lock().unwrap();
            let before = items.len();
            items.retain(|p| p.transfer.as_deref() != Some(transfer));
            before != items.len()
        };
        if removed {
            self.save();
        }
        removed
    }

    pub fn retry_transfer(&self, transfer: &str) -> bool {
        let found = {
            let mut items = self.items.lock().unwrap();
            match items.iter_mut().find(|p| p.transfer.as_deref() == Some(transfer)) {
                Some(item) => {
                    item.status = "queued".into();
                    item.transfer = None;
                    true
                }
                None => false,
            }
        };
        if found {
            self.save();
        }
        found
    }

    pub fn requeue_peer(&self, peer: &str) {
        {
            let mut items = self.items.lock().unwrap();
            for item in items.iter_mut().filter(|p| p.peer == peer && p.status == "sending") {
                item.status = "queued".into();
                item.transfer = None;
            }
        }
        self.save();
    }

    pub fn pending_count(&self) -> usize {
        self.items.lock().unwrap().iter().filter(|p| matches!(p.status.as_str(), "queued" | "sending")).count()
    }

    fn save(&self) {
        let Ok(bytes) = serde_json::to_vec_pretty(&*self.items.lock().unwrap()) else { return };
        if let Some(parent) = self.path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let tmp = self.path.with_extension("json.tmp");
        if std::fs::write(&tmp, bytes).is_ok() {
            let _ = std::fs::rename(tmp, &self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_persists_claims_and_completes() {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("send-queue-{}-{stamp}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let source = dir.join("hello.txt");
        std::fs::write(&source, b"hello").unwrap();
        let state = dir.join("queue.json");

        let queue = SendQueue::open(state.clone());
        assert_eq!(queue.enqueue(&[("peer".into(), "Phone".into())], &[source], None), 1);
        assert_eq!(queue.enqueue(&[("peer".into(), "Phone".into())], &[state.with_file_name("hello.txt")], None), 0);

        let reopened = SendQueue::open(state);
        let claimed = reopened.claim_ready("peer");
        assert_eq!(claimed.len(), 1);
        assert_eq!(reopened.claim_ready("peer").len(), 0);
        reopened.mark_transfer(claimed[0].id, "transfer");
        assert!(reopened.complete_transfer("transfer"));
        assert_eq!(reopened.pending_count(), 0);

        let _ = std::fs::remove_dir_all(dir);
    }
}
