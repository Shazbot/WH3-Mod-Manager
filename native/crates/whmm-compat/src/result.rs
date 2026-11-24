//! The result of the compat check: the Rust twin of `PackCollisions` (`src/packFileTypes.ts`) plus two extra lists.
//! Field names and shapes equal the TypeScript ones (camelCase). Records keep their insertion order on the wire.
use std::collections::HashMap;

use serde::ser::{SerializeMap, Serializer};
use serde::Serialize;

/// A JS object used as a record: serialised as a JSON object in insertion order.
#[derive(Debug, Clone, PartialEq)]
pub struct OrderedMap<V>(pub Vec<(String, V)>);

impl<V> Default for OrderedMap<V> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<V> OrderedMap<V> {
    pub fn get(&self, key: &str) -> Option<&V> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl<V: Serialize> Serialize for OrderedMap<V> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (key, value) in &self.0 {
            map.serialize_entry(key, value)?;
        }
        map.end()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackFileCollision {
    pub first_pack_name: String,
    pub second_pack_name: String,
    pub file_name: String,
    pub are_same_size: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackTableCollision {
    pub first_pack_name: String,
    pub second_pack_name: String,
    pub file_name: String,
    pub second_file_name: String,
    pub key: String,
    pub value: String,
}

/// `DBRefOrigin`: one reference to a vanilla table key, with where it came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
pub struct DbRefOrigin {
    #[serde(rename = "originDBFileName")]
    pub origin_db_file_name: String,
    #[serde(rename = "targetDBFileName")]
    pub target_db_file_name: String,
    pub value: String,
    #[serde(rename = "originFieldName")]
    pub origin_field_name: String,
    #[serde(rename = "targetFieldName")]
    pub target_field_name: String,
    #[serde(rename = "originFileSuffix")]
    pub origin_file_suffix: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UniqueId {
    pub value: String,
    pub pack_file_name: String,
    pub table_row: Vec<String>,
    pub pack_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UniqueIdsCollision {
    pub table_name: String,
    pub field_name: String,
    pub value: UniqueId,
    pub value_two: UniqueId,
    pub first_pack_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub second_pack_name: Option<String>,
}

/// `position` is the UTF-16 index of the match, a JS number.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ScriptListener {
    pub value: String,
    pub pack_file_name: String,
    pub pack_name: String,
    pub position: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ScriptListenerCollision {
    pub pack_file_name: String,
    pub value: ScriptListener,
    pub value_two: ScriptListener,
    pub first_pack_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub second_pack_name: Option<String>,
    pub has_remove_listener: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FileAnalysisError {
    pub msg: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line_num: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub col_num: Option<u32>,
    pub pack_name: String,
    pub pack_file_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FileToFileReference {
    pub reference: String,
    pub pack_name: String,
    pub pack_file_name: String,
}

/// An XML file for which the JS validator would throw: the TypeScript path runs fast-xml-parser on it instead.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct XmlFallbackFile {
    pub pack_name: String,
    pub pack_file_name: String,
    /// `vmd`, `wsmodel`, `material` or `xml`.
    pub kind: String,
}

/// `PackCollisions` plus `xmlFallbackFiles` and `loadWarnings`.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackCollisions {
    pub pack_file_collisions: Vec<PackFileCollision>,
    pub pack_table_collisions: Vec<PackTableCollision>,
    /// References to vanilla table keys that no loaded pack defines, per pack, sorted like `refSorting`.
    #[specta(type = HashMap<String, Vec<DbRefOrigin>>)]
    pub missing_table_references: OrderedMap<Vec<DbRefOrigin>>,
    #[specta(type = HashMap<String, Vec<UniqueIdsCollision>>)]
    pub unique_ids_collisions: OrderedMap<Vec<UniqueIdsCollision>>,
    #[specta(type = HashMap<String, Vec<ScriptListenerCollision>>)]
    pub script_listener_collisions: OrderedMap<Vec<ScriptListenerCollision>>,
    #[specta(type = HashMap<String, HashMap<String, Vec<FileAnalysisError>>>)]
    pub pack_file_analysis_errors: OrderedMap<OrderedMap<Vec<FileAnalysisError>>>,
    #[specta(type = HashMap<String, HashMap<String, Vec<FileToFileReference>>>)]
    pub missing_file_refs: OrderedMap<OrderedMap<Vec<FileToFileReference>>>,
    /// XML files the native checker could not decide (see `XmlFallbackFile`).
    pub xml_fallback_files: Vec<XmlFallbackFile>,
    /// Packs that could not be read; they are checked as empty packs, like the TypeScript loader does.
    pub load_warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
pub enum CheckType {
    Files,
    TableKeys,
    MissingKeys,
}

/// One progress report, like the arguments of `OnPackChecked`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Progress {
    pub current_index: u32,
    pub max_index: u32,
    pub first_pack_name: String,
    pub second_pack_name: String,
    pub kind: CheckType,
}
