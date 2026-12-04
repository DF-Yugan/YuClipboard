#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod adb;
mod ai_host;
mod audio_host;
mod cloud_host;
mod files;
mod hotspot;
mod lan_host;
mod notify;
mod osfiles;
mod pcfs_host;
mod quick_panel;
mod send_queue;
mod system;
mod update;
mod win_v_hook;
mod window_tracker;

use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use syncboard_core::ai::AiResult;
use syncboard_core::snippets::{Snippet, SnippetStore};
use syncboard_core::sync::ClipSync;
use syncboard_core::{Engine, Event, PORT};
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder, WindowEvent, Wry};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

const MAIN: &str = "main";
/// Once per run: tell the user where the window went after the first close.
static HINT_SHOWN: AtomicBool = AtomicBool::new(false);
/// The 添加手机 QR stays valid this long. The UI only replaces it well before that, because
/// replacing it abandons a scan in progress (the phone keeps waiting on the old code).
const WIFI_QR_TTL: Duration = Duration::from_secs(30 * 60);

struct App {
    engine: Arc<Engine>,
    sync: Arc<ClipSync>,
    snippets: Arc<SnippetStore>,
    ai: Arc<ai_host::AiHost>,
    sends: Arc<send_queue::SendQueue>,
    /// Recent transfers and pending pair requests, kept so a recreated window can show them.
    transfers: Mutex<Vec<Value>>,
    pair_requests: Mutex<Vec<Value>>,
    /// Phone apps that sent notifications lately, newest first: (package, name). For the
    /// per-app switches; kept in memory only.
    notif_apps: Mutex<Vec<(String, String)>>,
    pause_item: Mutex<Option<CheckMenuItem<Wry>>>,
    /// Cancels the running phone-setup flow (USB watch or wireless pairing).
    setup_cancel: Mutex<Option<Arc<AtomicBool>>>,
    /// Whether YSync turned the hotspot on (so it turns it off again).
    hotspot_ours: AtomicBool,
    /// The wireless pairing in progress: its QR service name, and where the phone app
    /// reported the pairing port (see `Event::AdbPairHint`).
    wifi_pairing: Mutex<Option<(String, Arc<Mutex<Option<adb::PairHint>>>)>>,
    /// The file manager's transfers.
    queue: files::Queue,
    /// The registered global shortcut that shows/hides the panel.
    hotkey: Mutex<Option<Shortcut>>,
    /// The registered global shortcut that opens the compact clipboard panel.
    quick_hotkey: Mutex<Option<Shortcut>>,
}

type St<'a> = tauri::State<'a, App>;

impl App {
    /// Whether the file manager started the engine transfer `id` (its queue, or opening a
    /// phone file); those stay out of the main window's transfer list.
    fn queue_owns(&self, id: &str) -> bool {
        self.queue.owns(id) || self.engine.is_managed(id)
    }
}

// ---------- window (light mode) ----------

/// Creates the management window on demand. Closing it only hides it, avoiding
/// repeated WebView2 process teardown while Alt+C can be pressed again.
fn show_window(app: &AppHandle) {
    if let Some(w) = app.get_webview_window(MAIN) {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        return;
    }
    let plain = std::env::var_os("YUCLIP_PLAIN_WINDOW").is_some();
    let mut b = WebviewWindowBuilder::new(app, MAIN, WebviewUrl::App("index.html".into()))
        .title("YSync")
        .inner_size(1120.0, 760.0)
        .min_inner_size(860.0, 620.0);
    if !plain {
        b = b.decorations(false).shadow(true);
    }
    #[cfg(windows)]
    {
        b = b.data_directory(config_dir().join("webview2"));
    }
    if let Err(e) = b.center().build() {
        eprintln!("[app] cannot create window: {e}");
    }
}

fn notify_ui(app: &AppHandle, name: &str, payload: Value) {
    if !app.webview_windows().is_empty() {
        let _ = app.emit(name, payload);
    }
}

/// Shows the panel when it is hidden or in the background, hides it when it already has
/// focus. Bound to the global shortcut (default Alt+C) and to the tray's "显示/隐藏".
fn toggle_window(app: &AppHandle) {
    use std::sync::atomic::Ordering::Relaxed;
    if HOTKEY_SHOWN.load(Relaxed) {
        if let Some(w) = app.get_webview_window(MAIN) {
            let _ = w.hide();
        }
        HOTKEY_SHOWN.store(false, Relaxed);
        log("[hotkey] management hidden");
    } else {
        show_window(app);
        HOTKEY_SHOWN.store(true, Relaxed);
        log("[hotkey] management shown");
    }
}

static HOTKEY_SHOWN: AtomicBool = AtomicBool::new(false);

/// "Alt+C" / "Ctrl+Shift+KeyK" → a shortcut the global-hotkey crate understands.
fn hotkey_shortcut(spec: &str) -> Option<Shortcut> {
    use std::str::FromStr;
    let parts: Vec<String> = spec
        .split('+')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(|p| match p.to_ascii_lowercase().as_str() {
            "alt" => "Alt".to_string(),
            "ctrl" | "control" => "Control".to_string(),
            "shift" => "Shift".to_string(),
            "win" | "meta" | "super" => "Super".to_string(),
            _ if p.chars().count() == 1 && p.chars().next().unwrap().is_ascii_alphabetic() => {
                format!("Key{}", p.to_ascii_uppercase())
            }
            _ if p.chars().count() == 1 && p.chars().next().unwrap().is_ascii_digit() => format!("Digit{p}"),
            _ => p.to_string(),
        })
        .collect();
    if parts.is_empty() {
        return None;
    }
    Shortcut::from_str(&parts.join("+")).ok()
}

fn register_hotkey(app: &AppHandle, st: &App) -> Result<(), String> {
    let gs = app.global_shortcut();
    if let Some(old) = st.hotkey.lock().unwrap().take() {
        let _ = gs.unregister(old);
    }
    if let Some(old) = st.quick_hotkey.lock().unwrap().take() {
        let _ = gs.unregister(old);
    }
    let (main_spec, quick_spec) = st.engine.with_store(|s| {
        (
            s.config.settings.hotkey.trim().to_string(),
            s.config.settings.quick_hotkey.trim().to_string(),
        )
    });
    for (spec, slot) in [(&main_spec, &st.hotkey), (&quick_spec, &st.quick_hotkey)] {
        if spec.is_empty() {
            continue;
        }
        let shortcut = hotkey_shortcut(spec).ok_or_else(|| format!("无法识别快捷键：{spec}"))?;
        gs.register(shortcut)
            .map_err(|e| format!("{spec} 注册失败（可能已被其他程序占用）：{e}"))?;
        *slot.lock().unwrap() = Some(shortcut);
    }
    Ok(())
}

#[tauri::command]
fn set_hotkey(app: AppHandle, st: St, hotkey: String) -> Result<(), String> {
    let hotkey = hotkey.trim().to_string();
    if hotkey.is_empty() {
        return Err("快捷键不能为空".into());
    }
    if hotkey_shortcut(&hotkey).is_none() {
        return Err(format!("无法识别快捷键：{hotkey}"));
    }
    let prev = st.engine.with_store(|s| s.config.settings.hotkey.clone());
    st.engine
        .with_store(|s| {
            s.config.settings.hotkey = hotkey.clone();
            let _ = s.save();
        });
    if let Err(e) = register_hotkey(&app, &st) {
        st.engine.with_store(|s| {
            s.config.settings.hotkey = prev;
            let _ = s.save();
        });
        let _ = register_hotkey(&app, &st);
        return Err(e);
    }
    Ok(())
}

