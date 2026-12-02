//! YuClipboard wire protocol (v0).
//!
//! Frame layout on the wire: `u32 big-endian length | payload`.
//! During the handshake the payload is plaintext JSON; after `hello` both sides
//! switch to AES-256-GCM records with a per-direction counter nonce.

pub mod crypto;
pub mod frame;
pub mod messages;

pub use crypto::{CryptoIdentity, Session, SessionError};
pub use frame::{read_frame, write_frame, FrameError, MAX_FRAME};
pub use messages::{DeviceId, Hello, Message, MessageError, PROTOCOL_VERSION};
