//! A JavaScript-faithful JSON value. `serde_json::Value` sorts object keys (the workspace never enables
//! `preserve_order`) and keeps 64-bit integers exactly; a flow's data is a JS object graph, where keys keep insertion
//! order and every number is a double. `Json` keeps both properties, so `Object.keys`/`Object.entries` order and
//! number rounding behave as they did in TypeScript.
use std::fmt;

use serde::de::{self, MapAccess, SeqAccess, Visitor};
use serde::ser::{SerializeMap, SerializeSeq};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use whmm_core::js::number_to_string;

#[derive(Clone, Debug, PartialEq, Default)]
pub enum Json {
    #[default]
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(JsonObject),
}

/// An object with unique keys in insertion order. Replacing a key keeps its position, like a JS property.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct JsonObject {
    entries: Vec<(String, Json)>,
}

impl JsonObject {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
    pub fn get(&self, key: &str) -> Option<&Json> {
        self.entries.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }
    pub fn get_mut(&mut self, key: &str) -> Option<&mut Json> {
        self.entries.iter_mut().find(|(k, _)| k == key).map(|(_, v)| v)
    }
    pub fn contains_key(&self, key: &str) -> bool {
        self.get(key).is_some()
    }
    /// `obj[key] = value`: replaces in place, else adds the key where a JS property would enumerate: array-index keys
    /// (`"0"`, `"12"`) first in ascending order, every other key after them in insertion order. Returns the previous
    /// value.
    pub fn insert(&mut self, key: impl Into<String>, value: Json) -> Option<Json> {
        let key = key.into();
        if let Some(slot) = self.entries.iter_mut().find(|(k, _)| *k == key) {
            return Some(std::mem::replace(&mut slot.1, value));
        }
        match array_index(&key) {
            None => self.entries.push((key, value)),
            Some(index) => {
                let position = self
                    .entries
                    .iter()
                    .position(|(existing, _)| array_index(existing).is_none_or(|other| other > index))
                    .unwrap_or(self.entries.len());
                self.entries.insert(position, (key, value));
            }
        }
        None
    }
    /// `delete obj[key]`.
    pub fn remove(&mut self, key: &str) -> Option<Json> {
        let index = self.entries.iter().position(|(k, _)| k == key)?;
        Some(self.entries.remove(index).1)
    }
    pub fn iter(&self) -> impl Iterator<Item = (&String, &Json)> {
        self.entries.iter().map(|(k, v)| (k, v))
    }
    pub fn keys(&self) -> impl Iterator<Item = &String> {
        self.entries.iter().map(|(k, _)| k)
    }
    pub fn values(&self) -> impl Iterator<Item = &Json> {
        self.entries.iter().map(|(_, v)| v)
    }
}

/// The value of a canonical array-index key (`"0"`, `"7"`, no leading zeros, below 2^32 - 1), else `None`.
fn array_index(key: &str) -> Option<u32> {
    let bytes = key.as_bytes();
    if bytes.is_empty() || bytes.len() > 10 || !bytes.iter().all(u8::is_ascii_digit) || (bytes.len() > 1 && bytes[0] == b'0') {
        return None;
    }
    key.parse::<u32>().ok().filter(|index| *index != u32::MAX)
}

impl FromIterator<(String, Json)> for JsonObject {
    fn from_iter<T: IntoIterator<Item = (String, Json)>>(iter: T) -> Self {
        let mut object = JsonObject::new();
        for (key, value) in iter {
            object.insert(key, value);
        }
        object
    }
}

impl From<&str> for Json {
    fn from(value: &str) -> Self {
        Json::Str(value.to_string())
    }
}
impl From<String> for Json {
    fn from(value: String) -> Self {
        Json::Str(value)
    }
}
impl From<bool> for Json {
    fn from(value: bool) -> Self {
        Json::Bool(value)
    }
}
impl From<f64> for Json {
    fn from(value: f64) -> Self {
        Json::Num(value)
    }
}
impl From<usize> for Json {
    fn from(value: usize) -> Self {
        Json::Num(value as f64)
    }
}
impl From<JsonObject> for Json {
    fn from(value: JsonObject) -> Self {
        Json::Obj(value)
    }
}
impl From<Vec<Json>> for Json {
    fn from(value: Vec<Json>) -> Self {
        Json::Arr(value)
    }
}