#[tauri::command]
fn set_quick_hotkey(app: AppHandle, st: St, hotkey: String) -> Result<(), String> {
    let hotkey = hotkey.trim().to_string();
    if hotkey.is_empty() {
        return Err("快捷键不能为空".into());
    }
    if hotkey_shortcut(&hotkey).is_none() {
        return Err(format!("无法识别快捷键：{hotkey}"));
    }
    let prev = st.engine.with_store(|s| s.config.settings.quick_hotkey.clone());
    st.engine.with_store(|s| {
        s.config.settings.quick_hotkey = hotkey.clone();
        let _ = s.save();
    });
    if let Err(e) = register_hotkey(&app, &st) {
        st.engine.with_store(|s| {
            s.config.settings.quick_hotkey = prev;
            let _ = s.save();
        });
        let _ = register_hotkey(&app, &st);
        return Err(e);
    }
    Ok(())
}

// ---------- commands ----------

fn state_json(st: &App) -> Value {
    let connected = st.engine.connected();
    // The phone can live under two ids (its app engine and the shell daemon keep
    // separate configs), and both records share the phone's name and LAN
    // address. List each physical device once, preferring the connected record.
    let mut list = st.engine.peers();
    list.sort_by_key(|p| !connected.iter().any(|(id, ..)| id == &p.id));
    let mut seen: Vec<(String, Option<String>)> = Vec::new();
    let mut peers: Vec<Value> = Vec::new();
    for p in list {
        let c = connected.iter().find(|(id, ..)| *id == p.id);
        let addr = c.map(|c| c.2.clone()).or_else(|| p.last_addr.clone());
        let key = (p.display_name().to_string(), addr.clone());
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        peers.push(json!({"id": p.id, "name": p.display_name(), "model": p.name, "alias": p.alias, "platform": p.platform, "app": p.app,
                "connected": c.is_some(), "addr": addr,
                "keyMismatch": st.engine.key_mismatch(&p.id)}));
    }
    let settings = st.engine.with_store(|s| s.config.settings.clone());
    let download_dir = st.engine.with_store(|s| s.download_dir());
    let adb = adb::find(settings.adb_path.as_deref());
    json!({
        "name": st.engine.device_name(),
        "version": update::VERSION,
        "port": st.engine.port(),
        "ips": syncboard_core::engine::local_ipv4s(),
        "peers": peers,
        "settings": settings,
        "downloadDir": download_dir,
        "paused": st.sync.paused(),
        "autostart": system::autostart_enabled(),
        "sendto": system::sendto_enabled(),
        "adb": adb.map(|p| p.display().to_string()),
        "scrcpy": scrcpy_exe(st).map(|p| p.display().to_string()),
        "transfers": *st.transfers.lock().unwrap(),
        "pairRequests": *st.pair_requests.lock().unwrap(),
    })
}

#[tauri::command]
fn get_state(st: St) -> Value {
    state_json(&st)
}

fn qr_svg(text: &str) -> String {
    qrcode::QrCode::new(text.as_bytes())
        .map(|q| {
            q.render::<qrcode::render::svg::Color>()
                .min_dimensions(220, 220)
                .quiet_zone(false)
                .dark_color(qrcode::render::svg::Color("#111827"))
                .light_color(qrcode::render::svg::Color("#ffffff"))
                .build()
        })
        .unwrap_or_default()
}

#[tauri::command]
fn pairing_qr(st: St) -> Value {
    let uri = st.engine.pairing_uri();
    json!({"uri": uri, "svg": qr_svg(&uri)})
}

#[tauri::command]
fn apk_qr() -> Value {
    let url = update::release_page();
    json!({"url": url, "apk": update::apk_name(), "svg": qr_svg(&url)})
}

#[tauri::command]
fn open_releases() {
    system::open_url(update::SITE);
}

// ---------- phone setup (USB / wireless / hotspot) ----------

fn adb_path(st: &App) -> Result<PathBuf, String> {
    let custom = st.engine.with_store(|s| s.config.settings.adb_path.clone());
    adb::find(custom.as_deref()).ok_or_else(|| "找不到 adb".to_string())
}

/// Starts a new setup flow, cancelling any previous one.
fn new_setup(st: &App) -> Arc<AtomicBool> {
    let cancel = Arc::new(AtomicBool::new(false));
    if let Some(old) = st.setup_cancel.lock().unwrap().replace(cancel.clone()) {
        old.store(true, Ordering::Relaxed);
    }
    cancel
}

fn setup_event(app: &AppHandle, stage: &str, text: &str) {
    notify_ui(app, "setup", json!({"stage": stage, "text": text}));
}

#[tauri::command]
fn setup_cancel(st: St) {
    if let Some(c) = st.setup_cancel.lock().unwrap().take() {
        c.store(true, Ordering::Relaxed);
    }
}

/// Watches `adb devices` until a phone is plugged in and authorized, then sets it up.
#[tauri::command]
fn setup_usb(app: AppHandle, st: St) -> Result<(), String> {
    let adb = adb_path(&st)?;
    let cancel = new_setup(&st);
    std::thread::spawn(move || {
        let mut last = String::new();
        while !cancel.load(Ordering::Relaxed) {
            let devs = adb::devices_with_state(&adb);
            let mut usb: Vec<_> = devs.iter().filter(|(s, _)| !s.contains(':') && !s.contains("._adb")).collect();
            // A real phone wins over an emulator that happens to be running.
            usb.sort_by_key(|(s, _)| s.starts_with("emulator-"));
            let text = if let Some((serial, _)) = usb.iter().find(|(_, s)| *s == adb::DevState::Ready) {
                let uri = app.state::<App>().engine.pairing_uri();
                let progress = |t: &str| setup_event(&app, "progress", t);
                match adb::setup_device(&adb, serial, &uri, true, &progress) {
                    Ok(()) => setup_event(&app, "waiting", "手机服务已启动，正在配对…"),
                    Err(e) => setup_event(&app, "error", &e),
                }
                return;
            } else if usb.iter().any(|(_, s)| *s == adb::DevState::Unauthorized) {
                "请在手机上点「允许 USB 调试」"
            } else {
                "等待手机通过 USB 连接…"
            };
            if last != text {
                last = text.to_string();
                setup_event(&app, "progress", text);
            }
            std::thread::sleep(Duration::from_millis(1200));
        }
    });
    Ok(())
}

/// Shows an Android "pair with QR code" code and sets the phone up once it is scanned.
#[tauri::command]
fn setup_wifi(app: AppHandle, st: St) -> Result<Value, String> {
    let adb = adb_path(&st)?;
    let cancel = new_setup(&st);
    let pairing = adb::WifiPairing::new(&syncboard_core::engine::local_ipv4s(), st.engine.new_pairing_token(WIFI_QR_TTL));
    let svg = qr_svg(&pairing.qr_text());
    let hint = Arc::new(Mutex::new(None));
    *st.wifi_pairing.lock().unwrap() = Some((pairing.name.clone(), hint.clone()));
    std::thread::spawn(move || {
        let progress = |t: &str| setup_event(&app, "progress", t);
        let r = adb::wifi_pair_and_connect(&adb, &pairing, &hint, &cancel, &progress).and_then(|serial| {
            let uri = app.state::<App>().engine.pairing_uri();
            adb::setup_device(&adb, &serial, &uri, false, &progress)
        });
        match r {
            Ok(()) => setup_event(&app, "waiting", "手机服务已启动，正在配对…"),
            Err(_) if cancel.load(Ordering::Relaxed) => {}
            Err(e) => setup_event(&app, "error", &e),
        }
    });
    Ok(json!({"svg": svg}))
}

#[tauri::command]
async fn hotspot_start(st: St<'_>) -> Result<Value, String> {
    let was_on = tauri::async_runtime::spawn_blocking(|| hotspot::info().map(|h| h.on))
        .await
        .map_err(|e| e.to_string())??;
    let h = tauri::async_runtime::spawn_blocking(hotspot::start).await.map_err(|e| e.to_string())??;
    if !was_on {
        st.hotspot_ours.store(true, Ordering::Relaxed);
    }
    Ok(json!({"ssid": h.ssid, "svg": qr_svg(&h.qr_text())}))
}

