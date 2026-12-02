use anyhow::{bail, Context, Result};
use base64::Engine;
use hmac::Mac;
use sha2::{Digest, Sha256};

const B64: base64::engine::general_purpose::GeneralPurpose =
    base64::engine::general_purpose::URL_SAFE_NO_PAD;

/// Enroll code: HMAC(secret, window) reduced to 6 digits, rotating every
/// 10 minutes. A fixed `CLIP_ENROLL_CODE` overrides rotation.
pub fn enroll_code(secret: &[u8], fixed: Option<&str>, now_s: i64) -> String {
    if let Some(code) = fixed {
        return code.to_string();
    }
    let window = now_s.div_euclid(600);
    let mut mac = hmac::Hmac::<Sha256>::new_from_slice(secret).expect("any key length");
    mac.update(b"enroll:");
    mac.update(window.to_string().as_bytes());
    let digest = mac.finalize().into_bytes();
    let n = u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]) % 1_000_000;
    format!("{n:06}")
}

/// Does `input` match the code for this window (previous window also accepted,
/// so a device that started typing just before the rotation still works)?
pub fn enroll_code_matches(secret: &[u8], fixed: Option<&str>, input: &str, now_s: i64) -> bool {
    let input = input.trim();
    if input.len() != 6 || !input.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    if let Some(code) = fixed {
        return input == code;
    }
    let current = enroll_code(secret, None, now_s);
    let previous = enroll_code(secret, None, now_s - 600);
    // constant-time-ish compare; the code is low entropy anyway and rate limited.
    input == current || input == previous
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

/// Byte string the client signs:
/// `METHOD "\n" path_and_query "\n" ts_ms "\n" nonce "\n" sha256hex(body)`
pub fn signing_base(method: &str, path: &str, ts: &str, nonce: &str, body: &[u8]) -> String {
    format!("{method}\n{path}\n{ts}\n{nonce}\n{}", sha256_hex(body))
}

/// Accepts base64url (no padding) as the canonical form, but tolerates padded
/// or standard-alphabet base64 from hand-written clients.
fn decode_b64(input: &str) -> Result<Vec<u8>> {
    use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
    let s = input.trim();
    B64.decode(s)
        .or_else(|_| STANDARD_NO_PAD.decode(s))
        .or_else(|_| STANDARD.decode(s))
        .context("not base64")
}

pub fn verify_ed25519(pubkey_b64: &str, message: &[u8], sig_b64: &str) -> Result<()> {
    use ed25519_dalek::{Signature, Verifier, VerifyingKey};

    let key_bytes = decode_b64(pubkey_b64).context("pubkey is not base64")?;
    let key_bytes: [u8; 32] = key_bytes
        .as_slice()
        .try_into()
        .map_err(|_| anyhow::anyhow!("pubkey must be 32 bytes"))?;
    let key = VerifyingKey::from_bytes(&key_bytes).context("invalid ed25519 public key")?;
    let sig_bytes = decode_b64(sig_b64).context("sig is not base64")?;
    let sig = Signature::from_slice(&sig_bytes).map_err(|_| anyhow::anyhow!("bad signature length"))?;
    key.verify(message, &sig).context("signature mismatch")?;
    Ok(())
}

/// Validates the `pubkey` field a device sends on enroll: base64url, 32 bytes.
pub fn parse_pubkey(pubkey_b64: &str) -> Result<String> {
    let bytes = decode_b64(pubkey_b64).context("pubkey is not base64")?;
    if bytes.len() != 32 {
        bail!("pubkey must be 32 bytes");
    }
    Ok(B64.encode(bytes))
}

pub fn check_ts(ts: &str, now_ms: i64) -> Result<()> {
    let ts: i64 = ts.trim().parse().context("X-Ts is not an integer")?;
    if (now_ms - ts).abs() > 300_000 {
        bail!("timestamp outside ±300s window");
    }
    Ok(())
}

pub fn random_id(prefix: &str, bytes: usize) -> String {
    use rand::RngCore;
    let mut buf = vec![0u8; bytes];
    rand::thread_rng().fill_bytes(&mut buf);
    format!("{prefix}{}", hex::encode(buf))
}
