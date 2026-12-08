//! JavaScript values as the renderer sent them, and the JavaScript string and number rules the sanitizers and the timing
//! report depend on.
//!
//! # Encoder contract (S16-2 writes the TypeScript encoder)
//! The adapter passes the renderer's raw values, so the Rust sanitizers see what the TypeScript ones saw. A value is
//! encoded as JSON, with these tagged forms for what JSON cannot say:
//! - `{"$undefined":true}`: `undefined` (also inside arrays and objects; a missing property is simply absent);
//! - `{"$number":"NaN"|"Infinity"|"-Infinity"|"-0"|<any JavaScript number text>}`: a number JSON cannot carry (`NaN`,
//!   the infinities, `-0`). Any text `Number(text)` accepts for a decimal number also decodes; others become `NaN`;
//! - `{"$buffer":i}`: an `ArrayBuffer.isView` value, i-th attachment of a buffer command (never in a plain command);
//! - `{"$object":{...}}`: escape for a plain object whose only key starts with `$` (the encoder wraps it so it cannot be
//!   mistaken for a tag). Everything else is plain JSON: numbers, strings, booleans, `null`, arrays, objects.
//!
//! JSON numbers are parsed with serde_json's `float_roundtrip`, so `1e21` and `123456789012345680000` are the doubles
//! JavaScript parses. Strings with lone surrogates cannot be JSON-decoded by serde_json: such a call fails with
//! `INVALID_ARGS` (no real path or id contains one).
use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) enum JsValue {
    #[default]
    Undefined,
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<JsValue>),
    Object(BTreeMap<String, JsValue>),
    /// An `ArrayBuffer.isView` value: an index into the buffers of a buffer command.
    Buffer(usize),
}

impl<'de> Deserialize<'de> for JsValue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(JsValue::from_json(Value::deserialize(deserializer)?))
    }
}

impl JsValue {
    pub(crate) fn from_json(value: Value) -> JsValue {
        match value {
            Value::Null => JsValue::Null,
            Value::Bool(flag) => JsValue::Bool(flag),
            Value::Number(number) => JsValue::Number(number.as_f64().unwrap_or(f64::NAN)),
            Value::String(text) => JsValue::String(text),
            Value::Array(items) => JsValue::Array(items.into_iter().map(JsValue::from_json).collect()),
            Value::Object(mut map) => {
                if map.len() == 1 {
                    let tag = map.keys().next().cloned().unwrap_or_default();
                    match (tag.as_str(), map.get(&tag)) {
                        ("$undefined", Some(Value::Bool(true))) => return JsValue::Undefined,
                        ("$number", Some(Value::String(text))) => return JsValue::Number(js_number_from_text(text)),
                        ("$buffer", Some(Value::Number(index))) => {
                            if let Some(index) = index.as_u64() {
                                return JsValue::Buffer(index as usize);
                            }
                        }
                        ("$object", Some(Value::Object(_))) => {
                            if let Some(Value::Object(inner)) = map.remove(&tag) {
                                return JsValue::Object(
                                    inner.into_iter().map(|(key, value)| (key, JsValue::from_json(value))).collect(),
                                );
                            }
                        }
                        _ => {}
                    }
                }
                JsValue::Object(map.into_iter().map(|(key, value)| (key, JsValue::from_json(value))).collect())
            }
        }
    }

    /// `typeof v === "object" && v !== null` (arrays and views included).
    pub(crate) fn is_object_like(&self) -> bool {
        matches!(self, JsValue::Object(_) | JsValue::Array(_) | JsValue::Buffer(_))
    }

    /// `v?.name` for a value that may be anything: only a plain object has own properties here.
    pub(crate) fn prop(&self, name: &str) -> Option<&JsValue> {
        match self {
            JsValue::Object(map) => map.get(name).filter(|value| !matches!(value, JsValue::Undefined)),
            _ => None,
        }
    }

    /// `v != null`.
    pub(crate) fn is_present(value: Option<&JsValue>) -> bool {
        !matches!(value, None | Some(JsValue::Undefined) | Some(JsValue::Null))
    }