#[tauri::command]
async fn hotspot_stop(st: St<'_>) -> Result<(), String> {
    if st.hotspot_ours.swap(false, Ordering::Relaxed) {
        tauri::async_runtime::spawn_blocking(hotspot::stop).await.map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
async fn stop_phone_service(st: St<'_>, id: String) -> Result<(), String> {
    st.engine.stop_peer_service(&id).await.map_err(|e| e.to_string())
}


#[tauri::command]
fn answer_pair(st: St, req: u64, accept: bool) {
    st.pair_requests.lock().unwrap().retain(|r| r["req"] != req);
    st.engine.answer_pair(req, accept);
}

#[tauri::command]
async fn check_update() -> Result<Value, String> {
    let latest = tauri::async_runtime::spawn_blocking(update::latest_version).await.map_err(|e| e.to_string())??;
    let newer = update::version_tuple(&latest) > update::version_tuple(update::VERSION);
    Ok(json!({"current": update::VERSION, "latest": latest, "newer": newer}))
}

/// Downloads `version`, swaps it in for this exe and restarts into it.
#[tauri::command]
async fn install_update(app: AppHandle, version: String) -> Result<(), String> {
    let ui = app.clone();
    let installed = tauri::async_runtime::spawn_blocking(move || {
        update::install(&version, |done, total| notify_ui(&ui, "updateProgress", json!({"done": done, "total": total})))
    })
    .await
    .map_err(|e| e.to_string())??;
    // After an elevated swap the helper starts the new exe itself.
    if let update::Installed::Swapped(exe) = installed {
        update::relaunch_after_exit(&exe);
    }
    app.exit(0);
    Ok(())
}

/// 发送测试通知: shows whether Windows lets YSync's notifications through.
#[tauri::command]
async fn test_notification() -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(|| notify::try_show("YSync 测试通知", &["手机发来的验证码和通知会这样显示"]))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
fn clip_history(st: St) -> Value {
    json!(st.sync.history())
}

#[tauri::command]
fn clip_recopy(st: St, text: String) {
    st.sync.recopy(text);
}

#[tauri::command]
fn clip_recopy_id(st: St, id: u64) -> Result<(), String> {
    if st.sync.recopy_id(id) {
        Ok(())
    } else {
        Err("这条历史已经过期".into())
    }
}

#[tauri::command]
fn snippet_list(st: St) -> Vec<Snippet> {
    st.snippets.list()
}

#[tauri::command]
fn snippet_save(
    app: AppHandle,
    st: St,
    id: Option<String>,
    title: String,
    text: String,
    pinned: bool,
) -> Result<Snippet, String> {
    let snippet = st
        .snippets
        .save(id.as_deref(), &title, &text, pinned)
        .map_err(|error| error.to_string())?;
    st.engine.send_snippet(&snippet);
    cloud_host::push_snippets(app.clone());
    notify_ui(&app, "snippetsChanged", json!({}));
    notify_ui(&app, "clipHistory", json!({}));
    Ok(snippet)
}

#[tauri::command]
fn snippet_delete(app: AppHandle, st: St, id: String) -> Result<bool, String> {
    let removed = st.snippets.delete(&id).map_err(|error| error.to_string())?;
    if removed {
        if let Some(snippet) = st.snippets.sync_snapshot().into_iter().find(|item| item.id == id) {
            st.engine.send_snippet(&snippet);
            cloud_host::push_snippets(app.clone());
        }
        notify_ui(&app, "snippetsChanged", json!({}));
        notify_ui(&app, "clipHistory", json!({}));
    }
    Ok(removed)
}

#[tauri::command]
fn snippet_activate(st: St, id: String, text: String) -> Result<(), String> {
    if st.snippets.get(&id).is_none() {
        return Err("这个常用片段已经不存在".into());
    }
    st.sync.recopy(text);
    Ok(())
}

#[tauri::command]
fn quick_activate(app: AppHandle, st: St, id: u64, paste: bool) -> Result<(), String> {
    if !st.sync.history().iter().any(|item| item.id == id) {
        return Err("这条历史已经过期".into());
    }
    if paste {
        let sync = st.sync.clone();
        quick_panel::paste_into_previous_after(&app, move || sync.recopy_id(id));
    } else {
        if !st.sync.recopy_id(id) {
            return Err("这条历史已经过期".into());
        }
        quick_panel::dismiss_to_previous(&app);
    }
    Ok(())
}

#[tauri::command]
fn quick_snippet_activate(
    app: AppHandle,
    st: St,
    id: String,
    text: String,
    paste: bool,
) -> Result<(), String> {
    if st.snippets.get(&id).is_none() {
        return Err("这个常用片段已经不存在".into());
    }
    if paste {
        let sync = st.sync.clone();
        quick_panel::paste_into_previous_after(&app, move || {
            sync.recopy(text);
            true
        });
    } else {
        st.sync.recopy(text);
        quick_panel::dismiss_to_previous(&app);
    }
    Ok(())
}

#[tauri::command]
fn quick_hide(app: AppHandle) {
    quick_panel::dismiss_to_previous(&app);
}

#[tauri::command]
fn ai_status(st: St) -> Value {
    st.ai.status()
}

#[tauri::command]
fn ai_save(
    st: St,
    provider: String,
    base_url: String,
    model: String,
    api_key: Option<String>,
) -> Result<Value, String> {
    st.ai.save(provider, base_url, model, api_key)
}

#[tauri::command]
async fn ai_run(
    app: AppHandle,
    st: St<'_>,
    action: String,
    input: String,
    instruction: Option<String>,
    language: Option<String>,
) -> Result<AiResult, String> {
    let host = st.ai.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        host.run(
            action,
            input,
            instruction.unwrap_or_default(),
            language.unwrap_or_default(),
        )
    })
    .await
    .map_err(|error| error.to_string())??;
    app.state::<App>()
        .sync
        .write_output(result.text.clone());
    Ok(result)
}

#[tauri::command]
fn clip_history_clear(st: St) {
    st.sync.clear_history();
}

// ---------- 投屏 (scrcpy) ----------

/// The phone's wireless-debugging port. scrcpy's --tcpip connects adb first.
const ADB_WIRELESS_PORT: u16 = 5555;

fn scrcpy_exe(st: &App) -> Option<PathBuf> {
    let custom = st.engine.with_store(|s| s.config.settings.scrcpy_path.clone());
    if let Some(p) = custom {
        if p.is_file() {
            return Some(p);
        }
    }
    let bundled = PathBuf::from(r"E:\Program Files\scrcpy-win64-v3.3.4\scrcpy.exe");
    if bundled.is_file() {
        return Some(bundled);
    }
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|d| d.join("scrcpy.exe"))
            .find(|p| p.is_file())
    })
}

fn start_scrcpy(exe: &PathBuf, ip: &str, quality: &str) -> std::io::Result<std::process::Child> {
    let mut cmd = std::process::Command::new(exe);
    cmd.arg(format!("--tcpip={ip}:{ADB_WIRELESS_PORT}"));
    if quality == "best" {
        cmd.args([
            "--max-size=3200",
            "--max-fps=120",
            "--video-codec=h264",
            "--video-bit-rate=30M",
            "--audio-codec=flac",
            "--audio-buffer=150",
        ]);
    } else {
        // smooth: the phone stays usable and the Wi-Fi link has headroom.
        cmd.args(["--max-size=1600", "--max-fps=60", "--video-bit-rate=8M"]);
    }
    cmd.spawn()
}

/// Opens scrcpy on the connected phone. Returns the address it used.
#[tauri::command]
fn mirror(st: St, peer: Option<String>, preset: Option<String>) -> Result<String, String> {
    let exe = scrcpy_exe(&st).ok_or_else(|| {
        "找不到 scrcpy。下载后放到 E:\\Program Files\\scrcpy-win64-v3.3.4，或在设置里指定 scrcpy.exe".to_string()
    })?;
    let peers = st.engine.connected();
    let (_, _, ip) = match peer {
        Some(p) => peers.into_iter().find(|(id, ..)| *id == p),
        None => peers.into_iter().next(),
    }
    .ok_or_else(|| "手机还没连上".to_string())?;
    let quality = preset.unwrap_or_else(|| st.engine.with_store(|s| s.config.settings.mirror_quality.clone()));
    start_scrcpy(&exe, &ip, &quality).map_err(|e| format!("启动 scrcpy 失败：{e}"))?;
    Ok(ip)
}

