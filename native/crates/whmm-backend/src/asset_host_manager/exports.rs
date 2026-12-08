//! The Visuals operations of `wh3AssetHostIpc.ts`: `prepareVisualsModelHost`, the model, animation, batch and catalog
//! operations, the preview release and the timing report command, plus the per-host pack initializer and the output
//! root (audit parts 1, 2, 4 and 9).
//!
//! # Entry and queue
//! Every operation takes its ordinal ticket, runs its synchronous entry section, and releases the ticket before its first
//! await on anything else. The entry section captures the lifecycle generation and enrols in the FIFO operation queue
//! (`previewExportQueue`): the fair mutex future is polled once there, which joins the wait list in call order. The
//! operation itself runs when the slot is free. `queueWaitMs` is measured from the admission through the gate.
//!
//! # The adapter snapshot (S16 decision 6)
//! The adapter reads everything TypeScript reads inside the queued operation (the game, the pack paths, the cache
//! path, the output root) when the call is made, and passes it in `snapshot`. A game switch while an operation waits in
//! the queue therefore runs against the old game's data. The pack paths are the adapter's `[...vanilla, ...sorted mods]`
//! list (it owns the load-order sort); a failure to build them travels as `packPathsError` and is raised after the host
//! has started, exactly where `getWh3AssetHostPackPathsForMods` throws.
//!
//! # Differences from TypeScript (Rust-only bug fixes, S16 decisions 2 and 8)
//! - A failed preparation of the output root is not remembered: the next operation retries it.
//! - A failed `stat` of an exported GLB (model or batch) returns `{success:false, error}` without disposing the host.
//!   The error text is the file system's message (Node's text is not reproduced).
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::task::Poll;
use std::time::{Duration, Instant};
use tokio::task::JoinSet;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use specta_typescript::Unknown;
use tokio::sync::OwnedMutexGuard;
use whmm_native_patches::helper::host::random_uuid;

use super::commands::AssetHostManagerResult;
use super::js::JsValue;
use super::launcher::{remote_error_message, response_succeeded};
use super::lifecycle::assert_active;
use super::previews::{basename, model_preview_url};
use super::sanitize::{
    normalize_asset_path, sanitize_animation_selections, sanitize_variant_selection_batch, sanitize_variant_selections,
    AnimationSelection, AssetPath, VariantSelection,
};
use super::win32::{dedupe_pack_paths, pack_state_key};
use super::{AssetHostManager, HostClient, Inner};
use crate::error::CommandError;

/// `WH3_ASSET_HOST_DDS_TEXTURES_CAPABILITY`.
const DDS_TEXTURES_CAPABILITY: &str = "exportModel.ddsTextures";
const NO_PACK_PATHS: &str = "No pack paths are available for WH3AssetHost.";

/// The error `getWh3AssetHostPackPathsForMods` threw (`MissingVanillaPacks`, `MissingPackPaths`).
#[derive(Debug, Clone, Deserialize, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AssetHostPackPathsError {
    /// Preserved in the adapter snapshot for wire parity; the TypeScript handler throws using `message` only.
    #[allow(dead_code)]
    pub code: String,
    pub message: String,
}

