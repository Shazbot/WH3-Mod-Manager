use serde::{Deserialize, Serialize};

/// Receives every event a command emits. `payload_json` is the serialised payload; the sink forwards it unchanged.
pub trait EventSink: Send + Sync {
    fn emit(&self, name: &str, payload_json: String);

    /// Sends a legacy window channel (`setIsDev`, `modsPopulated`...) to one window, or to all of them. The payload is
    /// the JSON of the single argument the renderer callback receives. Sinks that know windows override this; the
    /// default delivers it like any other event (a headless consumer sees it by channel name).
    fn emit_window(&self, target: WindowTarget, channel: &str, payload_json: String) {
        let _ = target;
        self.emit(channel, payload_json);
    }

    /// A pack's staged edits changed (`packs::PackStagingReport`, names and sizes only). Shells whose pages hold a
    /// copy of the staging (Tauri) pass it to every window; Electron's main process tracks this itself.
    fn pack_staging_changed(&self, report_json: String) {
        let _ = report_json;
    }

    /// Hands a versioned `AppState` delta to the Electron main process (its `appData` mirror). Shells without a mirror
    /// (Tauri) override it with a no-op, so they pay nothing for it.
    fn emit_state_delta(&self, delta_json: String) {
        self.emit(APP_STATE_DELTA_EVENT, delta_json);
    }

    /// The backend asks the shell to quit the app (close-on-play, `app/launch.rs`, five seconds after a successful
    /// launch). Electron answers with `app.exit()`, Tauri with `AppHandle::exit(0)`; sinks without an app ignore it.
    fn exit_requested(&self) {}
}

/// Name of the main-only event that carries an `AppState` delta (`src/appStateMirror.ts`).
pub const APP_STATE_DELTA_EVENT: &str = "app_state_delta";

/// Which window a legacy channel goes to. The labels are the Tauri window labels (`capabilities/main.json`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowTarget {
    All,
    Main,
    Viewer,
    Skills,
    TechTrees,
}

impl WindowTarget {
    /// The window label, `None` for every window.
    pub fn label(self) -> Option<&'static str> {
        match self {
            Self::All => None,
            Self::Main => Some("main"),
            Self::Viewer => Some("viewer"),
            Self::Skills => Some("skills"),
            Self::TechTrees => Some("tech_trees"),
        }
    }

    /// Wire name used on the napi callback (`all` for every window).
    pub fn as_str(self) -> &'static str {
        self.label().unwrap_or("all")
    }
}

/// Sink that drops everything.
pub struct NullSink;
impl EventSink for NullSink {
    fn emit(&self, _name: &str, _payload_json: String) {}
}

/// A typed event: a payload struct plus its wire name. Register new events in `events::all_events`.
pub trait BackendEvent: Serialize + specta::Type {
    const NAME: &'static str;

    /// The legacy window channel the event is also sent on, with its payload JSON (`None`: the event is backend-only).
    fn window_mirror(&self) -> Option<(WindowTarget, &'static str, String)> {
        None
    }
}

/// The renderer's progress card channel (`vanillaDbCacheBuildProgress`).
pub const CACHE_PROGRESS_CHANNEL: &str = "vanillaDbCacheBuildProgress";

const DB_PHASES: [&str; 6] = ["indexing", "parsing", "encoding", "validating", "writing", "complete"];
const INDEX_PHASES: [&str; 5] = ["reading-packs", "encoding", "validating", "writing", "complete"];
const CACHE_STATUSES: [&str; 4] = ["running", "complete", "failed", "cancelled"];

/// The `VanillaDbCacheBuildProgress` object of the progress card: `{ buildId, game, kind?, phase, percent, status,
/// detail? }` with the phase and status allow-lists and `percent` clamped to 0..100 (what the TypeScript adapters did
/// with the native events). `None` for a phase or status the card does not know.
#[allow(clippy::too_many_arguments)]
fn cache_progress_payload(
    kind: Option<&str>,
    build_id: &str,
    game: &str,
    phase: &str,
    percent: f64,
    status: &str,
    detail: Option<&str>,
) -> Option<String> {
    let phases: &[&str] = if kind.is_some() { &INDEX_PHASES } else { &DB_PHASES };
    if !phases.contains(&phase) || !CACHE_STATUSES.contains(&status) {
        return None;
    }
    let percent = if percent.is_finite() { percent.clamp(0.0, 100.0) } else { 0.0 };
    let mut object = whmm_core::json::JsonObject::new();
    object.insert("buildId", build_id.into());
    object.insert("game", game.into());
    if let Some(kind) = kind {
        object.insert("kind", kind.into());
    }
    object.insert("phase", phase.into());
    object.insert("percent", percent.into());
    object.insert("status", status.into());
    if let Some(detail) = detail {
        object.insert("detail", detail.into());
    }
    Some(whmm_core::json::Json::Obj(object).to_json_string())
}

/// Pilot event of `dev_ticker`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DevTick {
    pub request_id: Option<String>,
    pub n: u32,
}

impl BackendEvent for DevTick {
    const NAME: &'static str = "dev_tick";
}

/// Byte progress from a streamed Workshop staging copy. The request id scopes both event delivery and cancellation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkshopStagingCopyProgress {
    pub request_id: Option<String>,
    #[specta(type = f64)]
    pub bytes_copied: u64,
    #[specta(type = f64)]
    pub total_bytes: u64,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkshopStagingProgressEvent {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    #[serde(flatten)]
    pub progress: crate::workshop_staging::progress::StagingProgress,
}
impl BackendEvent for WorkshopStagingProgressEvent {
    const NAME: &'static str = "workshop_staging_progress";
}
impl BackendEvent for WorkshopStagingCopyProgress {
    const NAME: &'static str = "workshop_staging_copy_progress";
}

