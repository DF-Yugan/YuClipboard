//! On-demand LAN discovery for the 添加设备 panel (docs/cloud-relay-and-mail.md §12.4).
//!
//! Nothing runs in the background: the multicast announcement and the listening
//! socket exist only while the panel is open, and stopping it stops both.

use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use syncboard_core::client::{self, Identity};
use syncboard_core::discovery::{self, Found, LAN_PORT};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::App;

static DISCOVERING: AtomicBool = AtomicBool::new(false);
static CANCEL_SCAN: AtomicBool = AtomicBool::new(false);
static FOUND: OnceLock<Mutex<Vec<Found>>> = OnceLock::new();

fn found() -> &'static Mutex<Vec<Found>> {
    FOUND.get_or_init(|| Mutex::new(Vec::new()))
}

fn emit_found(app: &AppHandle) {
    let items: Vec<Value> = found()
        .lock()
        .unwrap()
        .iter()
        .map(|f| {
            json!({"addr": f.addr, "port": f.port, "id": f.id, "name": f.name, "platform": f.platform})
        })
        .collect();
    let _ = app.emit("lan", json!({"devices": items}));
}

/// Starts (or stops) the announcement/listen loop. Closing the panel must call this
/// with `false`.
#[tauri::command]
pub fn lan_discover(app: AppHandle, enable: bool) {
    if enable {
        if DISCOVERING.swap(true, Ordering::SeqCst) {
            return;
        }
        found().lock().unwrap().clear();
        let me = app.state::<App>().engine.device_id();
        let name = app.state::<App>().engine.device_name();
        std::thread::spawn(move || {
            let sock = discovery::listener();
            let sender = discovery::sender();
            while DISCOVERING.load(Ordering::SeqCst) {
                let announce = discovery::Announce {
                    v: 1,
                    id: me.clone(),
                    name: name.clone(),
                    platform: "windows".into(),
                    port: LAN_PORT,
                };
                if let Some(s) = &sender {
                    discovery::announce(s, &announce);
                }
                if let Some(sock) = &sock {
                    let seen = discovery::listen(sock, &me, Duration::from_millis(2500));
                    if !seen.is_empty() {
                        let mut list = found().lock().unwrap();
                        for f in seen {
                            if let Some(existing) = list.iter_mut().find(|e| e.id == f.id) {
                                *existing = f;
                            } else {
                                list.push(f);
                            }
                        }
                        drop(list);
                        emit_found(&app);
                    }
                } else {
                    // No listening socket (another instance owns the port): keep
                    // announcing, then back off a moment.
                    std::thread::sleep(Duration::from_millis(1500));
                }
            }
        });
    } else {
        DISCOVERING.store(false, Ordering::SeqCst);
    }
}

/// The devices found so far, for a panel that just opened.
#[tauri::command]
pub fn lan_state() -> Value {
    let items: Vec<Value> = found()
        .lock()
        .unwrap()
        .iter()
        .map(|f| json!({"addr": f.addr, "port": f.port, "id": f.id, "name": f.name, "platform": f.platform}))
        .collect();
    json!({"running": DISCOVERING.load(Ordering::SeqCst), "devices": items})
}

/// A read-only snapshot for the desktop Connection Doctor. It deliberately
/// composes the existing engine state instead of introducing another network
/// manager, so pairing, sessions and cloud behavior remain unchanged.
#[tauri::command]
pub async fn lan_diagnostics(st: State<'_, App>) -> Result<Value, String> {
    let state = crate::state_json(&st);
    let port = st.engine.port();
    let self_probe = tauri::async_runtime::spawn_blocking(move || {
        discovery::probe(&std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), port)
    })
    .await
    .map_err(|e| e.to_string())?;
    let interfaces = discovery::local_networks();
    let peers = state.get("peers").cloned().unwrap_or_else(|| json!([]));
    let online = peers
        .as_array()
        .map(|items| items.iter().filter(|p| p.get("connected") == Some(&Value::Bool(true))).count())
        .unwrap_or(0);
    let mut hints = Vec::new();
    if interfaces.is_empty() {
        hints.push("没有检测到可用的 IPv4 局域网接口，请先连接 Wi-Fi 或热点。");
    }
    if !self_probe {
        hints.push("本机 SyncBoard 引擎没有回应探测，请检查端口是否被占用。");
    }
    if online == 0 {
        hints.push("当前没有在线设备；请确认对方已启动 SyncBoard，并允许专用网络防火墙访问。");
    }
    if !interfaces.is_empty() {
        hints.push("仍然发现不了时，确认路由器未开启 AP/客户端隔离，或尝试手动扫描本网段。");
    }
    Ok(json!({
        "supported": true,
        "deviceName": state.get("name").cloned().unwrap_or(Value::Null),
        "listeningPort": st.engine.port(),
        "discoveryPort": discovery::DISCOVERY_PORT,
        "selfProbe": self_probe,
        "interfaces": interfaces,
        "peers": peers,
        "onlineCount": online,
        "discoveryRunning": DISCOVERING.load(Ordering::SeqCst),
        "foundCount": found().lock().unwrap().len(),
        "cloudBound": state.pointer("/settings/cloud_device").is_some_and(|v| !v.is_null()),
        "hints": hints,
    }))
}

/// Explicit 手动扫描本网段: probes every host in the local /24 on the engine port.
/// Never automatic, because it is 254 connection attempts.
#[tauri::command]
pub fn lan_scan(app: AppHandle) -> Value {
    if CANCEL_SCAN.swap(false, Ordering::SeqCst) {
        return json!({"ok": true, "cancelled": true});
    }
    std::thread::spawn(move || {
        let live = discovery::scan_subnet(LAN_PORT, &CANCEL_SCAN);
        let _ = app.emit("lanScan", json!({"hosts": live}));
    });
    json!({"ok": true, "started": true})
}

/// Pairs with a device found on the LAN (PC↔PC) using the 6-digit code flow: the
/// other side shows the request and confirms, this side shows the same code.
#[tauri::command]
pub async fn lan_pair(app: AppHandle, st: State<'_, App>, addr: String) -> Result<Value, String> {
    let addr = if addr.contains(':') {
        addr
    } else {
        format!("{addr}:{LAN_PORT}")
    };
    let me = Identity {
        id: st.engine.device_id(),
        name: st.engine.device_name(),
    };
    let show = app.clone();
    let addr2 = addr.clone();
    let pair = client::pair_code_full_from(&addr, &me, "windows", st.engine.port(), move |code| {
        let _ = show.emit("lanCode", json!({"code": code, "addr": addr2}));
    })
    .await
    .map_err(|e| format!("配对失败：{e}"))?;
    let (id, name, platform, psk) = pair;
    st.engine
        .adopt_peer(&id, &name, &platform, psk, &addr)
        .map_err(|e| format!("保存设备失败：{e}"))?;
    Ok(json!({"id": id, "name": name, "platform": platform, "addr": addr}))
}
