//! Buildings tab data (S3d-2 part 1): the fifty tables and the loc keys they read ([`extract`]), the merge of the
//! sources and the data build `buildBuildingsData` ([`assemble`], output types in [`types`]), the icon plan
//! ([`icons`]) and the two disk caches ([`cache`]: the vanilla core, [`model_cache`]: the finished model).
/// Output-only view structs (serialised to the renderer, typed in the generated bindings).
macro_rules! row_view {
    ($(#[$m:meta])* pub struct $name:ident { $($(#[$fm:meta])* pub $f:ident : $t:ty,)* }) => {
        $(#[$m])*
        #[derive(Debug, Clone, serde::Serialize, specta::Type)]
        #[serde(rename_all = "camelCase")]
        pub struct $name { $($(#[$fm])* pub $f: $t,)* }
    };
}

pub mod assemble;
pub mod cache;
pub mod derive;
pub mod extract;
pub mod icons;
pub mod model_cache;
pub mod pending;
pub mod types;
pub mod view;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod view_tests;

use serde::{Deserialize, Serialize, Serializer};
use std::collections::HashMap;
use whmm_core::js::is_js_whitespace;

pub use crate::unit_viewer::Num;

/// `String#trim`.
pub fn js_trim(text: &str) -> &str {
    text.trim_matches(|c: char| (c as u32) <= 0xffff && is_js_whitespace(c as u16))
}

/// Whether `key` is a JS array index (a canonical integer string below 2^32 - 1): such keys come first, ascending, when
/// a plain object is enumerated.
pub fn is_array_index(key: &str) -> bool {
    let b = key.as_bytes();
    if b.is_empty() || b.len() > 10 {
        return false;
    }
    if b[0] == b'0' {
        return b.len() == 1;
    }
    b.iter().all(u8::is_ascii_digit) && key.parse::<u64>().is_ok_and(|v| v <= 4_294_967_294)
}

/// A plain JS object used as a string keyed record: lookups by key, insertion order, and the enumeration order of JS
/// (integer-like keys first and ascending, then the others in insertion order). Assigning an existing key keeps its
/// position, like a JS property.
#[derive(Debug, Clone)]
pub struct JsRecord<V> {
    entries: Vec<(String, V)>,
    index: HashMap<String, usize>,
    ints: usize,
}

impl<V> Default for JsRecord<V> {
    fn default() -> Self {
        JsRecord { entries: Vec::new(), index: HashMap::new(), ints: 0 }
    }
}

impl<V: PartialEq> PartialEq for JsRecord<V> {
    fn eq(&self, other: &Self) -> bool {
        self.entries == other.entries
    }
}

impl<V> JsRecord<V> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get(&self, key: &str) -> Option<&V> {
        self.index.get(key).map(|&i| &self.entries[i].1)
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut V> {
        let i = *self.index.get(key)?;
        Some(&mut self.entries[i].1)
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.index.contains_key(key)
    }

    /// `record[key] = value`.
    pub fn insert(&mut self, key: &str, value: V) {
        match self.index.get(key) {
            Some(&i) => self.entries[i].1 = value,
            None => self.push_new(key, value),
        }
    }

    fn push_new(&mut self, key: &str, value: V) {
        if is_array_index(key) {
            self.ints += 1;
        }
        self.index.insert(key.to_string(), self.entries.len());
        self.entries.push((key.to_string(), value));
    }

    /// `(record[key] ||= init())`.
    pub fn get_or_insert_with(&mut self, key: &str, init: impl FnOnce() -> V) -> &mut V {
        let i = match self.index.get(key) {
            Some(&i) => i,
            None => {
                self.push_new(key, init());
                self.entries.len() - 1
            }
        };
        &mut self.entries[i].1
    }

    fn js_order(&self) -> Option<Vec<usize>> {
        if self.ints == 0 {
            return None;
        }
        let mut ints: Vec<(u64, usize)> = Vec::with_capacity(self.ints);
        let mut rest: Vec<usize> = Vec::with_capacity(self.entries.len() - self.ints);
        for (i, (key, _)) in self.entries.iter().enumerate() {
            if is_array_index(key) {
                ints.push((key.parse().unwrap_or(0), i));
            } else {
                rest.push(i);
            }
        }
        ints.sort_by_key(|&(n, _)| n);
        Some(ints.into_iter().map(|(_, i)| i).chain(rest).collect())
    }

    /// The entries in JS enumeration order (`Object.entries`).
    pub fn iter(&self) -> Box<dyn Iterator<Item = (&String, &V)> + '_> {
        match self.js_order() {
            None => Box::new(self.entries.iter().map(|(k, v)| (k, v))),
            Some(order) => Box::new(order.into_iter().map(move |i| (&self.entries[i].0, &self.entries[i].1))),
        }
    }

    pub fn keys(&self) -> impl Iterator<Item = &String> + '_ {
        self.iter().map(|(k, _)| k)
    }

    pub fn values(&self) -> impl Iterator<Item = &V> + '_ {
        self.iter().map(|(_, v)| v)
    }

    /// Mutable access to every value (the order is not JS order; use it for in-place updates only).
    pub fn values_mut(&mut self) -> impl Iterator<Item = &mut V> + '_ {
        self.entries.iter_mut().map(|(_, v)| v)
    }
}

impl<V: Serialize> Serialize for JsRecord<V> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(Some(self.entries.len()))?;
        for (key, value) in self.iter() {
            map.serialize_entry(key, value)?;
        }
        map.end()
    }
}

