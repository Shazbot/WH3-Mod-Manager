use std::collections::HashMap;
use std::future::Future;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::pin::Pin;
use std::sync::{Arc, Mutex, OnceLock};
use std::task::{Context, Poll};
use std::time::Duration;

use tokio::sync::{oneshot, watch};

use crate::error::CommandError;
use crate::events::{BackendEvent, EventSink};
use crate::registry::{BufferFuture, Command, Invoke};

/// Set once by a program whose allocator keeps freed memory: hands the calling thread's back to the system.
static ALLOCATOR_COLLECT: OnceLock<fn()> = OnceLock::new();
/// The backend pool, whose threads each have freed memory of their own to hand back.
static COLLECT_POOL: OnceLock<Arc<rayon::ThreadPool>> = OnceLock::new();
static COLLECTOR: Collector = Collector::new();

/// Long enough for the caller of a heavy job to have sent and dropped its result.
const ALLOCATOR_COLLECT_DELAY: Duration = Duration::from_secs(2);

pub fn set_allocator_collect(collect: fn()) {
    let _ = ALLOCATOR_COLLECT.set(collect);
}

/// Runs the collect hook, when one is set, shortly afterwards on every pool thread and on a helper thread. Requests are
/// coalesced; pool threads take it between their jobs and only the helper thread waits for them.
pub(crate) fn collect_allocator_later() {
    let Some(&collect) = ALLOCATOR_COLLECT.get() else { return };
    COLLECTOR.request(ALLOCATOR_COLLECT_DELAY, move || {
        if let Some(pool) = COLLECT_POOL.get() {
            pool.broadcast(|_| collect());
        }
        collect();
    });
}

/// Calls [`collect_allocator_later`] when dropped: for a heavy job that ends on any path.
pub(crate) struct CollectAfter;

impl Drop for CollectAfter {
    fn drop(&mut self) {
        collect_allocator_later();
    }
}

/// At most one thread and one pending run, with a run after the last request.
struct Collector {
    state: Mutex<CollectorState>,
}

struct CollectorState {
    requested: bool,
    running: bool,
}

