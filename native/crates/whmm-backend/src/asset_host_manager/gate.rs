//! The ordinal gate (S16 audit part 3). A napi command runs on a worker thread at an arbitrary later time, so two calls
//! made in order from JavaScript can start in the other order. The TypeScript adapter therefore numbers every
//! order-sensitive call (`start`, `stop`, `app_exit`, and the exports of step 1b) synchronously, in call order, starting
//! at 1 per backend instance. The gate admits them strictly in that order.
//!
//! A command takes its [`Ticket`], runs its synchronous entry section, and drops the ticket before its first await on
//! anything else, so the gate never spans I/O and adds no latency beyond a wakeup.
//!
//! **Lost ordinals.** A number can go missing (arguments that fail to deserialise never reach the body, a runtime
//! shutting down). If the expected ordinal has not arrived within [`LOST_ORDINAL_TIMEOUT`] while a higher one waits, the
//! lowest waiting ordinal skips ahead: it logs once and is admitted. A skipped ordinal that arrives late is admitted
//! immediately (its ticket releases nothing), so a late command still runs, only unordered.
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::{oneshot, Notify};

use super::clock::Clock;

pub(crate) const LOST_ORDINAL_TIMEOUT: Duration = Duration::from_secs(5);

struct GateState {
    /// The ordinal admitted next.
    next: u32,
    waiting: BTreeSet<u32>,
}

pub(crate) struct Gate {
    clock: Arc<dyn Clock>,
    state: Mutex<GateState>,
    notify: Notify,
    lost_after: Duration,
}

/// Admission of one command. Dropping it lets the next ordinal in.
pub(crate) struct Ticket<'a> {
    gate: &'a Gate,
    ordinal: u32,
    releases: bool,
}

impl Gate {
    pub(crate) fn new(clock: Arc<dyn Clock>, lost_after: Duration) -> Self {
        Self {
            clock,
            state: Mutex::new(GateState {
                next: 1,
                waiting: BTreeSet::new(),
            }),
            notify: Notify::new(),
            lost_after,
        }
    }

    /// Resolves when `ordinal` is up (or skipped to, or already passed).
    pub(crate) async fn enter(&self, ordinal: u32) -> Ticket<'_> {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            // Registered before the state is read, so a release between the read and the await is not missed.
            notified.as_mut().enable();
            {
                let mut state = self.state.lock().unwrap();
                state.waiting.remove(&ordinal);
                if ordinal < state.next {
                    return Ticket {
                        gate: self,
                        ordinal,
                        releases: false,
                    };
                }
                if ordinal == state.next {
                    return Ticket {
                        gate: self,
                        ordinal,
                        releases: true,
                    };
                }
                state.waiting.insert(ordinal);
            }
            let (timeout_tx, timeout_rx) = oneshot::channel();
            let timer = self.clock.after(
                self.lost_after,
                Box::new(move || {
                    let _ = timeout_tx.send(());
                }),
            );
            tokio::select! {
                _ = &mut notified => timer.cancel(),
                _ = timeout_rx => {
                    let mut state = self.state.lock().unwrap();
                    // Only the lowest waiting ordinal may skip: the others are waiting for it, not for a lost number.
                    if state.next < ordinal && state.waiting.first() == Some(&ordinal) {
                        log::warn!(
                            "WH3AssetHost manager: ordinal {} never arrived within {} s; skipping to {ordinal}",
                            state.next,
                            self.lost_after.as_secs()
                        );
                        state.next = ordinal;
                        state.waiting.remove(&ordinal);
                        drop(state);
                        self.notify.notify_waiters();
                        return Ticket { gate: self, ordinal, releases: true };
                    }
                }
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn next(&self) -> u32 {
        self.state.lock().unwrap().next
    }
}

impl Drop for Ticket<'_> {
    fn drop(&mut self) {
        if !self.releases {
            return;
        }
        {
            let mut state = self.gate.state.lock().unwrap();
            if state.next == self.ordinal {
                state.next += 1;
            }
        }
        self.gate.notify.notify_waiters();
    }
}
