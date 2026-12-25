//! Campaign save commands (S22-1): the save reads and writes the `campaignSaveWorker` / `campaignSaveWriteWorker`
//! forks did, as main-only backend commands on the CPU pool with the request's cancel token.
//!
//! * `campaign_save_read` = `readSaveForMap`'s native half: the slot-template resources come from the current
//!   Buildings model when its signature resolves (otherwise the read goes on without them and logs), and `text` is
//!   exactly `JSON.stringify({ regions, faction_to_chars })`.
//! * `campaign_save_write` = `writeCampaignSave`: the caller sends the edits as JSON. The output is a same
//!   directory temp file renamed over the target, so a failure or cancel never truncates an existing file.
use std::collections::HashMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::backend::CommandContext;
use crate::buildings::{model_for, slot_template_resources};
#[cfg(any(test, feature = "test-harness"))]
use crate::collect_commands;
use crate::error::CommandError;
use crate::esf_common::{cancel_check, esf_error, node_read_error, node_write_error};
#[cfg(any(test, feature = "test-harness"))]
use crate::registry::Command;

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CampaignSaveReadArgs {
    pub file_path: String,
    /// The signature of the Buildings model to take the slot-template resources from; absent reads without them.
    #[serde(default)]
    #[specta(optional)]
    pub buildings_signature: Option<String>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CampaignSaveReadResult {
    pub campaign_key: Option<String>,
    /// `JSON.stringify({ regions, faction_to_chars })`.
    pub text: String,
    pub warnings: Vec<String>,
}

/// `slotTemplateResourceMap`: the lower cased `key` to `resource`, a later row winning.
pub(crate) fn resource_map(
    ctx: &CommandContext,
    signature: &str,
) -> Result<HashMap<String, String>, CommandError> {
    let model = model_for(ctx, signature)?;
    Ok(map_resources(slot_template_resources(&model)))
}

/// Lower cased key to resource; a later row wins.
pub(crate) fn map_resources(
    rows: Vec<crate::buildings::BuildingsSlotTemplateResource>,
) -> HashMap<String, String> {
    rows.into_iter()
        .map(|row| (row.key.to_lowercase(), row.resource))
        .collect()
}

fn read_save(
    ctx: &CommandContext,
    args: &CampaignSaveReadArgs,
) -> Result<CampaignSaveReadResult, CommandError> {
    ctx.check_cancelled()?;
    let resources = args.buildings_signature.as_deref().and_then(|signature| {
        match resource_map(ctx, signature) {
            Ok(map) => Some(map),
            Err(error) => {
                log::info!("readSaveForMap: buildings slot templates unavailable: {error}");
                None
            }
        }
    });
    let outer = std::fs::read(&args.file_path).map_err(|e| node_read_error(&args.file_path, &e))?;
    let state = whmm_esf::campaign_save::read_campaign_state_with(
        outer,
        resources.as_ref(),
        cancel_check(ctx),
    )
    .map_err(esf_error)?;
    Ok(CampaignSaveReadResult {
        campaign_key: state.campaign_key.clone(),
        text: state.to_map_json(),
        warnings: state.warnings,
    })
}

/// Reads a campaign save or startpos (compressed or not) into the map state.
#[specta::specta]
pub async fn campaign_save_read(
    ctx: CommandContext,
    args: CampaignSaveReadArgs,
) -> Result<CampaignSaveReadResult, CommandError> {
    let backend = ctx.backend().clone();
    backend.spawn_heavy(move || read_save(&ctx, &args)).await?
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CampaignSaveWriteArgs {
    pub source_path: String,
    pub output_path: String,
    /// `campaignEditsToJson(edits)`.
    pub edits_json: String,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CampaignSaveWriteResult {
    pub applied: Vec<String>,
    pub skipped: Vec<String>,
}

fn write_save(
    ctx: &CommandContext,
    args: &CampaignSaveWriteArgs,
) -> Result<CampaignSaveWriteResult, CommandError> {
    ctx.check_cancelled()?;
    let outer =
        std::fs::read(&args.source_path).map_err(|e| node_read_error(&args.source_path, &e))?;
    let outcome = whmm_esf::campaign_save::apply_campaign_edits_json_with(
        &outer,
        &args.edits_json,
        cancel_check(ctx),
    )
    .map_err(esf_error)?;
    // Nothing applied: the output is a copy of the input, as the napi function wrote it.
    let bytes: &[u8] = outcome.buffer.as_deref().unwrap_or(&outer);
    ctx.check_cancelled()?;
    whmm_core::fs_safe::write_file_safely(Path::new(&args.output_path), bytes)
        .map_err(|e| node_write_error(&args.output_path, &e))?;
    Ok(CampaignSaveWriteResult {
        applied: outcome.applied,
        skipped: outcome.skipped,
    })
}

/// Applies the edits to a copy of a save and writes it to `outputPath` (never the source: the caller refuses that).
#[specta::specta]
pub async fn campaign_save_write(
    ctx: CommandContext,
    args: CampaignSaveWriteArgs,
) -> Result<CampaignSaveWriteResult, CommandError> {
    let backend = ctx.backend().clone();
    backend.spawn_heavy(move || write_save(&ctx, &args)).await?
}

#[cfg(any(test, feature = "test-harness"))]
pub(crate) fn commands() -> Vec<Command> {
    collect_commands![campaign_save_read, campaign_save_write]
}