impl Collector {
    const fn new() -> Self {
        Self { state: Mutex::new(CollectorState { requested: false, running: false }) }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, CollectorState> {
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Runs `collect` after `delay` on the helper thread, which is started if none is waiting or running. A request made
    /// while it runs makes it run once more. The thread is detached: it delays neither the caller nor the exit.
    fn request(&'static self, delay: Duration, collect: impl Fn() + Send + 'static) {
        {
            let mut state = self.state();
            state.requested = true;
            if std::mem::replace(&mut state.running, true) {
                return;
            }
        }
        let spawned = std::thread::Builder::new().name("whmm-allocator-collect".into()).spawn(move || loop {
            std::thread::sleep(delay);
            self.state().requested = false;
            collect();
            let mut state = self.state();
            if !state.requested {
                state.running = false;
                return;
            }
        });
        if spawned.is_err() {
            self.state().running = false;
        }
    }
}

/// Cancellation handle shared by `Backend::cancel` and the running command.
#[derive(Clone)]
pub struct CancelToken {
    tx: Arc<watch::Sender<bool>>,
}

impl CancelToken {
    pub(crate) fn new() -> Self {
        Self {
            tx: Arc::new(watch::channel(false).0),
        }
    }
    pub fn cancel(&self) {
        self.tx.send_replace(true);
    }
    pub fn is_cancelled(&self) -> bool {
        *self.tx.borrow()
    }
    /// Resolves once cancelled (immediately if it already was).
    pub async fn cancelled(&self) {
        let mut rx = self.tx.subscribe();
        let _ = rx.wait_for(|cancelled| *cancelled).await;
    }
}

/// State shared by every command. **Later slices add fields here** (app settings, caches, open packs); keep them
/// behind interior mutability, the `Backend` is `Send + Sync` and cloned freely.
pub(crate) struct Shared {
    pub(crate) version: String,
    pub(crate) sink: Arc<dyn EventSink>,
    /// `request_id -> token` of in-flight requests.
    pub(crate) cancels: Mutex<HashMap<String, CancelToken>>,
    pub(crate) commands: HashMap<&'static str, Command>,
    pool: OnceLock<Arc<rayon::ThreadPool>>,
    /// Open vanilla cache readers (F2a), keyed by normalised path.
    pub(crate) caches: crate::vanilla_cache::CacheRegistry,
    /// The current skills model (S3b-1).
    pub(crate) skills: crate::skills::SkillsState,
    /// The current technology model (S3b-2).
    pub(crate) tech: crate::tech::TechState,
    /// The current unit viewer model (S3c).
    pub(crate) unit_viewer: crate::unit_viewer::UnitViewerState,
    /// The current ancillaries model (S3d-1).
    pub(crate) ancillaries: crate::ancillaries::AncillariesState,
    /// The current buildings model (S3d-2).
    pub(crate) buildings: crate::buildings::BuildingsState,
    /// The cached campaign map (S3e).
    pub(crate) esf_map: crate::esf_map::EsfMapState,
    /// The Mixer startpos builds in flight (S22-1).
    pub(crate) mixer_startpos: crate::mixer_startpos::MixerStartposState,
    /// Open packs of the pack viewer (S4b-1).
    pub(crate) packs: Arc<crate::packs::PackRegistry>,
    /// Waited-for Workshop downloads of the running `steam_download_wait_start` commands (S13).
    pub(crate) download_waits: crate::steam_worker::DownloadWaits,
    /// The open Visuals sessions (S17-1b).
    pub(crate) visuals_sessions: crate::visuals_session::VisualsSessions,
    /// The Visuals DDS hover previews (S17-1c).
    pub(crate) visuals_dds: crate::visuals_session::DdsPreviews,
    /// The Unit Viewer helper sessions (S17-1c).
    pub(crate) uv_helper_sessions: crate::visuals_session::UvHelperSessions,
    /// The WH3AssetHost lifecycle, decision relay and Visuals/Unit Painter operations (S16).
    pub(crate) asset_host_manager: crate::asset_host_manager::AssetHostManager,
    /// Open Workshop optimizer runs (S20-1b), scoped to this backend instance.
    pub(crate) workshop_optimizer: crate::workshop_optimizer::optimizer::OptimizerHandles,
    /// Analysis results for pack compression, scoped to this backend instance (S21-1a).
    pub(crate) pack_compression: crate::pack_compression::cache::AnalysisCache,
    /// One optimizer background run shared across all optimizer handles (S21).
    pub(crate) workshop_background: crate::workshop_staging::background::BackgroundOptimizer,
    pub(crate) workshop_staging_progress: crate::workshop_staging::progress::OptimizerProgressObservers,
    /// Persistent Workshop optimizer scheduler (S23).
    pub(crate) workshop_optimizer_background:
        Arc<crate::workshop_optimizer::background::scheduler::Scheduler>,
    /// The control server's pushed state and pending round trips (S24-1b).
    pub(crate) app_control: Arc<crate::app_control::hub::Hub>,
    /// The app shell state: platform facts, flags, the log file (T1).
    pub(crate) app: Arc<crate::app::AppState>,
    // More caches / open packs go here.
}

/// Long-lived backend: one per process (Electron main) or per app (Tauri).
#[derive(Clone)]
pub struct Backend {
    pub(crate) shared: Arc<Shared>,
}

/// Removes the cancellation entry when the request ends, however it ends.
pub(crate) struct CancelGuard<'a> {
    backend: &'a Backend,
    request_id: Option<String>,
}

impl Drop for CancelGuard<'_> {
    fn drop(&mut self) {
        if let Some(id) = &self.request_id {
            if let Ok(mut map) = self.backend.shared.cancels.lock() {
                map.remove(id);
            }
        }
    }
}

impl Backend {
    pub fn new(version: impl Into<String>, sink: Arc<dyn EventSink>) -> Self {
        Self::with_commands(version, sink, crate::commands::all_commands())
    }

