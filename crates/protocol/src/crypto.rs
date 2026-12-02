use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use hkdf::Hkdf;
use sha2::{Digest, Sha256};
use x25519_dalek::{PublicKey, StaticSecret};

const INFO_SEND_INITIATOR: &[u8] = b"yuclipboard/v0 i2r";
const INFO_SEND_RESPONDER: &[u8] = b"yuclipboard/v0 r2i";

#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error("key agreement failed")]
    KeyAgreement,
    #[error("aead: {0}")]
    Aead(String),
    #[error("counter exhausted")]
    CounterExhausted,
}

/// X25519 identity used for pairing.
#[derive(Clone)]
pub struct CryptoIdentity {
    secret: StaticSecret,
    public: PublicKey,
}

impl CryptoIdentity {
    pub fn generate() -> Self {
        let secret = StaticSecret::random_from_rng(rand::rngs::OsRng);
        let public = PublicKey::from(&secret);
        Self { secret, public }
    }

    pub fn from_secret(secret: StaticSecret) -> Self {
        let public = PublicKey::from(&secret);
        Self { secret, public }
    }

    pub fn public(&self) -> PublicKey {
        self.public
    }

    pub fn public_b64(&self) -> String {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD.encode(self.public.as_bytes())
    }
}

struct AeadKey {
    cipher: Aes256Gcm,
    counter: u64,
}

impl AeadKey {
    fn new(key: [u8; 32]) -> Self {
        Self { cipher: Aes256Gcm::new_from_slice(&key).expect("32-byte key"), counter: 0 }
    }

    fn nonce(&self) -> [u8; 12] {
        let mut n = [0u8; 12];
        n[4..].copy_from_slice(&self.counter.to_be_bytes());
        n
    }

    fn seal(&mut self, plaintext: &[u8]) -> Result<Vec<u8>, SessionError> {
        let n = self.nonce();
        let nonce = Nonce::from_slice(&n);
        let out = self
            .cipher
            .encrypt(nonce, Payload { msg: plaintext, aad: &[] })
            .map_err(|e| SessionError::Aead(e.to_string()))?;
        self.counter = self.counter.checked_add(1).ok_or(SessionError::CounterExhausted)?;
        Ok(out)
    }

    fn open(&mut self, ciphertext: &[u8]) -> Result<Vec<u8>, SessionError> {
        let n = self.nonce();
        let nonce = Nonce::from_slice(&n);
        let out = self
            .cipher
            .decrypt(nonce, Payload { msg: ciphertext, aad: &[] })
            .map_err(|e| SessionError::Aead(e.to_string()))?;
        self.counter = self.counter.checked_add(1).ok_or(SessionError::CounterExhausted)?;
        Ok(out)
    }
}

/// Post-handshake record layer. One `Session` per TCP connection.
pub struct Session {
    send: AeadKey,
    recv: AeadKey,
}

impl Session {
    /// Derive directional keys from an X25519 shared secret.
    ///
    /// `transcript` should contain both hello payloads (as sent on the wire) so
    /// that a tampered/replayed handshake produces different keys.
    pub fn derive(
        identity: &CryptoIdentity,
        remote_pub: &PublicKey,
        is_initiator: bool,
        transcript: &[u8],
    ) -> Result<Self, SessionError> {
        let shared = identity.secret.diffie_hellman(remote_pub);
        if shared.was_contributory() == false {
            return Err(SessionError::KeyAgreement);
        }
        let salt = Sha256::digest(transcript);
        let hk = Hkdf::<Sha256>::new(Some(&salt), shared.as_bytes());
        let mut initiator_key = [0u8; 32];
        let mut responder_key = [0u8; 32];
        hk.expand(INFO_SEND_INITIATOR, &mut initiator_key).map_err(|_| SessionError::KeyAgreement)?;
        hk.expand(INFO_SEND_RESPONDER, &mut responder_key).map_err(|_| SessionError::KeyAgreement)?;
        let (send_key, recv_key) = if is_initiator {
            (initiator_key, responder_key)
        } else {
            (responder_key, initiator_key)
        };
        Ok(Self { send: AeadKey::new(send_key), recv: AeadKey::new(recv_key) })
    }

    pub fn seal(&mut self, plaintext: &[u8]) -> Result<Vec<u8>, SessionError> {
        self.send.seal(plaintext)
    }

    pub fn open(&mut self, ciphertext: &[u8]) -> Result<Vec<u8>, SessionError> {
        self.recv.open(ciphertext)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use x25519_dalek::StaticSecret;

    fn pair() -> (CryptoIdentity, CryptoIdentity) {
        let a = CryptoIdentity::from_secret(StaticSecret::from([7u8; 32]));
        let b = CryptoIdentity::from_secret(StaticSecret::from([9u8; 32]));
        (a, b)
    }

    #[test]
    fn both_sides_agree() {
        let (a, b) = pair();
        let transcript = b"hello-a|hello-b";
        let mut sa = Session::derive(&a, &b.public(), true, transcript).unwrap();
        let mut sb = Session::derive(&b, &a.public(), false, transcript).unwrap();

        let ct = sa.seal(b"ping").unwrap();
        assert_eq!(sb.open(&ct).unwrap(), b"ping");
        let ct2 = sb.seal(b"pong").unwrap();
        assert_eq!(sa.open(&ct2).unwrap(), b"pong");
    }

    #[test]
    fn tampered_ciphertext_fails() {
        let (a, b) = pair();
        let t = b"t";
        let mut sa = Session::derive(&a, &b.public(), true, t).unwrap();
        let mut sb = Session::derive(&b, &a.public(), false, t).unwrap();
        let mut ct = sa.seal(b"secret").unwrap();
        ct[0] ^= 1;
        assert!(sb.open(&ct).is_err());
    }

    #[test]
    fn different_transcript_yields_different_keys() {
        let (a, b) = pair();
        let mut sa = Session::derive(&a, &b.public(), true, b"t1").unwrap();
        let mut sb = Session::derive(&b, &a.public(), false, b"t2").unwrap();
        let ct = sa.seal(b"x").unwrap();
        assert!(sb.open(&ct).is_err());
    }

    #[test]
    fn counter_reuse_rejected() {
        let (a, b) = pair();
        let mut sa = Session::derive(&a, &b.public(), true, b"t").unwrap();
        let mut sb = Session::derive(&b, &a.public(), false, b"t").unwrap();
        let ct = sa.seal(b"one").unwrap();
        assert_eq!(sb.open(&ct).unwrap(), b"one");
        // replaying the same ciphertext must fail: nonce already advanced
        assert!(sb.open(&ct).is_err());
    }
}
