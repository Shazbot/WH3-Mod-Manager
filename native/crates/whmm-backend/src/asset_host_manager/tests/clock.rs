//! A manual clock: timers fire inside `advance`, synchronously, in deadline order. It stands in for paused tokio time
//! (the `test-util` feature is not enabled here) and has the same observable order as the TypeScript fake timers.
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::super::clock::{Clock, TimerHandle};

type Callback = Box<dyn FnOnce() + Send>;

#[derive(Default)]
struct Timers {
    now_ms: u64,
    next_id: u64,
    timers: Vec<(u64, u64, Callback)>,
}

#[derive(Default, Clone)]
pub(super) struct ManualClock {
    timers: Arc<Mutex<Timers>>,
}

impl ManualClock {
    /// Moves time forward and runs every timer that falls due, earliest first. Callbacks run outside the lock, so they
    /// may start new timers (which fire in the same call if they are already due).
    pub(super) fn advance(&self, ms: u64) {
        let target = self.timers.lock().unwrap().now_ms + ms;
        loop {
            let due = {
                let mut timers = self.timers.lock().unwrap();
                let next = timers
                    .timers
                    .iter()
                    .enumerate()
                    .filter(|(_, (_, deadline, _))| *deadline <= target)
                    .min_by_key(|(_, (id, deadline, _))| (*deadline, *id))
                    .map(|(index, _)| index);
                match next {
                    Some(index) => {
                        let (_, deadline, callback) = timers.timers.remove(index);
                        timers.now_ms = timers.now_ms.max(deadline);
                        Some(callback)
                    }
                    None => {
                        timers.now_ms = target;
                        None
                    }
                }
            };
            match due {
                Some(callback) => callback(),
                None => return,
            }
        }
    }

    pub(super) fn pending(&self) -> usize {
        self.timers.lock().unwrap().timers.len()
    }
}

impl Clock for ManualClock {
    fn after(&self, delay: Duration, callback: Callback) -> TimerHandle {
        let mut timers = self.timers.lock().unwrap();
        timers.next_id += 1;
        let id = timers.next_id;
        let deadline = timers.now_ms + delay.as_millis() as u64;
        timers.timers.push((id, deadline, callback));
        let shared = self.timers.clone();
        TimerHandle::new(move || {
            shared
                .lock()
                .unwrap()
                .timers
                .retain(|(timer, _, _)| *timer != id)
        })
    }
}