    pub fn with_commands(
        version: impl Into<String>,
        sink: Arc<dyn EventSink>,
        commands: Vec<Command>,
    ) -> Self {
        let commands = commands.into_iter().map(|c| (c.name, c)).collect();
        let asset_host_manager = crate::asset_host_manager::AssetHostManager::new(sink.clone());
        let packs = Arc::new(crate::packs::PackRegistry::default());
        let app = Arc::new(crate::app::AppState::with_packs(sink.clone(), packs.clone()));
        let app_control: Arc<crate::app_control::hub::Hub> = Arc::default();
        app.attach_control(app_control.clone());
        let shared = Arc::new(Shared {
                version: version.into(),
                sink,
                cancels: Mutex::new(HashMap::new()),
                commands,
                pool: OnceLock::new(),
                caches: Default::default(),
                skills: Default::default(),
                tech: Default::default(),
                unit_viewer: Default::default(),
                ancillaries: Default::default(),
                buildings: Default::default(),
                esf_map: Default::default(),
                mixer_startpos: Default::default(),
                packs,
                download_waits: Default::default(),
                visuals_sessions: Default::default(),
                visuals_dds: Default::default(),
                uv_helper_sessions: Default::default(),
                asset_host_manager,
                workshop_optimizer: Default::default(),
                pack_compression: Default::default(),
                workshop_background: Default::default(),
                workshop_staging_progress: Default::default(),
                workshop_optimizer_background: Arc::default(),
                app_control,
                app,
            });
        shared.app.feature.attach_sessions(Arc::downgrade(&shared));
        let weak = Arc::downgrade(&shared);
        shared.asset_host_manager.set_warmup(Arc::new(move || {
            let weak = weak.clone();
            Box::pin(async move {
                match weak.upgrade() {
                    Some(shared) => crate::app::asset_host::warm_vanilla_cache(&Backend { shared }).await,
                    None => Ok(()),
                }
            })
        }));
        let (app_state, manager) = (shared.app.clone(), shared.asset_host_manager.downgrade());
        shared.asset_host_manager.set_router(Box::new(move |name, payload| {
            crate::app::asset_host::route_event(&app_state, manager.upgrade(), name, payload);
        }));
        Self { shared }
    }

    /// A context for work the shell starts itself (no request id): cancel it through the returned token's owner.
    pub(crate) fn standalone_context(&self) -> CommandContext {
        CommandContext { backend: self.clone(), request_id: None, token: CancelToken::new(), tap: None }
    }

    /// A context whose cancellation is `token` (a launch's quit token).
    pub(crate) fn context_with_token(&self, token: CancelToken) -> CommandContext {
        CommandContext { backend: self.clone(), request_id: None, token, tap: None }
    }

    /// A context for a command a launch runs in-process: cancelled with `token`, carrying `request_id`, and every event
    /// it emits is also handed to `tap` (event name, payload JSON), so the launch sees the progress it would otherwise
    /// only get from the sink.
    pub(crate) fn tapped_context(&self, token: CancelToken, request_id: &str, tap: EventTap) -> CommandContext {
        CommandContext { backend: self.clone(), request_id: Some(request_id.to_owned()), token, tap: Some(tap) }
    }

    pub fn version(&self) -> &str {
        &self.shared.version
    }

