//! The handle host (T3c): what `ensureFeatureHandle`, `createSerializedBuilds` and `degradedHandle.ts` did for the Unit
//! Viewer in `ipcMainListeners.ts`, in Rust.
//!
//! A feature keeps ONE handle (the model it built in the backend, under the key of the game, language, folder and mods it was
//! built for). `ensure` returns it untouched while it is good; a degraded one (built while the vanilla pack index was
//! unconfirmed) only once the index is confirmed with a new number or 30 s have passed. A rebuild goes through the queue:
//! callers with the same key share ONE build (and its failure), a different key waits for the one in flight, and the check is
//! made again inside it against the request the caller captured. A failed rebuild keeps the old handle and moves its
//! `tried_at` and `cooldown_until` on. The Skills and Technology handles (T8b) are on it too (`skills.rs`, `tech.rs`).
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard};

use tokio::sync::OnceCell;

use crate::error::CommandError;

/// How long a degraded handle waits before it asks for another rebuild with the same confirmation number.
pub(crate) const DEGRADED_RETRY_MS: f64 = 30_000.0;

/// `DegradedState`: times are monotonic milliseconds (`performance.now()` in TypeScript).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct DegradedState {
    pub degraded: bool,
    /// The confirmation number the build used; `None` when its index was not confirmed.
    pub confirmation: Option<u64>,
    /// When the handle was built or a rebuild of it was last tried.
    pub tried_at: f64,
    /// After a failed rebuild, all retries are suppressed until this deadline, even if the confirmation changed.
    pub cooldown_until: Option<f64>,
}

impl DegradedState {
    /// `degradedStateOf`.
    pub(crate) fn of(degraded: bool, confirmation: Option<u64>, now: f64) -> Self {
        Self { degraded, confirmation, tried_at: now, cooldown_until: None }
    }
}

/// `needsDegradedRebuild`. `confirmed_now` is only called for a degraded handle.
pub(crate) fn needs_degraded_rebuild(state: &DegradedState, now: f64, confirmed_now: impl FnOnce() -> Option<u64>) -> bool {
    if !state.degraded {
        return false;
    }
    if state.cooldown_until.is_some_and(|until| now < until) {
        return false;
    }
    let Some(confirmation) = confirmed_now() else { return false };
    Some(confirmation) != state.confirmation || now - state.tried_at >= DEGRADED_RETRY_MS
}

/// What a handle of a feature has to carry.
pub(crate) trait FeatureHandle: Clone + Send + Sync + 'static {
    fn key(&self) -> &str;
    fn degraded_state(&self) -> &DegradedState;
    fn degraded_state_mut(&mut self) -> &mut DegradedState;
}

/// A stored handle and the serial it was stored under (a handle that was replaced has another serial).
#[derive(Clone, Debug)]
pub(crate) struct Stored<H> {
    pub serial: u64,
    pub handle: H,
}

struct Pending<H> {
    key: String,
    epoch: u64,
    cell: Arc<OnceCell<Result<Stored<H>, CommandError>>>,
}

struct Slot<H> {
    current: Option<Stored<H>>,
    next_serial: u64,
    epoch: u64,
}

/// The handle of one feature and its build queue.
pub(crate) struct HandleHost<H: FeatureHandle> {
    slot: Mutex<Slot<H>>,
    pending: Mutex<Option<Pending<H>>>,
    /// One build at a time: the model in the backend is replaced by a build for other mods.
    turn: tokio::sync::Mutex<()>,
}

impl<H: FeatureHandle> Default for HandleHost<H> {
    fn default() -> Self {
        Self { slot: Mutex::new(Slot { current: None, next_serial: 0, epoch: 0 }), pending: Mutex::new(None), turn: tokio::sync::Mutex::new(()) }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The clock and the index checks of one `ensure` (test seams: production passes the monotonic clock and the state).
pub(crate) struct EnsureEnv<'a> {
    pub now: &'a (dyn Fn() -> f64 + Sync),
    /// The confirmation number of the index request NOW (for the hit check made before the queue).
    pub confirmed_now: &'a (dyn Fn() -> Option<u64> + Sync),
    /// The confirmation number for the request the caller captured; `None` once its game is no longer current.
    pub confirmed_captured: &'a (dyn Fn() -> Option<u64> + Sync),
}

impl<H: FeatureHandle> HandleHost<H> {
    /// The handle in the slot, if any.
    pub(crate) fn current(&self) -> Option<Stored<H>> {
        lock(&self.slot).current.clone()
    }

