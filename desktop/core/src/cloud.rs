//! Cloud relay client: enrollment, signed HTTP calls and the WebSocket
//! signature. The transport loop lives in the app crate; this module only
//! builds and signs requests so Android and Windows can share the format.

use std::time::{SystemTime, UNIX_EPOCH};
use std::sync::Arc;

use anyhow::{anyhow, bail, Context, Result};
use base64::Engine;
use ed25519_dalek::{Signer, SigningKey};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

pub const API_BASE: &str = "https://api.df-yugan.online";
pub const RELAY_BASE: &str = "wss://relay.df-yugan.online";
pub const STATUS_URL: &str = "https://status.df-yugan.online";

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    hex::encode(h.finalize())
}

/// The bytes each request signs: method, path, timestamp, nonce, body hash.
pub fn signing_base(method: &str, path: &str, ts: i64, nonce: &str, body: &[u8]) -> String {
    format!(
        "{method}\n{path}\n{ts}\n{nonce}\n{}",
        sha256_hex(body)
    )
}

/// Random single-use nonce (base64url, 16 bytes).
pub fn nonce() -> String {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use rand::RngCore;
    let mut buf = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut buf);
    URL_SAFE_NO_PAD.encode(buf)
}

/// A freshly generated device keypair: (secret hex, public base64url).
pub fn generate_key() -> (String, String) {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use rand::RngCore;
    let mut seed = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut seed);
    let key = SigningKey::from_bytes(&seed);
    (
        hex::encode(seed),
        URL_SAFE_NO_PAD.encode(key.verifying_key().to_bytes()),
    )
}

/// Public key for a stored secret; `None` when the secret is malformed.
pub fn pubkey_of(secret_hex: &str) -> Option<String> {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let seed: [u8; 32] = hex::decode(secret_hex).ok()?.try_into().ok()?;
    let key = SigningKey::from_bytes(&seed);
    Some(URL_SAFE_NO_PAD.encode(key.verifying_key().to_bytes()))
}

pub struct CloudClient {
    pub base: String,
    pub device: String,
    key: SigningKey,
    agent: ureq::Agent,
}

impl CloudClient {
    pub fn new(device: &str, secret_hex: &str) -> Result<Self> {
        let seed: [u8; 32] = hex::decode(secret_hex)
            .context("设备密钥不是十六进制")?
            .try_into()
            .map_err(|_| anyhow!("设备密钥长度不对"))?;
        let tls = ureq::native_tls::TlsConnector::new().context("初始化系统 TLS 失败")?;
        let agent = ureq::AgentBuilder::new()
            .tls_connector(Arc::new(tls))
            .timeout_connect(std::time::Duration::from_secs(6))
            .timeout(std::time::Duration::from_secs(12))
            .build();
        Ok(Self {
            base: API_BASE.to_string(),
            device: device.to_string(),
            key: SigningKey::from_bytes(&seed),
            agent,
        })
    }

    /// Signature headers for one request; the body slice must be byte-identical
    /// to what is sent.
    fn headers(&self, method: &str, path: &str, body: &[u8]) -> Vec<(String, String)> {
        let ts = now_ms();
        let nonce = nonce();
        let base = signing_base(method, path, ts, &nonce, body);
        let sig = self.key.sign(base.as_bytes());
        use base64::engine::general_purpose::STANDARD;
        vec![
            ("X-Device".into(), self.device.clone()),
            ("X-Ts".into(), ts.to_string()),
            ("X-Nonce".into(), nonce),
            ("X-Sig".into(), STANDARD.encode(sig.to_bytes())),
        ]
    }

    pub fn enroll(&self, code: &str, name: &str, platform: &str) -> Result<String> {
        let pubkey = {
            use base64::engine::general_purpose::URL_SAFE_NO_PAD;
            URL_SAFE_NO_PAD.encode(self.key.verifying_key().to_bytes())
        };
        let body = json!({"pubkey": pubkey, "platform": platform, "name": name});
        let resp = self
            .agent
            .post(&format!("{}/v1/enroll", self.base))
            .set("X-Enroll-Code", code)
            .send_json(body)
            .map_err(map_err)
            .context("绑定失败")?;
        let v: Value = resp.into_json().context("服务器返回了非 JSON")?;
        let device = v["data"]["device"]
            .as_str()
            .ok_or_else(|| anyhow!("服务器没有返回设备号"))?;
        Ok(device.to_string())
    }