    /// Sorted command names.
    pub fn command_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .shared
            .commands
            .keys()
            .map(|n| (*n).to_string())
            .collect();
        names.sort();
        names
    }

    /// The pool for CPU-heavy command work. Created on first use with whmm-core's default thread count.
    pub fn pool(&self) -> &Arc<rayon::ThreadPool> {
        self.shared.pool.get_or_init(|| {
            let pool = Arc::new(
                rayon::ThreadPoolBuilder::new()
                    .num_threads(whmm_core::codec_bench::default_threads())
                    .thread_name(|i| format!("whmm-backend-{i}"))
                    .build()
                    .expect("backend rayon pool"),
            );
            if ALLOCATOR_COLLECT.get().is_some() {
                let _ = COLLECT_POOL.set(pool.clone());
            }
            pool
        })
    }

    /// Runs `f` on the rayon pool and awaits it. A panic in `f` becomes `INTERNAL`.
    pub async fn spawn_cpu<T: Send + 'static>(
        &self,
        f: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, CommandError> {
        let (tx, rx) = oneshot::channel();
        self.pool().spawn(move || {
            let _ = tx.send(catch_unwind(AssertUnwindSafe(f)));
        });
        match rx.await {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(payload)) => Err(CommandError::internal(panic_message(payload.as_ref()))),
            Err(_) => Err(CommandError::internal("CPU task was dropped")),
        }
    }

    /// [`Backend::spawn_cpu`] for a job that can allocate a lot (a build, search, check or save): what it freed goes back
    /// to the system shortly afterwards.
    pub(crate) async fn spawn_heavy<T: Send + 'static>(
        &self,
        f: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, CommandError> {
        let after = CollectAfter;
        self.spawn_cpu(move || {
            let _after = after;
            f()
        })
        .await
    }

    /// Drops every model, the cached map and every open vanilla reader; the backend stays usable and rebuilds on
    /// demand. For a process that outlives a backend's usefulness (tests, benchmarks); the app never needs it.
    pub fn release_memory(&self) {
        let shared = &self.shared;
        shared.skills.clear();
        shared.tech.clear();
        shared.unit_viewer.clear();
        shared.ancillaries.clear();
        shared.buildings.clear();
        shared.esf_map.clear();
        shared.caches.clear();
        shared.packs.clear();
        shared.visuals_sessions.clear();
        shared.visuals_dds.clear();
        shared.uv_helper_sessions.clear();
        shared.pack_compression.clear();
    }

    /// Requests cancellation of an in-flight request. Unknown ids are ignored.
    pub fn cancel(&self, request_id: &str) {
        let token = self
            .shared
            .cancels
            .lock()
            .ok()
            .and_then(|m| m.get(request_id).cloned());
        if let Some(token) = token {
            token.cancel();
        }
    }

    /// Registers the request id (when given) and builds the command context. The guard removes the registration.
    pub(crate) fn begin(
        &self,
        request_id: Option<&str>,
    ) -> Result<(CommandContext, Option<CancelGuard<'_>>), CommandError> {
        let token = CancelToken::new();
        let guard = match request_id {
            Some(id) => {
                let mut map = self
                    .shared
                    .cancels
                    .lock()
                    .map_err(|_| CommandError::internal("cancel registry poisoned"))?;
                if map.contains_key(id) {
                    return Err(CommandError::invalid_args(format!(
                        "Request id {id} is already in flight"
                    )));
                }
                map.insert(id.to_string(), token.clone());
                Some(CancelGuard {
                    backend: self,
                    request_id: Some(id.to_string()),
                })
            }
            None => None,
        };
        Ok((
            CommandContext {
                backend: self.clone(),
                request_id: request_id.map(str::to_string),
                token,
                tap: None,
            },
            guard,
        ))
    }

    /// Runs one command. `args_json` is the serialised args struct; the result is the serialised return value. A buffer
    /// command is `INVALID_ARGS` here: use [`Backend::call_with_buffers`].
    pub async fn call(
        &self,
        name: &str,
        args_json: &str,
        request_id: Option<&str>,
    ) -> Result<String, CommandError> {
        let command = self
            .shared
            .commands
            .get(name)
            .ok_or_else(|| CommandError::unknown_command(name))?;
        let Invoke::Plain(invoke) = &command.invoke else {
            return Err(CommandError::invalid_args(format!(
                "Command '{name}' takes buffers: call it with commandWithBuffers."
            )));
        };
        let (ctx, _guard) = self.begin(request_id)?;
        let fut = std::panic::catch_unwind(AssertUnwindSafe(|| invoke(ctx, args_json.to_string())))
            .map_err(|p| CommandError::internal(panic_message(p.as_ref())))?;
        CatchPanic { fut }.await
    }

    /// Runs one plain command under an already-registered context (same cancel token, request id and events), without
    /// registering the request id a second time.
    pub(crate) async fn call_in(
        &self,
        ctx: &CommandContext,
        name: &str,
        args_json: &str,
    ) -> Result<String, CommandError> {
        let command = self
            .shared
            .commands
            .get(name)
            .ok_or_else(|| CommandError::unknown_command(name))?;
        let Invoke::Plain(invoke) = &command.invoke else {
            return Err(CommandError::invalid_args(format!(
                "Command '{name}' takes buffers: call it with commandWithBuffers."
            )));
        };
        let fut = std::panic::catch_unwind(AssertUnwindSafe(|| {
            invoke(ctx.clone(), args_json.to_string())
        }))
        .map_err(|p| CommandError::internal(panic_message(p.as_ref())))?;
        CatchPanic { fut }.await
    }

    /// [`Backend::call`] for a caller inside the backend: the typed command function instead of its name and JSON, under
    /// the same rules (the request id is registered while it runs and refused when in flight, and a panic is `INTERNAL`).
    pub(crate) async fn run<T, F>(
        &self,
        request_id: Option<&str>,
        command: impl FnOnce(CommandContext) -> F,
    ) -> Result<T, CommandError>
    where
        F: Future<Output = Result<T, CommandError>> + Send + 'static,
    {
        let (ctx, _guard) = self.begin(request_id)?;
        catch_command(ctx, command).await
    }

    /// [`Backend::call_in`] likewise: the command shares the caller's context, so its request id is not registered again.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) async fn run_in<T, F>(
        &self,
        ctx: &CommandContext,
        command: impl FnOnce(CommandContext) -> F,
    ) -> Result<T, CommandError>
    where
        F: Future<Output = Result<T, CommandError>> + Send + 'static,
    {
        catch_command(ctx.clone(), command).await
    }

    /// Runs one buffer command: `buffers` are the byte attachments the args refer to as `{"$buffer": i}` (owned copies:
    /// the caller copies them out of JavaScript before the call), and the result carries the buffers the command
    /// returns. A plain command is `INVALID_ARGS` here: use [`Backend::call`].
    pub async fn call_with_buffers(
        &self,
        name: &str,
        args_json: &str,
        buffers: Vec<Vec<u8>>,
        request_id: Option<&str>,
    ) -> Result<(String, Vec<Vec<u8>>), CommandError> {
        let command = self
            .shared
            .commands
            .get(name)
            .ok_or_else(|| CommandError::unknown_command(name))?;
        let Invoke::Buffers(invoke) = &command.invoke else {
            return Err(CommandError::invalid_args(format!(
                "Command '{name}' does not take buffers: call it with command."
            )));
        };
        let (ctx, _guard) = self.begin(request_id)?;
        let fut = std::panic::catch_unwind(AssertUnwindSafe(|| {
            invoke(ctx, args_json.to_string(), buffers)
        }))
        .map_err(|p| CommandError::internal(panic_message(p.as_ref())))?;
        CatchBufferPanic { fut }.await
    }
}

