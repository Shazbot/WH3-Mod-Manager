//! Skills data (S3b-1): table extraction ([`extract`]), the ordered map it relies on ([`ordmap`]) and the
//! per-tree layout ([`tree`]).
pub mod abilities;
pub mod assemble;
pub mod cache;
pub mod extract;
pub mod localize;
pub mod ordmap;
pub mod tooltips;
pub mod tree;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::cell::Cell;

thread_local! {
    static LOSSLESS: Cell<bool> = const { Cell::new(false) };
}

/// Runs `f` with [`js_num`] writing non-finite numbers as the strings `"NaN"`, `"Infinity"`, `"-Infinity"` (the cache
/// format, which [`de_num`] reads back) instead of `null`.
pub fn with_lossless<R>(f: impl FnOnce() -> R) -> R {
    let previous = LOSSLESS.with(|c| c.replace(true));
    let result = f();
    LOSSLESS.with(|c| c.set(previous));
    result
}

fn non_finite_text(value: f64) -> &'static str {
    if value.is_nan() {
        "NaN"
    } else if value > 0.0 {
        "Infinity"
    } else {
        "-Infinity"
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum NumOrText {
    Num(f64),
    Text(String),
    Null(()),
}

/// Reads what [`js_num`] wrote: a number, `null` (NaN), or the lossless strings.
pub fn de_num<'de, D: Deserializer<'de>>(deserializer: D) -> Result<f64, D::Error> {
    Ok(match NumOrText::deserialize(deserializer)? {
        NumOrText::Num(v) => v,
        NumOrText::Null(()) => f64::NAN,
        NumOrText::Text(t) => match t.as_str() {
            "Infinity" => f64::INFINITY,
            "-Infinity" => f64::NEG_INFINITY,
            _ => f64::NAN,
        },
    })
}

/// A number that survives the cache whatever it is (always lossless), for tuple fields `serde(with)` cannot reach.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LossyF64(pub f64);

impl Serialize for LossyF64 {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if self.0.is_finite() {
            serializer.serialize_f64(self.0)
        } else {
            serializer.serialize_str(non_finite_text(self.0))
        }
    }
}

impl<'de> Deserialize<'de> for LossyF64 {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        de_num(deserializer).map(LossyF64)
    }
}

/// Serialises an `f64` the way `JSON.stringify` prints a JS number: integers without `.0`, NaN and infinities as
/// `null`.
pub fn js_num<S: Serializer>(value: &f64, serializer: S) -> Result<S::Ok, S::Error> {
    if !value.is_finite() {
        if LOSSLESS.with(Cell::get) {
            serializer.serialize_str(non_finite_text(*value))
        } else {
            serializer.serialize_none()
        }
    } else if value.fract() == 0.0 && value.abs() < 9.0e15 {
        serializer.serialize_i64(*value as i64)
    } else {
        serializer.serialize_f64(*value)
    }
}

/// An ordered list serialised as a JSON object (a JS record in insertion order).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct JsObject<V>(pub Vec<(String, V)>);

impl<V: Serialize> Serialize for JsObject<V> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (key, value) in &self.0 {
            map.serialize_entry(key, value)?;
        }
        map.end()
    }
}

impl<'de, V: Deserialize<'de>> Deserialize<'de> for JsObject<V> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visit<V>(std::marker::PhantomData<V>);
        impl<'de, V: Deserialize<'de>> serde::de::Visitor<'de> for Visit<V> {
            type Value = JsObject<V>;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a JSON object")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut entries = Vec::with_capacity(map.size_hint().unwrap_or(0));
                while let Some(entry) = map.next_entry::<String, V>()? {
                    entries.push(entry);
                }
                Ok(JsObject(entries))
            }
        }
        deserializer.deserialize_map(Visit(std::marker::PhantomData))
    }
}

/// `Option<f64>` as a JS number (`None` is omitted by `skip_serializing_if`).
pub fn opt_js_num<S: Serializer>(value: &Option<f64>, serializer: S) -> Result<S::Ok, S::Error> {
    match value {
        Some(v) => js_num(v, serializer),
        None => serializer.serialize_none(),
    }
}

/// `Math.round`: halves round toward positive infinity.
pub fn js_round(value: f64) -> f64 {
    if !value.is_finite() {
        return value;
    }
    let floor = value.floor();
    if value - floor >= 0.5 {
        floor + 1.0
    } else {
        floor
    }
}

impl<V: specta::Type> specta::Type for JsObject<V> {
    fn definition(types: &mut specta::Types) -> specta::datatype::DataType {
        <std::collections::HashMap<String, V> as specta::Type>::definition(types)
    }
}