#[tauri::command]
fn set_alias(app: AppHandle, st: St, id: String, alias: String) -> Result<(), String> {
    st.engine.set_alias(&id, &alias).map_err(|e| e.to_string())?;
    update_tray(&app);
    notify_ui(&app, "state", state_json(&st));
    Ok(())
}

/// Forgets finished transfers; running ones stay.
#[tauri::command]
fn transfers_clear(st: St) {
    st.transfers.lock().unwrap().retain(|t| t["type"] == "fileProgress");
}

#[tauri::command]
fn unpair(st: St, id: String) -> Result<(), String> {
    st.engine.unpair(&id).map_err(|e| e.to_string())
}

#[tauri::command]
async fn send_paths(app: AppHandle, peer: Option<String>, paths: Vec<String>) -> Result<(), String> {
    send_files(&app, peer, paths.into_iter().map(PathBuf::from).collect()).await.map(|_| ())
}

#[tauri::command]
fn pick_and_send(app: AppHandle, peer: Option<String>) {
    pick_files(app, peer);
}

#[tauri::command]
fn set_settings(app: AppHandle, st: St, patch: Value) -> Result<(), String> {
    st.engine.with_store(|s| {
        let mut cur = serde_json::to_value(&s.config.settings).unwrap();
        if let (Some(c), Some(p)) = (cur.as_object_mut(), patch.as_object()) {
            for (k, v) in p {
                c.insert(k.clone(), v.clone());
            }
        }
        s.config.settings = serde_json::from_value(cur).map_err(|e| e.to_string())?;
        s.save().map_err(|e| e.to_string())
    })?;
    let win_v = st.engine.with_store(|s| s.config.settings.win_v_takeover);
    win_v_hook::set_enabled(&app, win_v);
    notify_ui(&app, "state", state_json(&st));
    Ok(())
}

#[tauri::command]
fn set_paused(app: AppHandle, st: St, minutes: Option<u64>, paused: bool) {
    apply_pause(&app, &st, paused, minutes);
}

#[tauri::command]
fn set_autostart(on: bool) -> Result<(), String> {
    system::set_autostart(on).map_err(|e| e.to_string())
}

#[tauri::command]
fn set_sendto(on: bool) -> Result<(), String> {
    system::set_sendto(on)
}

#[tauri::command]
fn open_downloads(st: St) {
    system::open_path(&st.engine.with_store(|s| s.download_dir()));
}

#[tauri::command]
fn diagnostics_text() -> Result<String, String> {
    let path = config_dir().join("app.log");
    let bytes = std::fs::read(&path).map_err(|e| format!("读取日志失败：{e}"))?;
    let from = bytes.len().saturating_sub(64 * 1024);
    let tail = String::from_utf8_lossy(&bytes[from..]);
    Ok(format!(
        "YSync {} · {}\nlog: {}\n\n{}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        path.display(),
        tail
    ))
}

#[tauri::command]
async fn adb_start(st: St<'_>) -> Result<String, String> {
    let custom = st.engine.with_store(|s| s.config.settings.adb_path.clone());
    tauri::async_runtime::spawn_blocking(move || {
        let adb = adb::find(custom.as_deref()).ok_or("没有找到 adb。请安装 Android Platform Tools，或在设置里指定 adb.exe。")?;
        adb::start_all(&adb)
    })
    .await
    .map_err(|e| e.to_string())?
}

// ---------- helpers ----------

async fn send_files(app: &AppHandle, peer: Option<String>, paths: Vec<PathBuf>) -> Result<(usize, usize), String> {
    let st = app.state::<App>();
    let engine = st.engine.clone();
    let sends = st.sends.clone();
    let connected: HashSet<String> = engine.connected().into_iter().map(|(id, ..)| id).collect();
    let connected_targets: Vec<(String, String)> = engine
        .peers()
        .into_iter()
        .filter(|p| p.app.is_none() && connected.contains(&p.id) && peer.as_deref().is_none_or(|id| id == p.id))
        .map(|p| (p.id.clone(), p.display_name().to_string()))
        .collect();
    let targets = if connected_targets.is_empty() {
        engine
            .peers()
            .into_iter()
            .filter(|p| p.app.is_none() && peer.as_deref().is_none_or(|id| id == p.id))
            .map(|p| (p.id.clone(), p.display_name().to_string()))
            .collect::<Vec<_>>()
    } else {
        connected_targets
    };
    if targets.is_empty() {
        return Err("没有已配对的设备".into());
    }
    send_files_to_targets(app, &engine, &sends, &targets, &paths, None).await
}

/// Explorer's "Send to → YSync 手机" means phones, not every paired device.
async fn send_files_to_phones(app: &AppHandle, paths: Vec<PathBuf>) -> Result<(usize, usize), String> {
    let st = app.state::<App>();
    let engine = st.engine.clone();
    let sends = st.sends.clone();
    let connected = engine.connected().into_iter().map(|(id, ..)| id).collect::<HashSet<_>>();
    let mut targets = phone_targets(&engine, true);
    if targets.is_empty() {
        targets = phone_targets(&engine, false);
    }
    if targets.is_empty() {
        return Err("没有已配对的手机".into());
    }
    log(&format!(
        "[send] Explorer -> {} phone(s), {} file(s), connected={}",
        targets.len(),
        paths.len(),
        targets.iter().filter(|(id, _)| connected.contains(id)).count()
    ));
    send_files_to_targets(app, &engine, &sends, &targets, &paths, None).await
}

fn phone_targets(engine: &Arc<Engine>, connected_only: bool) -> Vec<(String, String)> {
    let connected: HashSet<String> = engine.connected().into_iter().map(|(id, ..)| id).collect();
    engine
        .peers()
        .into_iter()
        .filter(|p| {
            p.platform == "android"
                && p.app.is_none()
                && (!connected_only || connected.contains(&p.id))
        })
        .map(|p| (p.id.clone(), p.display_name().to_string()))
        .collect()
}

async fn send_files_to_targets(
    app: &AppHandle,
    engine: &Arc<Engine>,
    sends: &send_queue::SendQueue,
    targets: &[(String, String)],
    paths: &[PathBuf],
    album: Option<&str>,
) -> Result<(usize, usize), String> {
    let connected: HashSet<String> = engine.connected().into_iter().map(|(id, ..)| id).collect();
    let added = sends.enqueue(targets, paths, album);
    let online = targets.iter().filter(|(id, _)| connected.contains(id)).count();
    for (target, _) in targets.iter().filter(|(id, _)| connected.contains(id)) {
        drain_send_queue(app, Some(target.clone()));
    }
    let sent = online * paths.len();
    let queued = if online == 0 { added } else { 0 };
    if sent + queued == 0 {
        return Err("文件没有加入发送队列".into());
    }
    Ok((sent, queued))
}

fn drain_send_queue(app: &AppHandle, only_peer: Option<String>) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let (engine, sends) = {
            let st = app.state::<App>();
            (st.engine.clone(), st.sends.clone())
        };
        let connected: HashSet<String> = engine.connected().into_iter().map(|(id, ..)| id).collect();
        let peers: Vec<String> = match only_peer {
            Some(peer) if connected.contains(&peer) => vec![peer],
            Some(_) => Vec::new(),
            None => connected.into_iter().collect(),
        };
        for peer in peers {
            let claimed = sends.claim_ready(&peer);
            if claimed.is_empty() {
                continue;
            }
            log(&format!("[send] draining {} queued file(s) for {peer}", claimed.len()));
            for item in claimed {
                let path = PathBuf::from(&item.path);
                let result = if let Some(album) = item.album.as_deref() {
                    engine.send_gallery_file(&peer, &path, album).await
                } else {
                    engine.send_file(&peer, &path).await
                };
                match result {
                    Ok(transfer) => sends.mark_transfer(item.id, &transfer),
                    Err(e) => {
                        sends.requeue(item.id);
                        log(&format!("[send] queued {} still waiting: {e}", item.path));
                    }
                }
            }
        }
    });
}

