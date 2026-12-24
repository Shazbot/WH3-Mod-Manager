//! Shared state of the control server: the snapshot TypeScript pushes, the busy and launch flags, and the pending
//! round trips (renderer forwards, post-exit work, launch outcomes).
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use tokio::sync::oneshot;

use super::wire::Ordered;

/// The snapshot `status` reports and the gates read. `AppState` (`app/state.rs`) refreshes everything but `ready`
/// whenever the game, its folders, the control switch, the running flag or the enabled mods change; `ready` is the
/// renderer's own report ([`Hub::set_ready`]).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AppState {
    pub app_version: String,
    /// The main window's renderer has reported ready and is still the same page.
    pub ready: bool,
    pub control_enabled: bool,
    pub game: String,
    pub process_name: String,
    pub game_path: Option<PathBuf>,
    pub is_game_running: bool,
    pub enabled_mod_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchOutcome {
    pub started: bool,
    pub message: Option<String>,
}

#[derive(Default)]
struct Inner {
    state: AppState,
    /// The launch the startGame handler began and has not reported yet.
    launch: Option<u32>,
    busy: bool,
    next_id: u32,
    /// The page that reported ready (`appControlReady`); only that page's reset clears the flag.
    ready_source: Option<u64>,
    /// Set in the Tauri build until the game launch is ported: a launch fails at once with this message.
    launch_unsupported: Option<String>,
}

#[derive(Default)]
pub struct Hub {
    inner: Mutex<Inner>,
    forwards: Mutex<HashMap<String, oneshot::Sender<Ordered>>>,
    waiters: Mutex<Vec<(u32, oneshot::Sender<LaunchOutcome>)>>,
    serving: AtomicBool,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Marks the game request section busy (a stop or launch is being handled); releases on drop.
pub struct BusyGuard(Arc<Hub>);

impl Drop for BusyGuard {
    fn drop(&mut self) {
        lock(&self.0.inner).busy = false;
    }
}

/// Waits for the next launch outcome; dropping it unregisters.
pub struct OutcomeWaiter {
    id: u32,
    pub rx: oneshot::Receiver<LaunchOutcome>,
    hub: Arc<Hub>,
}

impl Drop for OutcomeWaiter {
    fn drop(&mut self) {
        lock(&self.hub.waiters).retain(|(id, _)| *id != self.id);
    }
}

/// The one launch the Rust orchestrator (`app/launch.rs`) is running. Reports `{started:false}` when dropped before an
/// outcome was reported, like the `finally` of the TypeScript handler.
pub struct LaunchSlot {
    id: u32,
    hub: Arc<Hub>,
    reported: bool,
    fallback_message: String,
}

impl LaunchSlot {
    /// Settles the launch (the first report wins).
    pub fn report(&mut self, outcome: LaunchOutcome) {
        if !self.reported {
            self.reported = true;
            self.hub.launch_outcome(self.id, outcome);
        }
    }
}

impl Drop for LaunchSlot {
    fn drop(&mut self) {
        let message = std::mem::take(&mut self.fallback_message);
        self.report(LaunchOutcome { started: false, message: Some(message) });
    }
}

pub struct ServingGuard(Arc<Hub>);

impl Drop for ServingGuard {
    fn drop(&mut self) {
        self.0.serving.store(false, Ordering::SeqCst);
    }
}

impl Hub {
    pub fn state(&self) -> AppState {
        lock(&self.inner).state.clone()
    }

    #[cfg(test)]
    pub fn set_state(&self, state: AppState) {
        // The campaign-load wait (S24-1a) reads the same flag when it runs standalone.
        crate::campaign_load::set_game_running(state.is_game_running);
        lock(&self.inner).state = state;
    }

    /// Replaces everything of the snapshot except `ready`. Skips an unchanged snapshot.
    pub fn apply_app_fields(&self, fields: AppState) {
        let mut inner = lock(&self.inner);
        let next = AppState { ready: inner.state.ready, ..fields };
        if inner.state == next {
            return;
        }
        // The campaign-load wait (S24-1a) reads the same flag when it runs standalone.
        crate::campaign_load::set_game_running(next.is_game_running);
        inner.state = next;
    }

    /// The main window's renderer says it is ready (mod list populated, config read). `source` identifies the page
    /// (the Electron `webContents` id; 1 in Tauri, which has one main webview).
    pub fn set_ready(&self, source: u64) {
        let mut inner = lock(&self.inner);
        inner.ready_source = Some(source);
        inner.state.ready = true;
    }

    /// A reload, crash or destroy of page `source` (`None`: whichever page was ready) ends its readiness. A report from
    /// another page than the ready one changes nothing. Returns whether the flag was cleared.
    pub fn clear_ready(&self, source: Option<u64>) -> bool {
        let mut inner = lock(&self.inner);
        match (inner.ready_source, source) {
            (None, _) => false,
            (Some(ready), Some(from)) if ready != from => false,
            _ => {
                inner.ready_source = None;
                inner.state.ready = false;
                true
            }
        }
    }

