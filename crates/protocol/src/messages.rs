use serde::{Deserialize, Serialize};

/// Bumped on any breaking wire change.
pub const PROTOCOL_VERSION: u8 = 0;

/// Stable per-install id (UUID string on the client side).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DeviceId(pub String);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Hello {
    pub v: u8,
    pub dev_id: DeviceId,
    pub name: String,
    /// base64(X25519 public key)
    pub pub_key: String,
    /// base64(16 random bytes), binds this handshake
    pub nonce: String,
    #[serde(default)]
    pub caps: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Message {
    Hello(Hello),
    ClipText {
        id: String,
        text: String,
    },
    Ping {
        ts: u64,
    },
    Pong {
        ts: u64,
    },
    TransferUnavailable {
        reason: String,
        item_id: String,
    },
    OtpCode {
        code: String,
        app: String,
    },
    NotifyPush {
        app: String,
        title: String,
        body: String,
        category: String,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum MessageError {
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("message too large: {0} bytes")]
    TooLarge(usize),
    #[error("unsupported protocol version {0}")]
    UnsupportedVersion(u8),
}

impl Message {
    pub fn encode(&self) -> Result<Vec<u8>, MessageError> {
        let bytes = serde_json::to_vec(self)?;
        if bytes.len() > super::frame::MAX_FRAME {
            return Err(MessageError::TooLarge(bytes.len()));
        }
        Ok(bytes)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, MessageError> {
        let msg: Message = serde_json::from_slice(bytes)?;
        if let Message::Hello(h) = &msg {
            if h.v != PROTOCOL_VERSION {
                return Err(MessageError::UnsupportedVersion(h.v));
            }
        }
        Ok(msg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hello() -> Hello {
        Hello {
            v: PROTOCOL_VERSION,
            dev_id: DeviceId("dev-1".into()),
            name: "PC".into(),
            pub_key: "AAAA".into(),
            nonce: "BBBB".into(),
            caps: vec!["clip.text".into()],
        }
    }

    #[test]
    fn hello_roundtrip() {
        let msg = Message::Hello(hello());
        let bytes = msg.encode().unwrap();
        assert_eq!(Message::decode(&bytes).unwrap(), msg);
    }

    #[test]
    fn tagged_json_shape() {
        let msg = Message::ClipText { id: "1".into(), text: "hi".into() };
        let v: serde_json::Value = serde_json::from_slice(&msg.encode().unwrap()).unwrap();
        assert_eq!(v["t"], "clip_text");
        assert_eq!(v["text"], "hi");
    }

    #[test]
    fn rejects_bad_version() {
        let mut h = hello();
        h.v = 9;
        let bytes = serde_json::to_vec(&Message::Hello(h)).unwrap();
        assert!(matches!(Message::decode(&bytes), Err(MessageError::UnsupportedVersion(9))));
    }
}
