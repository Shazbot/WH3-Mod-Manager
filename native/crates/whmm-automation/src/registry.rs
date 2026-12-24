//! `registry.ts`: one request from raw JSON to result.
use whmm_core::json::{Json, JsonObject};

use crate::context::Context;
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

/// `executeAutomationRequest`.
pub fn execute(context: &Context, input: &Json) -> Result<Outcome> {
    let (operation, mut request) = parse_request(input)?;
    context.cancel.check()?;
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
    diagnostics.extend(outcome.diagnostics);
    Ok(Outcome {
        data: outcome.data,
        diagnostics,
    })
}
