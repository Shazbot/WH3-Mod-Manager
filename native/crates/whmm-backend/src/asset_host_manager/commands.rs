//! Backend commands of the asset-host manager. Thin: they unpack the arguments and call the manager.
use serde::{Deserialize, Serialize};
use specta_typescript::Unknown;

use super::exports::{
    AssetHostAnimationCatalogArgs, AssetHostBatchResult, AssetHostCatalogResult,
    AssetHostExportAnimationsArgs, AssetHostExportBatchArgs, AssetHostExportModelArgs,
    AssetHostExportResult,
};
use super::js::JsValue;
use super::lifecycle::StartInputs;
use super::painter::{
    AssetHostPainterExportArgs, AssetHostPainterOpenArgs, AssetHostPainterSavePathRespondArgs,
    PainterOpenResult, PainterResult,
};
use super::previews::IMMUTABLE_CACHE_CONTROL;
use crate::asset_host_run::host_path;
use crate::backend::CommandContext;
use crate::error::CommandError;
use crate::registry::Command;
use crate::{collect_buffer_commands, collect_commands};

/// The resolved host executable, or the text of the error `resolveWh3AssetHostExecutablePath` threw.
#[derive(Debug, Clone, Default, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AssetHostExecutable {
    /// UTF-16 code units of the path (a lone surrogate survives the trip).
    #[serde(default)]
    pub path_units: Option<Vec<u16>>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AssetHostManagerStartArgs {
    /// Call-order number, see `gate.rs`.
    pub ordinal: u32,
    pub executable: AssetHostExecutable,
    /// The Electron main process id (`--parent-pid`).
    pub parent_pid: u32,
    /// `<userData>/model-previews` for step 1b; unused by the lifecycle.
    #[serde(default)]
    pub output_root: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AssetHostOrdinalArgs {
    pub ordinal: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AssetHostManagerResult {
    pub success: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl AssetHostManagerResult {
    pub(crate) fn ok() -> Self {
        Self {
            success: true,
            error: None,
        }
    }
    pub(crate) fn failed(error: impl Into<String>) -> Self {
        Self {
            success: false,
            error: Some(error.into()),
        }
    }
}

/// `startWh3AssetHost`: activates the lifecycle and starts (or joins, or reuses) the host. Main-only.
#[specta::specta]
pub async fn asset_host_manager_start(
    ctx: CommandContext,
    args: AssetHostManagerStartArgs,
) -> Result<AssetHostManagerResult, CommandError> {
    let executable = match (args.executable.error, args.executable.path_units) {
        (Some(error), _) => Err(error),
        (None, Some(units)) => host_path(&units).map_err(|error| error.message),
        (None, None) => Err("WH3AssetHost executable path is missing.".to_string()),
    };
    let manager = ctx.backend().shared.asset_host_manager.clone();
    let output_root = args.output_root;
    Ok(manager
        .start(
            args.ordinal,
            StartInputs {
                executable,
                parent_pid: args.parent_pid,
                output_root,
            },
        )
        .await)
}

/// `stopWh3AssetHost`. Main-only.
#[specta::specta]
pub async fn asset_host_manager_stop(
    ctx: CommandContext,
    args: AssetHostOrdinalArgs,
) -> Result<AssetHostManagerResult, CommandError> {
    Ok(ctx
        .backend()
        .shared
        .asset_host_manager
        .stop(args.ordinal)
        .await)
}

/// `stopHostForAppExit`. Main-only; idempotent.
#[specta::specta]
pub async fn asset_host_manager_app_exit(
    ctx: CommandContext,
    args: AssetHostOrdinalArgs,
) -> Result<AssetHostManagerResult, CommandError> {
    Ok(ctx
        .backend()
        .shared
        .asset_host_manager
        .app_exit(args.ordinal)
        .await)
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AssetHostDecisionRespondArgs {
    /// `null` stands for anything that is not a string (the renderer sent a bad value).
    #[serde(default)]
    pub request_id: Option<String>,
    #[serde(default)]
    pub action: Option<String>,
}

/// `respondWh3AssetHostDecision`. Main-only; no ordinal.
#[specta::specta]
pub async fn asset_host_decision_respond(
    ctx: CommandContext,
    args: AssetHostDecisionRespondArgs,
) -> Result<AssetHostManagerResult, CommandError> {
    Ok(ctx
        .backend()
        .shared
        .asset_host_manager
        .respond_decision(args.request_id, args.action))
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AssetHostVanillaCacheRespondArgs {
    pub request_id: String,
    /// The message of the error `ensureWh3AssetHostVanillaCache` threw; absent on success.
    #[serde(default)]
    pub error: Option<String>,
}

/// The adapter's answer to `asset_host_vanilla_cache_request`. `success` is false when the request is not pending
/// (the start was cancelled meanwhile). Main-only; no ordinal.
#[specta::specta]
pub async fn asset_host_vanilla_cache_respond(
    ctx: CommandContext,
    args: AssetHostVanillaCacheRespondArgs,
) -> Result<AssetHostManagerResult, CommandError> {
    let pending = ctx
        .backend()
        .shared
        .asset_host_manager
        .respond_vanilla_cache(&args.request_id, args.error);
    Ok(if pending {
        AssetHostManagerResult::ok()
    } else {
        AssetHostManagerResult::failed("The vanilla cache request is no longer pending.")
    })
}

/// `exportVisualsModel`. Main-only, ordinal-gated, queued (FIFO).
#[specta::specta]
pub async fn asset_host_export_model(
    ctx: CommandContext,
    args: AssetHostExportModelArgs,
) -> Result<AssetHostExportResult, CommandError> {
    ctx.backend()
        .shared
        .asset_host_manager
        .export_model(args)
        .await
}

/// `exportVisualsModelAnimations`. Main-only, ordinal-gated, queued.
#[specta::specta]
pub async fn asset_host_export_animations(
    ctx: CommandContext,
    args: AssetHostExportAnimationsArgs,
) -> Result<AssetHostExportResult, CommandError> {
    ctx.backend()
        .shared
        .asset_host_manager
        .export_animations(args)
        .await
}

/// `exportVisualsModelBatch`. Main-only, ordinal-gated, queued.
#[specta::specta]
pub async fn asset_host_export_batch(
    ctx: CommandContext,
    args: AssetHostExportBatchArgs,
) -> Result<AssetHostBatchResult, CommandError> {
    ctx.backend()
        .shared
        .asset_host_manager
        .export_batch(args)
        .await
}

/// `getVisualsModelAnimationCatalog`. Main-only, ordinal-gated, queued.
#[specta::specta]
pub async fn asset_host_animation_catalog(
    ctx: CommandContext,
    args: AssetHostAnimationCatalogArgs,
) -> Result<AssetHostCatalogResult, CommandError> {
    ctx.backend()
        .shared
        .asset_host_manager
        .animation_catalog(args)
        .await
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AssetHostPreviewReleaseArgs {
    pub ordinal: u32,
    /// The renderer's value (a falsy one does nothing); encoded as described in `js.rs`.
    #[serde(default)]
    #[specta(type = Unknown, optional)]
    pub preview_id: JsValue,
}

/// `releaseVisualsModelPreview`: always `{success:true}`. Main-only, ordinal-gated.
#[specta::specta]
pub async fn asset_host_preview_release(
    ctx: CommandContext,
    args: AssetHostPreviewReleaseArgs,
) -> Result<AssetHostManagerResult, CommandError> {
    Ok(ctx
        .backend()
        .shared
        .asset_host_manager
        .release_preview(args.ordinal, &args.preview_id)
        .await)
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AssetHostPreviewTimingReportArgs {
    pub ordinal: u32,
    /// The renderer's report, encoded as described in `js.rs`.
    #[serde(default)]
    #[specta(type = Unknown, optional)]
    pub report: JsValue,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AssetHostPreviewTimingReportResult {
    pub success: bool,
    /// The line the adapter prints with `console.log`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub log_line: Option<String>,
}

/// `reportVisualsModelPreviewTiming`. Main-only, ordinal-gated.
#[specta::specta]
pub async fn asset_host_preview_timing_report(
    ctx: CommandContext,
    args: AssetHostPreviewTimingReportArgs,
) -> Result<AssetHostPreviewTimingReportResult, CommandError> {
    let (success, log_line) = ctx
        .backend()
        .shared
        .asset_host_manager
        .report_preview_timing(args.ordinal, &args.report)
        .await;
    Ok(AssetHostPreviewTimingReportResult { success, log_line })
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AssetHostPreviewReadArgs {
    pub preview_id: String,
    /// The URL path segments after the preview id, already decoded by the adapter (`decodeURIComponent`).
    pub segments: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AssetHostPreviewReadResult {
    /// `200` (the file bytes are attachment 0) or `404` (no attachment).
    pub status: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub mime_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub cache_control: Option<String>,
}

/// `exportUnitPainterTextures`: main-only, ordinal-gated and FIFO-queued. RGBA arrays are `$buffer` attachments.
#[specta::specta]
pub async fn asset_host_painter_export(
    ctx: CommandContext,
    args: AssetHostPainterExportArgs,
    buffers: Vec<Vec<u8>>,
) -> Result<(PainterResult, Vec<Vec<u8>>), CommandError> {
    let result = ctx
        .backend()
        .shared
        .asset_host_manager
        .export_painter(args, buffers)
        .await?;
    Ok((result, Vec::new()))
}

/// `openUnitPainterProject`: dialog selection is in the adapter; decoded tile payloads are returned as attachments.
#[specta::specta]
pub async fn asset_host_painter_open(
    ctx: CommandContext,
    args: AssetHostPainterOpenArgs,
    _buffers: Vec<Vec<u8>>,
) -> Result<(PainterOpenResult, Vec<Vec<u8>>), CommandError> {
    ctx.backend()
        .shared
        .asset_host_manager
        .open_painter(args)
        .await
}

/// Resolves or cancels an `asset_host_painter_save_path_request`. It is deliberately not ordinal-gated so the
/// adapter can answer while the export owns the queue slot.
#[specta::specta]
pub async fn asset_host_painter_save_path_respond(
    ctx: CommandContext,
    args: AssetHostPainterSavePathRespondArgs,
) -> Result<AssetHostManagerResult, CommandError> {
    Ok(ctx
        .backend()
        .shared
        .asset_host_manager
        .respond_painter_save_path(args))
}

/// `serveModelPreview` without the `Response`. A buffer command (the file bytes come back as attachment 0), main-only and
/// not ordinal-gated: reads may run in any order. Malformed URLs (a bad `%` escape) are the adapter's own 500.
pub async fn asset_host_preview_read(
    ctx: CommandContext,
    args: AssetHostPreviewReadArgs,
    _buffers: Vec<Vec<u8>>,
) -> Result<(AssetHostPreviewReadResult, Vec<Vec<u8>>), CommandError> {
    let read = ctx
        .backend()
        .shared
        .asset_host_manager
        .preview_read(&args.preview_id, &args.segments)
        .await;
    let result = AssetHostPreviewReadResult {
        status: read.status,
        mime_type: read.mime_type.map(str::to_string),
        cache_control: (read.status == 200).then(|| IMMUTABLE_CACHE_CONTROL.to_string()),
    };
    let buffers = if read.status == 200 {
        vec![read.bytes]
    } else {
        Vec::new()
    };
    Ok((result, buffers))
}

pub(crate) fn commands() -> Vec<Command> {
    let mut commands = collect_commands![
        asset_host_manager_start,
        asset_host_manager_stop,
        asset_host_manager_app_exit,
        asset_host_decision_respond,
        asset_host_vanilla_cache_respond,
        asset_host_export_model,
        asset_host_export_animations,
        asset_host_export_batch,
        asset_host_animation_catalog,
        asset_host_preview_release,
        asset_host_preview_timing_report,
        asset_host_painter_save_path_respond
    ];
    commands.extend(collect_buffer_commands![
        asset_host_preview_read,
        asset_host_painter_export,
        asset_host_painter_open
    ]);
    commands
}
