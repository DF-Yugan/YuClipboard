//! User-managed text snippets kept separate from clipboard history.

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_SNIPPETS: usize = 200;
const MAX_TITLE: usize = 80;
const MAX_TEXT: usize = 20_000;
const SCHEMA: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Snippet {
    pub id: String,
    pub title: String,
    pub text: String,
    pub pinned: bool,
    pub created_at: u64,
    pub updated_at: u64,
    #[serde(default)]
    pub version: u64,
    #[serde(default)]
    pub deleted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deleted_at: Option<u64>,
}

#[derive(Default, Serialize, Deserialize)]
struct SnippetFile {
    #[serde(default)]
    schema: u32,
    #[serde(default)]
    items: Vec<Snippet>,
}

pub struct SnippetStore {
    path: PathBuf,
    items: Mutex<Vec<Snippet>>,
}

impl SnippetStore {
    pub fn open(dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(dir)?;
        let path = dir.join("snippets.json");
        let mut items = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<SnippetFile>(&bytes).ok())
            .filter(|file| file.schema == SCHEMA)
            .map(|file| file.items)
            .unwrap_or_default();
        prune_tombstones(&mut items);
        items.truncate(MAX_SNIPPETS);
        sort_items(&mut items);
        Ok(Self {
            path,
            items: Mutex::new(items),
        })
    }

    pub fn list(&self) -> Vec<Snippet> {
        let mut items = self
            .items
            .lock()
            .unwrap()
            .iter()
            .filter(|item| !item.deleted)
            .cloned()
            .collect::<Vec<_>>();
        sort_items(&mut items);
        items
    }

    pub fn get(&self, id: &str) -> Option<Snippet> {
        self.items
            .lock()
            .unwrap()
            .iter()
            .find(|item| item.id == id && !item.deleted)
            .cloned()
    }

    /// Includes tombstones so a reconnecting PC cannot resurrect a deleted snippet.
    pub fn sync_snapshot(&self) -> Vec<Snippet> {
        let mut items = self.items.lock().unwrap().clone();
        items.sort_by(|a, b| a.updated_at.cmp(&b.updated_at).then_with(|| a.id.cmp(&b.id)));
        items
    }

    pub fn save(
        &self,
        id: Option<&str>,
        title: &str,
        text: &str,
        pinned: bool,
    ) -> Result<Snippet> {
        let title = title.trim();
        if text.trim().is_empty() {
            bail!("片段内容不能为空");
        }
        if text.chars().count() > MAX_TEXT {
            bail!("片段不能超过 {MAX_TEXT} 个字符");
        }
        let title = if title.is_empty() {
            default_title(text)
        } else {
            title.chars().take(MAX_TITLE).collect()
        };
        let now = now_ms();
        let mut items = self.items.lock().unwrap();
        let snippet = if let Some(id) = id.filter(|id| !id.is_empty()) {
            let item = items
                .iter_mut()
                .find(|item| item.id == id)
                .ok_or_else(|| anyhow::anyhow!("这个片段已经不存在"))?;
            item.title = title;
            item.text = text.to_string();
            item.pinned = pinned;
            item.updated_at = now.max(item.updated_at.saturating_add(1));
            item.version = item.version.saturating_add(1);
            item.deleted = false;
            item.deleted_at = None;
            item.clone()
        } else {
            if items.iter().filter(|item| !item.deleted).count() >= MAX_SNIPPETS {
                bail!("最多保存 {MAX_SNIPPETS} 个常用片段");
            }
            let snippet = Snippet {
                id: crate::crypto::random_id(),
                title,
                text: text.to_string(),
                pinned,
                created_at: now,
                updated_at: now,
                version: 1,
                deleted: false,
                deleted_at: None,
            };
            items.push(snippet.clone());
            snippet
        };
        sort_items(&mut items);
        persist(&self.path, &items)?;
        Ok(snippet)
    }

    pub fn delete(&self, id: &str) -> Result<bool> {
        let mut items = self.items.lock().unwrap();
        let Some(item) = items.iter_mut().find(|item| item.id == id && !item.deleted) else {
            return Ok(false);
        };
        let now = now_ms();
        item.deleted = true;
        item.deleted_at = Some(now);
        item.updated_at = now.max(item.updated_at.saturating_add(1));
        item.version = item.version.saturating_add(1);
        prune_tombstones(&mut items);
        sort_items(&mut items);
        persist(&self.path, &items)?;
        Ok(true)
    }

    /// Last-write-wins merge for a snippet received over an encrypted PC session.
    pub fn merge(&self, remote: Snippet) -> Result<bool> {
        if remote.id.is_empty() || remote.text.len() > MAX_TEXT {
            return Ok(false);
        }
        let mut items = self.items.lock().unwrap();
        let changed = match items.iter_mut().find(|item| item.id == remote.id) {
            Some(local) if newer(&remote, local) => {
                *local = remote;
                true
            }
            Some(_) => false,
            None => {
                items.push(remote);
                true
            }
        };
        if !changed {
            return Ok(false);
        }
        prune_tombstones(&mut items);
        sort_items(&mut items);
        persist(&self.path, &items)?;
        Ok(true)
    }
}

