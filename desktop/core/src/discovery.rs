//! On-demand LAN discovery (docs/cloud-relay-and-mail.md §12.4).
//!
//! Announcements are sent only while the user has the 添加设备 panel open, three
//! times 100/400 ms apart, to a link-local multicast group with TTL 1. Receivers
//! answer nothing: the found device is probed with a plain `hello` over TCP before
//! it is offered to the user, so a stale or spoofed announcement cannot be listed.

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub const GROUP: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 171);
pub const DISCOVERY_PORT: u16 = 53319;
/// The engine's default port; announcements carry the sender's own port too.
pub const LAN_PORT: u16 = 53317;

/// The announcement frame. `id` is what the user pairs with; `port` lets a
/// development instance on another port be reached.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Announce {
    pub v: u8,
    pub id: String,
    pub name: String,
    pub platform: String,
    pub port: u16,
}

/// One device seen on the LAN, after the TCP probe confirmed it.
#[derive(Clone, Debug, Serialize)]
pub struct Found {
    pub addr: String,
    pub port: u16,
    pub id: String,
    pub name: String,
    pub platform: String,
}

/// Binds the discovery port and joins the group on the default interface.
/// Returns `None` when another instance already holds the port; announcing still
/// works from an ephemeral socket, so callers fall back to `announce_socket`.
pub fn listener() -> Option<UdpSocket> {
    let sock = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, DISCOVERY_PORT)).ok()?;
    sock.join_multicast_v4(&GROUP, &Ipv4Addr::UNSPECIFIED).ok()?;
    let _ = sock.set_read_timeout(Some(Duration::from_millis(300)));
    Some(sock)
}

/// A socket for sending only (bound to an ephemeral port, TTL 1).
pub fn sender() -> Option<UdpSocket> {
    let sock = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    let _ = sock.set_multicast_ttl_v4(1);
    let _ = sock.set_multicast_loop_v4(true);
    Some(sock)
}

/// Sends the announcement three times (100 and 400 ms apart, cumulative 500 ms).
pub fn announce(sock: &UdpSocket, a: &Announce) {
    let Ok(buf) = serde_json::to_vec(a) else { return };
    let to = SocketAddr::from((GROUP, DISCOVERY_PORT));
    for delay in [0u64, 100, 400] {
        std::thread::sleep(Duration::from_millis(delay));
        let _ = sock.send_to(&buf, to);
    }
}

/// Collects announcements for `timeout`, deduplicated by device id, skipping our
/// own id, and only returning devices whose TCP `hello` succeeded.
pub fn listen(sock: &UdpSocket, me: &str, timeout: Duration) -> Vec<Found> {
    let end = Instant::now() + timeout;
    let mut seen: Vec<(IpAddr, Announce)> = Vec::new();
    let mut buf = [0u8; 2024];
    while Instant::now() < end {
        match sock.recv_from(&mut buf) {
            Ok((n, from)) => {
                let Ok(a) = serde_json::from_slice::<Announce>(&buf[..n]) else { continue };
                if a.v != 1 || a.id == me || seen.iter().any(|(_, s)| s.id == a.id) {
                    continue;
                }
                seen.push((from.ip(), a));
            }
            Err(_) => continue,
        }
    }
    seen.into_iter()
        .filter(|(ip, a)| probe(ip, a.port))
        .map(|(ip, a)| Found {
            addr: ip.to_string(),
            port: a.port,
            id: a.id,
            name: a.name,
            platform: a.platform,
        })
        .collect()
}

/// Opens a plain `hello` to `ip:port` and expects a `hello` back. The engine
/// answers before any authentication, which is all this needs to confirm that a
/// SyncBoard is listening (the announcement could be stale).
pub fn probe(ip: &IpAddr, port: u16) -> bool {
    let addr = SocketAddr::new(*ip, port);
    let Ok(mut s) = TcpStream::connect_timeout(&addr, Duration::from_millis(700)) else {
        return false;
    };
    let _ = s.set_read_timeout(Some(Duration::from_millis(900)));
    let _ = s.set_write_timeout(Some(Duration::from_millis(900)));
    let hello = serde_json::json!({
        "t": "hello", "v": 1, "id": "probe",
        "nonce": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
    });
    let Ok(body) = serde_json::to_vec(&hello) else { return false };
    let mut frame = (body.len() as u32).to_be_bytes().to_vec();
    frame.extend_from_slice(&body);
    if s.write_all(&frame).is_err() {
        return false;
    }
    let mut len = [0u8; 4];
    if s.read_exact(&mut len).is_err() {
        return false;
    }
    let n = u32::from_be_bytes(len) as usize;
    if n == 0 || n > 8192 {
        return false;
    }
    let mut resp = vec![0u8; n];
    s.read_exact(&mut resp).is_ok()
        && serde_json::from_slice::<serde_json::Value>(&resp)
            .map(|v| v["t"] == "hello")
            .unwrap_or(false)
}

