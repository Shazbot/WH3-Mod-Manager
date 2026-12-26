//! JSON helpers for the control protocol: JavaScript coercions of parsed values, a lenient line parser and an
//! insertion-ordered object (responses are written with the same key order `JSON.stringify` gave in TypeScript).
use std::fmt;

use serde::de::{Deserialize, Deserializer, MapAccess, Visitor};
use serde_json::value::RawValue;
use serde_json::Value;
use whmm_core::js::number_to_string;

pub use whmm_platform::PROTOCOL_VERSION;

/// `String(value)` of a parsed JSON value (`None` is `undefined`).
pub fn js_string(value: Option<&Value>) -> String {
    match value {
        None => "undefined".to_owned(),
        Some(Value::Null) => "null".to_owned(),
        Some(Value::Bool(flag)) => flag.to_string(),
        Some(Value::Number(number)) => number_to_string(number.as_f64().unwrap_or(f64::NAN)),
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| if item.is_null() { String::new() } else { js_string(Some(item)) })
            .collect::<Vec<_>>()
            .join(","),
        Some(Value::Object(_)) => "[object Object]".to_owned(),
    }
}

/// JavaScript truthiness of a parsed JSON value (`None` is `undefined`).
pub fn js_truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64().is_some_and(|n| n != 0.0 && !n.is_nan()),
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Array(_) | Value::Object(_)) => true,
    }
}

/// `params.<key>` where `params` is the request's `params ?? {}`: only an object has members.
pub fn param<'a>(params: Option<&'a Value>, key: &str) -> Option<&'a Value> {
    params.and_then(Value::as_object).and_then(|object| object.get(key))
}

/// Rewrites every number literal outside strings that overflows a double (`1e999`, JavaScript's `Infinity`) to `null`.
/// `serde_json` rejects those, `JSON.parse` accepts them. `None` when nothing needed rewriting.
fn null_overflowing_numbers(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut changed = false;
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte == b'"' {
            let start = index;
            index += 1;
            while index < bytes.len() && bytes[index] != b'"' {
                index += if bytes[index] == b'\\' { 2 } else { 1 };
            }
            index = (index + 1).min(bytes.len());
            out.extend_from_slice(&bytes[start..index]);
        } else if byte == b'-' || byte.is_ascii_digit() {
            let start = index;
            while index < bytes.len() && matches!(bytes[index], b'0'..=b'9' | b'+' | b'-' | b'.' | b'e' | b'E') {
                index += 1;
            }
            let token = &text[start..index];
            if token.parse::<f64>().is_ok_and(f64::is_infinite) {
                out.extend_from_slice(b"null");
                changed = true;
            } else {
                out.extend_from_slice(token.as_bytes());
            }
        } else {
            out.push(byte);
            index += 1;
        }
    }
    if changed {
        String::from_utf8(out).ok()
    } else {
        None
    }
}

/// `JSON.parse` of a request line. An overflowing number becomes `null` (so a `timeoutSeconds` of `1e999` is "not a
/// number" and takes its default) instead of failing the whole line.
pub fn parse_json(line: &str) -> Option<Value> {
    match serde_json::from_str::<Value>(line) {
        Ok(value) => Some(value),
        Err(_) => serde_json::from_str(&null_overflowing_numbers(line)?).ok(),
    }
}

pub fn json_string(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_owned())
}

/// A JSON object whose members keep their order; values are raw JSON text.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Ordered {
    fields: Vec<(String, String)>,
}

impl Ordered {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with(mut self, key: &str, raw: impl Into<String>) -> Self {
        self.set(key, raw);
        self
    }

    /// Replaces the member in place, or appends it (`{...object, key: value}`).
    pub fn set(&mut self, key: &str, raw: impl Into<String>) {
        let raw = raw.into();
        match self.fields.iter_mut().find(|(name, _)| name == key) {
            Some(field) => field.1 = raw,
            None => self.fields.push((key.to_owned(), raw)),
        }
    }

