//! The graph model (`SerializedNode`, `SerializedConnection`), node results and the payload abstraction the executor
//! works with.
use std::fmt::Debug;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::json::{Json, JsonObject};
use crate::taint::ResultTaint;

/// A node of a serialized flow. The whole JSON object is kept (the prepared graph is handed back as it is), with `id`
/// and `type` read once.
#[derive(Clone, Debug, PartialEq)]
pub struct SerializedNode {
    pub id: String,
    pub node_type: String,
    pub raw: JsonObject,
}

impl SerializedNode {
    pub fn new(raw: JsonObject) -> Self {
        let text = |key: &str| raw.get(key).and_then(Json::as_str).unwrap_or("").to_string();
        Self { id: text("id"), node_type: text("type"), raw: raw.clone() }
    }

    /// `node.data` (an empty object when it is missing or not an object).
    pub fn data(&self) -> Option<&JsonObject> {
        self.raw.get("data").and_then(Json::as_obj)
    }

    /// `node.data`, created when missing.
    pub fn data_mut(&mut self) -> &mut JsonObject {
        if !matches!(self.raw.get("data"), Some(Json::Obj(_))) {
            self.raw.insert("data", Json::Obj(JsonObject::new()));
        }
        match self.raw.get_mut("data") {
            Some(Json::Obj(data)) => data,
            _ => unreachable!("data was just made an object"),
        }
    }

    pub fn data_get(&self, key: &str) -> Option<&Json> {
        self.data().and_then(|data| data.get(key))
    }

    /// `node.data.isDisabled === true`.
    pub fn is_disabled(&self) -> bool {
        matches!(self.data_get("isDisabled"), Some(Json::Bool(true)))
    }
}

impl<'de> Deserialize<'de> for SerializedNode {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Self::new(JsonObject::deserialize(deserializer)?))
    }
}

impl Serialize for SerializedNode {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.raw.serialize(serializer)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SerializedConnection {
    /// `connection.id`; empty when absent (the key then falls back to the endpoints).
    pub id: String,
    pub source_id: String,
    pub target_id: String,
    /// `null` and absent are the same here.
    pub source_handle: Option<String>,
    pub target_handle: Option<String>,
    pub raw: JsonObject,
}

impl SerializedConnection {
    pub fn new(raw: JsonObject) -> Self {
        let text = |key: &str| raw.get(key).and_then(Json::as_str).unwrap_or("").to_string();
        let handle = |key: &str| raw.get(key).and_then(Json::as_str).map(str::to_string);
        Self {
            id: text("id"),
            source_id: text("sourceId"),
            target_id: text("targetId"),
            source_handle: handle("sourceHandle"),
            target_handle: handle("targetHandle"),
            raw: raw.clone(),
        }
    }

    /// `getConnectionKey`: connections are not guaranteed to carry an id, so identity falls back to their endpoints.
    pub fn key(&self) -> String {
        if !self.id.is_empty() {
            return self.id.clone();
        }
        format!(
            "{}|{}|{}|{}",
            self.source_id,
            self.source_handle.as_deref().unwrap_or(""),
            self.target_id,
            self.target_handle.as_deref().unwrap_or("")
        )
    }
}

impl<'de> Deserialize<'de> for SerializedConnection {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Self::new(JsonObject::deserialize(deserializer)?))
    }
}

impl Serialize for SerializedConnection {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.raw.serialize(serializer)
    }
}

/// `NATIVE_PATCH_SCHEMA_HANDLE_PREFIX`.
pub const NATIVE_PATCH_SCHEMA_HANDLE_PREFIX: &str = "output-schema:";

/// `isNativePatchSchemaConnection`.
pub fn is_native_patch_schema_connection(source: Option<&SerializedNode>, source_handle: Option<&str>) -> bool {
    source.is_some_and(|node| node.node_type == "nativepatch")
        && source_handle.is_some_and(|handle| handle.starts_with(NATIVE_PATCH_SCHEMA_HANDLE_PREFIX))
}

/// The table list and source files of a `TableSelection` payload.
#[derive(Clone, Debug)]
pub struct TableSelectionParts<P> {
    pub tables: Vec<P>,
    /// `(sourceFile.path, sourceFile)`; `None` when the file has no string path.
    pub source_files: Vec<(Option<String>, P)>,
}

