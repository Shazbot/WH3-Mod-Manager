//! The WH3AssetHost manager (S16): the Rust port of the lifecycle and decision parts of `src/wh3AssetHostIpc.ts`
//! (audit part 2): activation and generations, the shared start, reuse of a connected host, the vanilla cache relay,
//! disposal rules and resets, the decision relay, and app exit. Exports, previews and the Unit Painter (steps 1b and 1c)
//! slot into the state below: the FIFO operation queue (`operation_queue`, a `tokio::sync::Mutex` held per operation, a
//! failed operation just releases its slot), the per-host initializer state key (`HostClient::init_state_key`), the
//! output-root attempt (`output_root_attempt`) and the preview registry (`previews`).
//!
//! # Commands (all main-only)
//! - `asset_host_manager_start {ordinal, executable: {pathUnits} | {error}, parentPid, outputRoot?}` -> `{success, error?}`.
//!   The adapter resolves the executable (`resolveWh3AssetHostExecutablePath`, app paths) and passes either its UTF-16
//!   units or the resolve error text. An error is raised where TypeScript raises it: after the running host was disposed,
//!   inside the start attempt (so a concurrent start joins it, and the failed-start handler runs). `outputRoot` is kept
//!   for step 1b (the `model-previews` directory); no `configure` command exists.
//! - `asset_host_manager_stop {ordinal}` -> `{success:true}`.
//! - `asset_host_manager_app_exit {ordinal}` -> `{success:true}`; idempotent; sets shutdown, deactivates, bumps the
//!   generation, clears the starting host and the preview registry, disposes.
//! - `asset_host_decision_respond {requestId, action}` -> `{success, error?}` (no ordinal; see below).
//! - `asset_host_vanilla_cache_respond {requestId, error?}` -> `{success}` (no ordinal).
//!
//! # Events
//! `asset_host_reset`, `asset_host_pid {pid | null}`, `asset_host_decision_request {requestId, decision}`,
//! `asset_host_decision_cancelled {requestId}`, `asset_host_vanilla_cache_request {requestId}`.
//!
//! # Adapter rules (S16-2 implements them)
//! - `ordinal`: a counter starting at 1 per backend instance, taken synchronously at the top of every
//!   `start`/`stop`/`app_exit` (and, in 1b, export) handler, before any await. See `gate.rs`.
//! - Decision requests: if no main window exists (or it is destroyed) or `webContents.send` throws, the adapter
//!   immediately calls `asset_host_decision_respond` with `cancelExport`. Rust needs nothing else for this.
//! - The vanilla cache relay: on `asset_host_vanilla_cache_request` the adapter runs `ensureWh3AssetHostVanillaCache()`
//!   and calls `asset_host_vanilla_cache_respond` with `error` set to the error message on failure.
//! - Forward `asset_host_reset` as `wh3AssetHostReset` and `asset_host_decision_cancelled` as
//!   `wh3AssetHostDecisionCancelled` when a window exists (errors swallowed). Keep the last `asset_host_pid` for the
//!   synchronous exit hook, which kills it and then calls `asset_host_manager_app_exit`.
//! - Respond commands carry no ordinal: respond versus the 110 s timer is safe under the decisions mutex, because
//!   both settle through one removal from one map (whichever removes first wins).
//!
//! # What differs from TypeScript (Rust-only bug fixes, S16 decision 2)
//! 1. An unattributable host error frame (`requestId: ""`) fails the oldest pending request at once (session core).
//! 2. Decisions are kept per session. A failed start that a *newer start superseded* (the lifecycle is active again with
//!    another generation) cancels only its own session's decisions and emits no reset: the stop that made it stale
//!    already sent one. A failed start that is merely stale (stopped, nothing started since) keeps today's behaviour
//!    (dispose, reset): the scenario table pins both.
//! 3. Every decision settled by anything but a successful respond emits `asset_host_decision_cancelled`, before the
//!    host is disposed and before the reset.
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use serde::Serialize;
use tokio::sync::watch;

use crate::events::{BackendEvent, EventSink};

mod clock;
mod commands;
mod decisions;
mod events;
mod gate;
mod launcher;
mod lifecycle;
#[cfg(test)]
mod tests;

pub(crate) use commands::commands;
pub(crate) use events::{
    AssetHostDecisionCancelled, AssetHostDecisionRequest, AssetHostPid, AssetHostReset,
    AssetHostVanillaCacheRequest,
};

use clock::{Clock, TokioClock};
use decisions::PendingDecision;
use gate::{Gate, LOST_ORDINAL_TIMEOUT};
use launcher::{HostLauncher, HostSession, RealLauncher};

/// `DECISION_RESPONSE_TIMEOUT_MS`.
pub(crate) const DECISION_TIMEOUT: Duration = Duration::from_millis(110_000);
/// `DEFAULT_REQUEST_TIMEOUT_MS`.
pub(crate) const REQUEST_TIMEOUT: Duration = Duration::from_millis(120_000);

#[derive(Clone)]
pub(crate) struct ManagerConfig {
    pub(crate) decision_timeout: Duration,
    pub(crate) gate_lost_after: Duration,
    pub(crate) request_timeout: Duration,
}

impl Default for ManagerConfig {
    fn default() -> Self {
        Self {
            decision_timeout: DECISION_TIMEOUT,
            gate_lost_after: LOST_ORDINAL_TIMEOUT,
            request_timeout: REQUEST_TIMEOUT,
        }
    }
}

