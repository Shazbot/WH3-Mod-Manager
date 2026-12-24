//! Pause points of the game switch, the config read, the mod scan and the watcher, for the flow tests only
//! (`game_tests.rs`): a test sees each point as an `app_hook` event of its recorder, may hold it, and can answer in place
//! of the Steam worker. Nothing of this is in a normal build.
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::oneshot;

use crate::events::EventSink;

#[derive(Default)]
pub(crate) struct Hooks {
    enabled: AtomicBool,
    next: AtomicU64,
    pending: Mutex<HashMap<u64, oneshot::Sender<Option<String>>>>,
}

impl Hooks {
    pub(crate) fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::SeqCst);
    }

    pub(crate) fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::SeqCst)
    }

    /// Emits the point and waits for the test's answer. A no-op when the test did not switch the points on.
    pub(crate) async fn run(&self, sink: &Arc<dyn EventSink>, kind: &str, payload: serde_json::Value) {
        self.run_result(sink, kind, payload, Duration::from_secs(900)).await;
    }

    /// Like `run`, and returns what the test answered (`None`: points off, no answer in time, or an empty answer).
    pub(crate) async fn run_result(
        &self,
        sink: &Arc<dyn EventSink>,
        kind: &str,
        payload: serde_json::Value,
        timeout: Duration,
    ) -> Option<String> {
        if !self.is_enabled() {
            return None;
        }
        let id = self.next.fetch_add(1, Ordering::SeqCst) + 1;
        let (sender, receiver) = oneshot::channel();
        self.pending.lock().unwrap().insert(id, sender);
        sink.emit("app_hook", serde_json::json!({ "id": id, "kind": kind, "payload": payload }).to_string());
        tokio::time::timeout(timeout, receiver).await.ok().and_then(Result::ok).flatten()
    }

    /// The test lets point `id` go on, with its answer.
    pub(crate) fn done_with(&self, id: u64, result: Option<String>) {
        if let Some(sender) = self.pending.lock().unwrap().remove(&id) {
            let _ = sender.send(result);
        }
    }
}
