//! The whole DB Clone execution in Rust: `executeDBDuplication` of `src/DBClone.ts` as one synchronous function.
//!
//! The core ([`execute_db_clone`]) works over `&Shared`, the arguments and a [`Reporter`]; the `db_clone_execute`
//! command in `mod.rs` is a thin wrapper that runs it on the CPU pool and emits `db_clone_progress`.
//!
//! **Result contract.** A failure the TypeScript returned as `{ ok: false, error }` is a [`DbCloneExecuteResult`]
//! with `status: "error"` (or `"canceled"`): `error` is the exact TypeScript text and `message` the text of the
//! terminal progress update the TypeScript sent, absent when it sent none ("Could not read selected pack: ...",
//! "No data folder configured for current game" and "Could not read locale packs for localization keys" report no
//! error stage). Rust emits only non-terminal progress events; the caller sends the terminal one from the result.
//! An unexpected failure (unreadable source, write failure, `PACK_DISK_FULL`, ID exhaustion, an invalid I64 text, an
//! invalid tree, unparsable localisation data) is a `CommandError` with its existing code and message, which the
//! caller maps with `describeDBCloneSaveError`.
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use whmm_core::db::FieldType;
use whmm_core::pack::PackGame;

use super::coerce::{coerce_cell_value, trim_js};
use super::ids::{allocate_ids, occupied_keys};
use super::localization::{build_localization, DbCloneLocalizationFile, DbCloneLocalizationSources};
use super::output::{db_file_payload, encode_cell_text, group_output, write_output, DbCloneOutputBatch};
use super::refs::{is_ignored_table, numeric_id_column};
use super::rewrite::{rewrite_file, DbCloneRename, FileShape, RenameIndex};
use super::routing::{join_path, same_path, vanilla_pack_paths, RoutingIndex};
use super::source::{column_values, open_reverse_packs, reverse_refs_in, source_rows, SourceCell};
use crate::backend::Shared;
use crate::error::CommandError;
use crate::events::BackendEvent;
use crate::pack_view::{JsTextOwned, ViewSchema};
use crate::packs::{base64, game_of, parse_db_table_path, view_schema, OpenPack};
use crate::vanilla_pack_cache::VanillaPackIndexArg;

// ---------------------------------------------------------------------------------------------------------------
// Wire types

/// One node of the clone tree. The tree is sent as a flat pre-order list (every parent before its children), because
/// a nested tree can be thousands of levels deep and JSON parsers stop at a fixed depth.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneTreeNode {
    #[specta(type = String)]
    pub name: JsTextOwned,
    pub table_name: String,
    pub column_name: String,
    #[specta(type = String)]
    pub value: JsTextOwned,
    pub is_indirect_ref: bool,
    /// Index of the parent in the list, which must come before this node; null for a root.
    #[specta(type = Option<u32>)]
    pub parent: Option<u32>,
}

/// An entry of `nodeNameToRef`: the node under the name that was looked up, without children.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneSelectedNode {
    /// The key in `nodeNameToRef` (the node's own name is `name`).
    #[specta(type = String)]
    pub lookup_name: JsTextOwned,
    #[specta(type = String)]
    pub name: JsTextOwned,
    pub table_name: String,
    pub column_name: String,
    #[specta(type = String)]
    pub value: JsTextOwned,
    pub is_indirect_ref: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum DbCloneDestination {
    Pack,
    Memory,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneExecuteArgs {
    pub pack_path: String,
    pub game: String,
    pub schema_path: String,
    /// The game's data folder; null when none is configured.
    pub data_folder: Option<String>,
    /// `gameToPackWithDBTablesName`: the data folder's pack with the vanilla DB tables.
    pub db_pack_name: String,
    /// The vanilla pack index: null when none can exist; unconfirmed routes to the db pack like a missing one.
    pub vanilla_pack_index: Option<VanillaPackIndexArg>,
    pub vanilla_loc_cache_path: Option<String>,
    /// `nodesNamesToDuplicate`, in order.
    #[specta(type = Vec<String>)]
    pub selected_names: Vec<JsTextOwned>,
    /// One entry per selected name that exists in `nodeNameToRef`.
    pub selected_nodes: Vec<DbCloneSelectedNode>,
    pub tree: Vec<DbCloneTreeNode>,
    /// `[name, value]` pairs of `nodeNameToRenameValue`.
    #[specta(type = Vec<[String; 2]>)]
    pub rename_values: Vec<[JsTextOwned; 2]>,
    /// `[name, value]` pairs of `defaultNodeNameToRenameValue`.
    #[specta(type = Vec<[String; 2]>)]
    pub default_rename_values: Vec<[JsTextOwned; 2]>,
    pub is_append_save: bool,
    pub save_packed_file_name: String,
    pub save_pack_file_name: String,
    pub destination: DbCloneDestination,
    /// `ddMMyy_HHmmss`, formatted by the caller.
    pub timestamp: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum DbCloneStatus {
    Done,
    Error,
    Canceled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum DbCloneGeneratedKind {
    Db,
    Loc,
}

/// One cell of a generated file: its column, the resolved text and the encoded bytes (base64).
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneGeneratedCell {
    pub name: String,
    /// `resolvedKeyValue`. A changed cell holds the raw rename value (not the coerced text) and a generated ID its
    /// allocated value.
    #[specta(type = String)]
    pub value: JsTextOwned,
    pub bytes_base64: String,
}

/// A generated file of the memory destination. The cells come in row order. Main rebuilds today's `PackedFile`:
/// `{ name, schemaFields: cells.map(c => ({ name: c.name, resolvedKeyValue: c.value, type: "Buffer",
/// fields: [{ type: "Buffer", val: Buffer.from(c.bytesBase64, "base64") }] })), file_size: fileSize, version,
/// tableSchema: JSON.parse(tableSchema), start_pos: -1 }`. A loc file has `kind: "loc"`, no `tableSchema` (main uses
/// its `LocVersion`, and `isKey` of `LocFields` per column) and rows of `[key, text, "false"]` cells named after
/// `LocFields` (`key`, `text`, `tooltip`).
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneGeneratedFile {
    pub name: String,
    pub kind: DbCloneGeneratedKind,
    pub version: Option<i32>,
    #[specta(type = u32)]
    pub file_size: usize,
    /// The schema version JSON of a DB file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub table_schema: Option<String>,
    pub cells: Vec<DbCloneGeneratedCell>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneExecuteResult {
    pub status: DbCloneStatus,
    /// The text of the terminal progress update, when there is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<String>)]
    pub message: Option<JsTextOwned>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<String>)]
    pub error: Option<JsTextOwned>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_pack_path: Option<String>,
    /// The memory destination only: the DB files in group order, then the loc file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generated_files: Option<Vec<DbCloneGeneratedFile>>,
}

/// A non-terminal `DBDuplicationProgress`. `requestId` is the id of the command call.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneProgress {
    pub request_id: Option<String>,
    /// `validating`, `discovering_indirect`, `cloning`, `localizing` or `writing`.
    pub stage: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<u32>)]
    pub current: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<u32>)]
    pub total: Option<usize>,
}