    /// Stores a handle without a build (tests of the code that only reads the current handle).
    #[cfg(test)]
    pub(crate) fn set_for_test(&self, handle: H) {
        let mut slot = lock(&self.slot);
        slot.next_serial += 1;
        let serial = slot.next_serial;
        slot.current = Some(Stored { serial, handle });
    }

    /// Drops the handle (a game switch).
    pub(crate) fn clear(&self) {
        let epoch = {
            let mut slot = lock(&self.slot);
            slot.current = None;
            slot.epoch = slot.epoch.wrapping_add(1);
            slot.epoch
        };
        let mut pending = lock(&self.pending);
        if pending.as_ref().is_some_and(|request| request.epoch != epoch) {
            *pending = None;
        }
    }

    /// Drops the handle but lets a build under way publish its own (a save or a language change invalidates what is
    /// there; unlike a game switch it does not fail the build behind it).
    pub(crate) fn drop_current(&self) {
        lock(&self.slot).current = None;
    }

    /// Whether no build holds the turn now.
    #[cfg(test)]
    pub(crate) fn try_turn(&self) -> bool {
        self.turn.try_lock().is_ok()
    }

    /// The build turn: while it is held no build runs, so the model in the backend is not replaced.
    pub(crate) async fn hold_turn(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.turn.lock().await
    }

    /// Drops the handle only if it is still the one stored under `serial`.
    pub(crate) fn drop_if(&self, serial: u64) {
        let mut slot = lock(&self.slot);
        if slot.current.as_ref().is_some_and(|stored| stored.serial == serial) {
            slot.current = None;
        }
    }

    fn usable(&self, key: &str, now: f64, confirmed: &(dyn Fn() -> Option<u64> + Sync)) -> Option<Stored<H>> {
        let stored = self.current()?;
        (stored.handle.key() == key && !needs_degraded_rebuild(stored.handle.degraded_state(), now, confirmed)).then_some(stored)
    }

