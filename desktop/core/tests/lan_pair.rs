//! PC↔PC code pairing: the joining PC speaks the phone side of the protocol but
//! claims platform "windows", and records the peer with `adopt_peer`.

use std::time::Duration;
use syncboard_core::client::{self, Identity};
use syncboard_core::crypto;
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
