use std::sync::{Arc, Mutex};

use serde_json::Value;
use tokio::sync::Notify;

use crate::backend::CommandContext;

/// A process-wide (per Backend) slot for the single optimizer background job.
/// Progress is retained so a launch joining a job cannot miss callbacks emitted
/// between taking its initial snapshot and subscribing to completion.
#[derive(Default)]
pub(crate) struct BackgroundOptimizer {
    slot: Mutex<Option<Arc<Run>>>,
}

pub(crate) struct Run {
    pub(crate) key: String,
    pub(crate) request_id: String,
    state: Mutex<RunState>,
    changed: Notify,
}

#[derive(Default)]
struct RunState {
    progress: Vec<Value>,
    finished: bool,
}

pub(crate) enum JoinDecision {
    Start,
    Joined(Arc<Run>),
}

impl BackgroundOptimizer {
    pub(crate) fn publish_for(&self, request_id: &str, progress: Value) {
        let run = self.slot.lock().ok().and_then(|slot| {
            slot.as_ref()
                .filter(|run| run.request_id == request_id)
                .cloned()
        });
        if let Some(run) = run {
            run.publish(progress);
        }
    }
    /// Returns the same-key run for joining. A different-key run is canceled and
    /// fully drained before the caller may register the replacement.
    pub(crate) async fn join_or_preempt(
        &self,
        ctx: &CommandContext,
        key: &str,
    ) -> Result<JoinDecision, ()> {
        loop {
            let existing = self.slot.lock().ok().and_then(|slot| slot.clone());
            let Some(run) = existing else {
                return Ok(JoinDecision::Start);
            };
            if run.key == key {
                return Ok(JoinDecision::Joined(run));
            }
            ctx.backend().cancel(&run.request_id);
            tokio::select! {
                _ = ctx.cancelled() => return Err(()),
                _ = run.wait_finished() => {},
            }
            if let Ok(mut slot) = self.slot.lock() {
                if slot
                    .as_ref()
                    .is_some_and(|current| Arc::ptr_eq(current, &run))
                {
                    *slot = None;
                }
            }
        }
    }

    pub(crate) fn register(&self, key: String, request_id: String) -> Option<Arc<Run>> {
        let run = Arc::new(Run {
            key,
            request_id,
            state: Mutex::new(RunState::default()),
            changed: Notify::new(),
        });
        let mut slot = self.slot.lock().ok()?;
        if slot.as_ref().is_some_and(|current| !current.is_finished()) {
            return None;
        }
        *slot = Some(run.clone());
        Some(run)
    }

    pub(crate) fn clear(&self, run: &Arc<Run>) {
        if let Ok(mut slot) = self.slot.lock() {
            if slot
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, run))
            {
                *slot = None;
            }
        }
    }
}

impl Run {
    pub(crate) fn publish(&self, progress: Value) {
        if let Ok(mut state) = self.state.lock() {
            if !state.finished {
                state.progress.push(progress);
            }
        }
        self.changed.notify_waiters();
    }

    pub(crate) fn finish(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.finished = true;
        }
        self.changed.notify_waiters();
    }

    pub(crate) fn is_finished(&self) -> bool {
        self.state
            .lock()
            .map(|state| state.finished)
            .unwrap_or(true)
    }

    pub(crate) async fn replay_and_wait(&self, mut on_progress: impl FnMut(&Value)) {
        let mut cursor = 0;
        let mut initial = true;
        loop {
            let notified = self.changed.notified();
            let (items, finished) = match self.state.lock() {
                Ok(state) => {
                    if initial {
                        cursor = state.progress.len().saturating_sub(1);
                        initial = false;
                    }
                    (state.progress[cursor..].to_vec(), state.finished)
                }
                Err(_) => return,
            };
            cursor += items.len();
            for item in &items {
                on_progress(item);
            }
            if finished {
                return;
            }
            notified.await;
        }
    }

    async fn wait_finished(&self) {
        loop {
            let notified = self.changed.notified();
            if self.is_finished() {
                return;
            }
            notified.await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::{Backend, CommandContext};
    use crate::events::NullSink;

    #[tokio::test]
    async fn same_key_join_replays_latest_then_every_future_progress_without_preempting() {
        let backend = Backend::new("test", Arc::new(NullSink));
        let context = CommandContext::for_test_on_backend(backend.clone(), "joiner");
        let coordinator = BackgroundOptimizer::default();
        let run = coordinator
            .register("same-key".into(), "background-request".into())
            .unwrap();
        run.publish(serde_json::json!({"stage":"first"}));
        run.publish(serde_json::json!({"stage":"latest"}));
        assert!(matches!(
            coordinator.join_or_preempt(&context, "same-key").await,
            Ok(JoinDecision::Joined(_))
        ));
        assert!(!run.is_finished());
        let (skip_context, _skip_registration) = backend.begin(Some("skip-request")).unwrap();
        assert!(matches!(
            coordinator.join_or_preempt(&skip_context, "same-key").await,
            Ok(JoinDecision::Joined(_))
        ));
        backend.cancel("skip-request");
        skip_context.cancelled().await;
        assert!(
            !run.is_finished(),
            "a joiner's skip must not cancel the shared run"
        );

        let joined = run.clone();
        let (seen_latest_tx, seen_latest_rx) = tokio::sync::oneshot::channel();
        let replay = tokio::spawn(async move {
            let mut observed = Vec::new();
            let mut seen_latest_tx = Some(seen_latest_tx);
            joined
                .replay_and_wait(|event| {
                    let stage = event["stage"].as_str().unwrap().to_string();
                    observed.push(stage.clone());
                    if stage == "latest" {
                        if let Some(tx) = seen_latest_tx.take() {
                            let _ = tx.send(());
                        }
                    }
                })
                .await;
            observed
        });
        seen_latest_rx.await.unwrap();
        run.publish(serde_json::json!({"stage":"next"}));
        run.finish();
        assert_eq!(replay.await.unwrap(), ["latest", "next"]);
    }

    #[tokio::test]
    async fn different_key_preempts_and_waits_for_registered_background_request() {
        let backend = Backend::new("test", Arc::new(NullSink));
        let (background_context, _registration) =
            backend.begin(Some("background-request")).unwrap();
        let caller = CommandContext::for_test_on_backend(backend.clone(), "foreground-request");
        let coordinator = BackgroundOptimizer::default();
        let run = coordinator
            .register("old-key".into(), "background-request".into())
            .unwrap();
        let finish_run = run.clone();
        let wait_for_cancel = tokio::spawn(async move {
            background_context.cancelled().await;
            finish_run.finish();
        });

        assert!(matches!(
            coordinator.join_or_preempt(&caller, "new-key").await,
            Ok(JoinDecision::Start)
        ));
        wait_for_cancel.await.unwrap();
        assert!(run.is_finished());
    }
}