impl BackendEvent for DbCloneProgress {
    const NAME: &'static str = "db_clone_progress";
}

/// Receives the progress of a run and says whether it was cancelled.
pub(crate) trait Reporter {
    fn progress(&self, stage: &'static str, message: Option<&str>, current: Option<usize>, total: Option<usize>);
    fn cancelled(&self) -> bool;
}

// ---------------------------------------------------------------------------------------------------------------
// Small helpers

#[cfg(test)]
thread_local! {
    /// Test hooks: the names of the propagated nodes and the renames of each pass, as `table.column:original=>value`.
    pub(crate) static PROPAGATED: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
    pub(crate) static PASSES: std::cell::RefCell<Vec<Vec<String>>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// A UTF-16 text under construction (names and values may hold lone surrogates).
#[derive(Clone)]
struct Txt(Vec<u16>);

impl Txt {
    fn new(text: &str) -> Self {
        Self(text.encode_utf16().collect())
    }
    fn s(mut self, text: &str) -> Self {
        self.0.extend(text.encode_utf16());
        self
    }
    fn u(mut self, units: &[u16]) -> Self {
        self.0.extend_from_slice(units);
        self
    }
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// `getDBCloneNodeKey`: `(table, column, value)`.
type Key = (String, String, Vec<u16>);

/// The way the run ends early: a result the TypeScript returned, or an unexpected failure.
enum Stop {
    Result(DbCloneExecuteResult),
    Error(CommandError),
}

impl From<CommandError> for Stop {
    fn from(error: CommandError) -> Self {
        Stop::Error(error)
    }
}

fn result(status: DbCloneStatus, message: Option<Vec<u16>>, error: Option<Vec<u16>>) -> DbCloneExecuteResult {
    DbCloneExecuteResult {
        status,
        message: message.map(JsTextOwned),
        error: error.map(JsTextOwned),
        output_pack_path: None,
        generated_files: None,
    }
}

/// `report("error", text); return { ok: false, error: text }`.
fn error_reported(text: Txt) -> Stop {
    Stop::Result(result(DbCloneStatus::Error, Some(text.0.clone()), Some(text.0)))
}

/// `return { ok: false, error: text }` without an error stage.
fn error_silent(text: Txt) -> Stop {
    Stop::Result(result(DbCloneStatus::Error, None, Some(text.0)))
}

fn canceled() -> Stop {
    Stop::Result(result(DbCloneStatus::Canceled, Some(units("Canceled")), Some(units("Canceled"))))
}

/// An object with JS `Object.entries` order over UTF-16 keys: array-index keys first (ascending), then the others in
/// first-insertion order. A repeated key keeps its position and takes the last value.
#[derive(Default)]
struct JsKeyedMap {
    entries: Vec<(Vec<u16>, Vec<u16>)>,
    index: HashMap<Vec<u16>, usize>,
}

/// A canonical array index: ASCII digits without a leading zero (except `0`), below 2^32 - 1.
fn array_index(key: &[u16]) -> Option<u64> {
    if key.is_empty() || key.len() > 10 || (key.len() > 1 && key[0] == u16::from(b'0')) || !key.iter().all(|unit| (0x30..=0x39).contains(unit)) {
        return None;
    }
    let number = key.iter().fold(0_u64, |acc, unit| acc * 10 + u64::from(unit - 0x30));
    (number < 4_294_967_295).then_some(number)
}

impl JsKeyedMap {
    fn set(&mut self, key: Vec<u16>, value: Vec<u16>) {
        match self.index.get(&key) {
            Some(&at) => self.entries[at].1 = value,
            None => {
                self.index.insert(key.clone(), self.entries.len());
                self.entries.push((key, value));
            }
        }
    }

    /// `Object.entries`.
    fn js_entries(&self) -> Vec<[JsTextOwned; 2]> {
        let mut numeric: Vec<(u64, &(Vec<u16>, Vec<u16>))> =
            self.entries.iter().filter_map(|entry| array_index(&entry.0).map(|number| (number, entry))).collect();
        numeric.sort_by_key(|(number, _)| *number);
        numeric
            .into_iter()
            .map(|(_, entry)| entry)
            .chain(self.entries.iter().filter(|entry| array_index(&entry.0).is_none()))
            .map(|(original, replacement)| [JsTextOwned(original.clone()), JsTextOwned(replacement.clone())])
            .collect()
    }
}

/// The flat tree: first entry by name (`findNodeInTree`) and the children of each entry in list order.
struct FlatTree<'a> {
    nodes: &'a [DbCloneTreeNode],
    first_by_name: HashMap<&'a [u16], usize>,
    first_child: Vec<usize>,
    next_sibling: Vec<usize>,
}

const NONE: usize = usize::MAX;

impl<'a> FlatTree<'a> {
    fn new(nodes: &'a [DbCloneTreeNode]) -> Result<Self, CommandError> {
        let mut first_by_name = HashMap::new();
        let mut first_child = vec![NONE; nodes.len()];
        let mut last_child = vec![NONE; nodes.len()];
        let mut next_sibling = vec![NONE; nodes.len()];
        for (index, node) in nodes.iter().enumerate() {
            first_by_name.entry(node.name.0.as_slice()).or_insert(index);
            let Some(parent) = node.parent else { continue };
            let parent = parent as usize;
            if parent >= nodes.len() {
                return Err(CommandError::invalid_args(format!("Invalid DB Clone tree: node {index} has parent {parent}, which is out of range")));
            }
            if parent >= index {
                return Err(CommandError::invalid_args(format!("Invalid DB Clone tree: node {index} has parent {parent}, which does not come before it")));
            }
            if last_child[parent] == NONE {
                first_child[parent] = index;
            } else {
                next_sibling[last_child[parent]] = index;
            }
            last_child[parent] = index;
        }
        Ok(Self { nodes, first_by_name, first_child, next_sibling })
    }

    /// `getIndirectChildrenNodes`: the `isIndirectRef` descendants reached through `isIndirectRef` children, each once,
    /// in pre-order. (Accepted difference: the TypeScript doubles its list with every indirect child and overflows
    /// the stack at 17; its first-seen order after the key dedupe is this order.)
    fn indirect_descendants(&self, start: usize) -> Vec<usize> {
        let mut out = Vec::new();
        let mut stack = Vec::new();
        let push_children = |parent: usize, stack: &mut Vec<usize>| {
            let mut kids = Vec::new();
            let mut child = self.first_child[parent];
            while child != NONE {
                if self.nodes[child].is_indirect_ref {
                    kids.push(child);
                }
                child = self.next_sibling[child];
            }
            stack.extend(kids.into_iter().rev());
        };
        push_children(start, &mut stack);
        while let Some(node) = stack.pop() {
            out.push(node);
            push_children(node, &mut stack);
        }
        out
    }
}

/// A node of `nodeRefsToHandle`.
struct RefNode {
    table: String,
    column: String,
    value: Vec<u16>,
    is_indirect: bool,
    /// The entry of the flat tree it came from; a node found during discovery has none (and so no children).
    tree_index: Option<usize>,
}

impl RefNode {
    fn key(&self) -> Key {
        (self.table.clone(), self.column.clone(), self.value.clone())
    }
}

/// A node that defines new keys (`nodesToDuplicate`, `newNodesToDuplicate`).
#[derive(Clone)]
struct DupNode {
    name: Vec<u16>,
    table: String,
    column: String,
    value: Vec<u16>,
    is_indirect: bool,
}

/// One output file's cells before grouping.
struct Batch {
    table: String,
    version_index: usize,
    version: Option<i32>,
    cells: Vec<SourceCell>,
}

/// A grouped DB output file.
struct OutFile {
    name: String,
    table: String,
    version_index: usize,
    version: Option<i32>,
    cells: Vec<SourceCell>,
    file_size: usize,
    row_count: usize,
}

struct Edit {
    /// `(index in the rows to save, column)`; none for a duplicate row, which is still coerced and encoded.
    target: Option<(usize, usize)>,
    field: FieldType,
    value: Vec<u16>,
}

fn has_invalid_file_name_char(value: &str) -> bool {
    value.chars().any(|c| matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || (c as u32) <= 31)
}

/// `validateOptionalFileName`.
pub(super) fn validate_optional_file_name(value: &str, label: &str) -> Option<String> {
    if value.is_empty() {
        return None;
    }
    let all: Vec<u16> = value.encode_utf16().collect();
    if trim_js(&all).len() != all.len() {
        return Some(format!("{label} cannot start or end with whitespace"));
    }
    if value.contains("..") {
        return Some(format!("{label} cannot include '..'"));
    }
    if has_invalid_file_name_char(value) {
        return Some(format!("{label} contains invalid characters (< > : \" / \\ | ? * or control characters)"));
    }
    None
}

// ---------------------------------------------------------------------------------------------------------------
// The run

/// Runs a DB Clone. See the module comment for the result contract.
pub(crate) fn execute_db_clone(shared: &Shared, args: &DbCloneExecuteArgs, reporter: &dyn Reporter) -> Result<DbCloneExecuteResult, CommandError> {
    let game = game_of(&args.game)?;
    let tree = FlatTree::new(&args.tree)?;
    let schema = view_schema(&args.schema_path)?;
    let mut run = Run {
        shared,
        game,
        args,
        rep: reporter,
        schema,
        tree,
        data_folder: args.data_folder.as_deref().filter(|folder| !folder.is_empty()),
        index: RoutingIndex::new(shared, args.vanilla_pack_index.as_ref()),
        search_paths: HashMap::new(),
        existing: HashMap::new(),
        reverse_packs: HashMap::new(),
        rename_values: args.rename_values.iter().map(|[name, value]| (name.0.clone(), value.0.clone())).collect(),
        default_rename_values: args.default_rename_values.iter().map(|[name, value]| (name.0.clone(), value.0.clone())).collect(),
        node_refs: Vec::new(),
        node_ref_set: HashSet::new(),
        original_lookup: HashMap::new(),
        new_nodes: Vec::new(),
        new_node_set: HashSet::new(),
        occupied_ids: HashMap::new(),
        emitted: HashMap::new(),
        batches: Vec::new(),
        packed_base: String::new(),
    };
    match run.go() {
        Ok(done) => Ok(done),
        Err(Stop::Result(result)) => Ok(result),
        Err(Stop::Error(error)) => Err(error),
    }
}

struct Run<'a> {
    shared: &'a Shared,
    game: PackGame,
    args: &'a DbCloneExecuteArgs,
    rep: &'a dyn Reporter,
    schema: Arc<ViewSchema>,
    tree: FlatTree<'a>,
    data_folder: Option<&'a str>,
    /// The vanilla pack index of this run, resolved once.
    index: RoutingIndex<'a>,
    /// `searchPackPathsByTable`.
    search_paths: HashMap<String, Rc<Vec<String>>>,
    /// `tableColumnValuesCache`.
    existing: HashMap<(String, String), Rc<HashSet<Vec<u16>>>>,
    /// The opened packs of each table's reverse lookups, opened once per run (`None`: the selected pack cannot be read).
    reverse_packs: HashMap<String, Option<Rc<Vec<Arc<OpenPack>>>>>,
    rename_values: HashMap<Vec<u16>, Vec<u16>>,
    default_rename_values: HashMap<Vec<u16>, Vec<u16>>,
    node_refs: Vec<RefNode>,
    node_ref_set: HashSet<Key>,
    /// `originalValueLookup`: `(table, column)` to original -> replacement.
    original_lookup: HashMap<(String, String), JsKeyedMap>,
    new_nodes: Vec<DupNode>,
    new_node_set: HashSet<Key>,
    /// `occupiedNumericIdsByTable`, as collision keys.
    occupied_ids: HashMap<String, HashSet<String>>,
    /// `emittedSourceRows`.
    emitted: HashMap<String, HashSet<String>>,
    batches: Vec<Batch>,
    packed_base: String,
}

impl Run<'_> {
    fn check_cancel(&self) -> Result<(), Stop> {
        if self.rep.cancelled() { Err(canceled()) } else { Ok(()) }
    }