/// Builds an object from `(key, value)` pairs in order.
pub fn obj<const N: usize>(pairs: [(&str, Json); N]) -> Json {
    Json::Obj(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

impl Json {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Json::Str(text) => Some(text),
            _ => None,
        }
    }
    pub fn as_obj(&self) -> Option<&JsonObject> {
        match self {
            Json::Obj(object) => Some(object),
            _ => None,
        }
    }
    pub fn as_obj_mut(&mut self) -> Option<&mut JsonObject> {
        match self {
            Json::Obj(object) => Some(object),
            _ => None,
        }
    }
    pub fn as_arr(&self) -> Option<&Vec<Json>> {
        match self {
            Json::Arr(items) => Some(items),
            _ => None,
        }
    }
    /// `value[key]` on an object (None elsewhere).
    pub fn get(&self, key: &str) -> Option<&Json> {
        self.as_obj().and_then(|object| object.get(key))
    }
    /// JS truthiness.
    pub fn is_truthy(&self) -> bool {
        match self {
            Json::Null => false,
            Json::Bool(value) => *value,
            Json::Num(value) => *value != 0.0 && !value.is_nan(),
            Json::Str(text) => !text.is_empty(),
            Json::Arr(_) | Json::Obj(_) => true,
        }
    }
    /// `String(value)`.
    pub fn to_js_string(&self) -> String {
        match self {
            Json::Null => "null".into(),
            Json::Bool(value) => value.to_string(),
            Json::Num(value) => number_to_string(*value),
            Json::Str(text) => text.clone(),
            Json::Arr(items) => items
                .iter()
                .map(|item| if matches!(item, Json::Null) { String::new() } else { item.to_js_string() })
                .collect::<Vec<_>>()
                .join(","),
            Json::Obj(_) => "[object Object]".into(),
        }
    }
    /// `JSON.stringify(value)` (no whitespace): keys in insertion order, numbers as `Number#toString`, non-finite
    /// numbers as `null`.
    pub fn to_json_string(&self) -> String {
        let mut out = String::new();
        self.write_json(&mut out);
        out
    }
    fn write_json(&self, out: &mut String) {
        match self {
            Json::Null => out.push_str("null"),
            Json::Bool(value) => out.push_str(if *value { "true" } else { "false" }),
            Json::Num(value) => {
                if value.is_finite() {
                    out.push_str(&number_to_string(*value));
                } else {
                    out.push_str("null");
                }
            }
            Json::Str(text) => write_json_string(text, out),
            Json::Arr(items) => {
                out.push('[');
                for (index, item) in items.iter().enumerate() {
                    if index > 0 {
                        out.push(',');
                    }
                    item.write_json(out);
                }
                out.push(']');
            }
            Json::Obj(object) => {
                out.push('{');
                for (index, (key, value)) in object.iter().enumerate() {
                    if index > 0 {
                        out.push(',');
                    }
                    write_json_string(key, out);
                    out.push(':');
                    value.write_json(out);
                }
                out.push('}');
            }
        }
    }
    /// `JSON.parse(text)`.
    pub fn parse(text: &str) -> Result<Json, serde_json::Error> {
        serde_json::from_str(text)
    }
}

fn write_json_string(text: &str, out: &mut String) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if (ch as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => out.push(ch),
        }
    }
    out.push('"');
}

impl Serialize for Json {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Json::Null => serializer.serialize_unit(),
            Json::Bool(value) => serializer.serialize_bool(*value),
            Json::Num(value) => {
                if !value.is_finite() {
                    serializer.serialize_unit()
                } else if value.fract() == 0.0 && value.abs() < 9_007_199_254_740_992.0 {
                    // -0 prints as 0 in JSON.stringify.
                    serializer.serialize_i64(*value as i64)
                } else {
                    serializer.serialize_f64(*value)
                }
            }
            Json::Str(text) => serializer.serialize_str(text),
            Json::Arr(items) => {
                let mut seq = serializer.serialize_seq(Some(items.len()))?;
                for item in items {
                    seq.serialize_element(item)?;
                }
                seq.end()
            }
            Json::Obj(object) => {
                let mut map = serializer.serialize_map(Some(object.len()))?;
                for (key, value) in object.iter() {
                    map.serialize_entry(key, value)?;
                }
                map.end()
            }
        }
    }
}

impl Serialize for JsonObject {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.len()))?;
        for (key, value) in self.iter() {
            map.serialize_entry(key, value)?;
        }
        map.end()
    }
}

struct JsonVisitor;

