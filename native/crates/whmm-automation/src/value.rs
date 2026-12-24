//! An ordered JSON value for results: keys keep their insertion order, numbers print as JavaScript does, and strings
//! can hold the lone surrogates a JavaScript string can.
use std::fmt::Write as _;

use whmm_core::js::number_to_string;
use whmm_core::json::Json;

#[derive(Debug, Clone, PartialEq, Default)]
pub enum Value {
    #[default]
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    /// UTF-16 text that is not valid Unicode (see [`Value::utf16`]).
    Utf16(Vec<u16>),
    Arr(Vec<Value>),
    Obj(Vec<(String, Value)>),
    /// `undefined`: a property that `JSON.stringify` leaves out and `util.inspect` shows.
    Undefined,
}

impl Value {
    pub fn utf16(units: &[u16]) -> Value {
        match String::from_utf16(units) {
            Ok(text) => Value::Str(text),
            Err(_) => Value::Utf16(units.to_vec()),
        }
    }

    pub fn strings<S: AsRef<str>>(items: impl IntoIterator<Item = S>) -> Value {
        Value::Arr(
            items
                .into_iter()
                .map(|item| Value::from(item.as_ref()))
                .collect(),
        )
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Obj(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    /// `object[key] = value` on an object; ignored elsewhere.
    pub fn set(&mut self, key: &str, value: impl Into<Value>) {
        if let Value::Obj(entries) = self {
            match entries.iter_mut().find(|(k, _)| k == key) {
                Some(slot) => slot.1 = value.into(),
                None => entries.push((key.to_string(), value.into())),
            }
        }
    }

    /// `JSON.stringify(value)`.
    pub fn to_json(&self) -> String {
        let mut out = String::new();
        self.write(&mut out, None, 0);
        out
    }

    /// `JSON.stringify(value, null, 2)`.
    pub fn to_json_pretty(&self) -> String {
        let mut out = String::new();
        self.write(&mut out, Some(2), 0);
        out
    }

    fn write(&self, out: &mut String, indent: Option<usize>, depth: usize) {
        let newline = |out: &mut String, depth: usize| {
            if let Some(width) = indent {
                out.push('\n');
                out.extend(std::iter::repeat_n(' ', width * depth));
            }
        };
        match self {
            Value::Null | Value::Undefined => out.push_str("null"),
            Value::Bool(value) => out.push_str(if *value { "true" } else { "false" }),
            Value::Num(value) if value.is_finite() => out.push_str(&number_to_string(*value)),
            Value::Num(_) => out.push_str("null"),
            Value::Str(text) => write_string(out, text.encode_utf16()),
            Value::Utf16(units) => write_string(out, units.iter().copied()),
            Value::Arr(items) => {
                out.push('[');
                for (index, item) in items.iter().enumerate() {
                    if index > 0 {
                        out.push(',');
                    }
                    newline(out, depth + 1);
                    item.write(out, indent, depth + 1);
                }
                if !items.is_empty() {
                    newline(out, depth);
                }
                out.push(']');
            }
            Value::Obj(entries) => {
                out.push('{');
                let defined = entries.iter().filter(|(_, v)| *v != Value::Undefined);
                for (index, (key, value)) in defined.enumerate() {
                    if index > 0 {
                        out.push(',');
                    }
                    newline(out, depth + 1);
                    write_string(out, key.encode_utf16());
                    out.push(':');
                    if indent.is_some() {
                        out.push(' ');
                    }
                    value.write(out, indent, depth + 1);
                }
                if entries.iter().any(|(_, v)| *v != Value::Undefined) {
                    newline(out, depth);
                }
                out.push('}');
            }
        }
    }
}

fn write_string(out: &mut String, units: impl Iterator<Item = u16>) {
    out.push('"');
    for unit in char::decode_utf16(units) {
        match unit {
            Ok('"') => out.push_str("\\\""),
            Ok('\\') => out.push_str("\\\\"),
            Ok('\u{8}') => out.push_str("\\b"),
            Ok('\u{c}') => out.push_str("\\f"),
            Ok('\n') => out.push_str("\\n"),
            Ok('\r') => out.push_str("\\r"),
            Ok('\t') => out.push_str("\\t"),
            Ok(c) if c < ' ' => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            Ok(c) => out.push(c),
            Err(lone) => {
                let _ = write!(out, "\\u{:04x}", lone.unpaired_surrogate());
            }
        }
    }
    out.push('"');
}

impl From<&Json> for Value {
    fn from(value: &Json) -> Self {
        match value {
            Json::Null => Value::Null,
            Json::Bool(value) => Value::Bool(*value),
            Json::Num(value) => Value::Num(*value),
            Json::Str(value) => Value::Str(value.clone()),
            Json::Arr(items) => Value::Arr(items.iter().map(Value::from).collect()),
            Json::Obj(object) => Value::Obj(
                object
                    .iter()
                    .map(|(k, v)| (k.clone(), Value::from(v)))
                    .collect(),
            ),
        }
    }
}

impl From<&str> for Value {
    fn from(value: &str) -> Self {
        Value::Str(value.to_string())
    }
}
impl From<&String> for Value {
    fn from(value: &String) -> Self {
        Value::Str(value.clone())
    }
}
impl From<String> for Value {
    fn from(value: String) -> Self {
        Value::Str(value)
    }
}
impl From<bool> for Value {
    fn from(value: bool) -> Self {
        Value::Bool(value)
    }
}
macro_rules! number {
    ($($ty:ty),*) => {$(
        impl From<$ty> for Value {
            fn from(value: $ty) -> Self {
                Value::Num(value as f64)
            }
        }
    )*};
}
number!(f64, i32, u32, i64, u64, usize);
impl From<Vec<Value>> for Value {
    fn from(value: Vec<Value>) -> Self {
        Value::Arr(value)
    }
}

/// Builds an object from `"key" => value` pairs, in order.
#[macro_export]
macro_rules! object {
    ($($key:expr => $value:expr),* $(,)?) => {
        $crate::value::Value::Obj(vec![$(($key.to_string(), $crate::value::Value::from($value))),*])
    };
}