    /// `getSearchPackPaths`: the selected pack, then the routed vanilla packs, deduplicated as exact strings.
    fn search_paths(&mut self, table: &str) -> Rc<Vec<String>> {
        if let Some(paths) = self.search_paths.get(table) {
            return paths.clone();
        }
        let mut paths = vec![self.args.pack_path.clone()];
        let routed = vanilla_pack_paths(&self.index, self.data_folder, &self.args.db_pack_name, table);
        for path in routed {
            if !paths.contains(&path) {
                paths.push(path);
            }
        }
        let paths = Rc::new(paths);
        self.search_paths.insert(table.to_string(), paths.clone());
        paths
    }

    /// `getExistingValuesForTableColumn`.
    fn existing_values(&mut self, table: &str, column: &str) -> Result<Rc<HashSet<Vec<u16>>>, Stop> {
        let key = (table.to_string(), column.to_string());
        if let Some(values) = self.existing.get(&key) {
            return Ok(values.clone());
        }
        self.check_cancel()?;
        let paths = self.search_paths(table);
        let values = column_values(self.shared, self.game, &paths, &self.args.schema_path, table, column)?;
        let values: Rc<HashSet<Vec<u16>>> = Rc::new(values.into_iter().map(|value| value.0).collect());
        self.existing.insert(key, values.clone());
        Ok(values)
    }