fn default_title(text: &str) -> String {
    let line = text
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("常用片段")
        .trim();
    let title = line.chars().take(MAX_TITLE).collect::<String>();
    if line.chars().count() > MAX_TITLE {
        format!("{title}…")
    } else {
        title
    }
}

fn sort_items(items: &mut [Snippet]) {
    items.sort_by(|a, b| {
        b.pinned
            .cmp(&a.pinned)
            .then_with(|| b.updated_at.cmp(&a.updated_at))
            .then_with(|| b.id.cmp(&a.id))
    });
}

fn newer(candidate: &Snippet, current: &Snippet) -> bool {
    candidate
        .version
        .cmp(&current.version)
        .then_with(|| candidate.updated_at.cmp(&current.updated_at))
        .then_with(|| candidate.deleted.cmp(&current.deleted))
        .is_gt()
}

fn prune_tombstones(items: &mut Vec<Snippet>) {
    let cutoff = now_ms().saturating_sub(60 * 24 * 60 * 60 * 1000);
    items.retain(|item| {
        !item.deleted || item.deleted_at.unwrap_or(item.updated_at) >= cutoff
    });
}

fn persist(path: &Path, items: &[Snippet]) -> Result<()> {
    let data = serde_json::to_vec_pretty(&SnippetFile {
        schema: SCHEMA,
        items: items.to_vec(),
    })?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, data)?;
    if std::fs::rename(&tmp, path).is_err() {
        std::fs::copy(&tmp, path)?;
        let _ = std::fs::remove_file(tmp);
    }
    Ok(())
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_DIR: AtomicU64 = AtomicU64::new(1);

    fn test_dir() -> PathBuf {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("snippet-tests");
        let dir = root.join(format!(
            "{}-{}",
            std::process::id(),
            NEXT_DIR.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn snippets_persist_and_pin_first() {
        let dir = test_dir();
        let store = SnippetStore::open(&dir).unwrap();
        let first = store.save(None, "邮箱", "name@example.com", false).unwrap();
        let second = store.save(None, "手机号", "13800000000", true).unwrap();
        drop(store);

        let reopened = SnippetStore::open(&dir).unwrap();
        let items = reopened.list();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].id, second.id);
        assert!(items[0].pinned);
        assert_eq!(
            reopened.get(&first.id).unwrap().text,
            "name@example.com"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn editing_and_delete_round_trip() {
        let dir = test_dir();
        let store = SnippetStore::open(&dir).unwrap();
        let item = store.save(None, "", "first line\nsecond line", false).unwrap();
        assert_eq!(item.title, "first line");
        let edited = store
            .save(Some(&item.id), "账号", "new text", true)
            .unwrap();
        assert_eq!(edited.id, item.id);
        assert_eq!(edited.version, 2);
        assert!(edited.pinned);
        assert!(store.delete(&item.id).unwrap());
        assert!(store.list().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn empty_snippets_are_rejected() {
        let dir = test_dir();
        let store = SnippetStore::open(&dir).unwrap();
        assert!(store.save(None, "空", "  \n", false).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn remote_merge_is_last_write_wins_and_keeps_tombstones() {
        let dir_a = test_dir();
        let dir_b = test_dir();
        let a = SnippetStore::open(&dir_a).unwrap();
        let b = SnippetStore::open(&dir_b).unwrap();
        let original = a.save(None, "邮箱", "old@example.com", false).unwrap();
        assert!(b.merge(original.clone()).unwrap());
        assert!(!b.merge(original.clone()).unwrap());

        let edited = a
            .save(Some(&original.id), "邮箱", "new@example.com", true)
            .unwrap();
        assert_eq!(edited.version, 2);
        assert!(b.merge(edited.clone()).unwrap());
        assert_eq!(b.get(&original.id).unwrap().text, "new@example.com");

        assert!(a.delete(&original.id).unwrap());
        let tombstone = a
            .sync_snapshot()
            .into_iter()
            .find(|item| item.id == original.id)
            .unwrap();
        assert!(tombstone.deleted);
        assert!(b.merge(tombstone).unwrap());
        assert!(b.get(&original.id).is_none());
        assert!(b.list().is_empty());
        let _ = std::fs::remove_dir_all(dir_a);
        let _ = std::fs::remove_dir_all(dir_b);
    }
}
