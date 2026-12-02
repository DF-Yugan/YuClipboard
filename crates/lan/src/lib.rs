//! LAN transport for YuClipboard: UDP discovery + TCP sessions.
//!
//! Security model (M1): encryption is mandatory (X25519 + AES-256-GCM) but the
//! peer is not yet authenticated; pairing codes land in M2. Do not treat the
//! current channel as proof of identity.

pub mod conn;
pub mod discovery;

pub use conn::{Conn, ConnError, Event, Server};
pub use discovery::{Peer, PeerDiscovery, DISCOVERY_PORT};