    /// `queryReverseReferences`.
    fn reverse(&mut self, table: &str, reverse_column: &str, value: &[u16]) -> Result<Vec<super::source::DbCloneReverseRef>, Stop> {
        let packs = match self.reverse_packs.get(table) {
            Some(packs) => packs.clone(),
            None => {
                let paths = self.search_paths(table);
                let packs = open_reverse_packs(self.shared, self.game, &paths).map(Rc::new);
                self.reverse_packs.insert(table.to_string(), packs.clone());
                packs
            }
        };
        let Some(packs) = packs else { return Ok(Vec::new()) };
        let schema = self.schema.clone();
        let targets = schema.refs().references().get(table).map_or(&[][..], Vec::as_slice);
        Ok(reverse_refs_in(&packs, &schema, table, reverse_column, targets, value)?)
    }

    /// `addNodeRefToHandle`.
    fn add_node_ref(&mut self, node: RefNode) -> Option<usize> {
        if is_ignored_table(&node.table) {
            return None;
        }
        if !self.node_ref_set.insert(node.key()) {
            return None;
        }
        self.node_refs.push(node);
        Some(self.node_refs.len() - 1)
    }

    /// `renameValues[name] != null ? renameValues[name] : defaultRenameValues[name]`.
    fn rename_for(&self, name: &[u16]) -> Option<&Vec<u16>> {
        self.rename_values.get(name).or_else(|| self.default_rename_values.get(name))
    }

    /// `buildDBCloneDirectRenameMap`, as the renames list: direct nodes only, a repeated cell keeps its first position
    /// and takes the last value.
    fn direct_renames(&self, nodes: &[DupNode]) -> Vec<DbCloneRename> {
        let mut renames: Vec<DbCloneRename> = Vec::new();
        let mut positions: HashMap<Key, usize> = HashMap::new();
        for node in nodes {
            if node.is_indirect {
                continue;
            }
            let Some(value) = self.rename_for(&node.name) else { continue };
            let rename = DbCloneRename {
                table_name: node.table.clone(),
                column_name: node.column.clone(),
                original: JsTextOwned(node.value.clone()),
                replacement: JsTextOwned(value.clone()),
            };
            match positions.get(&(node.table.clone(), node.column.clone(), node.value.clone())) {
                Some(&at) => renames[at] = rename,
                None => {
                    positions.insert((node.table.clone(), node.column.clone(), node.value.clone()), renames.len());
                    renames.push(rename);
                }
            }
        }
        renames
    }

