//! An insertion-ordered string map: a repeated key keeps its first position and takes the last value (what the
//! TypeScript's `findIndex` + `splice(index, 1, value)` dedupes do), in O(1) instead of a scan.
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Serialize)]
pub struct OrdMap<V> {
    items: Vec<(String, V)>,
    #[serde(skip)]
    index: HashMap<String, usize>,
}

impl<V> Default for OrdMap<V> {
    fn default() -> Self {
        OrdMap {
            items: Vec::new(),
            index: HashMap::new(),
        }
    }
}

/// The serialized shape; reading it builds the lookup, with a repeated key treated as `upsert` treats it.
impl<'de, V: Deserialize<'de>> Deserialize<'de> for OrdMap<V> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename = "OrdMap")]
        struct Items<V> {
            items: Vec<(String, V)>,
        }
        Ok(Self::from_items(Items::deserialize(deserializer)?.items))
    }
}

impl<V> OrdMap<V> {
    pub fn new() -> Self {
        Self::default()
    }

    fn from_items(items: Vec<(String, V)>) -> Self {
        let mut map = OrdMap { items: Vec::with_capacity(items.len()), index: HashMap::with_capacity(items.len()) };
        for (key, value) in items {
            map.upsert(&key, value);
        }
        map
    }

    /// Replaces in place or appends.
    pub fn upsert(&mut self, key: &str, value: V) {
        match self.index.get(key) {
            Some(&i) => self.items[i].1 = value,
            None => {
                self.index.insert(key.to_string(), self.items.len());
                self.items.push((key.to_string(), value));
            }
        }
    }

    pub fn get(&self, key: &str) -> Option<&V> {
        self.index.get(key).map(|&i| &self.items[i].1)
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut V> {
        match self.index.get(key) {
            Some(&i) => Some(&mut self.items[i].1),
            None => None,
        }
    }

    pub fn entry_or_insert_with(&mut self, key: &str, make: impl FnOnce() -> V) -> &mut V {
        let i = match self.index.get(key) {
            Some(&i) => i,
            None => {
                self.index.insert(key.to_string(), self.items.len());
                self.items.push((key.to_string(), make()));
                self.items.len() - 1
            }
        };
        &mut self.items[i].1
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.index.contains_key(key)
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&String, &V)> {
        self.items.iter().map(|(k, v)| (k, v))
    }

    pub fn values(&self) -> impl Iterator<Item = &V> {
        self.items.iter().map(|(_, v)| v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upsert_keeps_first_position_last_value() {
        let mut m = OrdMap::new();
        m.upsert("a", 1);
        m.upsert("b", 2);
        m.upsert("a", 3);
        assert_eq!(
            m.iter().map(|(k, v)| (k.as_str(), *v)).collect::<Vec<_>>(),
            vec![("a", 3), ("b", 2)]
        );
    }

    #[test]
    fn the_serialized_shape_is_unchanged_and_reads_back_ready_for_lookups() {
        // As the cache files written before hold it.
        let json = r#"{"items":[["b",{"items":[["y",1]]}],["a",{"items":[]}]]}"#;
        let map: OrdMap<OrdMap<i32>> = serde_json::from_str(json).unwrap();
        assert_eq!(map.get("b").and_then(|inner| inner.get("y")), Some(&1));
        assert!(map.contains_key("a"));
        assert_eq!(serde_json::to_string(&map).unwrap(), json);

        let map: OrdMap<i32> = serde_json::from_str(r#"{"items":[["a",1],["b",2],["a",3]]}"#).unwrap();
        assert_eq!((map.len(), map.get("a"), map.get("b")), (2, Some(&3), Some(&2)));
        assert_eq!(serde_json::to_string(&map).unwrap(), r#"{"items":[["a",3],["b",2]]}"#);
    }
}
