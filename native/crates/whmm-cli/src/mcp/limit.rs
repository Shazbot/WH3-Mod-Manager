//! `makeResponse`: the tool result of a response, within the size limit of the server.
use whmm_automation::{Json, JsonObject, Value};

const WRITES: [&str; 8] = [
    "pack_create",
    "pack_write_files",
    "pack_patch_table",
    "pack_clone",
    "pack_subset",
    "pack_read_file",
    "pack_texture_inspect",
    "rigid_patch",
];

const SUMMARY_KEYS: [&str; 16] = [
    "path",
    "outputPath",
    "reportPath",
    "manifestPath",
    "targetPath",
    "fileCount",
    "total",
    "count",
    "valid",
    "complete",
    "selfContained",
    "hasChanges",
    "added",
    "removed",
    "changed",
    "identical",
];

fn text_of(value: Option<&Value>) -> Option<&Value> {
    value.filter(|value| matches!(value, Value::Str(_) | Value::Utf16(_)))
}

fn render(envelope: Value, is_error: bool, text: Option<Value>) -> Value {
    let text = text.unwrap_or_else(|| Value::Str(envelope.to_json()));
    let mut result = whmm_automation::object!(
        "content" => vec![whmm_automation::object!("type" => "text", "text" => text)],
        "structuredContent" => envelope,
    );
    if is_error {
        result.set("isError", true);
    }
    result
}

/// The result, if it is within the limit.
fn fitting(result: Value, limit: usize) -> Option<Value> {
    (result.to_json().len() <= limit).then_some(result)
}

/// `error` with its message also as the text of the result.
fn failure(message: String, details: Option<Value>) -> Value {
    let mut error = whmm_automation::object!("code" => "VALIDATION", "message" => &message);
    if let Some(details) = details {
        error.set("details", details);
    }
    let envelope = whmm_automation::object!("ok" => false, "error" => error);
    render(envelope, true, Some(Value::Str(message)))
}

fn compact_summary(data: Option<&Value>) -> Value {
    let mut summary = Value::Obj(Vec::new());
    for key in SUMMARY_KEYS {
        if let Some(value) = data.and_then(|data| data.get(key)) {
            if matches!(
                value,
                Value::Str(_) | Value::Utf16(_) | Value::Num(_) | Value::Bool(_)
            ) {
                summary.set(key, value.clone());
            }
        }
    }
    summary
}

pub fn tool_result(response: Value, operation: &str, request: &JsonObject, limit: usize) -> Value {
    let ok = response.get("ok") == Some(&Value::Bool(true));
    let data = response.get("data").filter(|_| ok);
    let failed_validation = operation == "pack_validate"
        && data.and_then(|data| data.get("valid")) == Some(&Value::Bool(false));
    let is_error = !ok || failed_validation;
    // The envelope moves into the result; its parts are needed only when that is too large.
    let full = render(response, is_error, None);
    if full.to_json().len() <= limit {
        return full;
    }
    let response = full.get("structuredContent");
    let data = response
        .and_then(|response| response.get("data"))
        .filter(|_| ok);

    let explicit_report = ["reportPath", "manifestPath"]
        .iter()
        .find_map(|key| request.get(key).and_then(Json::as_str))
        .map(Value::from);
    let returned_report = text_of(data.and_then(|data| {
        data.get("reportPath")
            .filter(|value| **value != Value::Null)
            .or_else(|| data.get("manifestPath"))
    }))
    .cloned()
    .or(explicit_report);
    let output_path = text_of(data.and_then(|data| data.get("outputPath")))
        .or_else(|| text_of(data.and_then(|data| data.get("extractedTo"))))
        .cloned();
    let completed = ok && output_path.is_some() && WRITES.contains(&operation);

    if let Some(report) = returned_report.filter(|_| ok) {
        let mut omitted =
            whmm_automation::object!("resultOmitted" => true, "reportPath" => report.clone());
        if let Some(manifest) = text_of(data.and_then(|data| data.get("manifestPath"))) {
            omitted.set("manifestPath", manifest.clone());
        }
        if completed {
            omitted.set("completed", true);
        }
        if let Some(output) = &output_path {
            omitted.set("outputPath", output.clone());
        }
        omitted.set("summary", compact_summary(data));
        let diagnostics = match response.and_then(|response| response.get("diagnostics")) {
            Some(Value::Arr(items)) => items.iter().take(8).cloned().collect(),
            _ => Vec::new(),
        };
        let envelope = whmm_automation::object!(
            "ok" => true,
            "data" => omitted,
            "diagnostics" => Value::Arr(diagnostics),
        );
        let text = match &report {
            Value::Str(path) => format!("Result omitted. Full report: {path}"),
            _ => "Result omitted.".to_string(),
        };
        if let Some(result) = fitting(render(envelope, is_error, Some(Value::Str(text))), limit) {
            return result;
        }
    }

    let mut details =
        whmm_automation::object!("resultOmitted" => true, "maxResponseBytes" => limit);
    if completed {
        details.set("completed", true);
        if let Some(output) = &output_path {
            details.set("outputPath", output.clone());
        }
    }
    let message = format!(
        "Tool result exceeds the {limit}-byte MCP response limit; reduce the requested result or provide reportPath."
    );
    if let Some(result) = fitting(failure(message, Some(details)), limit) {
        return result;
    }
    let with_path = output_path.filter(|_| completed).map(|output| {
        whmm_automation::object!("resultOmitted" => true, "completed" => true, "outputPath" => output)
    });
    let message =
        "Tool result exceeded the MCP response limit. Reduce the requested result or provide reportPath.";
    if let Some(result) = fitting(failure(message.to_string(), with_path), limit) {
        return result;
    }
    let without_path = completed.then(|| {
        whmm_automation::object!("resultOmitted" => true, "completed" => true, "pathOmitted" => true)
    });
    let message =
        "Tool result exceeded the MCP response limit. The requested output path is known to the caller.";
    failure(message.to_string(), without_path)
}