impl<'de, V: Deserialize<'de>> Deserialize<'de> for JsRecord<V> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visit<V>(std::marker::PhantomData<V>);
        impl<'de, V: Deserialize<'de>> serde::de::Visitor<'de> for Visit<V> {
            type Value = JsRecord<V>;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a JSON object")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut out = JsRecord::new();
                while let Some((key, value)) = map.next_entry::<String, V>()? {
                    out.insert(&key, value);
                }
                Ok(out)
            }
        }
        deserializer.deserialize_map(Visit(std::marker::PhantomData))
    }
}

impl<V: specta::Type> specta::Type for JsRecord<V> {
    fn definition(types: &mut specta::Types) -> specta::datatype::DataType {
        <HashMap<String, V> as specta::Type>::definition(types)
    }
}

/// `Record<string, T | undefined>` as JSON: the entries holding `undefined` are dropped (`JSON.stringify`).
pub fn ser_record_skip_none<S: Serializer>(record: &JsRecord<Option<String>>, serializer: S) -> Result<S::Ok, S::Error> {
    use serde::ser::SerializeMap;
    let mut map = serializer.serialize_map(None)?;
    for (key, value) in record.iter() {
        if let Some(value) = value {
            map.serialize_entry(key, value)?;
        }
    }
    map.end()
}

#[cfg(test)]
mod record_tests {
    use super::*;

    #[test]
    fn integer_keys_come_first_like_a_js_object() {
        let mut r: JsRecord<u32> = JsRecord::new();
        r.insert("b", 1);
        r.insert("10", 2);
        r.insert("a", 3);
        r.insert("2", 4);
        r.insert("b", 5);
        r.insert("01", 6);
        r.insert("4294967295", 7);
        let json = serde_json::to_string(&r).unwrap();
        assert_eq!(json, r#"{"2":4,"10":2,"b":5,"a":3,"01":6,"4294967295":7}"#);
        assert_eq!(r.keys().cloned().collect::<Vec<_>>(), ["2", "10", "b", "a", "01", "4294967295"]);
        assert!(is_array_index("4294967294") && !is_array_index("4294967295") && !is_array_index("-1") && !is_array_index(""));
    }

    #[test]
    fn none_entries_are_dropped() {
        let mut r: JsRecord<Option<String>> = JsRecord::new();
        r.insert("x", None);
        r.insert("y", Some("v".into()));
        #[derive(Serialize)]
        struct W<'a>(#[serde(serialize_with = "ser_record_skip_none")] &'a JsRecord<Option<String>>);
        assert_eq!(serde_json::to_string(&W(&r)).unwrap(), r#"{"y":"v"}"#);
    }
}
