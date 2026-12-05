//! The node actions, one module per group. `execute_node` dispatches by node type; a type is only dispatched here once
//! it is listed in `COVERED_NODE_TYPES`.
use crate::json::{Json, JsonObject};

pub mod sources;
pub mod custom;
pub mod deepclone;
pub mod filters;
pub mod generate;
pub mod luafn;
pub mod nativepatch;
pub mod onnx;
pub mod onnx_flow;
pub mod onnx_inspect;
pub mod onnx_rows;
pub mod numeric;
pub mod packops;
pub mod reference;
pub mod tableops;
pub mod tables;
pub mod text;
pub mod textedit;
pub mod writers;
pub mod xmldom;
pub mod xmlformat;
pub mod cssselect;
pub mod xmledit;

/// `getNodeConfig`: the config as it is when the request carries one (even `null`), else the text parsed as JSON
/// (`None` for empty or unparsable text).
pub fn get_node_config(config: Option<&Json>, text_value: &str) -> Option<Json> {
    if let Some(config) = config {
        return Some(config.clone());
    }
    if text_value.is_empty() {
        return None;
    }
    Json::parse(text_value).ok()
}

/// `parsed?.key` on a config: `None` unless the config is an object with the key.
pub fn config_field<'a>(parsed: &'a Option<Json>, key: &str) -> Option<&'a Json> {
    parsed.as_ref().and_then(|config| config.get(key))
}

/// `x ?? fallback` for a string-ish config field (`null` and missing fall back).
pub fn config_string(parsed: &Option<Json>, key: &str) -> Option<String> {
    match config_field(parsed, key) {
        None | Some(Json::Null) => None,
        Some(value) => Some(value.to_js_string()),
    }
}

/// A payload object from `(key, value)` pairs in order.
pub fn object_of(pairs: Vec<(&str, Json)>) -> Json {
    Json::Obj(pairs.into_iter().map(|(key, value)| (key.to_string(), value)).collect::<JsonObject>())
}
