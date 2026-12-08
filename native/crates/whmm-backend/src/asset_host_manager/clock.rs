//! Timers of the asset-host manager. Every timer is a callback, not a future: the callback runs at the moment the timer
//! fires, so "the 110 s decision timer fires, then a respond arrives" has the same order as a Node `setTimeout` callback
//! followed by an IPC call. Production spawns a task per timer; the tests drive a manual clock (`tests/clock.rs`)
//! because the tokio `test-util` feature (paused time) is not enabled in this workspace.
use std::time::Duration;

/// Cancels the timer it came from; dropping it does nothing (the timer still fires).
pub(crate) struct TimerHandle(Box<dyn FnOnce() + Send>);

impl TimerHandle {
    pub(crate) fn new(cancel: impl FnOnce() + Send + 'static) -> Self {
        Self(Box::new(cancel))
    }

    pub(crate) fn cancel(self) {
        (self.0)();
    }
}

pub(crate) trait Clock: Send + Sync {
    /// Runs `callback` once, `delay` from now, unless the handle is cancelled first.
    fn after(&self, delay: Duration, callback: Box<dyn FnOnce() + Send>) -> TimerHandle;
}

/// The real clock (needs a tokio runtime).
pub(crate) struct TokioClock;

impl Clock for TokioClock {
    fn after(&self, delay: Duration, callback: Box<dyn FnOnce() + Send>) -> TimerHandle {
        let task = tokio::spawn(async move {
            tokio::time::sleep(delay).await;
            callback();
        });
        TimerHandle::new(move || task.abort())
    }
}
