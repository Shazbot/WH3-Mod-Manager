//! JSON-RPC lines as the MCP SDK of the Node server takes them: which messages are accepted, and what it answers to
//! those it refuses.
use whmm_automation::{Json, JsonObject, Value};

pub const PARSE_ERROR_TOO_LONG: i32 = -32600;
pub const METHOD_NOT_FOUND: i32 = -32601;
pub const INVALID_PARAMS: i32 = -32602;
pub const INTERNAL_ERROR: i32 = -32603;

/// The longest message line, the limit of the Node SDK's read buffer.
pub const MAX_LINE_BYTES: usize = 10 * 1024 * 1024;

/// The protocol versions the Node server accepts; another is answered with the newest.
const VERSIONS: [&str; 5] = [
    "2025-11-25",
    "2025-06-18",
    "2025-03-26",
    "2024-11-05",
    "2024-10-07",
];

#[derive(Debug)]
pub enum Message {
    Request {
        id: Json,
        method: String,
        params: Option<JsonObject>,
    },
    Notification {
        method: String,
        params: Option<JsonObject>,
    },
    /// An answer to a request the server never sends.
    Response,
    /// Not JSON: skipped without a word.
    Noise,
    /// JSON that is no message.
    Invalid,
}

fn is_id(value: &Json) -> bool {
    match value {
        Json::Str(_) => true,
        Json::Num(number) => number.fract() == 0.0 && number.abs() <= 9_007_199_254_740_991.0,
        _ => false,
    }
}

fn only(object: &JsonObject, keys: &[&str]) -> bool {
    object.keys().all(|key| keys.contains(&key.as_str()))
}

/// `params` of a request or notification: absent or an object whose `_meta`, if any, is well formed.
fn params(object: &JsonObject) -> Option<Option<JsonObject>> {
    let params = match object.get("params") {
        None => return Some(None),
        Some(Json::Obj(params)) => params,
        Some(_) => return None,
    };
    match params.get("_meta") {
        None => {}
        Some(Json::Obj(meta)) => {
            if meta.get("progressToken").is_some_and(|token| !is_id(token)) {
                return None;
            }
        }
        Some(_) => return None,
    }
    Some(Some(params.clone()))
}

pub fn parse(line: &str) -> Message {
    let line = line.trim();
    if line.is_empty() {
        return Message::Noise;
    }
    let object = match Json::parse(line) {
        Ok(Json::Obj(object)) => object,
        Ok(_) => return Message::Invalid,
        Err(_) => return Message::Noise,
    };
    if object.get("jsonrpc").and_then(Json::as_str) != Some("2.0") {
        return Message::Invalid;
    }
    let id = object.get("id");
    if let Some(method) = object.get("method") {
        let (Some(method), Some(params)) = (method.as_str(), params(&object)) else {
            return Message::Invalid;
        };
        let method = method.to_string();
        return match id {
            Some(id) if is_id(id) && only(&object, &["jsonrpc", "id", "method", "params"]) => {
                Message::Request {
                    id: id.clone(),
                    method,
                    params,
                }
            }
            None if only(&object, &["jsonrpc", "method", "params"]) => {
                Message::Notification { method, params }
            }
            _ => Message::Invalid,
        };
    }
    let result = matches!(object.get("result"), Some(Json::Obj(_)))
        && id.is_some_and(is_id)
        && only(&object, &["jsonrpc", "id", "result"]);
    let error = object.get("error").is_some_and(|error| {
        matches!(error.get("code"), Some(Json::Num(_)))
            && error.get("message").and_then(Json::as_str).is_some()
    }) && id.is_none_or(is_id)
        && only(&object, &["jsonrpc", "id", "error"]);
    match result || error {
        true => Message::Response,
        false => Message::Invalid,
    }
}

/// `{"result": .., "jsonrpc": "2.0", "id": ..}`, in the Node SDK's key order.
pub fn result_line(id: &Json, result: &Value) -> String {
    format!(
        "{{\"result\":{},\"jsonrpc\":\"2.0\",\"id\":{}}}",
        result.to_json(),
        Value::from(id).to_json()
    )
}

pub fn error_line(id: &Json, code: i32, message: &str) -> String {
    format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":{},\"error\":{{\"code\":{code},\"message\":{}}}}}",
        Value::from(id).to_json(),
        Value::from(message).to_json()
    )
}

/// One zod `invalid_type` issue.
struct Wrong<'a> {
    expected: &'static str,
    path: &'a [&'static str],
    value: Option<&'a Json>,
}

impl Wrong<'_> {
    fn issue(&self) -> Value {
        let received = match self.value {
            None => "undefined",
            Some(Json::Null) => "null",
            Some(Json::Bool(_)) => "boolean",
            Some(Json::Num(_)) => "number",
            Some(Json::Str(_)) => "string",
            Some(Json::Arr(_)) => "array",
            Some(Json::Obj(_)) => "object",
        };
        whmm_automation::object!(
            "expected" => self.expected,
            "code" => "invalid_type",
            "path" => Value::strings(self.path),
            "message" => format!("Invalid input: expected {}, received {received}", self.expected),
        )
    }
}

fn issues_text(issues: Vec<Value>) -> String {
    Value::Arr(issues).to_json_pretty()
}

