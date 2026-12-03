//! PC↔PC code pairing: the joining PC speaks the phone side of the protocol but
//! claims platform "windows", and records the peer with `adopt_peer`.

use std::time::Duration;
use std::net::{IpAddr, Ipv4Addr};
use syncboard_core::client::{self, Identity};
use syncboard_core::crypto;
use syncboard_core::discovery;
use syncboard_core::{Engine, Event};

fn temp_dir(tag: &str) -> std::path::PathBuf {
    // Under target/, not %TEMP%: the sandbox this runs in refuses to create
    // directories in the user's temp folder.
    let base = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/test-tmp");
    let _ = std::fs::create_dir_all(&base);
    base.join(format!("lan-{tag}-{}", crypto::random_id()))
}

#[tokio::test]
async fn code_pairing_between_two_pcs() {
    // The device that will be paired with (the one showing 允许/拒绝).
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let host = Engine::start(&temp_dir("host"), 0, tx).await.unwrap();
    let addr = format!("127.0.0.1:{}", host.port());

    // Accept the pending request as soon as it appears.
    let accept = tokio::spawn(async move {
        loop {
            if let Some(Event::PairRequest { req, .. }) = rx.recv().await {
                host.answer_pair(req, true);
                return;
            }
        }
    });

    let joiner_dir = temp_dir("joiner");
    let (jtx, _jrx) = tokio::sync::mpsc::unbounded_channel();
    let joiner = Engine::start(&joiner_dir, 0, jtx).await.unwrap();

    let me = Identity { id: joiner.device_id(), name: joiner.device_name() };
    let mut shown = String::new();
    let (id, name, platform, psk) = tokio::time::timeout(
        Duration::from_secs(10),
        client::pair_code_full(&addr, &me, "windows", |code| shown = code.to_string()),
    )
    .await
    .expect("pairing timed out")
    .expect("pairing failed");

    assert_eq!(shown.len(), 6, "code shown: {shown}");
    assert!(shown.chars().all(|c| c.is_ascii_digit()));
    assert_eq!(platform, "windows");
    assert!(!name.is_empty(), "paired name");
    joiner.adopt_peer(&id, &name, &platform, psk, "127.0.0.1").unwrap();

    let peer = joiner.with_store(|s| s.config.peers.iter().find(|p| p.id == id).cloned());
    let peer = peer.expect("peer recorded");
    assert_eq!(peer.platform, "windows");
    assert_eq!(peer.last_addr.as_deref(), Some("127.0.0.1"));

    // The session works with the adopted psk (handshake + auth both succeed).
    let (mut r, mut w) = client::connect_session(&addr, &me, &psk).await.unwrap();
    w.write(&syncboard_core::frame::Message::new(serde_json::json!({"t":"ping"})))
        .await
        .unwrap();
    let first = tokio::time::timeout(Duration::from_secs(5), r.read()).await;
    assert!(first.is_ok(), "session went silent");

    accept.await.unwrap();
}

#[tokio::test]
async fn rejected_code_pairing_reports_an_error() {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let host = Engine::start(&temp_dir("reject"), 0, tx).await.unwrap();
    let addr = format!("127.0.0.1:{}", host.port());
    let reject = tokio::spawn(async move {
        loop {
            if let Some(Event::PairRequest { req, .. }) = rx.recv().await {
                host.answer_pair(req, false);
                return;
            }
        }
    });
    let me = Identity { id: "dev_joiner2".into(), name: "Second PC".into() };
    let res = tokio::time::timeout(
        Duration::from_secs(10),
        client::pair_code_full(&addr, &me, "windows", |_| {}),
    )
    .await
    .expect("timed out")
    .map(|_| ());
    assert!(res.is_err(), "pairing should have been rejected");
    reject.await.unwrap();
}

#[tokio::test]
async fn engine_answers_the_lan_discovery_probe() {
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let engine = Engine::start(&temp_dir("probe"), 0, tx).await.unwrap();
    let port = engine.port();
    let found = tokio::task::spawn_blocking(move || {
        discovery::probe(&IpAddr::V4(Ipv4Addr::LOCALHOST), port)
    })
    .await
    .unwrap();
    assert!(found, "a running engine must answer LAN discovery");
}

#[tokio::test]
async fn paired_pcs_open_a_link_without_manual_connect() {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let host = Engine::start(&temp_dir("auto-host"), 0, tx).await.unwrap();
    let host_addr = format!("127.0.0.1:{}", host.port());
    let accept_host = host.clone();
    let accept = tokio::spawn(async move {
        loop {
            if let Some(Event::PairRequest { req, .. }) = rx.recv().await {
                accept_host.answer_pair(req, true);
                return;
            }
        }
    });

    let (jtx, mut jrx) = tokio::sync::mpsc::unbounded_channel();
    let joiner = Engine::start(&temp_dir("auto-joiner"), 0, jtx).await.unwrap();
    let me = Identity { id: joiner.device_id(), name: joiner.device_name() };
    let (host_id, host_name, platform, psk) = tokio::time::timeout(
        Duration::from_secs(10),
        client::pair_code_full_from(&host_addr, &me, "windows", joiner.port(), |_| {}),
    )
    .await
    .expect("pairing timed out")
    .expect("pairing failed");
    joiner.adopt_peer(&host_id, &host_name, &platform, psk, &host_addr).unwrap();
    accept.await.unwrap();

    host.start_pc_links();
    joiner.start_pc_links();
    let joiner_id = joiner.device_id();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let host_linked = host.connected().iter().any(|(id, ..)| id == &joiner_id);
            let joiner_linked = joiner.connected().iter().any(|(id, ..)| id == &host_id);
            if host_linked && joiner_linked {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("paired PCs did not connect automatically");

    // The shared session must carry both clipboard data and files.
    host.send_clip(syncboard_core::ClipContent::Text("pc-to-pc".into()));
    let clip = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(Event::Clip { content, .. }) = jrx.recv().await {
                break content;
            }
        }
    })
    .await
    .expect("clipboard did not arrive");
    assert_eq!(clip, syncboard_core::ClipContent::Text("pc-to-pc".into()));

    let receive_dir = temp_dir("auto-receive");
    std::fs::create_dir_all(&receive_dir).unwrap();
    joiner.with_store(|s| {
        s.config.settings.download_dir = Some(receive_dir.clone());
        s.save().unwrap();
    });
    let source = temp_dir("auto-source").with_extension("txt");
    std::fs::write(&source, b"p2p file").unwrap();
    host.send_file(&joiner_id, &source).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(Event::FileDone { incoming: true, path: Some(path), .. }) = jrx.recv().await {
                break path;
            }
        }
    })
    .await
    .expect("file did not arrive");
    assert_eq!(std::fs::read(receive_dir.join(source.file_name().unwrap())).unwrap(), b"p2p file");
}
