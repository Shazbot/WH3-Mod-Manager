//! File-level campaign save operations: what `campaignSaveWorker.ts` and `campaignSaveWriteWorker.ts` do around
//! `extractCampaignState` and `applyCampaignEdits`.

use std::collections::HashMap;

use crate::campaign_state::extract_from_buffer;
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
    let opened = open_esf_buffer(&outer)?;
    let inner = match opened {
        Some(inner) => {
            drop(outer);
            inner
        }
        None => outer,
    };
    let state = extract_from_buffer(&inner, resource_by_slot_template)?;
    drop(inner);
    Ok(state.to_json())
}

/// `writeCampaignSave`'s worker: returns the bytes to write (None = write the input unchanged) and the result JSON.
pub fn apply_campaign_edits_json(outer: &[u8], edits_json: &str) -> Result<(Option<Vec<u8>>, String)> {
    let edits = parse_edits(edits_json)?;
    let outcome = apply_campaign_edits(outer, &edits, &ApplyOptions::default())?;
    let json = result_json(&outcome.applied, &outcome.skipped);
    Ok((outcome.buffer, json))
}
