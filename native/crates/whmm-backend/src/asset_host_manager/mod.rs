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
//! - `asset_host_painter_export {ordinal, assetPath, variantSelections, textures, projectState, targetPackPath,
//!   snapshot, schemaPath?, vanillaPackNames?, dataFolder?}` consumes RGBA buffers; queued with Visuals. If no target
//!   path is supplied it emits the save-path request and holds the queue slot until `asset_host_painter_save_path_respond`.
//! - `asset_host_painter_save_path_respond {requestId, filePath?}` -> `{success, error?}`; no ordinal.
//! - `asset_host_painter_open {packPath}` -> project metadata with decoded texture buffers; no ordinal or host.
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
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::time::{Duration, Instant};

use serde::Serialize;
use tokio::sync::watch;
#[cfg(test)]
use tokio::sync::Notify;

use crate::events::{BackendEvent, EventSink};

mod clock;
mod commands;
mod decisions;
mod events;
mod exports;
mod gate;
mod js;
mod launcher;
mod lifecycle;
mod painter;
mod previews;
mod sanitize;
#[cfg(test)]
mod tests;
mod win32;

pub(crate) use commands::{
    asset_host_decision_respond, asset_host_manager_app_exit, asset_host_manager_stop, asset_host_painter_open,
    asset_host_painter_save_path_respond, asset_host_preview_release, asset_host_preview_timing_report, commands,
    AssetHostManagerResult, AssetHostOrdinalArgs,
};
pub(crate) use exports::{
    AssetHostAnimationCatalogArgs, AssetHostBatchResult, AssetHostCatalogResult, AssetHostExportAnimationsArgs,
    AssetHostExportBatchArgs, AssetHostExportModelArgs, AssetHostExportResult, AssetHostPackPathsError,
    AssetHostSnapshot,
};
pub(crate) use js::JsValue;
pub(crate) use launcher::BoxFut;
pub(crate) use lifecycle::StartInputs;
pub(crate) use painter::{
    AssetHostPainterExportArgs, AssetHostPainterOpenArgs, AssetHostPainterSavePathRespondArgs, PainterResult,
};
pub(crate) use sanitize::{normalize_asset_path, sanitize_variant_selections, AssetPath};
pub(crate) use win32::dedupe_pack_paths;
pub(crate) use events::{
    AssetHostDecisionCancelled, AssetHostDecisionRequest, AssetHostPainterSavePathRequest,
    AssetHostPid, AssetHostReset,
};

use clock::{Clock, TokioClock};
use decisions::PendingDecision;
use gate::{Gate, LOST_ORDINAL_TIMEOUT};
use launcher::{HostLauncher, HostSession, RealLauncher};

/// `DECISION_RESPONSE_TIMEOUT_MS`.
pub(crate) const DECISION_TIMEOUT: Duration = Duration::from_millis(110_000);
/// `DEFAULT_REQUEST_TIMEOUT_MS`.
pub(crate) const REQUEST_TIMEOUT: Duration = Duration::from_millis(120_000);
/// Unit Painter can spend several minutes rasterizing a paint project.
pub(crate) const PAINTER_REQUEST_TIMEOUT: Duration = Duration::from_secs(600);

#[derive(Clone)]
pub(crate) struct ManagerConfig {
    pub(crate) decision_timeout: Duration,
    pub(crate) gate_lost_after: Duration,
    pub(crate) request_timeout: Duration,
    /// Dedicated timeout for `exportPaintedVariant`; tests can shorten it without changing manager defaults.
    pub(crate) painter_request_timeout: Duration,
    /// `process.platform === "win32"` for the export operations: `cfg!(windows)`; tests turn it on to run the scenario
    /// table on every platform (and off to run the platform rows).
    pub(crate) windows: bool,
    /// Test seam: receives `register:<id>` and `revoke:<id>` at the moment the preview registry changes, so the scenario
    /// driver can order them among its other events (the TypeScript driver logs the same two events).
    pub(crate) trace: Option<Arc<dyn Fn(String) + Send + Sync>>,
    /// Narrow scenario-driver hooks for Unit Painter's writer and generation boundary.
    #[cfg(test)]
    pub(crate) painter_write_error: Option<String>,
    #[cfg(test)]
    pub(crate) painter_pack_write: Option<Arc<dyn Fn(String, Vec<String>) + Send + Sync>>,
    #[cfg(test)]
    pub(crate) painter_build_hold: Option<(Arc<Notify>, Arc<Notify>)>,
}

impl Default for ManagerConfig {
    fn default() -> Self {
        Self {
            decision_timeout: DECISION_TIMEOUT,
            gate_lost_after: LOST_ORDINAL_TIMEOUT,
            request_timeout: REQUEST_TIMEOUT,
            painter_request_timeout: PAINTER_REQUEST_TIMEOUT,
            windows: cfg!(windows),
            trace: None,
            #[cfg(test)]
            painter_write_error: None,
            #[cfg(test)]
            painter_pack_write: None,
            #[cfg(test)]
            painter_build_hold: None,
        }
    }
}

/// One host client: the TypeScript `Wh3AssetHostClientApi` plus what the manager tracks around it. The same object is
/// the starting client and, once published, the running host.
pub(crate) struct HostClient {
    #[allow(dead_code)]
    pub(crate) id: u64,
    pub(crate) session_id: String,
    pub(crate) session: Arc<dyn HostSession>,
    disposed: AtomicBool,
    disposed_tx: watch::Sender<bool>,
    pid_announced: AtomicBool,
    /// The capabilities the host reported in hello.
    capabilities: Mutex<HashSet<String>>,
    /// The per-host initializer state key (`Wh3AssetHostPackInitializer.initializedStateKey`).
    pub(crate) init_state_key: Mutex<Option<String>>,
}