/// What the executor needs to know about a node payload. S7-1 runs on `Json`; a typed table payload only has to
/// implement these five methods.
pub trait FlowPayload: Clone + Debug {
    /// `data?.type` when it is a string.
    fn type_tag(&self) -> Option<&str>;
    /// For a non-array object payload: `data[handle] ?? null` (`Some(None)` is null). `None` when the payload is not
    /// such an object.
    fn handle_output(&self, handle: &str) -> Option<Option<Self>>;
    /// JS truthiness of the payload.
    fn is_truthy(&self) -> bool;
    /// The parts of a `TableSelection` payload (`None` for any other payload).
    fn table_selection_parts(&self) -> Option<TableSelectionParts<Self>>;
    /// `{type:"TableSelection", tables, sourceFiles, tableCount}`.
    fn build_table_selection(tables: Vec<Self>, source_files: Vec<Self>) -> Self;
    /// The payload as JSON, for the test-only `includeNodeData` response.
    fn to_node_data_json(&self) -> Json;
}

impl FlowPayload for Json {
    fn type_tag(&self) -> Option<&str> {
        self.get("type").and_then(Json::as_str)
    }
    fn handle_output(&self, handle: &str) -> Option<Option<Self>> {
        let object = self.as_obj()?;
        Some(object.get(handle).filter(|value| !matches!(value, Json::Null)).cloned())
    }
    fn is_truthy(&self) -> bool {
        Json::is_truthy(self)
    }
    fn table_selection_parts(&self) -> Option<TableSelectionParts<Self>> {
        if self.type_tag() != Some("TableSelection") {
            return None;
        }
        let list = |key: &str| self.get(key).and_then(Json::as_arr).cloned().unwrap_or_default();
        Some(TableSelectionParts {
            tables: list("tables"),
            source_files: list("sourceFiles")
                .into_iter()
                .map(|file| (file.get("path").and_then(Json::as_str).map(str::to_string), file))
                .collect(),
        })
    }
    fn to_node_data_json(&self) -> Json {
        self.clone()
    }
    fn build_table_selection(tables: Vec<Self>, source_files: Vec<Self>) -> Self {
        let count = tables.len();
        crate::json::obj([
            ("type", "TableSelection".into()),
            ("tables", Json::Arr(tables)),
            ("sourceFiles", Json::Arr(source_files)),
            ("tableCount", count.into()),
        ])
    }
}

/// `NodeExecutionResult`. `taint: None` is a result nothing vouches for (the executor always sets one for a node that
/// ran; a missing record counts as unverified).
#[derive(Clone, Debug)]
pub struct NodeResult<P> {
    pub success: bool,
    pub data: Option<P>,
    pub else_data: Option<P>,
    /// Handle name to payload, in insertion order. The executor never reads it (audit E11).
    pub multi_outputs: Option<Vec<(String, P)>>,
    pub active_output_handles: Option<Vec<String>>,
    pub error: Option<String>,
    pub warnings: Option<Vec<String>>,
    pub taint: Option<ResultTaint>,
    /// The failure was a partial-save refusal.
    pub partial_save_refusal: bool,
    /// `noteFailedReplacementSave`: a Save Changes that failed after it started writing a replacement pack.
    pub failed_replacement_save: Option<FailedReplacementSave>,
}

/// What `getFailedReplacementSave(result)` returns.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FailedReplacementSave {
    pub output_path: String,
    pub replaced_pack_paths: Vec<String>,
}

impl<P> NodeResult<P> {
    pub fn ok(data: Option<P>) -> Self {
        Self {
            success: true,
            data,
            else_data: None,
            multi_outputs: None,
            active_output_handles: None,
            error: None,
            warnings: None,
            taint: None,
            partial_save_refusal: false,
            failed_replacement_save: None,
        }
    }
    pub fn failure(message: impl Into<String>) -> Self {
        Self { success: false, error: Some(message.into()), ..Self::ok(None) }
    }
}

/// The input a node receives, shaped like `inputData` of the TypeScript executor.
#[derive(Clone, Debug)]
pub enum InputData<P> {
    /// `null`.
    Null,
    One(P),
    /// An array: merge nodes (the non-null inputs), Lookup (`[source, index]`), Read TSV (`[schema, packs|null]`) and a
    /// Save Changes fed by several changed-column selections.
    List(Vec<Option<P>>),
    /// `{type:"NativePatchFlowInputs", tables:{[handle]: payload}}`, in insertion order.
    NativePatchInputs(Vec<(String, Option<P>)>),
}

impl<P> InputData<P> {
    pub fn one(&self) -> Option<&P> {
        match self {
            InputData::One(payload) => Some(payload),
            _ => None,
        }
    }
}