    /// JavaScript truthiness.
    pub(crate) fn truthy(&self) -> bool {
        match self {
            JsValue::Undefined | JsValue::Null => false,
            JsValue::Bool(flag) => *flag,
            JsValue::Number(number) => *number != 0.0 && !number.is_nan(),
            JsValue::String(text) => !text.is_empty(),
            JsValue::Array(_) | JsValue::Object(_) | JsValue::Buffer(_) => true,
        }
    }

    pub(crate) fn as_str(&self) -> Option<&str> {
        match self {
            JsValue::String(text) => Some(text),
            _ => None,
        }
    }

    /// `String(v)` / a template literal interpolation. A buffer view cannot be rendered without knowing its type: it
    /// prints as an object (the timing report never receives one).
    pub(crate) fn to_js_string(&self) -> String {
        match self {
            JsValue::Undefined => "undefined".to_string(),
            JsValue::Null => "null".to_string(),
            JsValue::Bool(flag) => flag.to_string(),
            JsValue::Number(number) => number_to_js_string(*number),
            JsValue::String(text) => text.clone(),
            JsValue::Array(items) => items
                .iter()
                .map(|item| match item {
                    JsValue::Undefined | JsValue::Null => String::new(),
                    other => other.to_js_string(),
                })
                .collect::<Vec<_>>()
                .join(","),
            JsValue::Object(_) | JsValue::Buffer(_) => "[object Object]".to_string(),
        }
    }
}

/// `Number(text)` for the texts an encoder produces (decimal numbers, `NaN`, `Infinity`, `-Infinity`, `-0`); anything
/// else is `NaN`.
fn js_number_from_text(text: &str) -> f64 {
    let trimmed = js_trim(text);
    match trimmed {
        "" => 0.0,
        "NaN" => f64::NAN,
        "Infinity" | "+Infinity" => f64::INFINITY,
        "-Infinity" => f64::NEG_INFINITY,
        _ => {
            let decimal = trimmed
                .bytes()
                .all(|byte| byte.is_ascii_digit() || matches!(byte, b'.' | b'e' | b'E' | b'+' | b'-'));
            if decimal {
                trimmed.parse::<f64>().unwrap_or(f64::NAN)
            } else {
                f64::NAN
            }
        }
    }
}

/// The characters `String.prototype.trim` removes: `WhiteSpace` and `LineTerminator` of ECMAScript.
pub(crate) fn is_js_whitespace(ch: char) -> bool {
    matches!(
        ch,
        '\u{9}'
            | '\u{A}'
            | '\u{B}'
            | '\u{C}'
            | '\u{D}'
            | ' '
            | '\u{A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
            | '\u{FEFF}'
    )
}

pub(crate) fn js_trim(text: &str) -> &str {
    text.trim_matches(is_js_whitespace)
}

/// `Number.isInteger`.
pub(crate) fn is_integer(value: f64) -> bool {
    value.is_finite() && value.fract() == 0.0
}

/// `typeof v === "number" && Number.isInteger(v)` for a value that may be anything.
pub(crate) fn as_integer(value: Option<&JsValue>) -> Option<f64> {
    match value {
        Some(JsValue::Number(number)) if is_integer(*number) => Some(*number),
        _ => None,
    }
}

/// `JSON.stringify` of an integer-valued number: `-0` is `0`, and integers print without a fraction.
pub(crate) fn integer_json(value: f64) -> Value {
    if value.abs() < 9.0e15 {
        Value::from(value as i64)
    } else {
        serde_json::Number::from_f64(value).map_or(Value::Null, Value::Number)
    }
}