impl<'de> Visitor<'de> for JsonVisitor {
    type Value = Json;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("any JSON value")
    }
    fn visit_bool<E>(self, value: bool) -> Result<Json, E> {
        Ok(Json::Bool(value))
    }
    fn visit_i64<E>(self, value: i64) -> Result<Json, E> {
        Ok(Json::Num(value as f64))
    }
    fn visit_u64<E>(self, value: u64) -> Result<Json, E> {
        Ok(Json::Num(value as f64))
    }
    fn visit_f64<E>(self, value: f64) -> Result<Json, E> {
        Ok(Json::Num(value))
    }
    fn visit_str<E>(self, value: &str) -> Result<Json, E> {
        Ok(Json::Str(value.to_string()))
    }
    fn visit_string<E>(self, value: String) -> Result<Json, E> {
        Ok(Json::Str(value))
    }
    fn visit_unit<E>(self) -> Result<Json, E> {
        Ok(Json::Null)
    }
    fn visit_none<E>(self) -> Result<Json, E> {
        Ok(Json::Null)
    }
    fn visit_some<D: Deserializer<'de>>(self, deserializer: D) -> Result<Json, D::Error> {
        Json::deserialize(deserializer)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Json, A::Error> {
        let mut items = Vec::with_capacity(seq.size_hint().unwrap_or(0).min(4096));
        while let Some(item) = seq.next_element()? {
            items.push(item);
        }
        Ok(Json::Arr(items))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Json, A::Error> {
        let mut object = JsonObject::new();
        while let Some((key, value)) = map.next_entry::<String, Json>()? {
            object.insert(key, value);
        }
        Ok(Json::Obj(object))
    }
}

impl<'de> Deserialize<'de> for Json {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Json, D::Error> {
        deserializer.deserialize_any(JsonVisitor)
    }
}

impl<'de> Deserialize<'de> for JsonObject {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<JsonObject, D::Error> {
        match Json::deserialize(deserializer)? {
            Json::Obj(object) => Ok(object),
            other => Err(de::Error::custom(format!("expected an object, found {}", type_name(&other)))),
        }
    }
}

fn type_name(value: &Json) -> &'static str {
    match value {
        Json::Null => "null",
        Json::Bool(_) => "a boolean",
        Json::Num(_) => "a number",
        Json::Str(_) => "a string",
        Json::Arr(_) => "an array",
        Json::Obj(_) => "an object",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn object_keeps_insertion_order_and_replaces_in_place() {
        let json = Json::parse(r#"{"b":1,"a":2,"b":3,"c":{"z":1,"y":2}}"#).unwrap();
        assert_eq!(json.to_json_string(), r#"{"b":3,"a":2,"c":{"z":1,"y":2}}"#);
    }

    #[test]
    fn integer_like_keys_enumerate_first_in_ascending_order() {
        let json = Json::parse(r#"{"b":1,"10":2,"a":3,"2":4,"01":5,"4294967295":6}"#).unwrap();
        assert_eq!(json.to_json_string(), r#"{"2":4,"10":2,"b":1,"a":3,"01":5,"4294967295":6}"#);
    }

    #[test]
    fn numbers_are_doubles_and_print_like_javascript() {
        let json = Json::parse(r#"[1,1.5,1e21,1e-7,9007199254740993,-0,0.1]"#).unwrap();
        assert_eq!(json.to_json_string(), "[1,1.5,1e+21,1e-7,9007199254740992,0,0.1]");
    }

    #[test]
    fn js_string_conversions() {
        let json = Json::parse(r#"[null,[1,[2,null],"x"],{"a":1},true,1.5]"#).unwrap();
        let items = json.as_arr().unwrap();
        assert_eq!(items[0].to_js_string(), "null");
        assert_eq!(items[1].to_js_string(), "1,2,,x");
        assert_eq!(items[2].to_js_string(), "[object Object]");
        assert_eq!(items[3].to_js_string(), "true");
        assert_eq!(items[4].to_js_string(), "1.5");
    }

    #[test]
    fn truthiness_matches_javascript() {
        for (text, truthy) in [
            ("null", false),
            ("false", false),
            ("0", false),
            ("\"\"", false),
            ("\"0\"", true),
            ("[]", true),
            ("{}", true),
            ("-1", true),
        ] {
            assert_eq!(Json::parse(text).unwrap().is_truthy(), truthy, "{text}");
        }
    }

    #[test]
    fn serializes_integers_without_a_fraction_and_non_finite_as_null() {
        let text = serde_json::to_string(&Json::Arr(vec![Json::Num(2.0), Json::Num(f64::NAN), Json::Num(-0.0), Json::Num(0.5)]))
            .unwrap();
        assert_eq!(text, "[2,null,0,0.5]");
    }

    #[test]
    fn json_stringify_escapes_like_javascript() {
        assert_eq!(Json::Str("a\"b\\c\n\u{1}\u{7f}".into()).to_json_string(), "\"a\\\"b\\\\c\\n\\u0001\u{7f}\"");
    }
}
