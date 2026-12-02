//! QQ Mail IMAP IDLE watcher.
//!
//! One blocking thread: TLS to imap.qq.com:993, IDLE, and on every new mail
//! build a notification. The processor callback is supplied by main so this
//! module stays free of delivery logic.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use tracing::{info, warn};

use crate::store::Store;

pub const IMAP_HOST: &str = "imap.qq.com:993";

pub struct MailCfg {
    pub user: String,
    pub pass: String,
    /// A callback that receives (subject, from, text).
    pub process: Arc<dyn Fn(&str, &str, &str) + Send + Sync>,
}

/// Cheap heuristic to drop obviously non-notification mail.
fn interesting(subject: &str) -> bool {
    let s = subject.trim();
    if s.is_empty() {
        return false;
    }
    // Skip replies to our own outgoing mails and obvious newsletters.
    !(s.starts_with("Re:") && s.contains("syncboard"))
}

pub(crate) struct Conn {
    tls: StreamOwned<ClientConnection, TcpStream>,
    tag: u32,
}

impl Conn {
    fn connect(verify: bool) -> Result<Self> {
        let mut roots = RootCertStore::empty();
        if verify {
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        }
        let cfg = ClientConfig::builder()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let name = ServerName::try_from(IMAP_HOST.split(':').next().unwrap_or(IMAP_HOST))
            .map_err(|e| anyhow!("imap server name: {e}"))?;
        let conn = ClientConnection::new(Arc::new(cfg), name).context("tls client")?;
        let sock = TcpStream::connect(IMAP_HOST).context("connect imap")?;
        sock.set_read_timeout(Some(Duration::from_secs(300)))?;
        sock.set_write_timeout(Some(Duration::from_secs(30)))?;
        let mut s = StreamOwned::new(conn, sock);
        let mut greeting = String::new();
        BufRead::read_line(&mut s, &mut greeting)?;
        if !greeting.starts_with("* OK") {
            bail!("bad greeting: {}", head(&greeting));
        }
        Ok(Self { tls: s, tag: 0 })
    }

    fn read(&mut self) -> Result<String> {
        let mut line = String::new();
        if BufRead::read_line(&mut self.tls, &mut line)? == 0 {
            bail!("imap connection closed");
        }
        Ok(line)
    }

    fn cmd(&mut self, body: &str) -> Result<Vec<String>> {
        self.tag += 1;
        let tag = format!("A{:04}", self.tag);
        write!(self.tls, "{tag} {body}\r\n")?;
        self.tls.flush()?;
        let mut lines = Vec::new();
        loop {
            let line = self.read()?;
            lines.push(line.clone());
            if line.starts_with(&tag) {
                if !(line.contains(" OK") || line.contains(" ok")) {
                    bail!("imap error: {}", head(&line));
                }
                return Ok(lines);
            }
        }
    }

    /// Fetch raw message bodies for a set of UIDs.
    fn fetch(&mut self, uid: &str) -> Result<Option<Vec<u8>>> {
        self.tag += 1;
        let tag = format!("A{:04}", self.tag);
        write!(self.tls, "{tag} UID FETCH {uid} (BODY.PEEK[])\r\n")?;
        self.tls.flush()?;
        let mut body: Option<Vec<u8>> = None;
        loop {
            let line = self.read()?;
            if line.starts_with(&tag) {
                return Ok(body);
            }
            if let Some(rest) = line.split_once('{') {
                let n: usize = rest
                    .1
                    .trim_end_matches(['}', '\r', '\n'])
                    .parse()
                    .unwrap_or(0);
                if n > 0 {
                    let mut buf = vec![0u8; n];
                    self.tls.read_exact(&mut buf)?;
                    body = Some(buf);
                    // consume trailing ")\r\n" that follows the literal
                    let _ = self.read();
                }
            }
        }
    }

    /// Marks one message seen, so a reconnect does not process it again.
    fn mark_seen(&mut self, uid: &str) -> Result<()> {
        self.cmd(&format!("UID STORE {uid} +FLAGS (\\Seen)"))?;
        Ok(())
    }

