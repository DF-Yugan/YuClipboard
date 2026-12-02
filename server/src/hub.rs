use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use tokio::sync::mpsc::UnboundedSender;

/// Live WebSocket sessions keyed by device id. Frames are queued into the
/// per-connection channel, so this is safe to use from blocking threads too.
#[derive(Default)]
pub struct Hub {
    inner: Mutex<HashMap<String, UnboundedSender<String>>>,
}

impl Hub {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn register(&self, device: &str, tx: UnboundedSender<String>) {
        if let Ok(mut map) = self.inner.lock() {
            map.insert(device.to_string(), tx);
        }
    }

    /// Removes the session only when it is still the registered one. A client
    /// that reconnects before the old socket notices the drop would otherwise
    /// delete the fresh session and silently stop receiving pushes.
    pub fn unregister(&self, device: &str, tx: &UnboundedSender<String>) {
        if let Ok(mut map) = self.inner.lock() {
            if map.get(device).map(|cur| cur.same_channel(tx)) == Some(true) {
                map.remove(device);
            }
        }
    }

    pub fn is_online(&self, device: &str) -> bool {
        self.inner
            .lock()
            .map(|map| map.contains_key(device))
            .unwrap_or(false)
    }

    /// Sends one text frame to a device. Returns false when it is offline.
    pub fn send(&self, device: &str, frame: &str) -> bool {
        let tx = self
            .inner
            .lock()
            .ok()
            .and_then(|map| map.get(device).cloned());
        match tx {
            Some(tx) => tx.send(frame.to_string()).is_ok(),
            None => false,
        }
    }

    pub fn online_devices(&self) -> Vec<String> {
        self.inner
            .lock()
            .map(|map| map.keys().cloned().collect())
            .unwrap_or_default()
    }
}