#[cfg(test)]
mod allocator_collect_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn collector() -> &'static Collector {
        Box::leak(Box::new(Collector::new()))
    }

    fn idle(collector: &Collector) {
        for _ in 0..500 {
            if !collector.state().running {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the collect thread did not end");
    }

    #[test]
    fn requests_before_the_run_are_one_run_and_a_request_during_it_is_one_more() {
        let collector = collector();
        let runs = Arc::new(AtomicUsize::new(0));
        let (entered_tx, entered) = std::sync::mpsc::channel();
        let (release, gate) = std::sync::mpsc::channel::<()>();
        let counted = runs.clone();
        let gate = Mutex::new(gate);
        let collect = move || {
            counted.fetch_add(1, Ordering::SeqCst);
            entered_tx.send(()).unwrap();
            gate.lock().unwrap().recv().unwrap();
        };
        collector.request(Duration::from_millis(50), collect);
        for _ in 0..20 {
            collector.request(Duration::from_millis(50), || panic!("a second thread was started"));
        }
        entered.recv_timeout(Duration::from_secs(5)).unwrap();
        // Jobs that end while the collect runs: the requester does not wait, and one more run follows.
        for _ in 0..20 {
            collector.request(Duration::from_millis(50), || panic!("a second thread was started"));
        }
        release.send(()).unwrap();
        entered.recv_timeout(Duration::from_secs(5)).unwrap();
        release.send(()).unwrap();
        idle(collector);
        assert_eq!(runs.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn without_a_hook_nothing_is_started() {
        assert!(ALLOCATOR_COLLECT.get().is_none());
        drop(CollectAfter);
        collect_allocator_later();
        assert!(!COLLECTOR.state().running);
        assert!(!COLLECTOR.state().requested);
    }
}

#[cfg(test)]
mod typed_call_tests {
    use super::*;
    use crate::events::NullSink;

    fn backend() -> Backend {
        Backend::new("test", Arc::new(NullSink))
    }

    #[tokio::test]
    async fn a_panic_is_internal_before_and_after_the_first_await_and_frees_the_request_id() {
        let backend = backend();
        let at_start = |_: CommandContext| -> std::future::Ready<Result<(), CommandError>> { panic!("at start") };
        let error = backend.run(Some("r"), at_start).await.unwrap_err();
        assert_eq!((error.code.as_str(), error.message.as_str()), (crate::INTERNAL, "backend panic: at start"));
        let later = |_| async {
            tokio::task::yield_now().await;
            if true {
                panic!("later");
            }
            Ok(())
        };
        let error = backend.run(Some("r"), later).await.unwrap_err();
        assert_eq!((error.code.as_str(), error.message.as_str()), (crate::INTERNAL, "backend panic: later"));
        backend.run(Some("r"), |_| async { Ok(()) }).await.unwrap();
    }

    #[tokio::test]
    async fn cancel_reaches_the_command_and_its_nested_calls_and_an_id_in_flight_is_refused() {
        let backend = backend();
        let (entered, wait) = oneshot::channel();
        let inner = backend.clone();
        let running = backend.run(Some("r"), |ctx| async move {
            entered.send(()).unwrap();
            ctx.cancel_token().cancelled().await;
            // the same context: the id is not registered again, and the nested command sees the cancellation
            inner
                .run_in(&ctx, |nested| async move {
                    assert_eq!(nested.request_id(), Some("r"));
                    nested.check_cancelled()
                })
                .await
        });
        let others = async {
            wait.await.unwrap();
            let refused = backend.run(Some("r"), |_| async { Ok(()) }).await.unwrap_err();
            assert_eq!(refused.code, crate::INVALID_ARGS);
            assert_eq!(refused.message, "Request id r is already in flight");
            backend.cancel("r");
        };
        let (cancelled, ()) = tokio::join!(running, others);
        assert_eq!(cancelled.unwrap_err().code, crate::CANCELLED);
        backend.run(Some("r"), |_| async { Ok(()) }).await.unwrap();
    }
}

#[cfg(test)]
mod buffer_command_tests {
    use super::*;

    #[tokio::test]
    async fn preview_read_returns_a_32_mib_attachment_and_enforces_transport_kind() {
        const SIZE: usize = 32 * 1024 * 1024;
        let backend = Backend::new("test", Arc::new(crate::events::NullSink));
        let directory = std::env::temp_dir().join(format!(
            "whmm-buffer-command-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let file = directory.join("large.glb");
        std::fs::write(&file, vec![0x5a; SIZE]).unwrap();
        backend
            .shared
            .asset_host_manager
            .inner
            .register_preview("buffer-test", file.to_string_lossy().as_ref());

        let args = r#"{"url":"whmm://model-preview/buffer-test/large.glb"}"#;
        let (json, buffers) = backend
            .call_with_buffers("app_asset_serve", args, Vec::new(), None)
            .await
            .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&json).unwrap()["status"],
            200
        );
        assert_eq!(buffers.len(), 1);
        assert_eq!(buffers[0].len(), SIZE);
        assert!(buffers[0].iter().all(|byte| *byte == 0x5a));

        let plain_error = backend
            .call("app_asset_serve", args, None)
            .await
            .unwrap_err();
        assert!(plain_error.message.contains("takes buffers"));
        let buffer_error = backend
            .call_with_buffers(
                "asset_host_manager_stop",
                r#"{"ordinal":1}"#,
                Vec::new(),
                None,
            )
            .await
            .unwrap_err();
        assert!(buffer_error.message.contains("does not take buffers"));
        std::fs::remove_dir_all(directory).unwrap();
    }
}

/// Starts a typed command and awaits it; a panic on the way is `INTERNAL`.
async fn catch_command<T, F>(ctx: CommandContext, command: impl FnOnce(CommandContext) -> F) -> Result<T, CommandError>
where
    F: Future<Output = Result<T, CommandError>> + Send + 'static,
{
    let fut = std::panic::catch_unwind(AssertUnwindSafe(|| command(ctx)))
        .map_err(|p| CommandError::internal(panic_message(p.as_ref())))?;
    CatchPanic { fut: Box::pin(fut) }.await
}

/// Passed to every command.
#[derive(Clone)]
pub struct CommandContext {
    backend: Backend,
    request_id: Option<String>,
    token: CancelToken,
    tap: Option<EventTap>,
}

/// Sees every event a command context emits (name, payload JSON).
pub(crate) type EventTap = Arc<dyn Fn(&str, &str) + Send + Sync>;

impl CommandContext {
    #[cfg(test)]
    pub(crate) fn for_test() -> Self {
        Self::for_test_with_sink(Arc::new(crate::events::NullSink))
    }

    #[cfg(test)]
    pub(crate) fn for_test_with_sink(sink: Arc<dyn crate::events::EventSink>) -> Self {
        let backend = Backend::new("test", sink);
        Self { backend, request_id: Some("test-request".into()), token: CancelToken::new(), tap: None }
    }

    #[cfg(test)]
    pub(crate) fn for_test_on_backend(backend: Backend, request_id: impl Into<String>) -> Self {
        Self { backend, request_id: Some(request_id.into()), token: CancelToken::new(), tap: None }
    }

    #[cfg(test)]
    pub(crate) fn cancel_for_test(&self) { self.token.cancel(); }

    pub fn backend(&self) -> &Backend {
        &self.backend
    }
    pub(crate) fn cancel_token(&self) -> CancelToken {
        self.token.clone()
    }
    pub(crate) fn with_cancel_token(&self, token: CancelToken) -> Self {
        Self {
            backend: self.backend.clone(),
            request_id: self.request_id.clone(),
            token,
            tap: self.tap.clone(),
        }
    }
    pub fn request_id(&self) -> Option<&str> {
        self.request_id.as_deref()
    }
    /// Sends a typed event to the sink.
    pub fn emit<E: BackendEvent>(&self, payload: &E) {
        match serde_json::to_string(payload) {
            Ok(json) => {
                if let Some(tap) = &self.tap {
                    tap(E::NAME, &json);
                }
                self.backend.shared.sink.emit(E::NAME, json);
            }
            Err(error) => log::error!("event {} failed to serialise: {error}", E::NAME),
        }
        if let Some((target, channel, json)) = payload.window_mirror() {
            self.backend.shared.sink.emit_window(target, channel, json);
        }
    }
    pub fn is_cancelled(&self) -> bool {
        self.token.is_cancelled()
    }
    pub(crate) fn cancel(&self) {
        self.token.cancel();
    }
    /// Resolves when the request is cancelled; use in `tokio::select!`.
    pub async fn cancelled(&self) {
        self.token.cancelled().await
    }
    /// `Err(CANCELLED)` once cancelled; call between work units.
    pub fn check_cancelled(&self) -> Result<(), CommandError> {
        if self.is_cancelled() {
            Err(CommandError::cancelled())
        } else {
            Ok(())
        }
    }
}

pub(crate) fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    let text = payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown panic".to_string());
    format!("backend panic: {text}")
}

/// Polls the command future inside `catch_unwind`, so a panic never unwinds into the runtime or across FFI.
struct CatchPanic<T = String> {
    fut: Pin<Box<dyn Future<Output = Result<T, CommandError>> + Send>>,
}

impl<T> Future for CatchPanic<T> {
    type Output = Result<T, CommandError>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        match catch_unwind(AssertUnwindSafe(|| self.fut.as_mut().poll(cx))) {
            Ok(poll) => poll,
            Err(payload) => {
                Poll::Ready(Err(CommandError::internal(panic_message(payload.as_ref()))))
            }
        }
    }
}

/// [`CatchPanic`] for a buffer command.
struct CatchBufferPanic {
    fut: BufferFuture,
}

impl Future for CatchBufferPanic {
    type Output = Result<(String, Vec<Vec<u8>>), CommandError>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        match catch_unwind(AssertUnwindSafe(|| self.fut.as_mut().poll(cx))) {
            Ok(poll) => poll,
            Err(payload) => {
                Poll::Ready(Err(CommandError::internal(panic_message(payload.as_ref()))))
            }
        }
    }
}

/// The context argument is injected by the router, so it is not part of a command's public signature.
impl specta::function::FunctionArg for CommandContext {
    fn to_datatype(_types: &mut specta::Types) -> Option<specta::datatype::DataType> {
        None
    }
}