/// One host client: the TypeScript `Wh3AssetHostClientApi` plus what the manager tracks around it. The same object is
/// the starting client and, once published, the running host.
pub(crate) struct HostClient {
    #[allow(dead_code)] // 1b: operations identify their host
    pub(crate) id: u64,
    pub(crate) session_id: String,
    pub(crate) session: Arc<dyn HostSession>,
    disposed: AtomicBool,
    disposed_tx: watch::Sender<bool>,
    pid_announced: AtomicBool,
    /// The capabilities the host reported in hello.
    capabilities: Mutex<HashSet<String>>,
    /// The per-host initializer state key (`Wh3AssetHostPackInitializer.initializedStateKey`); 1b fills it.
    #[allow(dead_code)]
    pub(crate) init_state_key: Mutex<Option<String>>,
}

impl HostClient {
    #[allow(dead_code)] // 1b: `hasCapability("exportModel.ddsTextures")`
    pub(crate) fn has_capability(&self, capability: &str) -> bool {
        self.capabilities
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .contains(capability)
    }
}

pub(crate) type StartOutcome = Result<Arc<HostClient>, String>;

pub(crate) struct Starting {
    pub(crate) id: u64,
    pub(crate) generation: u32,
    pub(crate) rx: watch::Receiver<Option<StartOutcome>>,
}

/// The module state of `wh3AssetHostIpc.ts` that the lifecycle reads and writes together.
#[derive(Default)]
pub(crate) struct State {
    /// `hostLifecycleActive`.
    pub(crate) active: bool,
    /// `hostLifecycleGeneration`.
    pub(crate) generation: u32,
    /// `hostShutdownRequested`; never reset.
    pub(crate) shutdown: bool,
    /// `runningHost`.
    pub(crate) running: Option<Arc<HostClient>>,
    /// `startingHost` / `startingHostGeneration`.
    pub(crate) starting: Option<Starting>,
    /// `startingHostClient`.
    pub(crate) starting_client: Option<Arc<HostClient>>,
}

/// Step 1b: a registered preview.
#[allow(dead_code)]
pub(crate) struct PreviewRecord {
    pub(crate) directory: PathBuf,
}

/// Step 1b: the memoized preparation of `<userData>/model-previews` (bug fix 4: a failure is not cached).
#[allow(dead_code)]
pub(crate) struct OutputRootAttempt;

pub(crate) struct Inner {
    sink: Arc<dyn EventSink>,
    launcher: Mutex<Arc<dyn HostLauncher>>,
    clock: Arc<dyn Clock>,
    config: ManagerConfig,
    gate: Gate,
    state: Mutex<State>,
    decisions: Mutex<Vec<PendingDecision>>,
    vanilla_waits:
        Mutex<std::collections::HashMap<String, tokio::sync::oneshot::Sender<Result<(), String>>>>,
    next_id: AtomicU64,
    /// Step 1b: the FIFO operation queue (`previewExportQueue`).
    #[allow(dead_code)]
    pub(crate) operation_queue: tokio::sync::Mutex<()>,
    #[allow(dead_code)]
    pub(crate) output_root: Mutex<Option<String>>,
    #[allow(dead_code)]
    pub(crate) output_root_attempt: tokio::sync::Mutex<Option<OutputRootAttempt>>,
    #[allow(dead_code)]
    pub(crate) previews: Mutex<std::collections::HashMap<String, PreviewRecord>>,
}

/// `Shared.asset_host_manager`. Cheap to clone.
#[derive(Clone)]
pub(crate) struct AssetHostManager {
    pub(crate) inner: Arc<Inner>,
}

impl AssetHostManager {
    pub(crate) fn new(sink: Arc<dyn EventSink>) -> Self {
        Self::with_parts(
            sink,
            Arc::new(RealLauncher::default()),
            Arc::new(TokioClock),
            ManagerConfig::default(),
        )
    }

    pub(crate) fn with_parts(
        sink: Arc<dyn EventSink>,
        launcher: Arc<dyn HostLauncher>,
        clock: Arc<dyn Clock>,
        config: ManagerConfig,
    ) -> Self {
        let gate = Gate::new(clock.clone(), config.gate_lost_after);
        Self {
            inner: Arc::new(Inner {
                sink,
                launcher: Mutex::new(launcher),
                clock,
                config,
                gate,
                state: Mutex::new(State::default()),
                decisions: Mutex::new(Vec::new()),
                vanilla_waits: Mutex::new(Default::default()),
                next_id: AtomicU64::new(1),
                operation_queue: tokio::sync::Mutex::new(()),
                output_root: Mutex::new(None),
                output_root_attempt: tokio::sync::Mutex::new(None),
                previews: Mutex::new(Default::default()),
            }),
        }
    }
}

impl Inner {
    pub(crate) fn state(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(crate) fn emit<E: BackendEvent + Serialize>(&self, event: &E) {
        match serde_json::to_string(event) {
            Ok(json) => self.sink.emit(E::NAME, json),
            Err(error) => log::error!("event {} failed to serialise: {error}", E::NAME),
        }
    }

    pub(crate) fn next_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::SeqCst)
    }

    pub(crate) fn weak(self: &Arc<Self>) -> Weak<Inner> {
        Arc::downgrade(self)
    }
}