    fn go(&mut self) -> Result<DbCloneExecuteResult, Stop> {
        let args = self.args;
        let (rep, shared, game) = (self.rep, self.shared, self.game);
        let schema = self.schema.clone();

        rep.progress("validating", Some("Preparing clone"), None, None);
        self.check_cancel()?;

        self.packed_base = if args.save_packed_file_name.is_empty() {
            format!("dbclone_{}_", args.timestamp)
        } else {
            args.save_packed_file_name.clone()
        };

        if shared.packs.open(&args.pack_path, game).is_err() {
            return Err(error_silent(Txt::new("Could not read selected pack: ").s(&args.pack_path)));
        }
        let Some(data_folder) = self.data_folder else {
            return Err(error_silent(Txt::new("No data folder configured for current game")));
        };
        let data_pack_path = join_path(data_folder, &args.db_pack_name);
        let is_current_pack_data_pack = same_path(&args.pack_path, &data_pack_path);

        if let Some(message) = validate_optional_file_name(&args.save_packed_file_name, "Table base name") {
            return Err(error_reported(Txt::new(&message)));
        }
        if let Some(message) = validate_optional_file_name(&args.save_pack_file_name, "Pack file name") {
            return Err(error_reported(Txt::new(&message)));
        }

        // nodesToDuplicate
        let by_lookup: HashMap<&[u16], &DbCloneSelectedNode> =
            args.selected_nodes.iter().map(|node| (node.lookup_name.0.as_slice(), node)).collect();
        let mut nodes_to_duplicate: Vec<DupNode> = Vec::new();
        for name in &args.selected_names {
            let Some(node) = by_lookup.get(name.0.as_slice()) else { continue };
            if is_ignored_table(&node.table_name) {
                continue;
            }
            nodes_to_duplicate.push(DupNode {
                name: node.name.0.clone(),
                table: node.table_name.clone(),
                column: node.column_name.clone(),
                value: node.value.0.clone(),
                is_indirect: node.is_indirect_ref,
            });
        }
        if nodes_to_duplicate.is_empty() {
            return Err(error_reported(Txt::new("No cloneable tables selected")));
        }
        let selected_keys: HashSet<Key> =
            nodes_to_duplicate.iter().map(|node| (node.table.clone(), node.column.clone(), node.value.clone())).collect();
        // nodeRefsToHandle: `findNodeInTree` is the first entry with the name.
        for name in &args.selected_names {
            let Some(&index) = self.tree.first_by_name.get(name.0.as_slice()) else {
                log::debug!("DB Clone: cannot find node in the tree");
                continue;
            };
            let node = &self.tree.nodes[index];
            self.add_node_ref(RefNode {
                table: node.table_name.clone(),
                column: node.column_name.clone(),
                value: node.value.0.clone(),
                is_indirect: node.is_indirect_ref,
                tree_index: Some(index),
            });
        }

        // Rename values, grouped by table.column in insertion order.
        let mut group_order: Vec<(String, String)> = Vec::new();
        let mut groups: HashMap<(String, String), (Vec<Vec<u16>>, HashSet<Vec<u16>>)> = HashMap::new();
        for node in &nodes_to_duplicate {
            if node.is_indirect {
                continue;
            }
            let new_value = self.rename_for(&node.name).filter(|value| !value.is_empty() && !trim_js(value).is_empty());
            let Some(new_value) = new_value else {
                return Err(error_reported(Txt::new("Missing rename value for ").u(&node.name)));
            };
            if *new_value == node.value {
                return Err(error_reported(Txt::new("Rename value for ").u(&node.name).s(" must differ from original key")));
            }
            let group_key = (node.table.clone(), node.column.clone());
            if !groups.contains_key(&group_key) {
                group_order.push(group_key.clone());
            }
            let (ordered, seen) = groups.entry(group_key).or_default();
            if !seen.insert(new_value.clone()) {
                return Err(error_reported(
                    Txt::new("Duplicate rename value '").u(new_value).s("' for ").s(&node.table).s(".").s(&node.column),
                ));
            }
            ordered.push(new_value.clone());
        }

        rep.progress("validating", Some("Checking key collisions"), Some(0), Some(group_order.len()));
        for (group_index, (table, column)) in group_order.iter().enumerate() {
            self.check_cancel()?;
            rep.progress("validating", Some(&format!("Checking {table}.{column}")), Some(group_index + 1), Some(group_order.len()));
            let existing = self.existing_values(table, column)?;
            self.check_cancel()?;
            for value in &groups[&(table.clone(), column.clone())].0 {
                if existing.contains(value) {
                    return Err(error_reported(
                        Txt::new("Key collision: ").s(table).s(".").s(column).s(" already contains '").u(value).s("'"),
                    ));
                }
            }
        }

        // Indirect discovery, breadth first from the nodes to handle.
        rep.progress("discovering_indirect", Some("Discovering indirect references"), Some(0), Some(self.node_refs.len()));
        let mut queue: VecDeque<usize> = (0..self.node_refs.len()).collect();
        let mut processed: HashSet<Key> = HashSet::new();
        while let Some(current) = queue.pop_front() {
            self.check_cancel()?;
            let node_key = self.node_refs[current].key();
            if !processed.insert(node_key) {
                continue;
            }
            let (table, column, value) = {
                let node = &self.node_refs[current];
                (node.table.clone(), node.column.clone(), node.value.clone())
            };
            let total = processed.len().max(processed.len() + queue.len());
            rep.progress("discovering_indirect", Some(&format!("Processing {table}.{column}")), Some(processed.len()), Some(total));
            let Some(references) = schema.refs().referenced_by().get(&table).and_then(|columns| columns.get(&column)) else { continue };
            if references.is_empty() {
                continue;
            }
            for (ref_table, ref_column) in references {
                if is_ignored_table(ref_table) {
                    continue;
                }
                self.check_cancel()?;
                for target in self.reverse(ref_table, ref_column, &value)? {
                    let key = (ref_table.clone(), target.target_column.clone(), target.value.0.clone());
                    if !selected_keys.contains(&key) {
                        continue;
                    }
                    let node = RefNode {
                        table: ref_table.clone(),
                        column: target.target_column,
                        value: target.value.0,
                        is_indirect: true,
                        tree_index: None,
                    };
                    if let Some(added) = self.add_node_ref(node) {
                        queue.push_back(added);
                    }
                }
            }
        }

        // First pass: direct renames of the selected nodes.
        let first_refs: Vec<(String, String, Vec<u16>)> =
            self.node_refs.iter().map(|node| (node.table.clone(), node.column.clone(), node.value.clone())).collect();
        let renames = self.direct_renames(&nodes_to_duplicate);
        self.handle_refs(&first_refs, renames)?;

        // Second pass: only the selected indirect descendants, renamed through the propagated nodes.
        let mut second_refs: Vec<(String, String, Vec<u16>)> = Vec::new();
        let mut second_set: HashSet<Key> = HashSet::new();
        for node in self.node_refs.iter().filter(|node| node.is_indirect) {
            let Some(start) = node.tree_index else { continue };
            for child in self.tree.indirect_descendants(start) {
                let child = &self.tree.nodes[child];
                if is_ignored_table(&child.table_name) {
                    continue;
                }
                let key = (child.table_name.clone(), child.column_name.clone(), child.value.0.clone());
                if !selected_keys.contains(&key) || !second_set.insert(key.clone()) {
                    continue;
                }
                second_refs.push(key);
            }
        }
        if !second_refs.is_empty() {
            let renames = self.direct_renames(&self.new_nodes.clone());
            self.handle_refs(&second_refs, renames)?;
        }

        // Group the batches by table.
        let batches = std::mem::take(&mut self.batches);
        let descriptors: Vec<DbCloneOutputBatch> = batches
            .iter()
            .map(|batch| DbCloneOutputBatch {
                name: format!("db\\{}\\{}", batch.table, self.packed_base),
                version: batch.version,
                column_count: schema.tables[&batch.table][batch.version_index].db.fields.len() as u32,
                cell_count: batch.cells.len(),
                cell_bytes: batch.cells.iter().map(|cell| cell.bytes.len()).sum(),
            })
            .collect();
        let groups = if batches.is_empty() { Vec::new() } else { group_output(&descriptors)? };
        self.check_cancel()?;
        let mut batches: Vec<Option<Batch>> = batches.into_iter().map(Some).collect();
        let mut db_files: Vec<OutFile> = Vec::new();
        for group in groups {
            let mut cells = Vec::new();
            let mut first = None;
            for index in &group.batch_indexes {
                let batch = batches[*index].take().expect("a batch belongs to one group");
                cells.extend(batch.cells);
                first.get_or_insert((batch.table, batch.version_index, batch.version));
            }
            let (table, version_index, version) = first.expect("a group has a batch");
            db_files.push(OutFile {
                name: descriptors[group.batch_indexes[0]].name.clone(),
                table,
                version_index,
                version,
                cells,
                file_size: group.file_size,
                row_count: group.row_count,
            });
        }
        drop(batches);

        // Localisation.
        let mut localization_files: Vec<DbCloneLocalizationFile> = Vec::new();
        rep.progress("localizing", Some("Generating localization keys"), Some(0), Some(db_files.len()));
        for (file_index, file) in db_files.iter().enumerate() {
            self.check_cancel()?;
            rep.progress("localizing", Some("Generating localization keys"), Some(file_index + 1), Some(db_files.len()));
            let Some(("db", table_name, _)) = parse_db_table_path(&file.name) else { continue };
            let version = &schema.tables[&file.table][file.version_index];
            let field_names = version.localised_field_names().map_err(|error| localisation_error(&file.table, error))?;
            if field_names.is_empty() {
                continue;
            }
            let fields = &version.db.fields;
            let referenced_columns = schema.refs().references().get(table_name).map_or(&[][..], Vec::as_slice);
            let fallback_key = referenced_columns
                .first()
                .filter(|_| referenced_columns.len() == 1)
                .filter(|name| !name.is_empty())
                .or_else(|| fields.iter().find(|field| field.is_key).map(|field| &field.name));
            let fallback_index = fallback_key.and_then(|key| fields.iter().position(|field| field.name == *key));
            let key_order = version.localised_key_order().map_err(|error| localisation_error(&file.table, error))?;
            let key_indexes: Vec<usize> = if !key_order.is_empty() { key_order.to_vec() } else { fallback_index.into_iter().collect() };
            let mut key_column_rewrites = Vec::new();
            for index in &key_indexes {
                let Some(column) = fields.get(*index) else {
                    return Err(CommandError::invalid_args(format!("Invalid localization key column {index} for {table_name}")).into());
                };
                key_column_rewrites.push(self.original_lookup.get(&(table_name.to_string(), column.name.clone())).map(JsKeyedMap::js_entries));
            }
            // chunkSchemaIntoRows: whole rows only, an incomplete last row is dropped.
            let width = fields.len();
            let rows = if width < 1 {
                Vec::new()
            } else {
                file.cells
                    .chunks_exact(width)
                    .map(|row| key_indexes.iter().map(|index| row[*index].value.clone()).collect())
                    .collect()
            };
            localization_files.push(DbCloneLocalizationFile {
                table_name: table_name.to_string(),
                fields: field_names.to_vec(),
                key_column_rewrites,
                rows,
            });
        }
        self.check_cancel()?;

        let loc_path = join_path(data_folder, "local_en.pack");
        self.check_cancel()?;

        let loc_name = format!("text\\db\\{}.loc", self.packed_base);
        let is_memory = args.destination == DbCloneDestination::Memory;
        rep.progress("localizing", Some("Building localization rows"), None, None);
        let sources = DbCloneLocalizationSources {
            vanilla_pack_path: loc_path,
            vanilla_cache_path: args.vanilla_loc_cache_path.clone(),
            selected_pack_path: (!is_current_pack_data_pack).then(|| args.pack_path.clone()),
        };
        let built = build_localization(shared, game, localization_files, &sources, is_memory)?;
        self.check_cancel()?;
        let Some(encoded) = built.encoded else {
            return Err(error_silent(Txt::new("Could not read locale packs for localization keys")));
        };

        let pack_base = if args.save_pack_file_name.is_empty() {
            format!("dbclone_{}", args.timestamp)
        } else {
            args.save_pack_file_name.clone()
        };

        if is_memory {
            rep.progress("writing", Some("Preparing generated rows for the Buildings tab"), None, None);
            let mut generated: Vec<DbCloneGeneratedFile> = db_files
                .into_iter()
                .map(|file| DbCloneGeneratedFile {
                    table_schema: Some(schema.tables[&file.table][file.version_index].json().to_string()),
                    name: file.name,
                    kind: DbCloneGeneratedKind::Db,
                    version: file.version,
                    file_size: file.file_size,
                    cells: file
                        .cells
                        .into_iter()
                        .map(|cell| DbCloneGeneratedCell { name: cell.column_name, value: cell.value, bytes_base64: base64(&cell.bytes) })
                        .collect(),
                })
                .collect();
            const LOC_COLUMNS: [&str; 3] = ["key", "text", "tooltip"];
            let mut loc_cells = Vec::new();
            for (row_index, [key, text]) in built.preview_rows.into_iter().enumerate() {
                let offsets = encoded.row_cell_offsets[row_index];
                let values = [key, text, JsTextOwned(units("false"))];
                for (column, value) in values.into_iter().enumerate() {
                    loc_cells.push(DbCloneGeneratedCell {
                        name: LOC_COLUMNS[column].to_string(),
                        value,
                        bytes_base64: base64(&encoded.bytes[offsets[column]..offsets[column + 1]]),
                    });
                }
            }
            generated.push(DbCloneGeneratedFile {
                name: loc_name,
                kind: DbCloneGeneratedKind::Loc,
                version: Some(1),
                file_size: encoded.bytes.len(),
                table_schema: None,
                cells: loc_cells,
            });
            let mut done = result(DbCloneStatus::Done, Some(units("Generated rows are ready in the Buildings tab")), None);
            done.generated_files = Some(generated);
            return Ok(done);
        }

        let new_pack_path = join_path(data_folder, &format!("{pack_base}.pack"));
        self.check_cancel()?;
        rep.progress("writing", Some("Writing pack file"), None, None);
        let mut payloads = Vec::new();
        for file in &db_files {
            payloads.push(db_file_payload(file.name.clone(), file.version, file.row_count, file.cells.iter().map(|cell| cell.bytes.as_slice()))?);
        }
        payloads.push((loc_name, encoded.bytes));
        write_output(shared, game, &new_pack_path, args.is_append_save, payloads.into_iter().map(Ok))?;
        if rep.cancelled() {
            return Err(Stop::Result(result(
                DbCloneStatus::Canceled,
                Some(units("Canceled after write started")),
                Some(units("Canceled (too late to stop writing)")),
            )));
        }
        let mut done = result(DbCloneStatus::Done, Some(units("Clone completed")), None);
        done.output_pack_path = Some(new_pack_path);
        Ok(done)
    }