/// `Number.prototype.toString()` (radix 10).
pub(crate) fn number_to_js_string(value: f64) -> String {
    if value.is_nan() {
        return "NaN".to_string();
    }
    if value == 0.0 {
        return "0".to_string();
    }
    if value.is_infinite() {
        return if value > 0.0 { "Infinity" } else { "-Infinity" }.to_string();
    }
    let sign = if value < 0.0 { "-" } else { "" };
    // `{:e}` prints the shortest digits that round-trip, as JavaScript does: `d.ddde<exp>`.
    let scientific = format!("{:e}", value.abs());
    let (mantissa, exponent) = scientific.split_once('e').expect("LowerExp has an exponent");
    let digits: String = mantissa.chars().filter(|ch| *ch != '.').collect();
    let exponent: i32 = exponent.parse().expect("integer exponent");
    let k = digits.len() as i32;
    let n = exponent + 1; // the decimal point sits after n digits
    let body = if k <= n && n <= 21 {
        format!("{digits}{}", "0".repeat((n - k) as usize))
    } else if 0 < n && n <= 21 {
        format!("{}.{}", &digits[..n as usize], &digits[n as usize..])
    } else if -6 < n && n <= 0 {
        format!("0.{}{digits}", "0".repeat((-n) as usize))
    } else {
        let e = n - 1;
        let exp = format!("e{}{}", if e < 0 { "-" } else { "+" }, e.abs());
        if k == 1 {
            format!("{digits}{exp}")
        } else {
            format!("{}.{}{exp}", &digits[..1], &digits[1..])
        }
    };
    format!("{sign}{body}")
}

/// `Number.prototype.toFixed(1)`: the exact binary value is rounded to one decimal, ties (only the odd multiples of
/// 0.25) go up in magnitude, `-0` prints `0.0`, a tiny negative prints `-0.0`, and magnitudes from 1e21 print like
/// `String(x)`.
pub(crate) fn to_fixed_1(value: f64) -> String {
    if value.is_nan() {
        return "NaN".to_string();
    }
    if value.is_infinite() {
        return if value > 0.0 { "Infinity" } else { "-Infinity" }.to_string();
    }
    if value.abs() >= 1e21 {
        return number_to_js_string(value);
    }
    let sign = if value < 0.0 { "-" } else { "" };
    let magnitude = value.abs();
    // A tie needs 10x = integer + 1/2, which for a double means x is an odd multiple of 1/4 (x * 4 is exact).
    let quarters = magnitude * 4.0;
    let tie = quarters.fract() == 0.0 && (quarters as u128) % 2 == 1;
    let body = if tie {
        let tenths = (magnitude * 10.0).ceil() as u128;
        format!("{}.{}", tenths / 10, tenths % 10)
    } else {
        format!("{magnitude:.1}")
    };
    format!("{sign}{body}")
}

/// `Math.round`: halves go toward +Infinity.
pub(crate) fn js_round(value: f64) -> f64 {
    if !value.is_finite() || value.fract() == 0.0 {
        return value;
    }
    let floor = value.floor();
    if value - floor >= 0.5 {
        floor + 1.0
    } else {
        floor
    }
}