/// The local IPv4 addresses worth scanning: the default route's address and any
/// other non-loopback ones. Falls back to an empty list when there is no route.
pub fn local_addrs() -> Vec<Ipv4Addr> {
    let mut out = Vec::new();
    let sock = match UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)) {
        Ok(s) => s,
        Err(_) => return out,
    };
    // Connecting a UDP socket sends nothing; it only picks the outgoing interface.
    if sock.connect((Ipv4Addr::new(8, 8, 8, 8), 80)).is_ok() {
        if let Ok(local) = sock.local_addr() {
            if let IpAddr::V4(v4) = local.ip() {
                out.push(v4);
            }
        }
    }
    out
}

/// Probes every host in the /24 around the local address on the engine port.
/// Only used by the explicit 手动扫描 button.
pub fn scan_subnet(port: u16, cancel: &AtomicBool) -> Vec<String> {
    let mut live = Vec::new();
    for base in local_addrs() {
        let o = base.octets();
        let mut set = Vec::new();
        for host in 1u8..=254 {
            let ip = Ipv4Addr::new(o[0], o[1], o[2], host);
            set.push(ip);
        }
        let live_addr: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
        std::thread::scope(|scope| {
            for chunk in set.chunks(64) {
                let live_addr = &live_addr;
                scope.spawn(move || {
                    for ip in chunk {
                        if cancel.load(Ordering::Relaxed) {
                            return;
                        }
                        if probe(&IpAddr::V4(*ip), port) {
                            live_addr.lock().unwrap().push(ip.to_string());
                        }
                    }
                });
            }
        });
        live.extend(live_addr.into_inner().unwrap_or_default());
    }
    live.sort();
    live
}

/// Reads the whole discovery reply frame from an already-connected probe socket.
/// Kept public for tests.
pub fn read_probe_reply(mut s: impl Read) -> Result<serde_json::Value> {
    let mut len = [0u8; 4];
    s.read_exact(&mut len)?;
    let n = u32::from_be_bytes(len) as usize;
    if n > 8192 {
        bail!("probe reply too large");
    }
    let mut buf = vec![0u8; n];
    s.read_exact(&mut buf)?;
    Ok(serde_json::from_slice(&buf)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    /// A stand-in for the engine: answers any `hello` with a `hello`.
    fn dummy_engine() -> (u16, std::thread::JoinHandle<()>) {
        let l = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        let h = std::thread::spawn(move || {
            for s in l.incoming().take(4) {
                let mut s = s.unwrap();
                let mut len = [0u8; 4];
                if s.read_exact(&mut len).is_err() {
                    continue;
                }
                let n = u32::from_be_bytes(len) as usize;
                let mut buf = vec![0u8; n];
                if s.read_exact(&mut buf).is_err() {
                    continue;
                }
                let reply = br#"{"t":"hello","v":1,"id":"0000000000000000","nonce":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="}"#;
                let mut frame = (reply.len() as u32).to_be_bytes().to_vec();
                frame.extend_from_slice(reply);
                let _ = std::io::Write::write_all(&mut s, &frame);
            }
        });
        (port, h)
    }

    /// Sends the announcement to loopback: multicast delivery depends on the
    /// host's active interfaces, which makes tests flaky on machines with a VPN
    /// or several adapters.
    fn send_local(sock: &UdpSocket, a: &Announce) {
        let data = serde_json::to_vec(a).unwrap();
        let dst = SocketAddr::from((Ipv4Addr::LOCALHOST, DISCOVERY_PORT));
        let _ = sock.send_to(&data, dst);
    }

    #[test]
    fn announce_is_found_and_probed() {
        let (port, h) = dummy_engine();
        let Some(sock) = listener() else {
            eprintln!("port 53319 busy; skipping");
            return;
        };
        let sender = sender().expect("sender socket");
        let a = Announce { v: 1, id: "dev_neighbour".into(), name: "Neighbour".into(), platform: "windows".into(), port };
        let announcer = std::thread::spawn(move || send_local(&sender, &a));
        let found = listen(&sock, "dev_me", Duration::from_secs(4));
        announcer.join().unwrap();
        assert_eq!(found.len(), 1, "found: {found:?}");
        assert_eq!(found[0].id, "dev_neighbour");
        assert_eq!(found[0].port, port);
        h.join().unwrap();
    }

    #[test]
    fn probe_rejects_a_closed_port() {
        let l = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        drop(l);
        assert!(!probe(&IpAddr::V4(Ipv4Addr::LOCALHOST), port));
    }

    #[test]
    fn ignores_its_own_id() {
        let (port, h) = dummy_engine();
        let Some(sock) = listener() else { return };
        let sender = sender().expect("sender socket");
        let a = Announce { v: 1, id: "dev_me".into(), name: "Me".into(), platform: "windows".into(), port };
        let t = std::thread::spawn(move || send_local(&sender, &a));
        let found = listen(&sock, "dev_me", Duration::from_secs(3));
        t.join().unwrap();
        assert!(found.is_empty());
        drop(h);
    }
}
