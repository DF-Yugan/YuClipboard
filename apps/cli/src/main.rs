//! Minimal LAN clip sync CLI used to exercise the M1 transport end to end.
//!
//!   yuclip serve              accept peers, mirror clip text both ways
//!   yuclip discover           list peers on the LAN
//!   yuclip send <addr> <text> one-shot push to a peer
//!   yuclip watch <addr>       stay connected, mirror clipboard both ways

use std::env;
use std::io;
use std::net::{TcpListener, TcpStream, ToSocketAddrs};
use std::process::ExitCode;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use arboard::Clipboard;
use sha2::{Digest, Sha256};
use yuclip_lan::{Conn, ConnError, PeerDiscovery, DISCOVERY_PORT};
use yuclip_protocol::{CryptoIdentity, DeviceId, Message};

const DEFAULT_PORT: u16 = 53317;
const RECV_TIMEOUT: Duration = Duration::from_millis(200);

fn main() -> ExitCode {
    let args: Vec<String> = env::args().collect();
    let result = match args.get(1).map(String::as_str) {
        Some("serve") => serve(args.get(2).and_then(|s| s.parse().ok()).unwrap_or(DEFAULT_PORT)),
        Some("discover") => discover(),
        Some("send") => match (args.get(2), args.get(3)) {
            (Some(addr), Some(_)) => send(addr, &args[3..].join(" ")),
            _ => usage(),
        },
        Some("watch") => match args.get(2) {
            Some(addr) => watch(addr),
            None => usage(),
        },
        _ => usage(),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn usage() -> io::Result<()> {
    eprintln!(
        "usage:\n  yuclip serve [port]\n  yuclip discover\n  yuclip send <ip:port> <text>\n  yuclip watch <ip:port>"
    );
    Ok(())
}

fn identity() -> (CryptoIdentity, DeviceId, String) {
    let name = env::var("COMPUTERNAME").unwrap_or_else(|_| "device".into());
    let mut h = Sha256::new();
    h.update(name.as_bytes());
    let digest = h.finalize();
    let id: String = digest[..8].iter().map(|b| format!("{b:02x}")).collect();
    (CryptoIdentity::generate(), DeviceId(id), name)
}

fn hash_text(text: &str) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(text.as_bytes());
    h.finalize().into()
}

fn msg_id() -> String {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos().to_string()).unwrap_or_default()
}

fn is_timeout(e: &ConnError) -> bool {
    matches!(e, ConnError::Io(io) if matches!(io.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut))
}

/// Bidirectional loop: local clipboard changes go out, remote text lands in the
/// clipboard. `last_remote` suppresses the echo of a just-applied remote value.
fn session(mut conn: Conn, peer_name: String) -> io::Result<()> {
    let mut clipboard = Clipboard::new().ok();
    let mut last_local = clipboard.as_mut().and_then(|c| c.get_text().ok()).map(|t| hash_text(&t));
    let mut last_remote: Option<[u8; 32]> = None;
    println!("[connected] {peer_name} ({})", conn.peer.addr);

    loop {
        if let Some(c) = clipboard.as_mut() {
            if let Ok(text) = c.get_text() {
                let h = hash_text(&text);
                if Some(h) != last_local && Some(h) != last_remote && !text.is_empty() {
                    if let Err(e) = conn.send(&Message::ClipText { id: msg_id(), text: text.clone() }) {
                        eprintln!("[send failed] {e}");
                        return Ok(());
                    }
                    last_local = Some(h);
                }
            }
        }

        conn.set_read_timeout(Some(RECV_TIMEOUT))?;
        match conn.recv() {
            Ok(Some(Message::ClipText { text, .. })) => {
                println!("[recv] {text}");
                let h = hash_text(&text);
                last_remote = Some(h);
                if let Some(c) = clipboard.as_mut() {
                    if let Err(e) = c.set_text(text) {
                        eprintln!("[clipboard write failed] {e}");
                    }
                }
            }
            Ok(Some(Message::Ping { .. })) => {}
            Ok(Some(other)) => println!("[msg] {other:?}"),
            Ok(None) => {
                println!("[disconnected] {peer_name}");
                return Ok(());
            }
            Err(e) if is_timeout(&e) => continue,
            Err(e) => {
                eprintln!("[recv error] {e}");
                return Ok(());
            }
        }
        thread::sleep(Duration::from_millis(50));
    }
}

fn serve(port: u16) -> io::Result<()> {
    let (id, dev_id, name) = identity();
    let listener = TcpListener::bind(("0.0.0.0", port))?;
    println!("[serve] {} port {port}; dev {}", name, dev_id.0);

    // Answer discovery probes so `yuclip discover` finds us.
    if let Ok(disc) = PeerDiscovery::bind(dev_id.clone(), &name, port) {
        thread::spawn(move || loop {
            let _ = disc.scan(Duration::from_millis(400));
        });
    }

    for stream in listener.incoming() {
        match stream {
            Ok(s) => {
                let id = id.clone();
                let name = name.clone();
                thread::spawn(move || match Conn::accept(s, &id, &name) {
                    Ok(conn) => {
                        let peer = conn.peer.name.clone();
                        if let Err(e) = session(conn, peer) {
                            eprintln!("[session error] {e}");
                        }
                    }
                    Err(e) => eprintln!("[handshake failed] {e}"),
                });
            }
            Err(e) => eprintln!("[accept error] {e}"),
        }
    }
    Ok(())
}

fn discover() -> io::Result<()> {
    let (_, dev_id, name) = identity();
    let disc = PeerDiscovery::bind(dev_id, &name, DEFAULT_PORT)?;
    println!("[discover] scanning for 1.5s ...");
    let peers = disc.scan(Duration::from_millis(1500))?;
    if peers.is_empty() {
        println!("no peers found");
    }
    for p in peers {
        println!("{}  {}  {}", p.name, p.addr, p.dev_id.0);
    }
    Ok(())
}

fn send(addr: &str, text: &str) -> io::Result<()> {
    let (id, _, name) = identity();
    let mut conn = Conn::connect(addr, &id, &name).map_err(to_io)?;
    conn.send(&Message::ClipText { id: msg_id(), text: text.to_string() }).map_err(to_io)?;
    println!("[sent] -> {addr}");
    Ok(())
}

fn watch(addr: &str) -> io::Result<()> {
    let (id, _, name) = identity();
    loop {
        println!("[watch] connecting to {addr} ...");
        match Conn::connect(addr, &id, &name) {
            Ok(conn) => {
                if let Err(e) = session(conn, addr.to_string()) {
                    eprintln!("[session error] {e}");
                }
            }
            Err(e) => eprintln!("[connect failed] {e}"),
        }
        thread::sleep(Duration::from_secs(2));
    }
}

fn to_io(e: ConnError) -> io::Error {
    io::Error::other(e.to_string())
}

#[allow(dead_code)]
fn resolve(addr: &str) -> io::Result<Vec<std::net::SocketAddr>> {
    addr.to_socket_addrs().map(|i| i.collect())
}

#[allow(dead_code)]
fn _touch(_: TcpStream, _: Instant) {}