/// What the adapter reads for an operation when the call is made (see the module doc).
#[derive(Debug, Clone, Deserialize, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AssetHostSnapshot {
    /// `appData.currentGame`.
    pub game: String,
    /// The already sorted and built pack list (`buildWh3AssetHostPackPaths`).
    #[serde(default)]
    #[specta(optional)]
    pub pack_paths: Option<Vec<String>>,
    #[serde(default)]
    #[specta(optional)]
    pub pack_paths_error: Option<AssetHostPackPathsError>,
    /// `getVanillaPackFilesCachePath()`.
    #[serde(default)]
    #[specta(optional)]
    pub vanilla_pack_files_cache_path: Option<String>,
    /// `<userData>/model-previews`.
    pub output_root: String,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AssetHostExportModelArgs {
    /// Call-order number, see `gate.rs`.
    pub ordinal: u32,
    /// The renderer's values, encoded as described in `js.rs` (they are `JsValue`s; `unknown` in the bindings).
    #[serde(default)]
    #[specta(type = Unknown, optional)]
    pub asset_path: JsValue,
    #[serde(default)]
    #[specta(type = Unknown, optional)]
    pub animation_paths: JsValue,
    #[serde(default)]
    #[specta(type = Unknown, optional)]
    pub variant_selections: JsValue,
    #[serde(default)]
    #[specta(type = Unknown, optional)]
    pub dds_textures: JsValue,
    pub snapshot: AssetHostSnapshot,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AssetHostExportAnimationsArgs {
    pub ordinal: u32,
    #[serde(default)]
    #[specta(type = Unknown, optional)]
    pub asset_path: JsValue,
    #[serde(default)]
    #[specta(type = Unknown, optional)]
    pub animation_selections: JsValue,
    #[serde(default)]
    #[specta(type = Unknown, optional)]
    pub variant_selections: JsValue,
    pub snapshot: AssetHostSnapshot,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AssetHostExportBatchArgs {
    pub ordinal: u32,
    #[serde(default)]
    #[specta(type = Unknown, optional)]
    pub asset_path: JsValue,
    #[serde(default)]
    #[specta(type = Unknown, optional)]
    pub animation_paths: JsValue,
    #[serde(default)]
    #[specta(type = Unknown, optional)]
    pub items: JsValue,
    #[serde(default)]
    #[specta(type = Unknown, optional)]
    pub dds_textures: JsValue,
    pub snapshot: AssetHostSnapshot,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AssetHostAnimationCatalogArgs {
    pub ordinal: u32,
    #[serde(default)]
    #[specta(type = Unknown, optional)]
    pub asset_path: JsValue,
    pub snapshot: AssetHostSnapshot,
}

/// The `timings` of the export results. Which keys are present depends on the operation and the outcome, as in
/// TypeScript: a failed model export has the first five, a successful one adds `glbBytes` and `ddsTextures`, a batch
/// has the first five plus `glbBytes`, animations have `queueWaitMs`, `hostExportMs` and `totalMs`.
#[derive(Debug, Clone, Default, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AssetHostExportTimings {
    pub queue_wait_ms: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub prepare_host_ms: Option<f64>,
    pub host_export_ms: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub register_ms: Option<f64>,
    pub total_ms: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub glb_bytes: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub dds_textures: Option<bool>,
}

/// The result of the model and animation exports.
#[derive(Debug, Clone, Default, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AssetHostExportResult {
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub preview_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub warnings: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub timings: Option<AssetHostExportTimings>,
}

impl AssetHostExportResult {
    fn failed(error: impl Into<String>) -> Self {
        Self { success: false, error: Some(error.into()), ..Default::default() }
    }
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AssetHostBatchItem {
    pub preview_id: String,
    pub url: String,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AssetHostBatchResult {
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub items: Option<Vec<AssetHostBatchItem>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub warnings: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub timings: Option<AssetHostExportTimings>,
}

impl AssetHostBatchResult {
    fn failed(error: impl Into<String>) -> Self {
        Self { success: false, error: Some(error.into()), ..Default::default() }
    }
}

/// The host's catalog object unchanged (`{success:false, error}` for a failed operation).
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(transparent)]
pub struct AssetHostCatalogResult(#[specta(type = Unknown)] pub Value);

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

/// JavaScript truthiness of a host JSON value.
fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64().is_some_and(|n| n != 0.0 && !n.is_nan()),
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Array(_)) | Some(Value::Object(_)) => true,
    }
}

/// `result.errors?.map((e) => e.message).filter(Boolean).join(" | ")`.
fn host_errors(result: &Value) -> String {
    messages(result.get("errors"))
        .into_iter()
        .filter(|message| !message.is_empty())
        .collect::<Vec<_>>()
        .join(" | ")
}

/// `result.warnings?.map((w) => w.message) ?? []`.
fn host_warnings(result: &Value) -> Vec<String> {
    messages(result.get("warnings"))
}

fn messages(list: Option<&Value>) -> Vec<String> {
    match list {
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| item.get("message").and_then(Value::as_str).unwrap_or_default().to_string())
            .collect(),
        _ => Vec::new(),
    }
}

