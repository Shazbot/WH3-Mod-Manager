//! `registry.ts`: one request from raw JSON to result.
use std::sync::atomic::Ordering;

use whmm_core::json::{Json, JsonObject};

use crate::context::{Context, CACHE_CONTENT, CACHE_INDEXES};
use crate::error::{AutomationError, Code, Result};
use crate::object;
use crate::ops::{self, Outcome};
use crate::pack_names::resolve_pack_inputs;
use crate::requests::request_schema;
use crate::schema::{validate, Issue};
use crate::value::Value;

/// A successful response: `{ ok: true, data, diagnostics }`.
pub fn success(outcome: Outcome) -> Value {
    object!("ok" => true, "data" => outcome.data, "diagnostics" => outcome.diagnostics)
}

/// The message of the one error an operation without a port returns.
pub fn not_ported(operation: &str) -> AutomationError {
    AutomationError::new(
        Code::Internal,
        format!("Operation {operation} is not ported yet"),
    )
}

/// Checks the operation name and the request against its schema.
pub fn parse_request(input: &Json) -> Result<(&str, JsonObject)> {
    let operation = input
        .get("operation")
        .and_then(Json::as_str)
        .ok_or_else(|| {
            AutomationError::with(
                Code::InvalidArgument,
                "Request must include an operation name",
                Value::Arr(Vec::new()),
            )
        })?;
    let schema = request_schema(operation)
        .ok_or_else(|| AutomationError::invalid(format!("Unknown operation: {operation}")))?;
    let request = validate(schema, input).map_err(|issues| {
        AutomationError::with(
            Code::InvalidArgument,
            "Request validation failed",
            Value::Arr(issues.iter().map(Issue::to_value).collect()),
        )
    })?;
    Ok((operation, request))
}

/// `bypassAutomationCaches`, and which part of the cache the operation may use: an affected diff takes decoded content
/// from it, never an index.
fn cache_scope(operation: &str, request: &JsonObject) -> u8 {
    match operation {
        "pack_diff" if request.get("affectedUnits").is_some_and(Json::is_truthy) => CACHE_CONTENT,
        "pack_extract" | "pack_create" | "pack_write_files" | "pack_patch_table"
        | "pack_subset" | "pack_clone" | "pack_diff" | "pack_validate" | "rigid_patch"
        | "app_status" | "mods_list" | "presets_list" | "presets_get" | "mods_set"
        | "game_launch" | "game_stop" => 0,
        _ => CACHE_INDEXES | CACHE_CONTENT,
    }
}

/// `executeAutomationRequest`.
pub fn execute(context: &Context, input: &Json) -> Result<Outcome> {
    let (operation, mut request) = parse_request(input)?;
    context.cancel.check()?;
    context
        .cache_scope
        .store(cache_scope(operation, &request), Ordering::Relaxed);
    context.disk.clear();
    context.forget_sources();
    let mut diagnostics = resolve_pack_inputs(context, &mut request)?;
    let outputs: Vec<String> = ["outputPath", "extractTo", "reportPath", "manifestPath"]
        .iter()
        .filter_map(|key| request.get(key).and_then(Json::as_str))
        .filter(|path| !path.is_empty())
        .map(str::to_string)
        .collect();
    context.policy.assert_outputs_distinct(&outputs)?;
    let handler = ops::handler(operation).ok_or_else(|| not_ported(operation))?;
    let outcome = handler(context, &request)?;
    context.check_sources()?;
    let written = context.disk.flush(context)?;
    if let Some(cache) = context.cache(CACHE_CONTENT) {
        cache.count_persistent_writes(written);
    }
    diagnostics.extend(outcome.diagnostics);
    Ok(Outcome {
        data: outcome.data,
        diagnostics,
    })
}