    /// Makes `launch` (and so `relaunch`) fail at once with `reason`: a shell that cannot start the game.
    pub fn set_launch_unsupported(&self, reason: Option<String>) {
        lock(&self.inner).launch_unsupported = reason;
    }

    pub fn launch_unsupported(&self) -> Option<String> {
        lock(&self.inner).launch_unsupported.clone()
    }

    #[cfg(test)]
    pub fn launch_in_progress(&self) -> bool {
        lock(&self.inner).launch.is_some()
    }

    /// `launchInProgress` of the status: a launch the renderer began, or a game request being handled.
    pub fn status_launch_in_progress(&self) -> bool {
        let inner = lock(&self.inner);
        inner.launch.is_some() || inner.busy
    }

    /// `None` while a launch or another game request is in progress.
    pub fn try_acquire(self: &Arc<Self>) -> Option<BusyGuard> {
        let mut inner = lock(&self.inner);
        if inner.launch.is_some() || inner.busy {
            return None;
        }
        inner.busy = true;
        Some(BusyGuard(self.clone()))
    }

    pub fn try_serve(self: &Arc<Self>) -> Option<ServingGuard> {
        (!self.serving.swap(true, Ordering::SeqCst)).then(|| ServingGuard(self.clone()))
    }

    /// Starts a launch of the Rust orchestrator: `None` while another launch (the renderer's, or one of this
    /// orchestrator) has not reported yet. A game request being handled (`busy`) does not count: the control server
    /// holds that section while it waits for exactly this launch.
    pub fn try_begin_launch(self: &Arc<Self>) -> Option<LaunchSlot> {
        let id = {
            let mut inner = lock(&self.inner);
            if inner.launch.is_some() {
                return None;
            }
            inner.next_id = inner.next_id.wrapping_add(1);
            inner.launch = Some(inner.next_id);
            inner.next_id
        };
        Some(LaunchSlot {
            id,
            hub: self.clone(),
            reported: false,
            fallback_message: "The launch stopped before the game started.".to_owned(),
        })
    }

    #[cfg(test)]
    pub fn launch_begin(&self, launch_id: u32) {
        lock(&self.inner).launch = Some(launch_id);
    }

    /// Settles the launch the handler began. An outcome of any other launch (one whose wait already timed out and
    /// cleared the flag, or one superseded by a later launch) is ignored. Returns whether it was applied.
    pub fn launch_outcome(&self, launch_id: u32, outcome: LaunchOutcome) -> bool {
        {
            let mut inner = lock(&self.inner);
            if inner.launch != Some(launch_id) {
                return false;
            }
            inner.launch = None;
        }
        let waiters = std::mem::take(&mut *lock(&self.waiters));
        for (_, waiter) in waiters {
            let _ = waiter.send(outcome.clone());
        }
        true
    }

    /// The outcome wait gave up (D-AC-LAUNCH-STUCK): a launch that never reports no longer blocks later requests.
    pub fn clear_launch(&self) {
        lock(&self.inner).launch = None;
    }

    fn next_id(&self) -> u32 {
        let mut inner = lock(&self.inner);
        inner.next_id = inner.next_id.wrapping_add(1);
        inner.next_id
    }

    /// Register before triggering the launch.
    pub fn wait_for_outcome(self: &Arc<Self>) -> OutcomeWaiter {
        let (tx, rx) = oneshot::channel();
        let id = self.next_id();
        lock(&self.waiters).push((id, tx));
        OutcomeWaiter { id, rx, hub: self.clone() }
    }

    /// Registers before the active launch can settle; `None` means there is no launch to wait for.
    pub fn wait_for_active_launch(self: &Arc<Self>) -> Option<OutcomeWaiter> {
        let mut inner = lock(&self.inner);
        inner.launch?;
        inner.next_id = inner.next_id.wrapping_add(1);
        let id = inner.next_id;
        let (tx, rx) = oneshot::channel();
        lock(&self.waiters).push((id, tx));
        Some(OutcomeWaiter { id, rx, hub: self.clone() })
    }

    pub fn register_forward(&self, renderer_id: String) -> oneshot::Receiver<Ordered> {
        let (tx, rx) = oneshot::channel();
        lock(&self.forwards).insert(renderer_id, tx);
        rx
    }

    pub fn remove_forward(&self, renderer_id: &str) {
        lock(&self.forwards).remove(renderer_id);
    }

    /// The renderer's `appControlResponse`. Matches by `id`; anything else is ignored. Returns whether it matched.
    pub fn forward_reply(&self, response_raw: &str) -> bool {
        let Some(response) = Ordered::parse(response_raw) else { return false };
        let Some(id) = response.get_value("id").and_then(|id| id.as_str().map(str::to_owned)) else { return false };
        let Some(entry) = lock(&self.forwards).remove(&id) else { return false };
        entry.send(response).is_ok()
    }

    /// Drops every pending round trip (their waiters see a closed channel).
    pub fn clear_pending(&self) {
        lock(&self.forwards).clear();
        lock(&self.waiters).clear();
    }
}
