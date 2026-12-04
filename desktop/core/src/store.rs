//! Persistent state: this device's identity, paired peers and settings.

use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Peer {
    pub id: String,
    pub name: String,
    pub platform: String,
    /// base64 pre-shared key from pairing.
    pub psk: String,
    #[serde(default)]
    pub last_addr: Option<String>,
    /// The user's own name for this device (备注), shown instead of `name`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    /// Set for file-manager apps that pair like a phone ("twinfile"); None for the
    /// SyncBoard phone service. They get no clipboard and no adb handling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
}

impl Peer {
    pub fn display_name(&self) -> &str {
        self.alias.as_deref().filter(|a| !a.is_empty()).unwrap_or(&self.name)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub sync_text: bool,
    pub sync_images: bool,
    /// Send this PC's clipboard to the phone; off = one way, phone → PC only.
    pub send_to_phone: bool,
    /// Send newly created Windows screenshots into the phone's Pictures/SyncBoard album.
    pub screenshot_gallery: bool,
    pub auto_accept_files: bool,
    /// None = Downloads\SyncBoard.
    pub download_dir: Option<PathBuf>,
    /// Restart the phone daemon over USB when a paired phone is offline and plugged in.
    pub auto_adb: bool,
    /// Custom adb.exe path; None = search PATH and the Android SDK.
    pub adb_path: Option<PathBuf>,
    /// "system", "light" or "dark".
    pub theme: String,
    /// Put verification codes from the phone's text messages on the clipboard.
    pub copy_sms_codes: bool,
    /// Show phone messages (codes, texts) as Windows notifications.
    pub phone_notifications: bool,
    /// Phone apps (package names) whose notifications aren't shown.
    pub muted_apps: Vec<String>,
    /// Skip a phone app's notifications while its PC version (WeChat, QQ...) is running.
    pub skip_running_apps: bool,
    /// Shrink images from the phone to what Windows clipboard history (Win+V) keeps.
    pub fit_clipboard_history: bool,
    /// Let paired devices (TwinFile) browse and change this PC's files.
    pub allow_remote_browse: bool,
    /// scrcpy.exe used by 投屏; None = the bundled path, then PATH.
    pub scrcpy_path: Option<PathBuf>,
    /// Mirror preset: "best" (30 Mbps, 120 fps) or "smooth" (8 Mbps, 60 fps).
    pub mirror_quality: String,
    /// Start 投屏 as soon as a phone connects.
    pub mirror_auto: bool,
    /// Global shortcut that shows/hides the panel, e.g. "Alt+C".
    pub hotkey: String,
    /// Global shortcut that opens the compact clipboard panel, e.g. "Alt+V".
    pub quick_hotkey: String,
    /// Optional takeover of Windows+V. Default off; disabling restores the system menu.
    pub win_v_takeover: bool,
    /// One-time migration marker for the compact clipboard-panel shell.
    pub compact_shell_migrated: bool,
    // ---------- cloud relay (P2) ----------
    /// Connect to the cloud relay so the phone can reach this PC off-LAN.
    pub cloud_enabled: bool,
    /// Server-side device id (`dev_...`) for this PC.
    pub cloud_device: Option<String>,
    /// Ed25519 secret for the cloud device (hex); the same key pairs on any reinstall.
    pub cloud_secret: Option<String>,
    /// Phone notifications arrive here (off-LAN).
    pub cloud_notifications: bool,
    /// History retention pushed to the server: 0, 1, 3, 7, 30, 90 days.
    pub cloud_retention: i64,
    /// QQ mail relay on the server (P3).
    pub cloud_mail: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            sync_text: true,
            sync_images: true,
            send_to_phone: true,
            screenshot_gallery: true,
            auto_accept_files: true,
            download_dir: None,
            auto_adb: true,
            adb_path: None,
            theme: "system".into(),
            copy_sms_codes: true,
            phone_notifications: true,
            muted_apps: Vec::new(),
            skip_running_apps: true,
            fit_clipboard_history: false,
            allow_remote_browse: false,
            scrcpy_path: None,
            mirror_quality: "smooth".into(),
            mirror_auto: false,
            hotkey: "Alt+C".into(),
            quick_hotkey: "Alt+V".into(),
            win_v_takeover: false,
            compact_shell_migrated: false,
            cloud_enabled: false,
            cloud_device: None,
            cloud_secret: None,
            cloud_notifications: true,
            cloud_retention: 30,
            cloud_mail: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub device_id: String,
    pub name: String,
    #[serde(default)]
    pub peers: Vec<Peer>,
    #[serde(default)]
    pub settings: Settings,
}

pub struct Store {
    path: PathBuf,
    pub config: Config,
}

impl Store {
    pub fn open(dir: &Path) -> Result<Store> {
        std::fs::create_dir_all(dir).map_err(|e| anyhow::anyhow!("create_dir_all {dir:?}: {e}"))?;
        let path = dir.join("config.json");
        let config = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(_) => Config {
                device_id: crate::crypto::random_id(),
                name: default_name(),
                peers: Vec::new(),
                settings: Settings::default(),
            },
        };
        let store = Store { path, config };
        store.save()?;
        Ok(store)
    }

    pub fn save(&self) -> Result<()> {
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(&self.config)?).map_err(|e| anyhow::anyhow!("write {tmp:?}: {e}"))?;
        std::fs::rename(&tmp, &self.path).map_err(|e| anyhow::anyhow!("rename {:?} -> {:?}: {e}", tmp, self.path))?;
        Ok(())
    }

    pub fn peer(&self, id: &str) -> Option<&Peer> {
        self.config.peers.iter().find(|p| p.id == id)
    }

    pub fn upsert_peer(&mut self, mut peer: Peer) {
        // Pairing again keeps the 备注.
        if peer.alias.is_none() {
            peer.alias = self.peer(&peer.id).and_then(|p| p.alias.clone());
        }
        self.config.peers.retain(|p| p.id != peer.id);
        self.config.peers.push(peer);
    }

    pub fn download_dir(&self) -> PathBuf {
        self.config.settings.download_dir.clone().unwrap_or_else(default_download_dir)
    }
}

fn default_name() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC".into())
}

fn default_download_dir() -> PathBuf {
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_else(|| ".".into());
    home.join("Downloads").join("SyncBoard")
}
