//! Requests from Rust to the unported TypeScript of the Electron main process. A game switch has side effects on
//! state that other groups still own (their sessions, handles and the mod scan). Rust emits the main-only event
//! `app_hook` and waits until TypeScript answers `app_hook_done`. Shells without that TypeScript (Tauri) skip them.
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::oneshot;

use crate::events::EventSink;

/// A hook that never answers must not hang a game switch forever.
pub(crate) const HOOK_TIMEOUT: Duration = Duration::from_secs(900);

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

    /// Emits the hook and waits for its answer. A no-op when hooks are off.
    pub(crate) async fn run(&self, sink: &Arc<dyn EventSink>, kind: &str, payload: serde_json::Value) {
        self.run_result(sink, kind, payload, HOOK_TIMEOUT).await;
    }

    /// Like `run`, and returns what TypeScript answered (`None`: hooks off, no answer in time, or an empty answer).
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
        self.pending.lock().unwrap_or_else(|p| p.into_inner()).insert(id, sender);
        sink.emit("app_hook", serde_json::json!({ "id": id, "kind": kind, "payload": payload }).to_string());
        match tokio::time::timeout(timeout, receiver).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => None,
            Err(_) => {
                self.pending.lock().unwrap_or_else(|p| p.into_inner()).remove(&id);
                log::warn!("app hook {kind} was not answered within {} s", timeout.as_secs());
                None
            }
        }
    }

    /// TypeScript finished hook `id`.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn done(&self, id: u64) {
        self.done_with(id, None);
    }

    /// TypeScript finished hook `id` and has a result for it.
    pub(crate) fn done_with(&self, id: u64, result: Option<String>) {
        if let Some(sender) = self.pending.lock().unwrap_or_else(|p| p.into_inner()).remove(&id) {
            let _ = sender.send(result);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::state::test_support::Recorder;

    #[tokio::test]
    async fn waits_for_the_answer_and_skips_when_off() {
        let recorder = Arc::new(Recorder::default());
        let sink: Arc<dyn EventSink> = recorder.clone();
        let hooks = Arc::new(Hooks::default());
        hooks.run(&sink, "scan", serde_json::json!({})).await; // off: returns at once
        assert!(recorder.0.lock().unwrap().is_empty());
        hooks.set_enabled(true);
        let waiting = {
            let hooks = hooks.clone();
            let sink = sink.clone();
            tokio::spawn(async move { hooks.run(&sink, "scan", serde_json::json!({ "game": "wh3" })).await })
        };
        while recorder.0.lock().unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
        let event = recorder.0.lock().unwrap()[0].clone();
        assert_eq!(event.1, "app_hook");
        let body: serde_json::Value = serde_json::from_str(&event.2).unwrap();
        assert_eq!(body["kind"], "scan");
        assert!(!waiting.is_finished());
        hooks.done(body["id"].as_u64().unwrap());
        waiting.await.unwrap();
    }
}