    /// The handle for `key`, built from `capture` when needed. The capture was made in the caller's tick, before anything was
    /// awaited or queued.
    pub(crate) async fn ensure<C, Fut>(
        &self,
        key: &str,
        env: &EnsureEnv<'_>,
        capture: C,
        build: impl FnOnce(C) -> Fut,
    ) -> Result<Stored<H>, CommandError>
    where
        Fut: Future<Output = Result<H, CommandError>>,
    {
        if let Some(hit) = self.usable(key, (env.now)(), env.confirmed_now) {
            return Ok(hit);
        }
        let epoch = lock(&self.slot).epoch;
        let cell = {
            let mut pending = lock(&self.pending);
            match pending.as_ref() {
                Some(existing) if existing.key == key && existing.epoch == epoch => existing.cell.clone(),
                _ => {
                    let cell = Arc::new(OnceCell::new());
                    *pending = Some(Pending { key: key.to_owned(), epoch, cell: cell.clone() });
                    cell
                }
            }
        };
        let result = cell
            .get_or_init(|| async {
                let _turn = self.turn.lock().await;
                if lock(&self.slot).epoch != epoch {
                    return Err(CommandError::internal("The game changed while this feature request was queued"));
                }
                // The global check was right for the hit above; once queued, the captured request decides.
                if let Some(again) = self.usable(key, (env.now)(), env.confirmed_captured) {
                    return Ok(again);
                }
                let old = self.current().filter(|stored| stored.handle.key() == key);
                match build(capture).await {
                    Ok(handle) => {
                        let mut slot = lock(&self.slot);
                        if slot.epoch != epoch {
                            return Err(CommandError::internal("The game changed while this feature was being built"));
                        }
                        slot.next_serial += 1;
                        let stored = Stored { serial: slot.next_serial, handle };
                        slot.current = Some(stored.clone());
                        Ok(stored)
                    },
                    Err(error) => {
                        let mut slot = lock(&self.slot);
                        if slot.epoch != epoch {
                            return Err(CommandError::internal("The game changed while this feature was being built"));
                        }
                        let Some(old) = old else { return Err(error) };
                        log::info!("Rebuilding a model that was built without the vanilla pack index failed; keeping the old one: {error}");
                        let tried_at = (env.now)();
                        // The same handle, with its clock moved on (or what is there now, if it was replaced meanwhile).
                        let stored = match slot.current.as_mut().filter(|stored| stored.serial == old.serial) {
                            Some(stored) => {
                                let state = stored.handle.degraded_state_mut();
                                state.tried_at = tried_at;
                                state.cooldown_until = Some(tried_at + DEGRADED_RETRY_MS);
                                stored.clone()
                            }
                            None => old,
                        };
                        Ok(stored)
                    }
                }
            })
            .await
            .clone();
        let mut pending = lock(&self.pending);
        if pending.as_ref().is_some_and(|existing| Arc::ptr_eq(&existing.cell, &cell)) {
            *pending = None;
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    use super::*;

    #[derive(Clone, Debug, PartialEq)]
    struct Fake {
        key: String,
        degraded: DegradedState,
        built: usize,
    }

    impl FeatureHandle for Fake {
        fn key(&self) -> &str {
            &self.key
        }
        fn degraded_state(&self) -> &DegradedState {
            &self.degraded
        }
        fn degraded_state_mut(&mut self) -> &mut DegradedState {
            &mut self.degraded
        }
    }

    fn state(degraded: bool, confirmation: Option<u64>, at: f64) -> DegradedState {
        DegradedState::of(degraded, confirmation, at)
    }

    // The five cases of `test/backend/degradedHandle.node.test.ts`.
    #[test]
    fn a_good_handle_never_asks_the_check_and_is_never_rebuilt() {
        let asked = AtomicUsize::new(0);
        let good = state(false, Some(3), 0.0);
        assert!(!needs_degraded_rebuild(&good, 10.0 * DEGRADED_RETRY_MS, || {
            asked.fetch_add(1, Ordering::SeqCst);
            Some(7)
        }));
        assert_eq!(asked.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn no_rebuild_while_the_index_is_not_confirmed_however_long_it_has_been() {
        assert!(!needs_degraded_rebuild(&state(true, None, 0.0), 100.0 * DEGRADED_RETRY_MS, || None));
    }

    #[test]
    fn rebuilds_at_once_when_the_confirmation_number_differs() {
        assert!(needs_degraded_rebuild(&state(true, None, 5.0), 5.0, || Some(1)));
        assert!(needs_degraded_rebuild(&state(true, Some(1), 5.0), 5.0, || Some(2)));
    }

    #[test]
    fn waits_the_exact_limit_when_the_number_is_the_same_counted_from_the_last_try() {
        let handle = state(true, Some(4), 1000.0);
        assert!(!needs_degraded_rebuild(&handle, 1000.0, || Some(4)));
        assert!(!needs_degraded_rebuild(&handle, 1000.0 + DEGRADED_RETRY_MS - 1.0, || Some(4)));
        assert!(needs_degraded_rebuild(&handle, 1000.0 + DEGRADED_RETRY_MS, || Some(4)));
        let tried = DegradedState { tried_at: 1000.0 + DEGRADED_RETRY_MS, ..handle };
        assert!(!needs_degraded_rebuild(&tried, 1000.0 + DEGRADED_RETRY_MS + 10.0, || Some(4)));
    }

    #[test]
    fn the_cooldown_after_a_failed_rebuild_suppresses_every_retry() {
        let handle = DegradedState { cooldown_until: Some(500.0), ..state(true, None, 0.0) };
        assert!(!needs_degraded_rebuild(&handle, 499.0, || Some(9)));
        assert!(needs_degraded_rebuild(&handle, 500.0, || Some(9)));
    }

    #[test]
    fn the_state_keeps_what_the_build_says() {
        assert_eq!(state(true, Some(9), 12.0), DegradedState { degraded: true, confirmation: Some(9), tried_at: 12.0, cooldown_until: None });
    }

    fn env<'a>(
        now: &'a (dyn Fn() -> f64 + Sync),
        confirmed: &'a (dyn Fn() -> Option<u64> + Sync),
    ) -> EnsureEnv<'a> {
        EnsureEnv { now, confirmed_now: confirmed, confirmed_captured: confirmed }
    }

    fn fake(key: &str, built: usize, degraded: DegradedState) -> Fake {
        Fake { key: key.to_owned(), degraded, built }
    }

    #[tokio::test]
    async fn a_good_handle_is_returned_untouched_and_a_new_key_rebuilds() {
        let host = HandleHost::<Fake>::default();
        let builds = Arc::new(AtomicUsize::new(0));
        let (now, confirmed) = (|| 0.0, || None);
        let env = env(&now, &confirmed);
        let run = |key: &'static str| {
            let builds = builds.clone();
            let host = &host;
            let env = &env;
            async move {
                host.ensure(key, env, (), |()| async move {
                    let n = builds.fetch_add(1, Ordering::SeqCst) + 1;
                    Ok(fake(key, n, state(false, None, 0.0)))
                })
                .await
            }
        };
        assert_eq!(run("a").await.unwrap().handle.built, 1);
        assert_eq!(run("a").await.unwrap().handle.built, 1);
        assert_eq!(builds.load(Ordering::SeqCst), 1);
        assert_eq!(run("b").await.unwrap().handle.built, 2);
        assert_eq!(run("a").await.unwrap().handle.built, 3);
    }

    #[tokio::test]
    async fn two_callers_with_the_same_key_cause_one_build_and_share_its_failure() {
        let host = Arc::new(HandleHost::<Fake>::default());
        let builds = Arc::new(AtomicUsize::new(0));
        let gate = Arc::new(tokio::sync::Notify::new());
        let (now, confirmed) = (|| 0.0, || None);
        let env = env(&now, &confirmed);
        let call = |ok: bool| {
            let (builds, gate, host, env) = (builds.clone(), gate.clone(), host.clone(), &env);
            async move {
                host.ensure("k", env, (), |()| async move {
                    builds.fetch_add(1, Ordering::SeqCst);
                    gate.notified().await;
                    if ok { Ok(fake("k", 1, state(false, None, 0.0))) } else { Err(CommandError::internal("boom")) }
                })
                .await
            }
        };
        // A host that does not share the build waits forever for a gate that opens once: the timeout turns that into a failure.
        let (first, second, _) = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            tokio::join!(call(false), call(true), async {
                while builds.load(Ordering::SeqCst) == 0 {
                    tokio::task::yield_now().await;
                }
                gate.notify_one();
            })
        })
        .await
        .expect("the callers never finished: the build was not shared");
        assert_eq!(builds.load(Ordering::SeqCst), 1);
        assert_eq!(first.unwrap_err().message, "boom");
        assert_eq!(second.unwrap_err().message, "boom");
    }