/// File-level progress from pack compression analysis, mirroring the renderer's existing payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackCompressionProgress { pub request_id: Option<String>, #[serde(flatten)] pub progress: crate::pack_compression::policy::AnalysisProgress }
impl BackendEvent for PackCompressionProgress { const NAME: &'static str = "pack_compression_progress"; }

/// Progress from a native vanilla pack index build; warm disk or registry hits emit no progress event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaPackIndexBuildProgress {
    pub request_id: Option<String>,
    pub build_id: String,
    pub game: String,
    pub phase: String,
    pub percent: f64,
    pub status: String,
    pub detail: Option<String>,
}
impl BackendEvent for VanillaPackIndexBuildProgress {
    const NAME: &'static str = "vanilla_pack_index_build_progress";

    fn window_mirror(&self) -> Option<(WindowTarget, &'static str, String)> {
        let payload = cache_progress_payload(Some("packIndex"), &self.build_id, &self.game, &self.phase, self.percent, &self.status, self.detail.as_deref())?;
        Some((WindowTarget::All, CACHE_PROGRESS_CHANNEL, payload))
    }
}

/// Progress from a native vanilla DB cache (`WDBC`) build; `kind` is absent as in the TypeScript channel
/// (`vanillaDbCacheBuildProgress`), and `build_id` is `<game>-<n>`. Disk or memory hits emit nothing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaDbCacheBuildProgress {
    pub request_id: Option<String>,
    pub build_id: String,
    pub game: String,
    pub phase: String,
    pub percent: f64,
    pub status: String,
    pub detail: Option<String>,
}
impl BackendEvent for VanillaDbCacheBuildProgress {
    const NAME: &'static str = "vanilla_db_cache_build_progress";

    fn window_mirror(&self) -> Option<(WindowTarget, &'static str, String)> {
        let payload = cache_progress_payload(None, &self.build_id, &self.game, &self.phase, self.percent, &self.status, self.detail.as_deref())?;
        Some((WindowTarget::All, CACHE_PROGRESS_CHANNEL, payload))
    }
}

/// Progress from a batched WVFC build. `phase` is `reading-packs`, `writing`, or `complete`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaPackFilesCacheProgress {
    pub request_id: Option<String>,
    pub phase: String,
    pub done: u32,
    pub total: u32,
}
impl BackendEvent for VanillaPackFilesCacheProgress {
    const NAME: &'static str = "vanilla_pack_files_cache_progress";
}

/// Type description of one event, for the bindings.
pub struct EventInfo {
    pub name: &'static str,
    pub define: fn(&mut specta::Types) -> specta::datatype::DataType,
}

fn info<E: BackendEvent>() -> EventInfo {
    EventInfo {
        name: E::NAME,
        define: |types| types.define::<E>(),
    }
}

/// Every event the backend can emit.
pub fn all_events() -> Vec<EventInfo> {
    vec![
        info::<DevTick>(),
        info::<crate::flows::FlowsLaunchProgress>(),
        info::<WorkshopStagingCopyProgress>(),
        info::<WorkshopStagingProgressEvent>(),
        info::<PackCompressionProgress>(),
        info::<VanillaPackIndexBuildProgress>(),
        info::<VanillaDbCacheBuildProgress>(),
        info::<VanillaPackFilesCacheProgress>(),
        info::<crate::compat::CompatProgress>(),
        info::<crate::search::GlobalSearchProgressEvent>(),
        info::<crate::search::GlobalSearchResultsEvent>(),
        info::<crate::db_clone::DbCloneProgress>(),
        info::<crate::native_patches::NativePatchesSkipped>(),
        info::<crate::native_patches::NativePatchesAttempt>(),
        info::<crate::mixer_startpos::MixerStartposProgress>(),
        info::<crate::watch::WatchReady>(),
        info::<crate::watch::WatchEvents>(),
        info::<crate::watch::WatchError>(),
        info::<crate::steam_worker::SteamWorkerMessage>(),
        info::<crate::steam_worker::SteamWorkerProtocolError>(),
        info::<crate::steam_worker::SteamDownloadWaitUpdate>(),
        info::<crate::asset_host_run::AssetHostStarted>(),
        info::<crate::asset_host_run::AssetHostLine>(),
        info::<crate::asset_host_manager::AssetHostReset>(),
        info::<crate::asset_host_manager::AssetHostPid>(),
        info::<crate::asset_host_manager::AssetHostDecisionRequest>(),
        info::<crate::asset_host_manager::AssetHostDecisionCancelled>(),
        info::<crate::asset_host_manager::AssetHostPainterSavePathRequest>(),
        info::<crate::workshop_optimizer::visual_check::WorkshopVisualCheckProgress>(),
        info::<crate::workshop_optimizer::visual_check::WorkshopVisualCheckStateEvent>(),
        info::<crate::workshop_optimizer::optimizer::WorkshopOptimizerProgress>(),
        info::<crate::workshop_optimizer::background::scheduler::BackgroundStatus>(),
        info::<crate::workshop_optimizer::background::log_format::OptimizerLog>(),
        info::<crate::workshop_optimizer::background::report::RunReportEvent>(),
    ]
}