/// Auto-imports screenshots emitted by Windows into the phone's visible gallery.
/// Existing files are recorded at startup so enabling the feature does not replay
/// the user's screenshot history.
fn spawn_screenshot_gallery(app: AppHandle, engine: Arc<Engine>, sends: Arc<send_queue::SendQueue>) {
    tauri::async_runtime::spawn(async move {
        let started = std::time::SystemTime::now();
        let mut seen: HashSet<PathBuf> = HashSet::new();
        let mut pending: HashMap<PathBuf, (u64, Option<std::time::SystemTime>)> = HashMap::new();
        log("[gallery] screenshot watcher started");
        loop {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let enabled = engine.with_store(|s| s.config.settings.screenshot_gallery);
            let files = screenshot_files();
            if !enabled {
                seen.extend(files);
                pending.clear();
                continue;
            }
            let targets = phone_targets(&engine, false);
            for path in files {
                if seen.contains(&path) {
                    continue;
                }
                let Ok(meta) = std::fs::metadata(&path) else { continue };
                if meta.len() == 0 || !meta.is_file() {
                    continue;
                }
                if meta.modified().ok().is_none_or(|modified| modified < started) {
                    seen.insert(path);
                    continue;
                }
                let signature = (meta.len(), meta.modified().ok());
                if pending.get(&path) != Some(&signature) {
                    log(&format!("[gallery] candidate {}", path.display()));
                    pending.insert(path.clone(), signature);
                    continue;
                }
                if targets.is_empty() {
                    continue;
                }
                let queued = sends.enqueue(&targets, std::slice::from_ref(&path), Some("YSync"));
                if queued > 0 {
                    log(&format!("[gallery] queued {} for {} phone(s)", path.display(), targets.len()));
                    for (target, _) in &targets {
                        drain_send_queue(&app, Some(target.clone()));
                    }
                }
                seen.insert(path.clone());
                pending.remove(&path);
            }
            if pending.len() > 200 {
                pending.clear();
            }
        }
    });
}

fn screenshot_files() -> Vec<PathBuf> {
    let Some(profile) = std::env::var_os("USERPROFILE").map(PathBuf::from) else { return Vec::new() };
    let mut dirs = vec![profile.join("Pictures").join("Screenshots")];
    dirs.push(profile.join("OneDrive").join("Pictures").join("Screenshots"));
    let mut files = Vec::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            let image = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg" | "webp"));
            if image && path.is_file() {
                files.push(path);
            }
        }
    }
    files
}

/// Lets the user choose where received files go.
#[tauri::command]
fn pick_scrcpy(app: AppHandle, st: St) {
    let cur = scrcpy_exe(&st);
    let mut d = app.dialog().file().set_title("选择 scrcpy.exe");
    if let Some(c) = &cur {
        if let Some(dir) = c.parent() {
            d = d.set_directory(dir);
        }
    }
    let a = app.clone();
    d.add_filter("scrcpy", &["exe"]).pick_file(move |f| {
        let Some(path) = f.and_then(|p| p.into_path().ok()) else { return };
        let st = a.state::<App>();
        let r = st.engine.with_store(|s| {
            s.config.settings.scrcpy_path = Some(path);
            s.save()
        });
        match r {
            Ok(()) => notify_ui(&a, "state", state_json(&st)),
            Err(e) => notify_ui(&a, "toast", json!({"kind": "error", "text": e.to_string()})),
        }
    });
}

#[tauri::command]
fn pick_download_dir(app: AppHandle, st: St) {
    let cur = st.engine.with_store(|s| s.download_dir());
    let a = app.clone();
    app.dialog().file().set_title("选择接收文件的位置").set_directory(cur).pick_folder(move |dir| {
        let Some(dir) = dir.and_then(|d| d.into_path().ok()) else { return };
        let st = a.state::<App>();
        let r = st.engine.with_store(|s| {
            s.config.settings.download_dir = Some(dir);
            s.save()
        });
        match r {
            Ok(()) => notify_ui(&a, "state", state_json(&st)),
            Err(e) => notify_ui(&a, "toast", json!({"kind": "error", "text": e.to_string()})),
        }
    });
}

fn pick_files(app: AppHandle, peer: Option<String>) {
    let a = app.clone();
    app.dialog().file().set_title("选择要发送到手机的文件").pick_files(move |files| {
        let Some(files) = files else { return };
        let paths: Vec<PathBuf> = files.into_iter().filter_map(|f| f.into_path().ok()).collect();
        let a2 = a.clone();
        tauri::async_runtime::spawn(async move {
            match send_files(&a2, peer, paths).await {
                Ok((sent, queued)) => {
                    let text = match (sent, queued) {
                        (_, 0) => format!("已开始发送 {sent} 个文件"),
                        (0, q) => format!("设备离线，{q} 个文件已排队，上线后自动发送"),
                        (s, q) => format!("已发送 {s} 个，离线排队 {q} 个"),
                    };
                    notify_ui(&a2, "toast", json!({"text": text}));
                }
                Err(e) => notify_ui(&a2, "toast", json!({"kind": "error", "text": e})),
            }
        });
    });
}

fn apply_pause(app: &AppHandle, st: &App, paused: bool, minutes: Option<u64>) {
    if paused {
        st.sync.pause(minutes.map(|m| Duration::from_secs(m * 60)));
    } else {
        st.sync.resume();
    }
    if let Some(item) = st.pause_item.lock().unwrap().as_ref() {
        let _ = item.set_checked(st.sync.paused());
    }
    update_tray(app);
    notify_ui(app, "state", state_json(st));
    // Re-check the tray state when a timed pause runs out.
    if let (true, Some(m)) = (paused, minutes) {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_secs(m * 60 + 1)).await;
            let st = app.state::<App>();
            if let Some(item) = st.pause_item.lock().unwrap().as_ref() {
                let _ = item.set_checked(st.sync.paused());
            }
            update_tray(&app);
            notify_ui(&app, "state", state_json(&st));
        });
    }
}

fn update_tray(app: &AppHandle) {
    let st = app.state::<App>();
    let n = st.engine.connected().len();
    let pending = st.sends.pending_count();
    let tip = if st.sync.paused() {
        "YSync · 已暂停同步".to_string()
    } else if n > 0 {
        format!("YSync · 已连接 {n} 台设备{}", if pending > 0 { format!(" · {pending} 个文件待发送") } else { String::new() })
    } else {
        format!("YSync · 等待手机连接{}", if pending > 0 { format!(" · {pending} 个文件排队") } else { String::new() })
    };
    if let Some(tray) = app.tray_by_id("main") {
        let _ = tray.set_tooltip(Some(tip));
    }
}

