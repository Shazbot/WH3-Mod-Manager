//! A virtual clock for the protocol tests (the tokio `test-util` feature is not enabled in this workspace). Timers fire
//! in `advance_to`, earliest first, and the runtime is given time to settle after each, like
//! `vi.advanceTimersByTimeAsync` in the TypeScript harness. Needs a current-thread runtime.
use std::future::Future;
use std::sync::{Arc, Mutex};

use tokio::sync::oneshot;

struct Inner {
    now: f64,
    next_id: u64,
    timers: Vec<(u64, f64, oneshot::Sender<()>)>,
}

#[derive(Clone)]
pub struct VClock(Arc<Mutex<Inner>>);

struct TimerGuard {
    clock: VClock,
    id: u64,
}

impl Drop for TimerGuard {
    fn drop(&mut self) {
        self.clock.0.lock().unwrap().timers.retain(|(id, _, _)| *id != self.id);
    }
}

impl VClock {
    pub fn new() -> Self {
        Self(Arc::new(Mutex::new(Inner { now: 0.0, next_id: 0, timers: Vec::new() })))
    }

    pub fn now(&self) -> f64 {
        self.0.lock().unwrap().now
    }

    /// Registers the timer now; dropping the future unregisters it (`clearTimeout`).
    pub fn sleep(&self, ms: f64) -> impl Future<Output = ()> + Send + 'static {
        let (tx, rx) = oneshot::channel();
        let id = {
            let mut inner = self.0.lock().unwrap();
            inner.next_id += 1;
            let id = inner.next_id;
            let deadline = inner.now + ms.max(0.0);
            inner.timers.push((id, deadline, tx));
            id
        };
        let guard = TimerGuard { clock: self.clone(), id };
        async move {
            let _guard = guard;
            let _ = rx.await;
        }
    }

    pub fn pending(&self) -> usize {
        self.0.lock().unwrap().timers.len()
    }

    /// Lets every ready task run (and the tasks they wake) before returning.
    pub async fn settle() {
        for _ in 0..200 {
            tokio::task::yield_now().await;
        }
    }

    pub async fn advance_to(&self, target: f64) {
        loop {
            let due = {
                let mut inner = self.0.lock().unwrap();
                let next = inner
                    .timers
                    .iter()
                    .enumerate()
                    .filter(|(_, (_, deadline, _))| *deadline <= target)
                    .min_by(|a, b| a.1 .1.partial_cmp(&b.1 .1).unwrap().then(a.1 .0.cmp(&b.1 .0)))
                    .map(|(index, _)| index);
                match next {
                    Some(index) => {
                        let (_, deadline, tx) = inner.timers.remove(index);
                        inner.now = inner.now.max(deadline);
                        Some(tx)
                    }
                    None => {
                        inner.now = inner.now.max(target);
                        None
                    }
                }
            };
            match due {
                Some(tx) => {
                    let _ = tx.send(());
                    Self::settle().await;
                }
                None => {
                    Self::settle().await;
                    return;
                }
            }
        }
    }
}
