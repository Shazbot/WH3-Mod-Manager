//! The few JavaScript coercions the campaign edit port needs, over `serde_json::Value`.
//!
//! These are JS rules (`Number(x)`, `String(x)`, truthiness, `Math.round`), not parsing: the edits arrive from
//! `JSON.stringify` and the TypeScript code relies on implicit coercion of whatever the caller put in them.

use serde_json::{Number, Value};
use whmm_core::js::string_to_number;
/// `Number.prototype.toString()`.
pub use whmm_core::js::number_to_string as js_num_str;

/// `value?.key` on an optional value (None for non-objects and missing keys).
pub fn prop<'a>(value: Option<&'a Value>, key: &str) -> Option<&'a Value> {
    value.and_then(|v| v.get(key))
}

/// `value ?? fallback`: None and null both fall through.
pub fn nullish(value: Option<&Value>) -> Option<&Value> {
    match value {
        Some(Value::Null) | None => None,
        other => other,
    }
}

/// A JSON number as the JavaScript double it parses to.
pub fn num(n: &Number) -> f64 {
    n.as_f64().unwrap_or(f64::NAN)
}

/// JavaScript truthiness of an optional (possibly undefined) value.
pub fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => {
            let n = num(n);
            !(n == 0.0 || n.is_nan())
        }
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(_)) | Some(Value::Object(_)) => true,
    }
}

/// `String(x)` / template literal interpolation.
pub fn to_js_string(value: Option<&Value>) -> String {
    match value {
        None => "undefined".to_string(),
        Some(Value::Null) => "null".to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::Number(n)) => js_num_str(num(n)),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| match item {
                Value::Null => String::new(),
                other => to_js_string(Some(other)),
            })
            .collect::<Vec<_>>()
            .join(","),
        Some(Value::Object(_)) => "[object Object]".to_string(),
    }
}

/// `Number(x)` on an optional (possibly undefined) value.
pub fn to_number(value: Option<&Value>) -> f64 {
    match value {
        None => f64::NAN,
        Some(Value::Null) => 0.0,
        Some(Value::Bool(b)) => {
            if *b {
                1.0
            } else {
                0.0
            }
        }
        Some(Value::Number(n)) => num(n),
        Some(Value::String(s)) => string_to_number(s),
        Some(Value::Array(items)) => match items.len() {
            0 => 0.0,
            1 => match &items[0] {
                Value::Null => 0.0,
                other => to_number(Some(&Value::String(to_js_string(Some(other))))),
            },
            _ => f64::NAN,
        },
        Some(Value::Object(_)) => f64::NAN,
    }
}

pub fn is_integer(x: f64) -> bool {
    x.is_finite() && x.trunc() == x
}

/// `Math.round`: ties go toward +Infinity.
pub fn js_round(x: f64) -> f64 {
    if !x.is_finite() {
        return x;
    }
    let floor = x.floor();
    if x - floor >= 0.5 {
        floor + 1.0
    } else {
        floor
    }
}

#[cfg(test)]
mod js_alignment_tests {
    use super::*;

    #[test]
    fn numbers_follow_javascript() {
        // A tie between the two shortest forms takes the even one.
        assert_eq!(js_num_str(-574.902_648_925_781_3), "-574.9026489257812");
        assert!(to_number(Some(&Value::String("\u{85}1".into()))).is_nan());
    }
}
