//! Shared state of the control server: the snapshot TypeScript pushes, the busy and launch flags, and the pending
//! round trips (renderer forwards, post-exit work, launch outcomes).
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use tokio::sync::oneshot;

use super::wire::Ordered;

/// What the Electron main process knows and Rust does not. Pushed whole (`app_control_set_state`) on every change.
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
}

#[derive(Default)]
pub struct Hub {
    inner: Mutex<Inner>,
    forwards: Mutex<HashMap<String, oneshot::Sender<Ordered>>>,
    exits: Mutex<HashMap<u32, oneshot::Sender<Option<String>>>>,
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

    pub fn set_state(&self, state: AppState) {
        // The campaign-load wait (S24-1a) reads the same flag when it runs standalone.
        crate::campaign_load::set_game_running(state.is_game_running);
        lock(&self.inner).state = state;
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

    pub fn register_exit(&self) -> (u32, oneshot::Receiver<Option<String>>) {
        let (tx, rx) = oneshot::channel();
        let id = self.next_id();
        lock(&self.exits).insert(id, tx);
        (id, rx)
    }

    pub fn exit_reply(&self, exit_id: u32, error: Option<String>) -> bool {
        match lock(&self.exits).remove(&exit_id) {
            Some(entry) => entry.send(error).is_ok(),
            None => false,
        }
    }

    /// Drops every pending round trip (their waiters see a closed channel).
    pub fn clear_pending(&self) {
        lock(&self.forwards).clear();
        lock(&self.exits).clear();
        lock(&self.waiters).clear();
    }
}
