use std::path::PathBuf;

use anyhow::{bail, Context};

/// Runtime configuration, read once from the environment (systemd
/// `EnvironmentFile=/etc/clip-server.env`).
pub struct Config {
    /// Address the server binds to. It must stay on loopback: nginx terminates TLS.
    pub bind: String,
    /// Path of the SQLite database.
    pub db_path: PathBuf,
    /// Secret used to derive the rotating enroll code and, later, to encrypt
    /// stored mail credentials. Never logged.
    pub clip_secret: Vec<u8>,
    /// Optional fixed enroll code; when set the code does not rotate.
    pub enroll_code: Option<String>,
    /// Optional token that gates the status page (`?token=`). Unset = public,
    /// as specified for `status.df-yugan.online`.
    pub status_token: Option<String>,
    /// DeepSeek key; the summary pipeline is disabled without it.
    pub deepseek_key: Option<String>,
    /// QQ mail account (the part before @qq.com is enough).
    pub mail_user: Option<String>,
    /// Prompt file for the summariser.
    pub prompt_path: PathBuf,
}

impl Config {
    pub fn from_env() -> anyhow::Result<Self> {
        let clip_secret = std::env::var("CLIP_SECRET").unwrap_or_default();
        if clip_secret.len() < 16 {
            bail!("CLIP_SECRET must be set (>= 16 chars)");
        }
        let clip_secret = match hex::decode(&clip_secret) {
            Ok(bytes) if bytes.len() >= 16 => bytes,
            _ => clip_secret.into_bytes(),
        };

        let enroll_code = std::env::var("CLIP_ENROLL_CODE").ok().filter(|c| !c.trim().is_empty());

        Ok(Self {
            bind: std::env::var("CLIP_BIND").unwrap_or_else(|_| "127.0.0.1:8094".into()),
            db_path: std::env::var("CLIP_DB")
                .map(PathBuf::from)
                .unwrap_or_else(|_| PathBuf::from("/var/lib/clip-server/state.db")),
            clip_secret,
            enroll_code,
            status_token: std::env::var("CLIP_STATUS_TOKEN").ok().filter(|t| !t.is_empty()),
            deepseek_key: std::env::var("DEEPSEEK_API_KEY").ok().filter(|k| !k.trim().is_empty()),
            mail_user: std::env::var("MAIL_USER").ok().filter(|u| !u.trim().is_empty()),
            prompt_path: std::env::var("CLIP_PROMPT")
                .map(PathBuf::from)
                .unwrap_or_else(|_| PathBuf::from("/opt/clip-server/prompts/summarize.txt")),
        })
    }

    pub fn prompt(&self) -> anyhow::Result<String> {
        std::fs::read_to_string(&self.prompt_path)
            .with_context(|| format!("reading prompt {}", self.prompt_path.display()))
    }
}