fn on_engine_event(app: &AppHandle, ev: Event) {
    let st = app.state::<App>();
    let v = serde_json::to_value(&ev).unwrap_or(Value::Null);
    match &ev {
        Event::PairRequest { req, name, platform, code } => {
            log(&format!("[pair] request req={req} from {name} ({platform}) code={code}"));
            if std::env::var_os("YUCLIP_AUTO_ACCEPT_PAIR").is_some() {
                st.engine.answer_pair(*req, true);
                log("[pair] auto accepted");
            }
        }
        Event::PeerConnected { id, name, addr } => {
            log(&format!("[peer] connected {name} {addr} ({id})"));
            drain_send_queue(app, Some(id.clone()));
            st.engine.send_snippets_to(id, &st.snippets.sync_snapshot());
            cloud_host::push_snippets(app.clone());
        }
        Event::PeerDisconnected { id } => {
            st.sends.requeue_peer(id);
            log(&format!("[peer] disconnected {id}"));
        }
        Event::Paired { id, name } => log(&format!("[pair] paired {name} ({id})")),
        Event::PairFailed { reason } => log(&format!("[pair] failed: {reason}")),
        _ => {}
    }
    match &ev {
        Event::FileDone { id, name, .. } if st.sends.complete_transfer(id) => {
            log(&format!("[send] queued file delivered: {name}"));
        }
        Event::FileFailed { id, name, reason, .. } if st.sends.retry_transfer(id) => {
            log(&format!("[send] queued file failed, will retry: {name}: {reason}"));
        }
        _ => {}
    }
    match &ev {
        Event::AdbPairHint { name, ip, pair_port, connect_port } => {
            eprintln!("[pair] {name} at {ip}:{pair_port} (connect {connect_port:?})");
            if let Some((current, hint)) = st.wifi_pairing.lock().unwrap().as_ref() {
                if current == name {
                    *hint.lock().unwrap() = Some(adb::PairHint {
                        pair_addr: format!("{ip}:{pair_port}"),
                        connect_addr: connect_port.map(|p| format!("{ip}:{p}")),
                    });
                }
            }
        }
        Event::AdbWake { addr, .. } => {
            // A paired phone rebooted: reconnect over wireless debugging and restart it.
            let (addr, custom) = (addr.clone(), st.engine.with_store(|s| s.config.settings.adb_path.clone()));
            std::thread::spawn(move || {
                eprintln!("[wake] {addr}");
                let Some(adb) = adb::find(custom.as_deref()) else {
                    eprintln!("[wake] no adb");
                    return;
                };
                match adb::connect_wireless(&adb, &addr) {
                    Ok(serial) => {
                        let r = adb::start_daemon(&adb, &serial);
                        eprintln!("[wake] start daemon on {serial}: {r:?}");
                        adb::disconnect(&adb, &serial);
                    }
                    Err(e) => eprintln!("[wake] adb connect {addr} failed: {e}"),
                }
            });
        }
        Event::Paired { name, .. } => {
            if let Some(c) = st.setup_cancel.lock().unwrap().take() {
                c.store(true, Ordering::Relaxed);
            }
            setup_event(app, "done", &format!("已与「{name}」配对"));
        }
        Event::OpenUrl { url, .. } => system::open_url(url),
        Event::PhoneNotification { pkg, app: name, title, text, .. } => {
            {
                let mut seen = st.notif_apps.lock().unwrap();
                seen.retain(|(p, _)| p != pkg);
                seen.insert(0, (pkg.clone(), name.clone()));
                seen.truncate(30);
            }
            let s = st.engine.with_store(|s| s.config.settings.clone());
            if s.phone_notifications && !s.muted_apps.contains(pkg) {
                let (pkg, skip_running) = (pkg.clone(), s.skip_running_apps);
                let head = if title.is_empty() { name.clone() } else { format!("{name} · {title}") };
                let text = text.clone();
                std::thread::spawn(move || {
                    if skip_running && pc_app_running(&pkg) {
                        return;
                    }
                    notify::show(&head, &[text.as_str()])
                });
            }
        }
        Event::Sms { peer, from, body, code, source } => on_sms(app, peer, from.as_deref(), body.as_deref(), code.as_deref(), source.as_deref()),
        Event::SnippetSync { from, snippet } => {
            match st.snippets.merge(snippet.clone()) {
                Ok(true) => {
                    st.engine.send_snippet_except(snippet, from);
                    notify_ui(app, "snippetsChanged", json!({}));
                    notify_ui(app, "clipHistory", json!({}));
                }
                Ok(false) => {}
                Err(error) => log(&format!("[snippet] merge failed: {error}")),
            }
        }
        Event::PairRequest { .. } => {
            st.pair_requests.lock().unwrap().push(v.clone());
            show_window(app);
        }
        // The file manager shows its own transfers.
        Event::FileProgress { id, done, .. } if st.queue_owns(id) => return files::on_progress(app, id, *done),
        Event::FileDone { id, .. } | Event::FileFailed { id, .. } if st.queue_owns(id) => return,
        Event::FileProgress { id, .. } | Event::FileDone { id, .. } | Event::FileFailed { id, .. } => {
            let mut t = st.transfers.lock().unwrap();
            t.retain(|x| x["id"] != *id);
            t.insert(0, v.clone());
            t.truncate(20);
        }
        _ => {}
    }
    if matches!(ev, Event::PeerConnected { .. } | Event::PeerDisconnected { .. } | Event::Paired { .. }) {
        update_tray(app);
        if matches!(ev, Event::PeerConnected { .. }) {
            // mirror_auto: open scrcpy as soon as the phone shows up.
            let st = app.state::<App>();
            if st.engine.with_store(|s| s.config.settings.mirror_auto) {
                if let Some(exe) = scrcpy_exe(&st) {
                    let quality = st.engine.with_store(|s| s.config.settings.mirror_quality.clone());
                    if let Some((_, ip)) = st.engine.connected().into_iter().next().map(|(id, _, ip)| (id, ip)) {
                        if let Err(e) = start_scrcpy(&exe, &ip, &quality) {
                            log(&format!("[mirror] {e}"));
                        } else {
                            log(&format!("[mirror] opened {ip} ({quality})"));
                        }
                    }
                }
            }
        }
    }
    notify_ui(app, "engine", v);
}

/// Whether the PC version of a phone app is running, so its own notifications already
/// show here (the phone's would come twice).
fn pc_app_running(pkg: &str) -> bool {
    let exes: &[&str] = match pkg {
        "com.tencent.mm" => &["weixin.exe", "wechat.exe"],
        "com.tencent.mobileqq" => &["qq.exe"],
        "com.tencent.tim" => &["tim.exe"],
        "com.tencent.wework" => &["wxwork.exe"],
        "com.alibaba.android.rimet" => &["dingtalk.exe"],
        "com.ss.android.lark" => &["feishu.exe", "lark.exe"],
        "org.telegram.messenger" => &["telegram.exe"],
        _ => return false,
    };
    let running = system::process_names();
    exes.iter().any(|e| running.contains(*e))
}

/// Phone apps for the per-app switches: those seen lately, then muted ones not seen.
#[tauri::command]
fn notif_apps(st: St) -> Vec<Value> {
    let muted = st.engine.with_store(|s| s.config.settings.muted_apps.clone());
    let seen = st.notif_apps.lock().unwrap().clone();
    let mut out: Vec<Value> = seen.iter().map(|(p, n)| json!({"pkg": p, "name": n, "muted": muted.contains(p)})).collect();
    for p in muted.iter().filter(|p| !seen.iter().any(|(s, _)| s == *p)) {
        out.push(json!({"pkg": p, "name": p, "muted": true}));
    }
    out
}

#[tauri::command]
fn set_app_muted(st: St, pkg: String, muted: bool) -> Result<(), String> {
    st.engine.with_store(|s| {
        let m = &mut s.config.settings.muted_apps;
        m.retain(|p| *p != pkg);
        if muted {
            m.push(pkg);
        }
        s.save().map_err(|e| e.to_string())
    })
}

/// A text message from the phone: copy its verification code, and show a notification.
fn on_sms(app: &AppHandle, peer: &str, from: Option<&str>, body: Option<&str>, code: Option<&str>, source: Option<&str>) {
    let st = app.state::<App>();
    let s = st.engine.with_store(|s| s.config.settings.clone());
    let copied = match code {
        Some(c) if s.copy_sms_codes => {
            st.sync.recopy(c.to_string());
            true
        }
        _ => false,
    };
    if !s.phone_notifications {
        return;
    }
    let phone = st.engine.peers().into_iter().find(|p| p.id == peer).map(|p| p.display_name().to_string()).unwrap_or_else(|| "手机".into());
    let who = source.or(from).unwrap_or("短信");
    let (title, line2) = match (code, body) {
        (Some(c), None) => (format!("验证码 {c}"), if copied { "已复制到剪贴板".to_string() } else { String::new() }),
        (Some(c), Some(_)) if copied => (format!("{who} · 验证码 {c} 已复制"), String::new()),
        _ => (who.to_string(), String::new()),
    };
    let first = match body {
        Some(b) => b.to_string(),
        None => format!("{who} · 来自{phone}"),
    };
    let lines: Vec<&str> = [first.as_str(), line2.as_str()].into_iter().filter(|l| !l.is_empty()).collect();
    let title = title.clone();
    let lines: Vec<String> = lines.into_iter().map(str::to_owned).collect();
    // WinRT calls can take a moment; keep them off the event loop.
    std::thread::spawn(move || notify::show(&title, &lines.iter().map(String::as_str).collect::<Vec<_>>()));
}