/// The result of `initialize`, or the message of the error.
pub fn initialize(params: Option<&JsonObject>) -> Result<Value, String> {
    let Some(params) = params else {
        let wrong = Wrong {
            expected: "object",
            path: &["params"],
            value: None,
        };
        return Err(issues_text(vec![wrong.issue()]));
    };
    let mut issues = Vec::new();
    let mut check = |expected, path: &[&'static str], value: Option<&Json>| {
        let fits = match expected {
            "string" => matches!(value, Some(Json::Str(_))),
            _ => matches!(value, Some(Json::Obj(_))),
        };
        if !fits {
            let wrong = Wrong {
                expected,
                path,
                value,
            };
            issues.push(wrong.issue());
        }
    };
    check(
        "string",
        &["params", "protocolVersion"],
        params.get("protocolVersion"),
    );
    check(
        "object",
        &["params", "capabilities"],
        params.get("capabilities"),
    );
    let client = params.get("clientInfo");
    match client {
        Some(Json::Obj(client)) => {
            check(
                "string",
                &["params", "clientInfo", "name"],
                client.get("name"),
            );
            check(
                "string",
                &["params", "clientInfo", "version"],
                client.get("version"),
            );
        }
        other => check("object", &["params", "clientInfo"], other),
    }
    if !issues.is_empty() {
        return Err(issues_text(issues));
    }
    let asked = params.get("protocolVersion").and_then(Json::as_str);
    let version = VERSIONS
        .into_iter()
        .find(|version| Some(*version) == asked)
        .unwrap_or(VERSIONS[0]);
    Ok(whmm_automation::object!(
        "protocolVersion" => version,
        "capabilities" => whmm_automation::object!(
            "tools" => whmm_automation::object!("listChanged" => true),
        ),
        "serverInfo" => whmm_automation::object!(
            "name" => "wh3mm-pack-tools",
            "version" => env!("CARGO_PKG_VERSION"),
        ),
    ))
}

/// The one parameter of `tools/list`.
pub fn list_params(params: Option<&JsonObject>) -> Result<(), String> {
    match params.and_then(|params| params.get("cursor")) {
        None | Some(Json::Str(_)) => Ok(()),
        value => Err(issues_text(vec![Wrong {
            expected: "string",
            path: &["params", "cursor"],
            value,
        }
        .issue()])),
    }
}

/// The name and arguments of `tools/call`, or the message of the error.
pub fn call_params(params: Option<&JsonObject>) -> Result<(&str, Json), String> {
    let invalid = |issues| format!("Invalid tools/call request: {}", issues_text(issues));
    let Some(params) = params else {
        let wrong = Wrong {
            expected: "object",
            path: &["params"],
            value: None,
        };
        return Err(invalid(vec![wrong.issue()]));
    };
    let mut issues = Vec::new();
    let name = params.get("name");
    if name.and_then(Json::as_str).is_none() {
        let wrong = Wrong {
            expected: "string",
            path: &["params", "name"],
            value: name,
        };
        issues.push(wrong.issue());
    }
    let arguments = params.get("arguments");
    if !matches!(arguments, None | Some(Json::Obj(_))) {
        let wrong = Wrong {
            expected: "record",
            path: &["params", "arguments"],
            value: arguments,
        };
        issues.push(wrong.issue());
    }
    match name.and_then(Json::as_str) {
        Some(name) if issues.is_empty() => Ok((
            name,
            arguments
                .cloned()
                .unwrap_or_else(|| Json::Obj(JsonObject::new())),
        )),
        _ => Err(invalid(issues)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_well_formed_messages_are_requests() {
        let request = |line| matches!(parse(line), Message::Request { .. });
        assert!(request(r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#));
        assert!(request(
            r#"{"jsonrpc":"2.0","id":"a","method":"ping","params":{}}"#
        ));
        for line in [
            r#"{"jsonrpc":"1.0","id":1,"method":"ping"}"#,
            r#"{"id":1,"method":"ping"}"#,
            r#"{"jsonrpc":"2.0","id":null,"method":"ping"}"#,
            r#"{"jsonrpc":"2.0","id":1.5,"method":"ping"}"#,
            r#"{"jsonrpc":"2.0","id":1,"method":"ping","params":[]}"#,
            r#"{"jsonrpc":"2.0","id":1,"method":"ping","params":{"_meta":5}}"#,
            r#"{"jsonrpc":"2.0","id":1,"method":"ping","extra":1}"#,
            r#"[{"jsonrpc":"2.0","id":1,"method":"ping"}]"#,
        ] {
            assert!(matches!(parse(line), Message::Invalid), "{line}");
        }
        assert!(matches!(parse("not json"), Message::Noise));
        assert!(matches!(parse("  "), Message::Noise));
        let deep = "[".repeat(100_000);
        assert!(matches!(parse(&deep), Message::Noise));
    }

    #[test]
    fn an_unknown_protocol_version_gets_the_newest() {
        let version = |asked: &str| {
            let text = format!(
                r#"{{"protocolVersion":"{asked}","capabilities":{{}},"clientInfo":{{"name":"a","version":"1"}}}}"#
            );
            let params = Json::parse(&text).unwrap();
            let result = initialize(params.as_obj()).unwrap();
            result.get("protocolVersion").cloned()
        };
        assert_eq!(version("2024-11-05"), Some("2024-11-05".into()));
        assert_eq!(version("1999-01-01"), Some("2025-11-25".into()));
    }
}