    /// `handleRefs`: one pass over the tables of `refs`, in first-seen order.
    fn handle_refs(&mut self, refs: &[(String, String, Vec<u16>)], renames: Vec<DbCloneRename>) -> Result<(), Stop> {
        let (rep, shared, game) = (self.rep, self.shared, self.game);
        let schema = self.schema.clone();
        let mut tables: Vec<&str> = Vec::new();
        for (table, _, _) in refs {
            if !is_ignored_table(table) && !tables.contains(&table.as_str()) {
                tables.push(table);
            }
        }
        let rename_index = RenameIndex::new(&renames);
        #[cfg(test)]
        PASSES.with(|passes| {
            passes.borrow_mut().push(
                renames
                    .iter()
                    .map(|r| format!("{}.{}:{}=>{}", r.table_name, r.column_name, String::from_utf16_lossy(&r.original.0), String::from_utf16_lossy(&r.replacement.0)))
                    .collect(),
            )
        });

        for (table_index, table) in tables.iter().enumerate() {
            let table = *table;
            self.check_cancel()?;
            rep.progress("cloning", Some(&format!("Cloning {table}")), Some(table_index + 1), Some(tables.len()));
            let selection: Vec<(&str, &[u16])> =
                refs.iter().filter(|(ref_table, _, _)| ref_table == table).map(|(_, column, value)| (column.as_str(), value.as_slice())).collect();
            let paths = self.search_paths(table);
            let files = source_rows(shared, game, &paths, &self.args.schema_path, table, &selection)?;
            self.check_cancel()?;
            let Some(versions) = schema.tables.get(table) else { continue };

            let that_reference = schema.refs().that_reference().get(table);
            let referenced_columns = schema.refs().references().get(table).map_or(&[][..], Vec::as_slice);
            let mut seen = self.emitted.remove(table).unwrap_or_default();
            let mut planned = Vec::with_capacity(files.len());
            for file in &files {
                let fields = &versions[file.version_index].db.fields;
                let shape = FileShape {
                    columns: fields.iter().map(|field| field.name.as_str()).collect(),
                    references: fields
                        .iter()
                        .map(|field| that_reference.and_then(|map| map.get(&field.name)).map(|(t, c)| (t.as_str(), c.as_str())))
                        .collect(),
                    identity_columns: referenced_columns
                        .iter()
                        .map(String::as_str)
                        .chain(fields.iter().filter(|field| field.is_key).map(|field| field.name.as_str()))
                        .collect(),
                };
                planned.push(rewrite_file(table, &shape, &file.rows, &rename_index, &mut seen)?);
            }
            self.emitted.insert(table.to_string(), seen);

            // Numeric IDs: the last field of that name, one per kept row.
            let id_column = numeric_id_column(game, table);
            let id_indexes: Vec<Option<usize>> = files
                .iter()
                .map(|file| id_column.and_then(|name| versions[file.version_index].db.fields.iter().rposition(|field| field.name == name)))
                .collect();
            let mut id_types: Vec<FieldType> = Vec::new();
            for (file_index, file) in files.iter().enumerate() {
                let Some(id_index) = id_indexes[file_index] else { continue };
                let field_type = &versions[file.version_index].db.fields[id_index].field_type;
                id_types.extend(planned[file_index].iter().filter(|row| row.source_identity.is_some()).map(|_| field_type.clone()));
            }
            let mut allocated = Vec::new();
            if let Some(id_column) = id_column.filter(|_| !id_types.is_empty()) {
                if !self.occupied_ids.contains_key(table) {
                    let existing = self.existing_values(table, id_column)?;
                    self.occupied_ids.insert(table.to_string(), occupied_keys(existing.iter().map(Vec::as_slice)));
                }
                let occupied = self.occupied_ids.get_mut(table).expect("inserted above");
                allocated = allocate_ids(table, id_column, &id_types, occupied)?;
            }

            let mut next_id = 0;
            for (file_index, mut file) in files.into_iter().enumerate() {
                let fields = &versions[file.version_index].db.fields;
                let id_index = id_indexes[file_index];
                let mut rows_to_save: Vec<Vec<SourceCell>> = Vec::new();
                let mut edits: Vec<Edit> = Vec::new();
                for rewrite in &planned[file_index] {
                    let mut row = std::mem::take(&mut file.rows[rewrite.row_index]);
                    let originals: Vec<Vec<u16>> = rewrite.changes.iter().map(|change| row[change.column_index].value.0.clone()).collect();
                    let keep = rewrite.source_identity.is_some();
                    let saved_index = rows_to_save.len();
                    for (change, original) in rewrite.changes.iter().zip(originals) {
                        let column_name = &fields[change.column_index].name;
                        self.original_lookup
                            .entry((table.to_string(), column_name.clone()))
                            .or_default()
                            .set(original.clone(), change.value.0.clone());
                        if change.propagated && self.new_node_set.insert((table.to_string(), column_name.clone(), original.clone())) {
                            let name = Txt::new(table).s(" ").s(column_name).s(" : ").u(&original).0;
                            if self.rename_values.get(&name).is_none_or(|value| value.is_empty()) {
                                self.rename_values.insert(name.clone(), change.value.0.clone());
                            }
                            #[cfg(test)]
                            PROPAGATED.with(|names| names.borrow_mut().push(String::from_utf16_lossy(&name)));
                            self.new_nodes.push(DupNode {
                                name,
                                table: table.to_string(),
                                column: column_name.clone(),
                                value: original,
                                is_indirect: false,
                            });
                        }
                        edits.push(Edit {
                            target: keep.then_some((saved_index, change.column_index)),
                            field: fields[change.column_index].field_type.clone(),
                            value: change.value.0.clone(),
                        });
                        row[change.column_index].value = change.value.clone();
                    }
                    // Duplicates still propagate changes into the second pass, and are still coerced and encoded.
                    if !keep {
                        continue;
                    }
                    if let Some(id_index) = id_index {
                        let id = units(&allocated[next_id].value);
                        next_id += 1;
                        edits.push(Edit { target: Some((saved_index, id_index)), field: fields[id_index].field_type.clone(), value: id.clone() });
                        row[id_index].value = JsTextOwned(id);
                    }
                    rows_to_save.push(row);
                }

                // dbCloneEncodeCells: every value is coerced first, then every cell is encoded; the last edit of a
                // cell wins.
                let coerced = edits.iter().map(|edit| coerce_cell_value(&edit.field, &edit.value)).collect::<Result<Vec<_>, _>>()?;
                for (edit, text) in edits.iter().zip(&coerced) {
                    let bytes = encode_cell_text(&edit.field, text)?;
                    if let Some((row, column)) = edit.target {
                        rows_to_save[row][column].bytes = bytes;
                    }
                }
                if !rows_to_save.is_empty() {
                    self.batches.push(Batch {
                        table: table.to_string(),
                        version_index: file.version_index,
                        version: file.version,
                        cells: rows_to_save.into_iter().flatten().collect(),
                    });
                }
            }
        }
        Ok(())
    }
}

fn localisation_error(table: &str, error: CommandError) -> CommandError {
    CommandError::new(error.code, format!("{} (table {table})", error.message))
}