/// `--send <files>` from the Explorer "Send to" menu.
fn handle_args(app: &AppHandle, args: &[String], first_launch: bool) {
    eprintln!("[app] args {args:?} first={first_launch}");
    if args.iter().any(|a| a == "--files") {
        files::show(app);
        return;
    }
    // `--setup-adb <serial>`: set up and pair one adb device (an emulator, a phone on a
    // remote adb server) the way 改用数据线 does, without the UI.
    if let Some(serial) = args.iter().position(|a| a == "--setup-adb").and_then(|i| args.get(i + 1)).cloned() {
        let app = app.clone();
        std::thread::spawn(move || {
            let st = app.state::<App>();
            let r = adb_path(&st).and_then(|adb| {
                let uri = st.engine.pairing_uri();
                adb::setup_device(&adb, &serial, &uri, true, &|t| eprintln!("[setup-adb] {t}"))
            });
            eprintln!("[setup-adb] {serial}: {r:?}");
        });
        return;
    }
    if let Some(i) = args.iter().position(|a| a == "--send") {
        let paths: Vec<PathBuf> = args[i + 1..].iter().map(PathBuf::from).collect();
        if paths.is_empty() {
            return;
        }
        let engine = app.state::<App>().engine.clone();
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            // On a cold start, give the phone a moment to reconnect.
            for _ in 0..if first_launch { 30 } else { 1 } {
                if !engine.connected().is_empty() {
                    break;
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
            match send_files_to_phones(&app, paths).await {
                Ok((sent, queued)) => log(&format!("[send] Explorer completed: sent={sent}, queued={queued}")),
                Err(e) => {
                    show_window(&app);
                    notify_ui(&app, "toast", json!({"kind": "error", "text": e}));
                }
            }
        });
    } else if !args.iter().any(|a| a == "--hidden") {
        show_window(app);
    }
}

fn build_tray(app: &tauri::App) -> tauri::Result<()> {
    let h = app.handle();
    let quick = MenuItem::with_id(h, "quick", "剪贴板 Win+V 面板", true, None::<&str>)?;
    let open = MenuItem::with_id(h, "open", "管理中心", true, None::<&str>)?;
    let paused = CheckMenuItem::with_id(h, "pause", "暂停同步", true, false, None::<&str>)?;
    let p5 = MenuItem::with_id(h, "pause5", "暂停 5 分钟", true, None::<&str>)?;
    let p30 = MenuItem::with_id(h, "pause30", "暂停 30 分钟", true, None::<&str>)?;
    let pause_menu = Submenu::with_items(h, "暂停", true, &[&paused, &p5, &p30])?;
    let send = MenuItem::with_id(h, "send", "发送文件到手机…", true, None::<&str>)?;
    let files_item = MenuItem::with_id(h, "files", "文件管理", true, None::<&str>)?;
    let adb = MenuItem::with_id(h, "adb", "启动手机服务 (ADB)", true, None::<&str>)?;
    let folder = MenuItem::with_id(h, "folder", "打开接收文件夹", true, None::<&str>)?;
    let quit = MenuItem::with_id(h, "quit", "退出", true, None::<&str>)?;
    let sep = || PredefinedMenuItem::separator(h);
    let menu = Menu::with_items(h, &[&quick, &open, &sep()?, &pause_menu, &send, &files_item, &folder, &adb, &sep()?, &quit])?;
    *app.state::<App>().pause_item.lock().unwrap() = Some(paused);

    TrayIconBuilder::with_id("main")
        .icon(app.default_window_icon().cloned().expect("icon"))
        .tooltip("YSync")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, e| {
            let st = app.state::<App>();
            match e.id().as_ref() {
                "quick" => quick_panel::show(app),
                "open" => show_window(app),
                "pause" => {
                    let now = !st.sync.paused();
                    apply_pause(app, &st, now, None);
                }
                "pause5" => apply_pause(app, &st, true, Some(5)),
                "pause30" => apply_pause(app, &st, true, Some(30)),
                "send" => pick_files(app.clone(), None),
                "files" => files::show(app),
                "folder" => system::open_path(&st.engine.with_store(|s| s.download_dir())),
                "adb" => {
                    let custom = st.engine.with_store(|s| s.config.settings.adb_path.clone());
                    let app = app.clone();
                    std::thread::spawn(move || {
                        let r = adb::find(custom.as_deref())
                            .ok_or_else(|| "没有找到 adb".to_string())
                            .and_then(|a| adb::start_all(&a));
                        let (kind, text) = match r {
                            Ok(t) => ("ok", t),
                            Err(t) => ("error", t),
                        };
                        app.dialog().message(text).title(if kind == "ok" { "YSync" } else { "启动失败" }).show(|_| {});
                    });
                }
                "quit" => app.exit(0),
                _ => {}
            }
        })
        .on_tray_icon_event(|tray, e| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                show_window(tray.app_handle());
            }
        })
        .build(app)?;
    Ok(())
}

/// While a paired phone is offline, polls `adb devices` and restarts the daemon on
/// phones that get plugged in. Idle (no adb at all) when every phone is connected.
fn spawn_auto_adb(app: AppHandle) {
    std::thread::spawn(move || {
        let mut started: Vec<String> = Vec::new();
        loop {
            std::thread::sleep(Duration::from_secs(5));
            let st = app.state::<App>();
            let s = st.engine.with_store(|s| s.config.settings.clone());
            // File-manager apps (TwinFile) have no phone service to start over adb.
            let peers: Vec<_> = st.engine.peers().into_iter().filter(|p| p.app.is_none()).collect();
            let connected = st.engine.connected();
            let all_online = peers.iter().all(|p| connected.iter().any(|c| c.0 == p.id));
            if !s.auto_adb || peers.is_empty() || all_online || st.setup_cancel.lock().unwrap().is_some() {
                started.clear();
                continue;
            }
            let Some(adb) = adb::find(s.adb_path.as_deref()) else { continue };
            let devs = adb::devices(&adb);
            started.retain(|d| devs.contains(d));
            for d in devs {
                if !started.contains(&d) && adb::start_daemon(&adb, &d).is_ok() {
                    started.push(d);
                }
            }
        }
    });
}

fn config_dir() -> PathBuf {
    let args = std::env::args().collect::<Vec<_>>();
    if let Some(index) = args.iter().position(|arg| arg == "--data") {
        if let Some(path) = args.get(index + 1).filter(|path| !path.trim().is_empty()) {
            return PathBuf::from(path);
        }
    }
    if let Some(p) = std::env::var_os("YUCLIP_DATA") {
        return PathBuf::from(p);
    }
    let roaming = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| ".".into())
        .join("SyncBoard");
    if std::fs::create_dir_all(&roaming).is_ok() {
        return roaming;
    }
    eprintln!("[app] cannot use {roaming:?}, falling back to LOCALAPPDATA");
    let local = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| ".".into())
        .join("SyncBoard");
    if std::fs::create_dir_all(&local).is_ok() {
        return local;
    }
    eprintln!("[app] cannot use {local:?}, falling back to .data next to the exe");
    let side = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(PathBuf::from))
        .unwrap_or_else(|| ".".into())
        .join(".data");
    let _ = std::fs::create_dir_all(&side);
    side
}

/// Appends a line to <config>/app.log so a launched-from-Explorer run can be diagnosed.
fn log(msg: &str) {
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(config_dir().join("app.log"))
    {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let _ = writeln!(f, "{now} {msg}");
    }
    eprintln!("{msg}");
}