impl HostClient {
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

/// `ensureWh3AssetHostVanillaCache`, run after hello.
pub(crate) type VanillaWarmup = Arc<dyn Fn() -> BoxFut<Result<(), String>> + Send + Sync>;
/// Sees every event the manager emits, to forward the window notices.
pub(crate) type EventRouter = Box<dyn Fn(&str, &str) + Send + Sync>;

pub(crate) struct Inner {
    sink: Arc<dyn EventSink>,
    warmup: OnceLock<VanillaWarmup>,
    router: OnceLock<EventRouter>,
    /// Ordinals handed out to the shells.
    issued: AtomicU32,
    launcher: Mutex<Arc<dyn HostLauncher>>,
    clock: Arc<dyn Clock>,
    config: ManagerConfig,
    gate: Gate,
    state: Mutex<State>,
    decisions: Mutex<Vec<PendingDecision>>,
    /// Test seam: without a warmup the manager asks for one with an event and waits for the answer.
    #[cfg(test)]
    vanilla_waits:
        Mutex<std::collections::HashMap<String, tokio::sync::oneshot::Sender<Result<(), String>>>>,
    /// Save dialogs are serviced by a separate main-only response command while the export owns the queue slot.
    painter_saves: Mutex<
        std::collections::HashMap<
            String,
            tokio::sync::oneshot::Sender<Result<Option<String>, String>>,
        >,
    >,
    next_id: AtomicU64,
    /// The FIFO operation queue (`previewExportQueue`): a fair mutex held per operation, so a failed operation just
    /// releases its slot.
    pub(crate) operation_queue: Arc<tokio::sync::Mutex<()>>,
    /// What the last `asset_host_manager_start` passed; an export that has to start a host uses it (`startHost` resolves
    /// the executable itself in TypeScript, the adapter resolves it in Rust's design).
    pub(crate) start_inputs: Mutex<Option<lifecycle::StartInputs>>,
    /// Whether `<userData>/model-previews` was prepared this run. Bug fix 4: only a success is remembered.
    pub(crate) output_root_prepared: tokio::sync::Mutex<bool>,
    /// The preview registry in registration order (`previews` plus the protocol's roots and serve timings).
    pub(crate) previews: Mutex<Vec<previews::PreviewEntry>>,
    /// The origin of the serve timings (`performance.now()`).
    epoch: Instant,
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
                warmup: OnceLock::new(),
                router: OnceLock::new(),
                issued: AtomicU32::new(0),
                launcher: Mutex::new(launcher),
                clock,
                config,
                gate,
                state: Mutex::new(State::default()),
                decisions: Mutex::new(Vec::new()),
                #[cfg(test)]
                vanilla_waits: Mutex::new(Default::default()),
                painter_saves: Mutex::new(Default::default()),
                next_id: AtomicU64::new(1),
                operation_queue: Arc::new(tokio::sync::Mutex::new(())),
                start_inputs: Mutex::new(None),
                output_root_prepared: tokio::sync::Mutex::new(false),
                previews: Mutex::new(Vec::new()),
                epoch: Instant::now(),
            }),
        }
    }
}

impl AssetHostManager {
    pub(crate) fn set_warmup(&self, warmup: VanillaWarmup) {
        let _ = self.inner.warmup.set(warmup);
    }

    pub(crate) fn set_router(&self, router: EventRouter) {
        let _ = self.inner.router.set(router);
    }

    pub(crate) fn next_ordinal(&self) -> u32 {
        self.inner.issued.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// Uses up the ordinal of a call that ends before it reaches the manager.
    pub(crate) async fn skip_ordinal(&self, ordinal: u32) {
        drop(self.inner.gate.enter(ordinal).await);
    }

    pub(crate) fn windows(&self) -> bool {
        self.inner.config.windows
    }

    /// A handle that does not keep the manager alive.
    pub(crate) fn downgrade(&self) -> WeakAssetHostManager {
        WeakAssetHostManager(Arc::downgrade(&self.inner))
    }
}

pub(crate) struct WeakAssetHostManager(Weak<Inner>);

impl WeakAssetHostManager {
    pub(crate) fn upgrade(&self) -> Option<AssetHostManager> {
        self.0.upgrade().map(|inner| AssetHostManager { inner })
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
            Ok(json) => {
                if let Some(router) = self.router.get() {
                    router(E::NAME, &json);
                }
                self.sink.emit(E::NAME, json)
            }
            Err(error) => log::error!("event {} failed to serialise: {error}", E::NAME),
        }
    }

    /// Milliseconds since the manager was created: the `performance.now()` of the serve timings.
    pub(crate) fn now_ms(&self) -> f64 {
        self.epoch.elapsed().as_secs_f64() * 1000.0
    }

    pub(crate) fn trace(&self, line: impl FnOnce() -> String) {
        if let Some(trace) = &self.config.trace {
            trace(line());
        }
    }

    pub(crate) fn next_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::SeqCst)
    }

    pub(crate) fn weak(self: &Arc<Self>) -> Weak<Inner> {
        Arc::downgrade(self)
    }
}