    fn uids(&mut self, search: &str) -> Result<Vec<String>> {
        let lines = self.cmd(&format!("UID SEARCH {search}"))?;
        let mut out = Vec::new();
        for line in lines {
            if let Some(rest) = line.strip_prefix("* SEARCH") {
                for part in rest.split_whitespace() {
                    if part.chars().all(|c| c.is_ascii_digit()) {
                        out.push(part.to_string());
                    }
                }
            }
        }
        Ok(out)
    }
}

impl Read for Conn {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.tls.read(buf)
    }
}

trait ReadLine {
    fn read_line(&mut self) -> Result<String>;
}

impl ReadLine for StreamOwned<ClientConnection, TcpStream> {
    fn read_line(&mut self) -> Result<String> {
        let mut line = String::new();
        let mut buf = BufReader::new(&mut *self);
        buf.read_line(&mut line)?;
        if line.is_empty() {
            bail!("imap connection closed");
        }
        Ok(line)
    }
}

fn head(s: &str) -> &str {
    s.get(..120).unwrap_or(s)
}

fn decode(h: &str) -> String {
    let b = h.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'=' && i + 2 < b.len() {
            let hex = &h[i + 1..i + 3];
            if let Ok(v) = u8::from_str_radix(hex, 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

/// Extract subject/from/plain text from a raw RFC822 message.
fn parse(raw: &[u8]) -> (String, String, String) {
    let parsed = mail_parser::MessageParser::default().parse(raw);
    let Some(m) = parsed else {
        return (String::new(), String::new(), String::new());
    };
    let subject = m.subject().map(|s| s.to_string()).unwrap_or_default();
    let from = m
        .from()
        .and_then(|a| a.first())
        .map(|a| {
            a.name()
                .map(|n| n.to_string())
                .filter(|n| !n.is_empty())
                .or_else(|| a.address().map(|s| s.to_string()))
                .unwrap_or_default()
        })
        .unwrap_or_default();
    let mut text = m
        .body_text(0)
        .map(|s| s.to_string())
        .unwrap_or_default();
    if text.trim().is_empty() {
        if let Some(html) = m.body_html(0) {
            let t = html.replace('<', " <");
            text = t
                .split('<')
                .filter(|s| !s.trim_start().starts_with('/'))
                .filter(|s| {
                    !(s.starts_with("style") || s.starts_with("head") || s.starts_with('!'))
                })
                .collect::<Vec<_>>()
                .join(" ");
        }
    }
    (subject, from, text.trim().to_string())
}

pub(crate) fn new_conn() -> Result<Conn> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    Conn::connect(true)
}

pub(crate) fn login(conn: &mut Conn, user: &str, pass: &str) -> Result<()> {
    conn.cmd(&format!(
        "LOGIN \"{}\" \"{}\"",
        user.replace('"', ""),
        pass.replace('"', "")
    ))
    .context("imap login")?;
    Ok(())
}

/// Runs forever: connects, processes unseen mail, then IDLEs for new mail.
pub fn run(store: Arc<Store>, processor: Arc<dyn Fn(&str, &str, &str) + Send + Sync>, read_pass: impl Fn() -> String + Send) {
    let mut backoff = 5u64;
    loop {
        let enabled = store
            .setting("mail_enabled")
            .ok()
            .flatten()
            .map(|v| v == "1")
            .unwrap_or(false);
        if !enabled {
            std::thread::sleep(Duration::from_secs(30));
            continue;
        }
        let user = store
            .setting("mail_user")
            .ok()
            .flatten()
            .filter(|v| !v.is_empty())
            .or_else(|| std::env::var("MAIL_USER").ok().filter(|v| !v.is_empty()))
            .unwrap_or_default();
        let pass = read_pass();
        if user.is_empty() || pass.is_empty() {
            warn!("mail enabled but account / auth code missing");
            std::thread::sleep(Duration::from_secs(60));
            continue;
        }
        // First run after enable: existing unread mail is history, not news. Mark it seen
        // and never push it (the phone would otherwise wake to a year of newsletters).
        let baseline = store
            .setting("mail_baseline")
            .ok()
            .flatten()
            .map(|v| v != "1")
            .unwrap_or(true);
        if baseline {
            match baseline_pass(&user, &pass) {
                Ok(n) => {
                    let _ = store.set_setting("mail_baseline", "1");
                    info!(mails = n, "mail baseline recorded, older unread mail skipped");
                    continue;
                }
                Err(e) => {
                    warn!("imap baseline: {e:#}");
                    std::thread::sleep(Duration::from_secs(backoff));
                    backoff = (backoff * 2).min(60);
                    continue;
                }
            }
        }
        match session(&processor, &user, &pass) {
            Ok(()) => backoff = 5,
            Err(e) => {
                warn!("imap: {e:#}");
                std::thread::sleep(Duration::from_secs(backoff));
                backoff = (backoff * 2).min(60);
            }
        }
    }
}

/// Marks every currently-unread message seen, without pushing anything. Returns how
/// many were skipped (mostly nothing for a mailbox that is kept read).
fn baseline_pass(user: &str, pass: &str) -> Result<usize> {
    let mut conn = new_conn()?;
    login(&mut conn, user, pass)?;
    let _ = conn.cmd("SELECT \"INBOX\"");
    let mut n = 0;
    for _ in 0..20 {
        let uids = conn.uids("UNSEEN")?;
        if uids.is_empty() {
            break;
        }
        for uid in uids.iter().take(50) {
            conn.mark_seen(uid)?;
            n += 1;
        }
    }
    let _ = conn.cmd("LOGOUT");
    Ok(n)
}

fn session(
    processor: &Arc<dyn Fn(&str, &str, &str) + Send + Sync>,
    user: &str,
    pass: &str,
) -> Result<()> {
    let mut conn = new_conn()?;
    login(&mut conn, user, pass)?;
    let _ = conn.cmd("SELECT \"INBOX\"");
    info!("imap connected for {user}");
    loop {
        // Pull anything unseen first (also covers mail that arrived while down).
        let uids = conn.uids("UNSEEN")?;
        let mut count = 0;
        for uid in uids.iter().take(20) {
            if let Some(raw) = conn.fetch(uid)? {
                let (subject, from, text) = parse(&raw);
                if interesting(&subject) {
                    processor(&subject, &from, &text);
                    count += 1;
                }
            }
            let _ = conn.mark_seen(uid);
        }
        if count > 0 {
            info!("imap processed {count} mail(s)");
        }
        idle(&mut conn)?;
    }
}

/// Enters IDLE and waits for a new-mail notification, then exits IDLE.
fn idle(conn: &mut Conn) -> Result<()> {
    conn.tag += 1;
    let tag = format!("A{:04}", conn.tag);
    write!(conn.tls, "{tag} IDLE\r\n")?;
    conn.tls.flush()?;
    let mut line = conn.read()?;
    if !line.starts_with('+') {
        bail!("idle refused: {}", head(&line));
    }
    info!("imap idle");
    // Stay in IDLE until the server reports new mail, or 25 min elapse.
    let started = std::time::Instant::now();
    let mut new_mail = false;
    while !new_mail && started.elapsed() < Duration::from_secs(25 * 60) {
        match conn.read() {
            Ok(l) => {
                line = l;
                if line.contains(" EXISTS") || line.contains(" RECENT") {
                    new_mail = true;
                }
            }
            Err(e) => {
                warn!("imap idle read: {e}");
                break;
            }
        }
    }
    write!(conn.tls, "DONE\r\n")?;
    conn.tls.flush()?;
    // Drain the tag line.
    loop {
        let l = conn.read()?;
        if l.starts_with(&tag) {
            break;
        }
    }
    Ok(())
}