fn main() {
    let log_path = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("syncboard.log")))
        .unwrap_or_else(|| PathBuf::from("syncboard.log"));
    let lp = log_path.clone();
    std::panic::set_hook(Box::new(move |info| {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&lp) {
            let _ = writeln!(f, "[panic] {info}");
        }
    }));
    // WebView2 keeps its user data under %LOCALAPPDATA% by default, which some
    // locked-down machines deny; keep it beside the config instead.
    if std::env::var_os("WEBVIEW2_USER_DATA_FOLDER").is_none() {
        let dir = config_dir().join("webview2");
        let _ = std::fs::create_dir_all(&dir);
        std::env::set_var("WEBVIEW2_USER_DATA_FOLDER", dir);
    }
    let args: Vec<String> = std::env::args().collect();
    update::cleanup();
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| handle_args(app, &argv, false)))
        .plugin(tauri_plugin_dialog::init())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    if event.state() == ShortcutState::Pressed {
                        let quick = app
                            .state::<App>()
                            .quick_hotkey
                            .lock()
                            .unwrap()
                            .as_ref()
                            .is_some_and(|registered| registered == shortcut);
                        if quick {
                            quick_panel::show(app);
                        } else {
                            toggle_window(app);
                        }
                    }
                })
                .build(),
        )
        .invoke_handler(tauri::generate_handler![
            get_state, pairing_qr, answer_pair, unpair, send_paths, pick_and_send, set_settings,
            set_paused, set_autostart, set_sendto, open_downloads, adb_start, setup_cancel, setup_usb,
            setup_wifi, hotspot_start, hotspot_stop, stop_phone_service, check_update, install_update, apk_qr, open_releases,
            files::open_files, files::local_places, files::local_list, files::local_mkdir, files::local_rename,
            files::local_delete, files::local_open, files::local_reveal, files::local_paste, files::phone_fs,
            files::phone_list, files::phone_thumb, files::phone_open, files::queue_state, files::queue_add,
            files::queue_cancel, files::queue_clear, clip_history, clip_recopy, clip_recopy_id, snippet_list, snippet_save, snippet_delete, snippet_activate, quick_activate, quick_snippet_activate, quick_hide, ai_status, ai_save, ai_run, clip_history_clear, mirror, pick_scrcpy, transfers_clear, set_alias, pick_download_dir, test_notification, notif_apps, set_app_muted,
            osfiles::stage_phone, osfiles::os_copy, osfiles::os_drag, osfiles::os_clip_files, set_hotkey, set_quick_hotkey, diagnostics_text,
            cloud_host::cloud_status, cloud_host::cloud_enroll, cloud_host::cloud_set_enabled,
            cloud_host::cloud_update_prefs, cloud_host::cloud_server_settings, cloud_host::cloud_server_devices,
            cloud_host::cloud_history, cloud_host::cloud_history_clear, cloud_host::cloud_mail_test,
            lan_host::lan_discover,
            lan_host::lan_state,
            lan_host::lan_diagnostics,
            lan_host::lan_scan,
            lan_host::lan_pair,
            cloud_host::cloud_unbind,
            audio_host::audio_status,
            audio_host::audio_set
        ])
        .setup(move |app| {
            let handle = app.handle().clone();
            window_tracker::start();
            notify::prepare();
            app.manage(osfiles::Staged::default());
            std::thread::spawn(osfiles::clean_old);
            let snippets = Arc::new(
                SnippetStore::open(&config_dir().join("snippets"))
                    .map_err(|error| format!("无法读取常用片段：{error}"))?,
            );
            let ai = Arc::new(ai_host::AiHost::open(&config_dir())?);
            let sends = Arc::new(send_queue::SendQueue::open(config_dir().join("send-queue.json")));
            let (engine, sync) = tauri::async_runtime::block_on(async {
                let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
                let engine = Engine::start(&config_dir(), PORT, tx).await?;
                engine.set_fs_host(Arc::new(pcfs_host::WinFsHost));
                let _ = engine.with_store(|store| {
                    if !store.config.settings.compact_shell_migrated {
                        store.config.settings.win_v_takeover = true;
                        store.config.settings.compact_shell_migrated = true;
                        store.save()
                    } else {
                        Ok(())
                    }
                });
                spawn_screenshot_gallery(app.handle().clone(), engine.clone(), sends.clone());
                let h = handle.clone();
                let history_handle = handle.clone();
                let sync = syncboard_core::sync::start(
                    engine.clone(),
                    config_dir().join("clip-history"),
                    rx,
                    move |ev| on_engine_event(&h, ev),
                    move || notify_ui(&history_handle, "clipHistory", json!({})),
                );
                engine.start_pc_links();
                Ok::<_, anyhow_like::Error>((engine, sync))
            })
            .map_err(|e| format!("无法启动：{e:#}（端口 {PORT} 是否被占用？）"))?;
            app.manage(App {
                engine,
                sync,
                snippets,
                ai,
                sends,
                transfers: Mutex::new(Vec::new()),
                pair_requests: Mutex::new(Vec::new()),
                notif_apps: Mutex::new(Vec::new()),
                pause_item: Mutex::new(None),
                setup_cancel: Mutex::new(None),
                hotspot_ours: AtomicBool::new(false),
                wifi_pairing: Mutex::new(None),
                queue: files::Queue::default(),
                hotkey: Mutex::new(None),
                quick_hotkey: Mutex::new(None),
            });
            build_tray(app)?;
            let win_v = app
                .state::<App>()
                .engine
                .with_store(|s| s.config.settings.win_v_takeover);
            win_v_hook::set_enabled(app.handle(), win_v);
            if let Err(e) = register_hotkey(app.handle(), &app.state::<App>()) {
                log(&format!("[hotkey] {e}"));
            }
            log(&format!("[app] engine started, port {}", app.state::<App>().engine.port()));
            if std::env::var_os("YUCLIP_PRINT_PAIR_URI").is_some() {
                let uri = app.state::<App>().engine.pairing_uri();
                log(&format!("[pair] uri {uri}"));
            }
            if app
                .state::<App>()
                .engine
                .with_store(|s| s.config.settings.cloud_enabled)
            {
                cloud_host::start_ws(app.handle().clone());
            }
            update_tray(app.handle());
            drain_send_queue(app.handle(), None);
            spawn_auto_adb(app.handle().clone());
            handle_args(app.handle(), &args, true);
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("failed to build app");

    app.run(|app, event| match event {
        // Keep running in the tray after the last window closes.
        RunEvent::ExitRequested { api, code: None, .. } => api.prevent_exit(),
        // Closing the panel keeps YSync in the tray instead of quitting.
        RunEvent::WindowEvent { label, event: WindowEvent::CloseRequested { api, .. }, .. } if label == MAIN => {
            api.prevent_close();
            if let Some(w) = app.get_webview_window(MAIN) {
                let _ = w.hide();
            }
            HOTKEY_SHOWN.store(false, Ordering::Relaxed);
            if !HINT_SHOWN.swap(true, Ordering::Relaxed) {
                std::thread::spawn(|| {
                    let _ = notify::try_show(
                        "YSync 仍在后台运行",
                        &["窗口已收起：右下角托盘 ^ 里可以找到它，左键单击打开管理中心，右键菜单可打开 Win+V 面板。"],
                    );
                });
            }
        }
        RunEvent::WindowEvent { label, event: WindowEvent::CloseRequested { api, .. }, .. } if label == quick_panel::QUICK => {
            api.prevent_close();
            quick_panel::hide(app);
        }
        RunEvent::WindowEvent { label, event: WindowEvent::Focused(false), .. } if label == quick_panel::QUICK => {
            quick_panel::hide(app);
        }
        RunEvent::WindowEvent { label, event: WindowEvent::Destroyed, .. } if label == MAIN || label == files::FILES || label == quick_panel::QUICK => {
            let app = app.clone();
            let destroyed = label.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(2));
                system::trim_working_set();
                log(&format!("[window] destroyed {destroyed}, remaining={}", app.webview_windows().len()));
            });
        }
        _ => {}
    });
}

mod anyhow_like {
    pub type Error = Box<dyn std::error::Error + Send + Sync>;
}