/// The TypeError JavaScript raises for `result.success` when the host answered without a result object.
fn require_object<'a>(result: &'a Value, property: &str) -> Result<&'a Value, String> {
    if result.is_null() {
        return Err(format!("Cannot read properties of null (reading '{property}')"));
    }
    Ok(result)
}

fn primary_file(result: &Value) -> Option<String> {
    result.get("primaryFile").and_then(Value::as_str).filter(|path| !path.is_empty()).map(str::to_string)
}

fn animation_references(selections: &[AnimationSelection]) -> Vec<Value> {
    selections.iter().map(|selection| selection.json.clone()).collect()
}

fn variant_json(selections: &[VariantSelection]) -> Vec<Value> {
    selections.iter().map(VariantSelection::to_json).collect()
}

/// Runs blocking file system work off the async threads.
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T, String> {
    tokio::task::spawn_blocking(work).await.map_err(|error| error.to_string())
}

/// `fs.promises.rm(path, { recursive: true, force: true })`: a missing path is fine, a file or a directory goes.
fn remove_path_all(path: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
        Err(error) if matches!(error.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => Ok(()),
        Err(error) => Err(error),
    }
}

/// Best-effort removal of an export directory (the `finally` blocks).
async fn remove_directory_quietly(path: PathBuf) {
    let _ = blocking(move || remove_path_all(&path)).await;
}

async fn file_size(path: String) -> Result<f64, String> {
    blocking(move || std::fs::metadata(&path).map(|metadata| metadata.len() as f64).map_err(|error| error.to_string()))
        .await?
}

/// What an operation holds after its synchronous entry section.
pub(super) struct Entered {
    queued_at: Instant,
    generation: u32,
    acquired: Option<OwnedMutexGuard<()>>,
    waiting: Pin<Box<dyn Future<Output = OwnedMutexGuard<()>> + Send>>,
}

impl Entered {
    /// Waits for the operation's turn in the queue; the guard releases the slot when the operation ends, however it ends.
    pub(super) async fn turn(self) -> (OwnedMutexGuard<()>, Instant, u32) {
        let guard = match self.acquired {
            Some(guard) => guard,
            None => self.waiting.await,
        };
        (guard, self.queued_at, self.generation)
    }
}

impl Inner {
    /// The ordinal gate plus the synchronous entry section of a queued operation.
    pub(super) async fn enter_queue(&self, ordinal: u32) -> Entered {
        let ticket = self.gate.enter(ordinal).await;
        let queued_at = Instant::now();
        let generation = self.state().generation;
        let queue = self.operation_queue.clone();
        let mut waiting: Pin<Box<dyn Future<Output = OwnedMutexGuard<()>> + Send>> =
            Box::pin(async move { queue.lock_owned().await });
        // One poll joins the fair wait list now, in call order; a free queue hands the slot over at once.
        let mut acquired = None;
        std::future::poll_fn(|cx| {
            if let Poll::Ready(guard) = waiting.as_mut().poll(cx) {
                acquired = Some(guard);
            }
            Poll::Ready(())
        })
        .await;
        drop(ticket);
        Entered { queued_at, generation, acquired, waiting }
    }

    pub(super) fn assert_active_now(&self, generation: u32) -> Result<(), String> {
        assert_active(&self.state(), generation)
    }

    /// TypeScript's final generation check and preview registration are one synchronous turn. Hold the state lock
    /// across both so app_exit cannot clear the registry between the check and registration (lock order: state, previews).
    fn register_preview_if_active(&self, generation: u32, id: &str, primary_file: &str) -> Result<(), String> {
        let state = self.state();
        assert_active(&state, generation)?;
        self.register_preview(id, primary_file);
        Ok(())
    }

    /// A batch is likewise checked and registered as one synchronous turn; app_exit cannot leave a partial registry.
    fn register_previews_if_active(&self, generation: u32, previews: &[(String, String)]) -> Result<(), String> {
        let state = self.state();
        assert_active(&state, generation)?;
        for (id, primary_file) in previews {
            self.register_preview(id, primary_file);
        }
        Ok(())
    }

