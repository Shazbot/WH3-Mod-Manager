//! Backend commands of the asset-host manager. Thin: they unpack the arguments and call the manager.
use serde::{Deserialize, Serialize};
use specta_typescript::Unknown;

use super::js::JsValue;
use super::painter::{AssetHostPainterOpenArgs, AssetHostPainterSavePathRespondArgs, PainterOpenResult};
use crate::backend::CommandContext;
use crate::error::CommandError;
#[cfg(any(test, feature = "test-harness"))]
use crate::registry::Command;
#[cfg(any(test, feature = "test-harness"))]
use crate::{collect_buffer_commands, collect_commands};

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

#[cfg(any(test, feature = "test-harness"))]
pub(crate) fn commands() -> Vec<Command> {
    let mut commands = collect_commands![
        asset_host_manager_stop,
        asset_host_manager_app_exit,
        asset_host_decision_respond,
        asset_host_preview_release,
        asset_host_preview_timing_report,
        asset_host_painter_save_path_respond
    ];
    commands.extend(collect_buffer_commands![
        asset_host_painter_open
    ]);
    commands
}
