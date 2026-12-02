use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use socket2::{Domain, Protocol, Socket, Type};
use yuclip_protocol::DeviceId;

pub const DISCOVERY_PORT: u16 = 53317;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Peer {
    pub dev_id: DeviceId,
    pub name: String,
    pub addr: SocketAddr,
}

#[derive(Debug, Serialize, Deserialize)]
struct Discover {
    t: String,
    dev: String,
    name: String,
    port: u16,
}

#[derive(Debug, Serialize, Deserialize)]
struct Here {
    t: String,
    dev: String,
    name: String,
    port: u16,
}

/// UDP broadcast discovery. One instance per device; M1 keeps it simple
/// (no retries, no backoff) and re-announces on demand.
pub struct PeerDiscovery {
    socket: UdpSocket,
    dev_id: DeviceId,
    name: String,
    tcp_port: u16,
}

impl PeerDiscovery {
    pub fn bind(dev_id: DeviceId, name: &str, tcp_port: u16) -> io::Result<Self> {
        let sock = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
        sock.set_reuse_address(true)?;
        sock.bind(&SocketAddr::from((Ipv4Addr::UNSPECIFIED, DISCOVERY_PORT)).into())?;
        sock.set_broadcast(true)?;
        let socket: UdpSocket = sock.into();
        socket.set_read_timeout(Some(Duration::from_millis(200)))?;
        Ok(Self { socket, dev_id, name: name.to_string(), tcp_port })
    }

    pub fn local_port(&self) -> io::Result<u16> {
        Ok(self.socket.local_addr()?.port())
    }

    fn payload(&self) -> Vec<u8> {
        serde_json::to_vec(&Discover {
            t: "discover".into(),
            dev: self.dev_id.0.clone(),
            name: self.name.clone(),
            port: self.tcp_port,
        })
        .expect("serialize discover")
    }

    fn here(&self) -> Vec<u8> {
        serde_json::to_vec(&Here {
            t: "here".into(),
            dev: self.dev_id.0.clone(),
            name: self.name.clone(),
            port: self.tcp_port,
        })
        .expect("serialize here")
    }

    /// Broadcast "discover" to 255.255.255.255 and the local /24 broadcast.
    pub fn announce(&self) -> io::Result<()> {
        let payload = self.payload();
        self.socket.send_to(&payload, SocketAddr::from((Ipv4Addr::BROADCAST, DISCOVERY_PORT)))?;
        if let Some(bcast) = subnet_broadcast() {
            let _ = self.socket.send_to(&payload, SocketAddr::new(IpAddr::V4(bcast), DISCOVERY_PORT));
        }
        Ok(())
    }

    /// Announce, then collect "here" replies for `timeout`, answering other
    /// peers' discovery probes along the way.
    pub fn scan(&self, timeout: Duration) -> io::Result<Vec<Peer>> {
        self.announce()?;
        let deadline = Instant::now() + timeout;
        let mut found: Vec<Peer> = Vec::new();
        let mut buf = [0u8; 1024];
        while Instant::now() < deadline {
            match self.socket.recv_from(&mut buf) {
                Ok((n, from)) => {
                    let Ok(v) = serde_json::from_slice::<serde_json::Value>(&buf[..n]) else { continue };
                    match v.get("t").and_then(|t| t.as_str()) {
                        Some("discover") => {
                            // Answer so the other side can see us too.
                            let _ = self.socket.send_to(&self.here(), from);
                        }
                        Some("here") => {
                            let dev = v.get("dev").and_then(|d| d.as_str()).unwrap_or_default();
                            if dev == self.dev_id.0 || found.iter().any(|p| p.dev_id.0 == dev) {
                                continue;
                            }
                            let name = v.get("name").and_then(|s| s.as_str()).unwrap_or("unknown");
                            let port = v.get("port").and_then(|p| p.as_u64()).unwrap_or(53317) as u16;
                            found.push(Peer {
                                dev_id: DeviceId(dev.to_string()),
                                name: name.to_string(),
                                addr: SocketAddr::new(from.ip(), port),
                            });
                        }
                        _ => {}
                    }
                }
                Err(ref e)
                    if e.kind() == io::ErrorKind::WouldBlock || e.kind() == io::ErrorKind::TimedOut =>
                {
                    continue
                }
                Err(e) => return Err(e),
            }
        }
        Ok(found)
    }
}

fn subnet_broadcast() -> Option<Ipv4Addr> {
    let probe = UdpSocket::bind(("0.0.0.0", 0)).ok()?;
    probe.connect(("8.8.8.8", 80)).ok()?;
    let SocketAddr::V4(local) = probe.local_addr().ok()? else { return None };
    let ip = local.ip().octets();
    Some(Ipv4Addr::new(ip[0], ip[1], ip[2], 255))
}

#[allow(dead_code)]
fn _unused(_: SocketAddrV4) {}