    /// `prepareOutputRoot`: clears previews a previous run abandoned, once, before the first export. Only a success is
    /// remembered (bug fix 4).
    async fn prepare_output_root(&self, output_root: &str) -> Result<(), String> {
        let mut prepared = self.output_root_prepared.lock().await;
        if *prepared {
            return Ok(());
        }
        let root = PathBuf::from(output_root);
        blocking(move || {
            remove_path_all(&root).map_err(|error| error.to_string())?;
            std::fs::create_dir_all(&root).map_err(|error| error.to_string())
        })
        .await??;
        *prepared = true;
        Ok(())
    }

    /// One request to a host; the result of a `success:true` response, the host's error message for a failed one.
    pub(super) async fn host_call(&self, host: &Arc<HostClient>, command: &str, fields: Value) -> Result<Value, String> {
        self.host_call_timeout(host, command, fields, self.config.request_timeout).await
    }

    pub(super) async fn host_call_timeout(
        &self,
        host: &Arc<HostClient>,
        command: &str,
        fields: Value,
        timeout: std::time::Duration,
    ) -> Result<Value, String> {
        let raw = host
            .session
            .request(command, &fields.to_string(), timeout)
            .await
            .map_err(|error| error.message)?;
        if !response_succeeded(&raw) {
            return Err(remote_error_message(&raw));
        }
        let response: Value =
            serde_json::from_str(&raw).map_err(|_| "WH3AssetHost sent a response that could not be read.".to_string())?;
        Ok(response.get("result").cloned().unwrap_or(Value::Null))
    }

    /// `Wh3AssetHostPackInitializer.ensureInitializedForPackPaths`: dedupes, initializes only when the state key
    /// changes, and stores the key only after the host accepted it.
    async fn ensure_initialized(&self, host: &Arc<HostClient>, snapshot: &AssetHostSnapshot, pack_paths: &[String]) -> Result<(), String> {
        let deduplicated = dedupe_pack_paths(pack_paths);
        if deduplicated.is_empty() {
            return Err(NO_PACK_PATHS.to_string());
        }
        let cache = snapshot.vanilla_pack_files_cache_path.as_deref().filter(|path| !path.is_empty());
        let key = pack_state_key(&deduplicated, &snapshot.output_root, cache);
        if host.init_state_key.lock().unwrap_or_else(|p| p.into_inner()).as_deref() == Some(key.as_str()) {
            return Ok(());
        }
        let mut fields = json!({"packPaths": deduplicated, "outputRoot": snapshot.output_root});
        if let Some(cache) = cache {
            fields["vanillaPackFilesCachePath"] = json!(cache);
        }
        self.host_call(host, "initialize", fields).await?;
        *host.init_state_key.lock().unwrap_or_else(|p| p.into_inner()) = Some(key);
        Ok(())
    }

    /// `prepareVisualsModelHost`. On a failure after the host started, the host is disposed here (and the error carries
    /// no host, so the caller does not dispose again).
    pub(super) async fn prepare_host(self: &Arc<Self>, snapshot: &AssetHostSnapshot, generation: u32) -> Result<Arc<HostClient>, String> {
        self.assert_active_now(generation)?;
        self.prepare_output_root(&snapshot.output_root).await?;
        self.assert_active_now(generation)?;
        let host = self.start_host(generation).await?;
        let outcome: Result<(), String> = async {
            self.assert_active_now(generation)?;
            let pack_paths = match (&snapshot.pack_paths_error, &snapshot.pack_paths) {
                (Some(error), _) => return Err(error.message.clone()),
                (None, Some(paths)) => paths.as_slice(),
                (None, None) => &[],
            };
            self.ensure_initialized(&host, snapshot, pack_paths).await?;
            self.assert_active_now(generation)
        }
        .await;
        match outcome {
            Ok(()) => Ok(host),
            Err(message) => {
                self.dispose_operation_host(&host);
                Err(message)
            }
        }
    }
}

fn model_export_failure(result: &Value, default: &str) -> (String, Vec<String>) {
    let errors = host_errors(result);
    (if errors.is_empty() { default.to_string() } else { errors }, host_warnings(result))
}

impl AssetHostManager {
    fn windows(&self) -> bool {
        self.inner.config.windows
    }

