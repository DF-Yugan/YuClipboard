//! Delivery helpers: push a frame to a device right now, or park it in the
//! offline queue when the device is not connected.

use serde_json::{json, Value};

use crate::auth::random_id;
use crate::state::AppState;

/// Sends `item` to `device`; queues it (with a fresh qid) when offline.
/// Returns true when it was written to a live socket.
pub fn deliver(state: &AppState, device: &str, mut item: Value) -> bool {
    let qid = match item.get("qid").and_then(|v| v.as_str()) {
        Some(q) if !q.is_empty() => q.to_string(),
        _ => random_id("q_", 8),
    };
    item["qid"] = json!(qid);
    let text = item.to_string();
    let sent = state.hub.send(device, &text);
    if !sent {
        if let Err(e) = state.store.offline_enqueue(device, &text, &qid) {
            tracing::warn!("offline enqueue failed for {device}: {e}");
        }
    }
    sent
}

/// Delivers a phone-notification push to a set of devices.
pub fn deliver_push(state: &AppState, devices: &[String], data: Value) -> usize {
    let frame = json!({"t": "push", "kind": "notif", "data": data});
    let mut n = 0;
    for d in devices {
        deliver(state, d, frame.clone());
        n += 1;
    }
    n
}

/// Delivers a clipboard text frame (verification codes only).
pub fn deliver_clip(state: &AppState, devices: &[String], text: &str) -> usize {
    let frame = json!({"t": "clip.text", "text": text});
    for d in devices {
        deliver(state, d, frame.clone());
    }
    devices.len()
}
