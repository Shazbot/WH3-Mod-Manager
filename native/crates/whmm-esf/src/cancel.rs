//! Cooperative cancellation for the long ESF operations (S22-1).
//!
//! The entry points that can run for seconds (`remove_factions_from_startpos_with`, `read_campaign_state_with`,
//! `apply_campaign_edits_json_with`) take a [`CancelCheck`], which they install for the current thread with
//! [`with_cancel`]. The deep code (node walks, the writer, the LZMA loops, the faction-removal passes) then calls
//! [`checkpoint`] between phases and [`Ticker`] per visited node, so no signature below the entry points changes.
//! A cancelled run returns [`cancelled_error`] (text [`CANCELLED`], tested with `EsfError::is_cancelled`); the
//! entry points write nothing themselves, and the callers delete their temp files on any error.
use std::cell::RefCell;
use std::sync::Arc;

use crate::error::{EsfError, Result};

/// The message of a cancelled run.
pub const CANCELLED: &str = "Cancelled";

/// `true` once the work should stop. Cheap to call, `Send + Sync` so a backend token can back it.
pub type CancelCheck = Arc<dyn Fn() -> bool + Send + Sync>;

/// Nodes (or records) between two checks inside a long walk.
pub const TICK_INTERVAL: u32 = 1 << 14;

/// A check that never cancels.
pub fn never() -> CancelCheck {
    Arc::new(|| false)
}

pub fn cancelled_error() -> EsfError {
    EsfError(CANCELLED.to_string())
}

impl EsfError {
    /// Whether this is the error of a cancelled run.
    pub fn is_cancelled(&self) -> bool {
        self.0 == CANCELLED
    }
}

struct Active {
    check: CancelCheck,
    interval: u32,
}

thread_local! {
    static ACTIVE: RefCell<Option<Active>> = const { RefCell::new(None) };
    static INTERVAL_OVERRIDE: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

struct Restore(Option<Active>);

impl Drop for Restore {
    fn drop(&mut self) {
        let previous = self.0.take();
        ACTIVE.with(|active| *active.borrow_mut() = previous);
    }
}

/// Runs `f` with `check` installed for this thread, then restores the previous one (also when `f` panics).
pub fn with_cancel<T>(check: CancelCheck, f: impl FnOnce() -> Result<T>) -> Result<T> {
    let interval = INTERVAL_OVERRIDE.with(|o| o.get()).unwrap_or(TICK_INTERVAL);
    let previous = ACTIVE.with(|active| {
        active.borrow_mut().replace(Active {
            check,
            interval: interval.max(1),
        })
    });
    let _restore = Restore(previous);
    checkpoint()?;
    f()
}

/// Runs `f` with every [`with_cancel`] scope on this thread using a [`Ticker`] interval of `interval` nodes instead
/// of [`TICK_INTERVAL`]. Tests use a tiny one so small fixtures reach the walk checkpoints.
pub fn with_tick_interval<T>(interval: u32, f: impl FnOnce() -> T) -> T {
    struct Reset(Option<u32>);
    impl Drop for Reset {
        fn drop(&mut self) {
            INTERVAL_OVERRIDE.with(|o| o.set(self.0));
        }
    }
    let _reset = Reset(INTERVAL_OVERRIDE.with(|o| o.replace(Some(interval))));
    f()
}

/// A phase boundary: `Err(cancelled)` when the installed check says so; free when none is installed.
pub fn checkpoint() -> Result<()> {
    let check = ACTIVE.with(|active| active.borrow().as_ref().map(|a| a.check.clone()));
    match check {
        Some(check) if check() => Err(cancelled_error()),
        _ => Ok(()),
    }
}

/// Nodes between two checks in the current scope ([`TICK_INTERVAL`] outside one). Walkers read it once and count
/// locally, so the hot loop never touches the thread-local.
pub fn interval() -> u32 {
    ACTIVE.with(|active| {
        active
            .borrow()
            .as_ref()
            .map_or(TICK_INTERVAL, |a| a.interval)
    })
}

/// A counter for a long loop: [`Ticker::tick`] checks cancellation once per interval.
pub struct Ticker {
    interval: u32,
    left: u32,
}

impl Ticker {
    pub fn new() -> Self {
        let interval = interval();
        Ticker {
            interval,
            left: interval,
        }
    }

    #[inline]
    pub fn tick(&mut self) -> Result<()> {
        self.left -= 1;
        if self.left == 0 {
            self.left = self.interval;
            return checkpoint();
        }
        Ok(())
    }
}

impl Default for Ticker {
    fn default() -> Self {
        Self::new()
    }
}