    /// `exportVisualsModel`.
    pub(crate) async fn export_model(&self, args: AssetHostExportModelArgs) -> Result<AssetHostExportResult, CommandError> {
        let inner = &self.inner;
        let (_slot, queued_at, generation) = inner.enter_queue(args.ordinal).await.turn().await;
        let queue_wait_ms = ms(queued_at.elapsed());
        let snapshot = &args.snapshot;
        let asset_path = match normalize_asset_path(self.windows(), &snapshot.game, &args.asset_path) {
            AssetPath::Ok(path) => path,
            AssetPath::Failure(error) => return Ok(AssetHostExportResult::failed(error)),
            AssetPath::Throws(message) => return Err(CommandError::new("TypeError", message)),
        };
        let animation_selections = sanitize_animation_selections(&args.animation_paths);
        let animation_paths: Vec<&str> = animation_selections.iter().map(|selection| selection.path.as_str()).collect();
        let variant_selections = sanitize_variant_selections(&args.variant_selections);
        let dds_requested = matches!(args.dds_textures, JsValue::Bool(true));
        let preview_id = random_uuid();
        let preview_directory = Path::new(&snapshot.output_root).join(&preview_id);
        let output_path = format!("{preview_id}\\model.glb");
        let mut host: Option<Arc<HostClient>> = None;
        let mut registered = false;

        let outcome: Result<AssetHostExportResult, String> = async {
            let prepare_started = Instant::now();
            let prepared = inner.prepare_host(snapshot, generation).await?;
            host = Some(prepared.clone());
            let prepare_host_ms = ms(prepare_started.elapsed());

            let dds_textures = dds_requested && prepared.has_capability(DDS_TEXTURES_CAPABILITY);
            let mut fields = json!({
                "assetPath": asset_path,
                "outputPath": output_path,
                "animationPaths": animation_paths,
                "variantSelections": variant_json(&variant_selections),
                "exportMaterials": true,
                "includeSkeleton": true,
                "mirrorMesh": true,
            });
            if dds_textures {
                fields["ddsTextures"] = json!(true);
            }
            if !animation_selections.is_empty() {
                fields["animationSelections"] = json!(animation_references(&animation_selections));
            }
            let host_export_started = Instant::now();
            let result = inner.host_call(&prepared, "exportModel", fields).await?;
            let host_export_ms = ms(host_export_started.elapsed());
            inner.assert_active_now(generation)?;

            let result = require_object(&result, "success")?;
            let primary = primary_file(result);
            if !truthy(result.get("success")) || primary.is_none() {
                let (error, warnings) = model_export_failure(result, "WH3AssetHost did not produce a GLB for this model.");
                return Ok(AssetHostExportResult {
                    success: false,
                    error: Some(error),
                    warnings: Some(warnings),
                    timings: Some(AssetHostExportTimings {
                        queue_wait_ms,
                        prepare_host_ms: Some(prepare_host_ms),
                        host_export_ms,
                        register_ms: Some(0.0),
                        total_ms: ms(queued_at.elapsed()),
                        ..Default::default()
                    }),
                    ..Default::default()
                });
            }
            let primary = primary.expect("checked above");

            let register_started = Instant::now();
            // Rust-only (decision 8): a missing file is an error result, the host stays.
            let glb_bytes = match file_size(primary.clone()).await {
                Ok(bytes) => bytes,
                Err(error) => return Ok(AssetHostExportResult::failed(error)),
            };
            inner.register_preview_if_active(generation, &preview_id, &primary)?;
            registered = true;
            let register_ms = ms(register_started.elapsed());

            Ok(AssetHostExportResult {
                success: true,
                preview_id: Some(preview_id.clone()),
                url: Some(model_preview_url(&preview_id, "model.glb")),
                warnings: Some(host_warnings(result)),
                timings: Some(AssetHostExportTimings {
                    queue_wait_ms,
                    prepare_host_ms: Some(prepare_host_ms),
                    host_export_ms,
                    register_ms: Some(register_ms),
                    total_ms: ms(queued_at.elapsed()),
                    glb_bytes: Some(glb_bytes),
                    dds_textures: Some(dds_textures),
                }),
                ..Default::default()
            })
        }
        .await;

        let result = match outcome {
            Ok(result) => result,
            Err(message) => {
                // A transport or process failure invalidates the host this operation used; an older generation's
                // operation leaves the replacement alone (`disposeOperationHost`).
                if let Some(host) = &host {
                    inner.dispose_operation_host(host);
                }
                AssetHostExportResult::failed(message)
            }
        };
        if !registered {
            remove_directory_quietly(preview_directory).await;
        }
        Ok(result)
    }