/// `typeof v === "number" && isFinite(v) ? v : 0`.
pub(crate) fn finite_number(value: Option<&JsValue>) -> f64 {
    match value {
        Some(JsValue::Number(number)) if number.is_finite() => *number,
        _ => 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn decode(value: Value) -> JsValue {
        JsValue::from_json(value)
    }

    #[test]
    fn tagged_forms_decode() {
        assert_eq!(decode(json!({"$undefined": true})), JsValue::Undefined);
        assert!(matches!(decode(json!({"$number": "NaN"})), JsValue::Number(n) if n.is_nan()));
        assert!(matches!(decode(json!({"$number": "-0"})), JsValue::Number(n) if n == 0.0 && n.is_sign_negative()));
        assert_eq!(decode(json!({"$number": "-Infinity"})), JsValue::Number(f64::NEG_INFINITY));
        assert_eq!(decode(json!({"$number": "1e21"})), JsValue::Number(1e21));
        assert_eq!(decode(json!({"$number": "-0.04"})), JsValue::Number(-0.04));
        assert_eq!(decode(json!({"$buffer": 3})), JsValue::Buffer(3));
        // Not a tag: wrong payload type, extra key, escaped.
        assert!(matches!(decode(json!({"$undefined": false})), JsValue::Object(_)));
        assert!(matches!(decode(json!({"$undefined": true, "a": 1})), JsValue::Object(_)));
        assert_eq!(
            decode(json!({"$object": {"$undefined": true}})),
            JsValue::Object([("$undefined".to_string(), JsValue::Bool(true))].into())
        );
    }

    #[test]
    fn json_numbers_round_trip_like_javascript() {
        let parsed: JsValue = serde_json::from_str("[1e21, 123456789012345680000, 1.5e-7, -0, 0.1]").unwrap();
        let JsValue::Array(items) = parsed else { panic!() };
        assert_eq!(items[0], JsValue::Number(1e21));
        assert_eq!(items[1], JsValue::Number(123456789012345680000.0));
        assert_eq!(items[2], JsValue::Number(1.5e-7));
        assert!(matches!(items[3], JsValue::Number(n) if n == 0.0 && n.is_sign_negative()));
        assert_eq!(items[4], JsValue::Number(0.1));
    }

    #[test]
    fn number_to_string_matches_javascript() {
        for (value, expected) in [
            (0.0, "0"),
            (-0.0, "0"),
            (1.0, "1"),
            (-2.5, "-2.5"),
            (0.1, "0.1"),
            (1e21, "1e+21"),
            (1e20, "100000000000000000000"),
            (123456789012345680000.0, "123456789012345680000"),
            (1.2345678901234568e25, "1.2345678901234568e+25"),
            (1e-7, "1e-7"),
            (1.5e-7, "1.5e-7"),
            (0.000001, "0.000001"),
            (0.0000015, "0.0000015"),
            (123.456, "123.456"),
            (f64::NAN, "NaN"),
            (f64::INFINITY, "Infinity"),
            (f64::NEG_INFINITY, "-Infinity"),
            (5e-324, "5e-324"),
            (1.7976931348623157e308, "1.7976931348623157e+308"),
        ] {
            assert_eq!(number_to_js_string(value), expected, "{value:e}");
        }
    }

    #[test]
    fn to_fixed_matches_javascript() {
        for (value, expected) in [
            (0.0, "0.0"),
            (-0.0, "0.0"),
            (0.25, "0.3"),
            (0.75, "0.8"),
            (1.25, "1.3"),
            (-1.25, "-1.3"),
            (2.5, "2.5"),
            (0.05, "0.1"),
            (0.45, "0.5"),
            (0.35, "0.3"),
            (-0.04, "-0.0"),
            (123.456, "123.5"),
            (12.34, "12.3"),
            (1e21, "1e+21"),
            (-1e21, "-1e+21"),
            (123456789012345680000.0, "123456789012345683968.0"),
            (f64::NAN, "NaN"),
            (f64::INFINITY, "Infinity"),
        ] {
            assert_eq!(to_fixed_1(value), expected, "{value:e}");
        }
    }

    #[test]
    fn math_round_matches_javascript() {
        for (value, expected) in [(2.5, 3.0), (-2.5, -2.0), (0.5, 1.0), (-0.5, 0.0), (0.49999999999999994, 0.0), (-0.4, 0.0), (1e21, 1e21), (1234.5, 1235.0)] {
            assert_eq!(js_round(value) + 0.0, expected, "{value}");
        }
        assert!(js_round(f64::NAN).is_nan());
    }

    #[test]
    fn js_string_conversion_follows_string() {
        assert_eq!(decode(json!({"a": 1})).to_js_string(), "[object Object]");
        assert_eq!(decode(json!([1, [2, 3], null])).to_js_string(), "1,2,3,");
        assert_eq!(decode(json!([])).to_js_string(), "");
        assert_eq!(decode(json!(false)).to_js_string(), "false");
        assert_eq!(decode(json!(null)).to_js_string(), "null");
        assert_eq!(decode(json!([{"$undefined": true}, 1])).to_js_string(), ",1");
    }

    #[test]
    fn trim_uses_the_javascript_whitespace_set() {
        assert_eq!(js_trim("\u{FEFF} a\u{A0}\u{2028}"), "a");
        // U+0085 and U+180E are not JavaScript whitespace.
        assert_eq!(js_trim("\u{85}a\u{180E}"), "\u{85}a\u{180E}");
    }

    #[test]
    fn integers_and_truthiness() {
        assert_eq!(as_integer(Some(&JsValue::Number(-0.0))), Some(-0.0));
        assert_eq!(as_integer(Some(&JsValue::Number(1.5))), None);
        assert_eq!(as_integer(Some(&JsValue::String("1".into()))), None);
        assert_eq!(integer_json(-0.0), json!(0));
        assert!(!JsValue::Number(f64::NAN).truthy());
        assert!(JsValue::Array(vec![]).truthy());
        assert!(!JsValue::String(String::new()).truthy());
    }
}
