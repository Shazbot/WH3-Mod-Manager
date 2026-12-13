//! File-level campaign save operations: what `campaignSaveWorker.ts` and `campaignSaveWriteWorker.ts` do around
//! `extractCampaignState` and `applyCampaignEdits`.

use std::collections::HashMap;

use crate::campaign_state::{extract_from_buffer, CampaignState};
use crate::cancel::{checkpoint, with_cancel, CancelCheck};
use crate::compressed::open_esf_buffer;
use crate::edit::campaign_edits::{apply_campaign_edits, parse_edits, result_json, ApplyOptions};
use crate::error::{EsfError, Result};
use serde_json::Value;

/// `slot_templates_tables` key (lower case) -> resource, as the worker receives it.
pub fn parse_resource_map(text: &str) -> Result<HashMap<String, String>> {
    let value: Value = serde_json::from_str(text).map_err(|e| EsfError(format!("Invalid JSON: {e}")))?;
    let Value::Object(entries) = value else {
        return Err(EsfError("resourceBySlotTemplate must be an object.".to_string()));
    };
    Ok(entries
        .into_iter()
        .filter_map(|(key, value)| match value {
            Value::String(resource) => Some((key, resource)),
            _ => None,
        })
        .collect())
}

/// `readCampaignSaveMap`'s worker: opens the (possibly compressed) save and returns the extracted state as JSON.
/// The compressed bytes are dropped as soon as the inner file exists.
pub fn read_campaign_state(outer: Vec<u8>, resource_by_slot_template: Option<&HashMap<String, String>>) -> Result<String> {
    Ok(read_campaign_state_with(outer, resource_by_slot_template, crate::cancel::never())?.to_json())
}

/// The extraction of [`read_campaign_state`], cancellable (`EsfError::is_cancelled`), returning the state itself so the
/// caller can emit its own JSON. Checked after the decompress and the parse, and inside the node walk.
pub fn read_campaign_state_with(
    outer: Vec<u8>,
    resource_by_slot_template: Option<&HashMap<String, String>>,
    cancel: CancelCheck,
) -> Result<CampaignState> {
    with_cancel(cancel, || {
        let opened = open_esf_buffer(&outer)?;
        checkpoint()?;
        let inner = match opened {
            Some(inner) => {
                drop(outer);
                inner
            }
            None => outer,
        };
        let state = extract_from_buffer(&inner, resource_by_slot_template)?;
        drop(inner);
        checkpoint()?;
        Ok(state)
    })
}

/// `writeCampaignSave`'s worker: returns the bytes to write (None = write the input unchanged) and the result JSON.
pub fn apply_campaign_edits_json(outer: &[u8], edits_json: &str) -> Result<(Option<Vec<u8>>, String)> {
    let outcome = apply_campaign_edits_json_with(outer, edits_json, crate::cancel::never())?;
    let json = result_json(&outcome.applied, &outcome.skipped);
    Ok((outcome.buffer, json))
}

/// The edit of [`apply_campaign_edits_json`], cancellable (`EsfError::is_cancelled`), returning the outcome (the
/// `applied` and `skipped` lists as text) so the caller can answer them without re-parsing JSON.
pub fn apply_campaign_edits_json_with(
    outer: &[u8],
    edits_json: &str,
    cancel: CancelCheck,
) -> Result<crate::edit::campaign_edits::ApplyOutcome> {
    with_cancel(cancel, || {
        let edits = parse_edits(edits_json)?;
        apply_campaign_edits(outer, &edits, &ApplyOptions::default())
    })
}