    /// `exportVisualsModelAnimations`.
    pub(crate) async fn export_animations(&self, args: AssetHostExportAnimationsArgs) -> Result<AssetHostExportResult, CommandError> {
        let inner = &self.inner;
        let (_slot, queued_at, generation) = inner.enter_queue(args.ordinal).await.turn().await;
        let queue_wait_ms = ms(queued_at.elapsed());
        let snapshot = &args.snapshot;
        let asset_path = match normalize_asset_path(self.windows(), &snapshot.game, &args.asset_path) {
            AssetPath::Ok(path) => path,
            AssetPath::Failure(error) => return Ok(AssetHostExportResult::failed(error)),
            AssetPath::Throws(message) => return Err(CommandError::new("TypeError", message)),
        };
        let animation_selections = sanitize_animation_selections(&args.animation_selections);
        if animation_selections.is_empty() {
            return Ok(AssetHostExportResult::failed("No animations were requested."));
        }
        let variant_selections = sanitize_variant_selections(&args.variant_selections);
        let preview_id = random_uuid();
        let preview_directory = Path::new(&snapshot.output_root).join(&preview_id);
        let output_path = format!("{preview_id}\\animations.glb");
        let mut host: Option<Arc<HostClient>> = None;
        let mut registered = false;

        let outcome: Result<AssetHostExportResult, String> = async {
            let prepared = inner.prepare_host(snapshot, generation).await?;
            host = Some(prepared.clone());
            let fields = json!({
                "assetPath": asset_path,
                "outputPath": output_path,
                "animationSelections": animation_references(&animation_selections),
                "variantSelections": variant_json(&variant_selections),
                "mirrorMesh": true,
            });
            let host_export_started = Instant::now();
            let result = inner.host_call(&prepared, "exportAnimations", fields).await?;
            let host_export_ms = ms(host_export_started.elapsed());
            inner.assert_active_now(generation)?;

            let result = require_object(&result, "success")?;
            let primary = primary_file(result);
            if !truthy(result.get("success")) || primary.is_none() {
                let (error, warnings) =
                    model_export_failure(result, "WH3AssetHost did not produce an animation GLB for this model.");
                return Ok(AssetHostExportResult { success: false, error: Some(error), warnings: Some(warnings), ..Default::default() });
            }
            let primary = primary.expect("checked above");
            inner.register_preview_if_active(generation, &preview_id, &primary)?;
            registered = true;
            Ok(AssetHostExportResult {
                success: true,
                preview_id: Some(preview_id.clone()),
                url: Some(model_preview_url(&preview_id, &basename(&primary))),
                warnings: Some(host_warnings(result)),
                timings: Some(AssetHostExportTimings {
                    queue_wait_ms,
                    host_export_ms,
                    total_ms: ms(queued_at.elapsed()),
                    ..Default::default()
                }),
                ..Default::default()
            })
        }
        .await;

        let result = match outcome {
            Ok(result) => result,
            Err(message) => {
                if let Some(host) = &host {
                    inner.dispose_operation_host(host);
                }
                AssetHostExportResult::failed(message)
            }
        };
        if !registered {
            remove_directory_quietly(preview_directory).await;
        }
        Ok(result)
    }

