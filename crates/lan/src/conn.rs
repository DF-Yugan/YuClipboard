use std::io::BufReader;
use std::net::{SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use base64::Engine as _;
use x25519_dalek::PublicKey;
use yuclip_protocol::{
    read_frame, write_frame, CryptoIdentity, DeviceId, FrameError, Hello, Message, MessageError,
    Session, SessionError, PROTOCOL_VERSION,
};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const CAPS: &[&str] = &["clip.text", "otp.code", "notify.push"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Peer {
    pub dev_id: DeviceId,
    pub name: String,
    pub addr: SocketAddr,
}

#[derive(Debug, thiserror::Error)]
pub enum ConnError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("frame: {0}")]
    Frame(#[from] FrameError),
    #[error("message: {0}")]
    Message(#[from] MessageError),
    #[error("crypto: {0}")]
    Crypto(#[from] SessionError),
    #[error("peer closed before handshake")]
    Closed,
    #[error("expected hello, got another message")]
    ExpectedHello,
    #[error("bad public key")]
    BadPublicKey,
}

/// An established, encrypted session with one peer.
pub struct Conn {
    pub peer: Peer,
    identity: CryptoIdentity,
    session: Session,
    reader: BufReader<TcpStream>,
    writer: TcpStream,
}

impl Conn {
    fn hello(identity: &CryptoIdentity, name: &str) -> Hello {
        let mut nonce = [0u8; 16];
        use rand::RngCore;
        rand::rngs::OsRng.fill_bytes(&mut nonce);
        Hello {
            v: PROTOCOL_VERSION,
            dev_id: DeviceId(identity_short_id(identity)),
            name: name.to_string(),
            pub_key: identity.public_b64(),
            nonce: base64::engine::general_purpose::STANDARD.encode(nonce),
            caps: CAPS.iter().map(|s| s.to_string()).collect(),
        }
    }

    pub fn connect<A: ToSocketAddrs>(
        addr: A,
        identity: &CryptoIdentity,
        name: &str,
    ) -> Result<Self, ConnError> {
        let stream = TcpStream::connect(addr)?;
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
        let mut writer = stream.try_clone()?;
        let mut reader = BufReader::new(stream.try_clone()?);

        let mine = Self::hello(identity, name);
        let my_bytes = Message::Hello(mine.clone()).encode()?;
        write_frame(&mut writer, &my_bytes)?;

        let their_bytes = read_frame(&mut reader)?.ok_or(ConnError::Closed)?;
        let Message::Hello(theirs) = Message::decode(&their_bytes)? else {
            return Err(ConnError::ExpectedHello);
        };

        let mut transcript = Vec::with_capacity(my_bytes.len() + their_bytes.len());
        transcript.extend_from_slice(&my_bytes);
        transcript.extend_from_slice(&their_bytes);
        let remote_pub = parse_pub_key(&theirs.pub_key)?;
        let session = Session::derive(identity, &remote_pub, true, &transcript)?;

        stream.set_read_timeout(None)?;
        Ok(Self {
            peer: Peer { dev_id: theirs.dev_id, name: theirs.name, addr: stream.peer_addr()? },
            identity: identity.clone(),
            session,
            reader,
            writer,
        })
    }

    pub fn accept(stream: TcpStream, identity: &CryptoIdentity, name: &str) -> Result<Self, ConnError> {
        // Windows inherits the listener's non-blocking flag on accept().
        stream.set_nonblocking(false)?;
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
        let mut writer = stream.try_clone()?;
        let mut reader = BufReader::new(stream.try_clone()?);

        let their_bytes = read_frame(&mut reader)?.ok_or(ConnError::Closed)?;
        let Message::Hello(theirs) = Message::decode(&their_bytes)? else {
            return Err(ConnError::ExpectedHello);
        };
        let mine = Self::hello(identity, name);
        let my_bytes = Message::Hello(mine).encode()?;
        write_frame(&mut writer, &my_bytes)?;

        let mut transcript = Vec::with_capacity(my_bytes.len() + their_bytes.len());
        transcript.extend_from_slice(&their_bytes);
        transcript.extend_from_slice(&my_bytes);
        let remote_pub = parse_pub_key(&theirs.pub_key)?;
        let session = Session::derive(identity, &remote_pub, false, &transcript)?;

        stream.set_read_timeout(None)?;
        Ok(Self {
            peer: Peer { dev_id: theirs.dev_id, name: theirs.name, addr: stream.peer_addr()? },
            identity: identity.clone(),
            session,
            reader,
            writer,
        })
    }

    pub fn send(&mut self, msg: &Message) -> Result<(), ConnError> {
        let bytes = msg.encode()?;
        let ct = self.session.seal(&bytes)?;
        write_frame(&mut self.writer, &ct)?;
        Ok(())
    }

    pub fn recv(&mut self) -> Result<Option<Message>, ConnError> {
        let Some(ct) = read_frame(&mut self.reader)? else {
            return Ok(None);
        };
        let pt = self.session.open(&ct)?;
        Ok(Some(Message::decode(&pt)?))
    }

    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> std::io::Result<()> {
        self.reader.get_ref().set_read_timeout(timeout)
    }
}

fn identity_short_id(identity: &CryptoIdentity) -> String {
    let pk = identity.public();
    let bytes = pk.as_bytes();
    bytes[..8].iter().map(|b| format!("{b:02x}")).collect()
}

fn parse_pub_key(b64: &str) -> Result<PublicKey, ConnError> {
    let raw = base64::engine::general_purpose::STANDARD
        .decode(b64)
        .map_err(|_| ConnError::BadPublicKey)?;
    let arr: [u8; 32] = raw.try_into().map_err(|_| ConnError::BadPublicKey)?;
    Ok(PublicKey::from(arr))
}

#[derive(Debug)]
pub enum Event {
    Connected(Peer),
    Message(Peer, Message),
    Disconnected(Peer, String),
}

/// Accept loop; spawn one thread per inbound connection.
pub struct Server {
    listener: TcpListener,
}

impl Server {
    pub fn bind(port: u16) -> std::io::Result<Self> {
        let listener = TcpListener::bind(("0.0.0.0", port))?;
        Ok(Self { listener })
    }

    pub fn local_addr(&self) -> std::io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    /// Blocks until `stop` is set. Events are pushed to `tx`.
    pub fn run(
        self,
        identity: CryptoIdentity,
        name: String,
        tx: Sender<Event>,
        stop: Arc<AtomicBool>,
    ) {
        self.listener.set_nonblocking(true).expect("set_nonblocking");
        while !stop.load(Ordering::Relaxed) {
            match self.listener.accept() {
                Ok((stream, _)) => {
                    let identity = identity.clone();
                    let name = name.clone();
                    let tx = tx.clone();
                    thread::spawn(move || {
                        let conn = match Conn::accept(stream, &identity, &name) {
                            Ok(c) => c,
                            Err(e) => {
                                let _ = tx.send(Event::Disconnected(
                                    Peer { dev_id: DeviceId(String::new()), name: String::new(), addr: "0.0.0.0:0".parse().unwrap() },
                                    format!("handshake: {e}"),
                                ));
                                return;
                            }
                        };
                        let peer = conn.peer.clone();
                        let _ = tx.send(Event::Connected(peer.clone()));
                        let mut conn = conn;
                        loop {
                            match conn.recv() {
                                Ok(Some(msg)) => {
                                    let _ = tx.send(Event::Message(peer.clone(), msg));
                                }
                                Ok(None) => {
                                    let _ = tx.send(Event::Disconnected(peer, "eof".into()));
                                    break;
                                }
                                Err(e) => {
                                    let _ = tx.send(Event::Disconnected(peer, e.to_string()));
                                    break;
                                }
                            }
                        }
                    });
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(100));
                }
                Err(e) => {
                    eprintln!("accept error: {e}");
                    thread::sleep(Duration::from_millis(200));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn localhost_roundtrip() {
        let identity = CryptoIdentity::generate();
        let server = Server::bind(0).unwrap();
        let port = server.local_addr().unwrap().port();
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let server_stop = stop.clone();
        let server_identity = identity.clone();
        let handle = thread::spawn(move || server.run(server_identity, "server".into(), tx, server_stop));

        let mut client = Conn::connect(("127.0.0.1", port), &identity, "client").unwrap();
        client.send(&Message::ClipText { id: "1".into(), text: "hello 局域网".into() }).unwrap();

        let ev = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let Event::Connected(peer) = ev else { panic!("expected connected, got {ev:?}") };
        assert_eq!(peer.name, "client");
        let ev = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let Event::Message(_, Message::ClipText { text, .. }) = ev else { panic!("expected clip text") };
        assert_eq!(text, "hello 局域网");

        stop.store(true, Ordering::Relaxed);
        let _ = handle.join();
    }
}
