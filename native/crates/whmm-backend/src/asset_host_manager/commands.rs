//! Backend commands of the asset-host manager. Thin: they unpack the arguments and call the manager.
use serde::{Deserialize, Serialize};

use super::lifecycle::StartInputs;
use crate::asset_host_run::host_path;
use crate::backend::CommandContext;
use crate::collect_commands;
use crate::error::CommandError;
use crate::registry::Command;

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

pub(crate) fn commands() -> Vec<Command> {
    collect_commands![
        asset_host_manager_start,
        asset_host_manager_stop,
        asset_host_manager_app_exit,
        asset_host_decision_respond,
        asset_host_vanilla_cache_respond
    ]
}