    pub fn remove(&mut self, key: &str) {
        self.fields.retain(|(name, _)| name != key);
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.fields.iter().find(|(name, _)| name == key).map(|(_, raw)| raw.as_str())
    }

    pub fn get_value(&self, key: &str) -> Option<Value> {
        self.get(key).and_then(|raw| serde_json::from_str(raw).ok())
    }

    /// An object's members in order (a duplicate key keeps its first position and its last value). `None` for anything
    /// that is not a JSON object.
    pub fn parse(raw: &str) -> Option<Self> {
        serde_json::from_str::<OrderedVisitorTarget>(raw).ok().map(|target| target.0)
    }

    pub fn to_json(&self) -> String {
        let mut out = String::from("{");
        for (index, (key, raw)) in self.fields.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            out.push_str(&json_string(key));
            out.push(':');
            out.push_str(raw);
        }
        out.push('}');
        out
    }
}

struct OrderedVisitorTarget(Ordered);

impl<'de> Deserialize<'de> for OrderedVisitorTarget {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = OrderedVisitorTarget;
            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a JSON object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut ordered = Ordered::new();
                while let Some((key, value)) = map.next_entry::<String, Box<RawValue>>()? {
                    ordered.set(&key, value.get());
                }
                Ok(OrderedVisitorTarget(ordered))
            }
        }
        deserializer.deserialize_map(V)
    }
}

/// `{"code","message"}` error body plus the response envelope.
pub fn failure_raw_id(id_raw: Option<String>, code: &str, message: &str) -> Ordered {
    let mut response = Ordered::new().with("v", PROTOCOL_VERSION.to_string());
    if let Some(id) = id_raw {
        response.set("id", id);
    }
    response.set("ok", "false");
    response.set(
        "error",
        Ordered::new().with("code", json_string(code)).with("message", json_string(message)).to_json(),
    );
    response
}

pub fn failure(id: &str, code: &str, message: &str) -> Ordered {
    failure_raw_id(Some(json_string(id)), code, message)
}

pub fn success(id: &str, result_raw: &str) -> Ordered {
    Ordered::new()
        .with("v", PROTOCOL_VERSION.to_string())
        .with("id", json_string(id))
        .with("ok", "true")
        .with("result", result_raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overflowing_numbers_become_null_but_strings_are_left_alone() {
        let value = parse_json(r#"{"a":"1e999","b":1e999,"c":[-1e999,2]}"#).unwrap();
        assert_eq!(value["a"], "1e999");
        assert!(value["b"].is_null());
        assert!(value["c"][0].is_null());
        assert_eq!(value["c"][1], 2);
        assert!(parse_json("{").is_none());
    }

    #[test]
    fn ordered_objects_keep_member_order() {
        let mut object = Ordered::parse(r#"{"v":1,"ok":true,"result":{"b":1,"a":2},"v":3}"#).unwrap();
        assert_eq!(object.to_json(), r#"{"v":3,"ok":true,"result":{"b":1,"a":2}}"#);
        object.set("id", "\"x\"");
        object.set("ok", "false");
        assert_eq!(object.to_json(), r#"{"v":3,"ok":false,"result":{"b":1,"a":2},"id":"x"}"#);
        assert!(Ordered::parse("null").is_none() && Ordered::parse("[1]").is_none());
    }

    #[test]
    fn js_coercions() {
        let value: Value = serde_json::from_str(r#"[1.5,"1",null,["a",null,2],{}]"#).unwrap();
        let items = value.as_array().unwrap();
        let strings: Vec<_> = items.iter().map(|item| js_string(Some(item))).collect();
        assert_eq!(strings, ["1.5", "1", "null", "a,,2", "[object Object]"]);
        assert_eq!(js_string(None), "undefined");
        assert!(!js_truthy(Some(&Value::from(0))) && js_truthy(Some(&Value::from("0"))) && js_truthy(Some(&Value::Array(vec![]))));
    }
}