    /// `exportVisualsModelBatch`.
    pub(crate) async fn export_batch(&self, args: AssetHostExportBatchArgs) -> Result<AssetHostBatchResult, CommandError> {
        let inner = &self.inner;
        let (_slot, queued_at, generation) = inner.enter_queue(args.ordinal).await.turn().await;
        let queue_wait_ms = ms(queued_at.elapsed());
        let snapshot = &args.snapshot;
        let asset_path = match normalize_asset_path(self.windows(), &snapshot.game, &args.asset_path) {
            AssetPath::Ok(path) => path,
            AssetPath::Failure(error) => return Ok(AssetHostBatchResult::failed(error)),
            AssetPath::Throws(message) => return Err(CommandError::new("TypeError", message)),
        };
        let animation_selections = sanitize_animation_selections(&args.animation_paths);
        let animation_paths: Vec<&str> = animation_selections.iter().map(|selection| selection.path.as_str()).collect();
        let items = sanitize_variant_selection_batch(&args.items);
        if items.is_empty() {
            return Ok(AssetHostBatchResult::failed("At least one comparison model is required."));
        }
        let dds_requested = matches!(args.dds_textures, JsValue::Bool(true));
        let batch_id = random_uuid();
        let batch_directory = Path::new(&snapshot.output_root).join(&batch_id);
        let to_create: Vec<(String, String, &Vec<VariantSelection>)> = items
            .iter()
            .map(|selections| {
                let preview_id = random_uuid();
                let output_path = format!("{batch_id}\\{preview_id}\\model.glb");
                (preview_id, output_path, selections)
            })
            .collect();
        let mut registered_ids: Vec<String> = Vec::new();
        let mut host: Option<Arc<HostClient>> = None;

        let outcome: Result<AssetHostBatchResult, String> = async {
            let prepare_started = Instant::now();
            let prepared = inner.prepare_host(snapshot, generation).await?;
            host = Some(prepared.clone());
            let prepare_host_ms = ms(prepare_started.elapsed());

            let dds_textures = dds_requested && prepared.has_capability(DDS_TEXTURES_CAPABILITY);
            let mut fields = json!({
                "assetPath": asset_path,
                "items": to_create
                    .iter()
                    .map(|(_, output_path, selections)| json!({"outputPath": output_path, "variantSelections": variant_json(selections)}))
                    .collect::<Vec<_>>(),
                "animationPaths": animation_paths,
                "exportMaterials": true,
                "includeSkeleton": true,
                "mirrorMesh": true,
            });
            if dds_textures {
                fields["ddsTextures"] = json!(true);
            }
            if !animation_selections.is_empty() {
                fields["animationSelections"] = json!(animation_references(&animation_selections));
            }
            let host_export_started = Instant::now();
            let batch = inner.host_call(&prepared, "exportModelBatch", fields).await?;
            let host_export_ms = ms(host_export_started.elapsed());
            inner.assert_active_now(generation)?;

            let batch = require_object(&batch, "exports")?;
            let Some(exports) = batch.get("exports").and_then(Value::as_array) else {
                return Err("Cannot read properties of undefined (reading 'length')".to_string());
            };
            if exports.len() != to_create.len() {
                return Ok(AssetHostBatchResult::failed(format!(
                    "WH3AssetHost returned {} batch results for {} requests.",
                    exports.len(),
                    to_create.len()
                )));
            }
            if let Some(failed) = exports.iter().find(|export| !truthy(export.get("success")) || primary_file(export).is_none()) {
                let (error, _) = model_export_failure(failed, "WH3AssetHost did not produce every comparison GLB.");
                let warnings = exports.iter().flat_map(host_warnings).collect();
                return Ok(AssetHostBatchResult { success: false, error: Some(error), warnings: Some(warnings), ..Default::default() });
            }

            // TS uses Promise.all here. Keep the 100-item cap while statting in parallel and retain the first completed
            // filesystem error, as Promise.all does.
            let mut stats = JoinSet::new();
            for export in exports {
                let path = primary_file(export).expect("checked above");
                stats.spawn(async move { file_size(path).await });
            }
            let mut glb_bytes = 0.0;
            while let Some(stat) = stats.join_next().await {
                match stat {
                    Ok(Ok(bytes)) => glb_bytes += bytes,
                    Ok(Err(error)) => return Ok(AssetHostBatchResult::failed(error)),
                    Err(error) => return Err(error.to_string()),
                }
            }

            let mut result_items = Vec::new();
            let registrations: Vec<(String, String)> = to_create
                .iter()
                .zip(exports)
                .map(|((preview_id, _, _), export)| (preview_id.clone(), primary_file(export).expect("checked above")))
                .collect();
            inner.register_previews_if_active(generation, &registrations)?;
            for ((preview_id, _, _), export) in to_create.iter().zip(exports) {
                registered_ids.push(preview_id.clone());
                result_items.push(AssetHostBatchItem {
                    preview_id: preview_id.clone(),
                    url: model_preview_url(preview_id, "model.glb"),
                    warnings: host_warnings(export),
                });
            }
            let warnings = result_items.iter().flat_map(|item| item.warnings.clone()).collect();
            Ok(AssetHostBatchResult {
                success: true,
                items: Some(result_items),
                warnings: Some(warnings),
                timings: Some(AssetHostExportTimings {
                    queue_wait_ms,
                    prepare_host_ms: Some(prepare_host_ms),
                    host_export_ms,
                    register_ms: Some(0.0),
                    total_ms: ms(queued_at.elapsed()),
                    glb_bytes: Some(glb_bytes),
                    ..Default::default()
                }),
                ..Default::default()
            })
        }
        .await;

        let result = match outcome {
            Ok(result) => result,
            Err(message) => {
                if let Some(host) = &host {
                    inner.dispose_operation_host(host);
                }
                for preview_id in &registered_ids {
                    inner.revoke_preview(preview_id);
                }
                AssetHostBatchResult::failed(message)
            }
        };
        if registered_ids.len() != to_create.len() {
            remove_directory_quietly(batch_directory).await;
        }
        Ok(result)
    }