    #[tokio::test]
    async fn clear_during_a_build_prevents_the_old_game_handle_from_being_published() {
        let host = Arc::new(HandleHost::<Fake>::default());
        let started = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let task = {
            let (host, started, release) = (host.clone(), started.clone(), release.clone());
            tokio::spawn(async move {
                let (now, confirmed) = (|| 0.0, || None);
                let env = env(&now, &confirmed);
                host.ensure("old-game-key", &env, (), |()| async move {
                    started.notify_one();
                    release.notified().await;
                    Ok(fake("old-game-key", 1, state(false, None, 0.0)))
                }).await
            })
        };
        tokio::time::timeout(std::time::Duration::from_secs(2), started.notified())
            .await
            .expect("build did not start");
        host.clear();
        release.notify_one();
        let result = tokio::time::timeout(std::time::Duration::from_secs(2), task)
            .await.expect("stale build did not finish").expect("worker panicked");
        assert_eq!(result.unwrap_err().message, "The game changed while this feature was being built");
        assert!(host.current().is_none());
    }

    #[tokio::test]
    async fn a_different_key_waits_for_the_build_in_flight() {
        let host = Arc::new(HandleHost::<Fake>::default());
        let order = Arc::new(Mutex::new(Vec::<&'static str>::new()));
        let gate = Arc::new(tokio::sync::Notify::new());
        let (now, confirmed) = (|| 0.0, || None);
        let env = env(&now, &confirmed);
        let call = |key: &'static str, wait: bool| {
            let (order, gate, host, env) = (order.clone(), gate.clone(), host.clone(), &env);
            async move {
                host.ensure(key, env, (), |()| async move {
                    order.lock().unwrap().push(key);
                    if wait {
                        gate.notified().await;
                    }
                    order.lock().unwrap().push("end");
                    Ok(fake(key, 1, state(false, None, 0.0)))
                })
                .await
            }
        };
        let (a, b, _) = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            tokio::join!(call("a", true), call("b", false), async {
                while order.lock().unwrap().is_empty() {
                    tokio::task::yield_now().await;
                }
                for _ in 0..20 {
                    tokio::task::yield_now().await;
                }
                assert_eq!(*order.lock().unwrap(), vec!["a"], "b must not start while a builds");
                gate.notify_one();
            })
        })
        .await
        .expect("the builds never finished");
        a.unwrap();
        b.unwrap();
        assert_eq!(*order.lock().unwrap(), vec!["a", "end", "b", "end"]);
    }

    #[tokio::test]
    async fn a_degraded_handle_is_rebuilt_when_the_index_is_confirmed_and_a_failed_rebuild_keeps_the_old_one() {
        use std::sync::atomic::AtomicU64;
        let host = HandleHost::<Fake>::default();
        let clock = AtomicU64::new(0);
        let confirmation = Mutex::new(None::<u64>);
        let now = || clock.load(Ordering::SeqCst) as f64;
        let confirmed = || *confirmation.lock().unwrap();
        let env = env(&now, &confirmed);
        // Built degraded, unconfirmed.
        let built = host.ensure("k", &env, (), |()| async { Ok(fake("k", 1, state(true, None, 0.0))) }).await.unwrap();
        assert_eq!(built.handle.built, 1);
        // Still unconfirmed: the handle is kept, however long it has been.
        clock.store(100_000, Ordering::SeqCst);
        let kept = host.ensure("k", &env, (), |()| async { panic!("must not rebuild") }).await.unwrap();
        assert_eq!(kept.serial, built.serial);
        // Confirmed now, and the rebuild fails: the old handle is kept and the cooldown holds.
        *confirmation.lock().unwrap() = Some(2);
        let old = host.ensure("k", &env, (), |()| async { Err(CommandError::internal("later")) }).await.unwrap();
        assert_eq!(old.serial, built.serial);
        assert_eq!(old.handle.degraded.cooldown_until, Some(100_000.0 + DEGRADED_RETRY_MS));
        let still = host.ensure("k", &env, (), |()| async { panic!("cooling down") }).await.unwrap();
        assert_eq!(still.serial, built.serial);
        // After the cooldown the rebuild runs and replaces the handle with a good one.
        clock.store(100_000 + DEGRADED_RETRY_MS as u64, Ordering::SeqCst);
        let rebuilt = host.ensure("k", &env, (), |()| async { Ok(fake("k", 2, state(false, Some(2), 130_000.0))) }).await.unwrap();
        assert_eq!(rebuilt.handle.built, 2);
        assert_ne!(rebuilt.serial, built.serial);
    }

    #[tokio::test]
    async fn without_an_old_handle_a_failure_is_thrown_and_drop_if_matches_the_serial() {
        let host = HandleHost::<Fake>::default();
        let (now, confirmed) = (|| 0.0, || None);
        let env = env(&now, &confirmed);
        let error = host.ensure("k", &env, (), |()| async { Err(CommandError::internal("nope")) }).await.unwrap_err();
        assert_eq!(error.message, "nope");
        let stored = host.ensure("k", &env, (), |()| async { Ok(fake("k", 1, state(false, None, 0.0))) }).await.unwrap();
        host.drop_if(stored.serial + 1);
        assert!(host.current().is_some());
        host.drop_if(stored.serial);
        assert!(host.current().is_none());
    }
}