    /// Signed call; returns the `data` object or the server's error message.
    pub fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value> {
        let bytes = body
            .map(|b| serde_json::to_vec(b).unwrap_or_default())
            .unwrap_or_default();
        let url = format!("{}{}", self.base, path);
        let mut req = match method {
            "POST" => self.agent.post(&url).set("Content-Type", "application/json"),
            _ => self.agent.get(&url),
        };
        for (k, v) in self.headers(method, path, &bytes) {
            req = req.set(&k, &v);
        }
        let resp = if method == "POST" {
            req.send_bytes(&bytes)
        } else {
            req.call()
        }
        .map_err(map_err)?;
        let v: Value = resp.into_json().context("服务器返回了非 JSON")?;
        if v["ok"].as_bool() == Some(true) {
            Ok(v["data"].clone())
        } else {
            bail!(
                "{}",
                v["error"]["message"].as_str().unwrap_or("服务器返回了错误")
            )
        }
    }

    pub fn ping(&self) -> Result<Value> {
        self.call("GET", "/v1/ping", None)
    }

    pub fn history(&self, before: Option<i64>, limit: usize) -> Result<Value> {
        let path = match before {
            Some(id) => format!("/v1/history?before={id}&limit={limit}"),
            None => format!("/v1/history?limit={limit}"),
        };
        self.call("GET", &path, None)
    }

    pub fn clear_history(&self) -> Result<Value> {
        self.call("POST", "/v1/history/clear", None)
    }

    pub fn settings(&self) -> Result<Value> {
        self.call("GET", "/v1/settings", None)
    }

    pub fn set_settings(&self, body: &Value) -> Result<Value> {
        self.call("POST", "/v1/settings", Some(body))
    }

    pub fn devices(&self) -> Result<Value> {
        self.call("GET", "/v1/devices", None)
    }

    pub fn mail_test(&self, user: &str, pass: &str) -> Result<Value> {
        self.call("POST", "/v1/mail/test", Some(&json!({"user": user, "pass": pass})))
    }

    pub fn put_snippet_envelope(
        &self,
        recipient: &str,
        sender_peer: &str,
        nonce: &str,
        ciphertext: &str,
    ) -> Result<Value> {
        self.call(
            "POST",
            "/v1/snippet-envelopes",
            Some(&json!({
                "recipient": recipient,
                "sender_peer": sender_peer,
                "nonce": nonce,
                "ciphertext": ciphertext,
            })),
        )
    }

    pub fn snippet_envelopes(&self, recipient: &str) -> Result<Value> {
        self.call(
            "GET",
            &format!("/v1/snippet-envelopes?recipient={recipient}"),
            None,
        )
    }

    /// Handshake frame for the relay WebSocket (signed over `GET /ws`).
    pub fn ws_auth(&self) -> Value {
        let ts = now_ms();
        let nonce = nonce();
        let base = signing_base("GET", "/ws", ts, &nonce, b"");
        let sig = self.key.sign(base.as_bytes());
        use base64::engine::general_purpose::STANDARD;
        json!({
            "t": "auth",
            "device": self.device,
            "ts": ts.to_string(),
            "nonce": nonce,
            "sig": STANDARD.encode(sig.to_bytes()),
        })
    }
}

fn map_err(e: ureq::Error) -> anyhow::Error {
    match e {
        ureq::Error::Status(code, resp) => {
            let text = resp.into_string().unwrap_or_default();
            if let Ok(v) = serde_json::from_str::<Value>(&text) {
                if let Some(msg) = v["error"]["message"].as_str() {
                    return anyhow!("{msg}（HTTP {code}）");
                }
            }
            anyhow!("服务器返回 HTTP {code}")
        }
        ureq::Error::Transport(t) => anyhow!("网络错误：{}", t.kind()),
    }
}