    /// `getVisualsModelAnimationCatalog`.
    pub(crate) async fn animation_catalog(&self, args: AssetHostAnimationCatalogArgs) -> Result<AssetHostCatalogResult, CommandError> {
        let inner = &self.inner;
        let (_slot, _queued_at, generation) = inner.enter_queue(args.ordinal).await.turn().await;
        let snapshot = &args.snapshot;
        let asset_path = match normalize_asset_path(self.windows(), &snapshot.game, &args.asset_path) {
            AssetPath::Ok(path) => path,
            AssetPath::Failure(error) => return Ok(AssetHostCatalogResult(json!({"success": false, "error": error}))),
            AssetPath::Throws(message) => return Err(CommandError::new("TypeError", message)),
        };
        let mut host: Option<Arc<HostClient>> = None;
        let outcome: Result<Value, String> = async {
            let prepared = inner.prepare_host(snapshot, generation).await?;
            host = Some(prepared.clone());
            let result = inner.host_call(&prepared, "getAnimationCatalog", json!({"assetPath": asset_path})).await?;
            inner.assert_active_now(generation)?;
            Ok(result)
        }
        .await;
        Ok(AssetHostCatalogResult(match outcome {
            Ok(result) => result,
            Err(message) => {
                if let Some(host) = &host {
                    inner.dispose_operation_host(host);
                }
                json!({"success": false, "error": message})
            }
        }))
    }

    /// `releaseVisualsModelPreview`: a falsy id does nothing; any other id is revoked, and its directory removed when a
    /// record existed.
    pub(crate) async fn release_preview(&self, ordinal: u32, preview_id: &JsValue) -> AssetHostManagerResult {
        let ticket = self.inner.gate.enter(ordinal).await;
        let directory = match preview_id.as_str() {
            Some(id) if preview_id.truthy() => self.inner.revoke_preview(id),
            _ => None,
        };
        drop(ticket);
        if let Some(directory) = directory {
            let target = PathBuf::from(&directory);
            match blocking(move || remove_path_all(&target)).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => log::warn!("Failed to remove Visuals model preview '{}': {error}", preview_id.to_js_string()),
                Err(error) => log::warn!("Failed to remove Visuals model preview '{}': {error}", preview_id.to_js_string()),
            }
        }
        AssetHostManagerResult::ok()
    }

    /// `reportVisualsModelPreviewTiming`: the adapter logs the returned line with `console.log`.
    pub(crate) async fn report_preview_timing(&self, ordinal: u32, report: &JsValue) -> (bool, Option<String>) {
        let ticket = self.inner.gate.enter(ordinal).await;
        let line = self.preview_timing_line(report);
        drop(ticket);
        (line.is_some(), line)
    }
}
