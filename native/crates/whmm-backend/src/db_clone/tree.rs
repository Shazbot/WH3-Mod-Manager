//! The DB Clone reference tree: `buildDBReferenceTree` and `buildDBIndirectReferences` of `src/DBClone.ts`, run in
//! process on the same lookups as `db_clone_execute` (`forward_rows`, `reverse_refs_in`).
//!
//! Trees cross the wire as flat pre-order lists (a nested tree can be thousands of levels deep and JSON parsers stop
//! at a fixed depth), and nothing here recurses on the data: the build is an arena, the walks use explicit stacks.
//! Cell text is UTF-16 (`JsTextOwned`) so names, values and keys compare exactly like JS strings.
//!
//! Rules that are easy to get wrong (all taken from the TypeScript):
//! - A node's identity is `(table, column, value)` (`getDBCloneNodeKey`), its name is `"<table> <column> : <value>"`.
//!   Two cells can share a name without sharing a key; names matter for `findParentOfNode` and the indirect search.
//! - `addNewChildNode` never sets `isIndirectRef` (absent), whatever its `isIndirect` flag says; that flag only keeps
//!   the child out of the queue. Only the final phase adds `isIndirectRef: true` nodes, so the indirect-to-direct
//!   upgrade of `addUniqueDBCloneNode` is not reachable from a build (it is kept, and tested, as a function).
//! - A remapped reference is recorded in `refsToUse` before its lookup, and an empty key cell ends only that reference
//!   lookup (children already added stay).
//! - The final phase lists the direct nodes once, then searches each with the references known at that moment.
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use whmm_core::pack::PackGame;

use super::refs::is_ignored_table;
use super::routing::{same_path, vanilla_pack_paths, RoutingIndex};
use super::source::{
    forward_rows, open_reverse_packs, reverse_refs_in, DbCloneForwardQuery, DbCloneForwardRow, DbCloneForwardRows,
    DbCloneForwardRowsArgs, DbCloneReverseRef,
};
use crate::backend::Shared;
use crate::error::CommandError;
use crate::pack_view::{JsTextOwned, ViewSchema};
use crate::packs::{game_of, view_schema, OpenPack};
use crate::vanilla_pack_cache::VanillaPackIndexArg;

/// One node of a tree as a flat pre-order list (every parent before its children). Unlike `DbCloneTreeNode`
/// (the `db_clone_execute` input), `isIndirectRef` can be absent: the TypeScript tree has it unset on direct nodes
/// and `false` on an upgraded one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneTreeWireNode {
    #[specta(type = String)]
    pub name: JsTextOwned,
    pub table_name: String,
    pub column_name: String,
    #[specta(type = String)]
    pub value: JsTextOwned,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_indirect_ref: Option<bool>,
    /// Index of the parent in the list, which must come before this node; null for the root (and for every node
    /// of an indirect-references result, which has no parents).
    #[specta(type = Option<u32>)]
    pub parent: Option<u32>,
}

/// A `DBCell` (`[table, column, value]`).
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneCellRef {
    pub table_name: String,
    pub column_name: String,
    #[specta(type = String)]
    pub value: JsTextOwned,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneTreeArgs {
    pub pack_path: String,
    pub game: String,
    pub schema_path: String,
    /// The game's data folder; null (or empty) when none is configured.
    pub data_folder: Option<String>,
    /// `gameToPackWithDBTablesName`.
    pub db_pack_name: String,
    /// The vanilla pack index: null when none can exist; unconfirmed routes to the db pack like a missing one.
    pub vanilla_pack_index: Option<VanillaPackIndexArg>,
    /// `currentDBTableSelection.dbName` / `dbSubname` (an absent subname selects the first physical file).
    pub db_name: String,
    pub db_subname: Option<String>,
    /// `deepCloneTarget`: a root cell when both are >= 0, otherwise a key lookup of the first selected node's value.
    #[specta(type = i32)]
    pub row: i32,
    #[specta(type = i32)]
    pub col: i32,
    pub existing_refs: Vec<DbCloneCellRef>,
    /// `selectedNodesByName`: only the first one's value is used, and whether the list is empty (indirect start).
    pub selected_nodes: Vec<DbCloneCellRef>,
    /// `existingTree` as a flat pre-order list; empty when there is none.
    pub existing_tree: Vec<DbCloneTreeWireNode>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneIndirectRefsArgs {
    pub pack_path: String,
    pub game: String,
    pub schema_path: String,
    pub data_folder: Option<String>,
    pub db_pack_name: String,
    /// The vanilla pack index: null when none can exist; unconfirmed routes to the db pack like a missing one.
    pub vanilla_pack_index: Option<VanillaPackIndexArg>,
    pub selected_node: DbCloneCellRef,
    pub existing_refs: Vec<DbCloneCellRef>,
}

pub(super) type Cell = (String, String, Vec<u16>);

fn cell_of(cell: &DbCloneCellRef) -> Cell {
    (cell.table_name.clone(), cell.column_name.clone(), cell.value.0.clone())
}

/// `${table} ${column} : ${value}`.
fn node_name(table: &str, column: &str, value: &[u16]) -> Vec<u16> {
    let mut name: Vec<u16> = table.encode_utf16().collect();
    name.push(u16::from(b' '));
    name.extend(column.encode_utf16());
    name.extend(" : ".encode_utf16());
    name.extend_from_slice(value);
    name
}

/// The forward search order of a table: the selected pack, then the routed vanilla packs that are not the selected
/// pack (`nodePath.relative(...) != ""`, so case and separators do not matter).
pub(crate) fn forward_pack_paths(selected: &str, vanilla: &[String]) -> Vec<String> {
    let mut paths = vec![selected.to_string()];
    paths.extend(vanilla.iter().filter(|path| !same_path(selected, path)).cloned());
    paths
}

/// The reverse search order of a table: `[...new Set([selected, ...vanilla])]`, which removes exact duplicates only.
pub(crate) fn reverse_pack_paths(selected: &str, vanilla: &[String]) -> Vec<String> {
    let mut paths = vec![selected.to_string()];
    for path in vanilla {
        if !paths.contains(path) {
            paths.push(path.clone());
        }
    }
    paths
}

/// Where lookups go: the packs of the call and the caches that live as long as it.
struct Lookups<'a> {
    shared: &'a Shared,
    game: PackGame,
    schema_path: &'a str,
    pack_path: &'a str,
    data_folder: Option<&'a str>,
    db_pack_name: &'a str,
    index: RoutingIndex<'a>,
    schema: Arc<ViewSchema>,
    vanilla: HashMap<String, Rc<Vec<String>>>,
    forward_paths: HashMap<String, Rc<Vec<String>>>,
    reverse_packs: HashMap<String, Option<Rc<Vec<Arc<OpenPack>>>>>,
}

impl Lookups<'_> {
    fn vanilla(&mut self, table: &str) -> Rc<Vec<String>> {
        if let Some(paths) = self.vanilla.get(table) {
            return paths.clone();
        }
        let paths = Rc::new(vanilla_pack_paths(&self.index, self.data_folder, self.db_pack_name, table));
        self.vanilla.insert(table.to_string(), paths.clone());
        paths
    }

    /// `queryForward`: the routed packs unless `pinned` names the pack and file of an earlier match.
    fn forward(
        &mut self,
        table: &str,
        column: &str,
        value: &[u16],
        pinned: Option<(&str, &str)>,
        first_row_only: bool,
    ) -> Result<Option<DbCloneForwardRows>, CommandError> {
        let (pack_paths, file_name) = match pinned {
            Some((pack, file)) => (vec![pack.to_string()], Some(file.to_string())),
            None => {
                let paths = match self.forward_paths.get(table) {
                    Some(paths) => paths.clone(),
                    None => {
                        let vanilla = self.vanilla(table);
                        let paths = Rc::new(forward_pack_paths(self.pack_path, &vanilla));
                        self.forward_paths.insert(table.to_string(), paths.clone());
                        paths
                    }
                };
                (paths.as_ref().clone(), None)
            }
        };
        forward_rows(
            self.shared,
            self.game,
            &DbCloneForwardRowsArgs {
                pack_paths,
                schema_path: self.schema_path.to_string(),
                table_name: table.to_string(),
                subname: None,
                file_name,
                query: DbCloneForwardQuery::Key {
                    columns: vec![column.to_string()],
                    value: JsTextOwned(value.to_vec()),
                    first_row_only,
                },
            },
        )
    }

    /// `queryReverseReferences`.
    fn reverse(&mut self, table: &str, column: &str, value: &[u16]) -> Result<Vec<DbCloneReverseRef>, CommandError> {
        let packs = match self.reverse_packs.get(table) {
            Some(packs) => packs.clone(),
            None => {
                let vanilla = self.vanilla(table);
                let paths = reverse_pack_paths(self.pack_path, &vanilla);
                let packs = open_reverse_packs(self.shared, self.game, &paths).map(Rc::new);
                self.reverse_packs.insert(table.to_string(), packs.clone());
                packs
            }
        };
        let Some(packs) = packs else { return Ok(Vec::new()) };
        let schema = self.schema.clone();
        let targets = schema.refs().references().get(table).map_or(&[][..], Vec::as_slice);
        reverse_refs_in(&packs, &schema, table, column, targets, value)
    }
}

/// `buildDBIndirectReferences` on lookups that already passed the data folder check. `known` is the set of references
/// already used (`existingRefs`); the references found by this call are tracked on top of it.
fn indirect_references(
    lookups: &mut Lookups,
    selected: &Cell,
    known: &HashSet<Cell>,
) -> Result<Vec<DbCloneTreeWireNode>, CommandError> {
    let (table, column, value) = selected;
    if is_ignored_table(table) {
        return Ok(Vec::new());
    }
    let schema = lookups.schema.clone();
    let Some(references) = schema.refs().referenced_by().get(table).and_then(|columns| columns.get(column)) else {
        return Ok(Vec::new());
    };
    if references.is_empty() || lookups.data_folder.is_none() {
        return Ok(Vec::new());
    }
    let mut seen_refs: HashSet<Cell> = HashSet::new();
    let mut seen_names: HashSet<Vec<u16>> = HashSet::new();
    let mut nodes = Vec::new();
    for (ref_table, ref_column) in references {
        if is_ignored_table(ref_table) {
            continue;
        }
        for target in lookups.reverse(ref_table, ref_column, value)? {
            let key = (ref_table.clone(), target.target_column.clone(), target.value.0.clone());
            // A reference counts as seen before its name is checked, like the TypeScript.
            if known.contains(&key) || !seen_refs.insert(key) {
                continue;
            }
            let name = node_name(ref_table, &target.target_column, &target.value.0);
            if !seen_names.insert(name.clone()) {
                continue;
            }
            nodes.push(DbCloneTreeWireNode {
                name: JsTextOwned(name),
                table_name: ref_table.clone(),
                column_name: target.target_column,
                value: target.value,
                is_indirect_ref: Some(true),
                parent: None,
            });
        }
    }
    Ok(nodes)
}

/// The fields both commands take to find packs.
struct Context<'a> {
    game: &'a str,
    schema_path: &'a str,
    pack_path: &'a str,
    data_folder: &'a Option<String>,
    db_pack_name: &'a str,
    vanilla_index: &'a Option<VanillaPackIndexArg>,
}

fn open_lookups<'a>(shared: &'a Shared, ctx: Context<'a>, schema: Arc<ViewSchema>) -> Result<Lookups<'a>, CommandError> {
    Ok(Lookups {
        shared,
        game: game_of(ctx.game)?,
        schema_path: ctx.schema_path,
        pack_path: ctx.pack_path,
        // An empty folder is a missing one (`!dataFolder`).
        data_folder: ctx.data_folder.as_deref().filter(|folder| !folder.is_empty()),
        db_pack_name: ctx.db_pack_name,
        index: RoutingIndex::new(shared, ctx.vanilla_index.as_ref()),
        schema,
        vanilla: HashMap::new(),
        forward_paths: HashMap::new(),
        reverse_packs: HashMap::new(),
    })
}

/// `db_clone_indirect_refs`.
pub(crate) fn build_indirect_refs(shared: &Shared, args: &DbCloneIndirectRefsArgs) -> Result<Vec<DbCloneTreeWireNode>, CommandError> {
    if is_ignored_table(&args.selected_node.table_name) {
        return Ok(Vec::new());
    }
    let schema = view_schema(&args.schema_path)?;
    let ctx = Context {
        game: &args.game,
        schema_path: &args.schema_path,
        pack_path: &args.pack_path,
        data_folder: &args.data_folder,
        db_pack_name: &args.db_pack_name,
        vanilla_index: &args.vanilla_pack_index,
    };
    let mut lookups = open_lookups(shared, ctx, schema)?;
    let known: HashSet<Cell> = args.existing_refs.iter().map(cell_of).collect();
    indirect_references(&mut lookups, &cell_of(&args.selected_node), &known)
}

// ---------------------------------------------------------------------------------------------------------------
// existingTree

/// The input tree reduced to what the build asks of it: `findParentOfNode(existingTree, name)?.tableName`.
struct ExistingTree {
    /// First node of that name in the search order (pre-order, children in list order) -> its parent's table; the
    /// root is its own parent.
    parent_table: HashMap<Vec<u16>, String>,
}

impl ExistingTree {
    fn new(nodes: &[DbCloneTreeWireNode]) -> Result<Option<Self>, CommandError> {
        if nodes.is_empty() {
            return Ok(None);
        }
        let mut children: Vec<Vec<usize>> = vec![Vec::new(); nodes.len()];
        for (index, node) in nodes.iter().enumerate() {
            match node.parent {
                None if index == 0 => {}
                None => {
                    return Err(CommandError::invalid_args(format!("Invalid existing tree: node {index} has no parent, but only the first node is a root")));
                }
                Some(parent) if (parent as usize) < index => children[parent as usize].push(index),
                Some(parent) => {
                    return Err(CommandError::invalid_args(format!("Invalid existing tree: node {index} has parent {parent}, which does not come before it")));
                }
            }
        }
        let mut parent_table = HashMap::new();
        let mut stack = vec![(0usize, 0usize)];
        while let Some((index, parent)) = stack.pop() {
            parent_table.entry(nodes[index].name.0.clone()).or_insert_with(|| nodes[parent].table_name.clone());
            stack.extend(children[index].iter().rev().map(|&child| (child, index)));
        }
        Ok(Some(Self { parent_table }))
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The build

pub(super) struct Node {
    pub(super) name: Vec<u16>,
    pub(super) table: String,
    pub(super) column: String,
    pub(super) value: Vec<u16>,
    pub(super) indirect: Option<bool>,
    pub(super) children: Vec<usize>,
}

impl Node {
    pub(super) fn key(&self) -> Cell {
        (self.table.clone(), self.column.clone(), self.value.clone())
    }
}

/// `addUniqueDBCloneNode`: the first path to a key owns the node; a direct candidate upgrades an indirect one (the
/// existing node keeps its place and children, and only that flag changes).
pub(super) fn add_unique(nodes: &mut Vec<Node>, by_key: &mut HashMap<Cell, usize>, parent: usize, candidate: Node) -> bool {
    let key = candidate.key();
    if let Some(&existing) = by_key.get(&key) {
        if nodes[existing].indirect == Some(true) && candidate.indirect != Some(true) {
            nodes[existing].indirect = Some(false);
        }
        return false;
    }
    nodes.push(candidate);
    let index = nodes.len() - 1;
    by_key.insert(key, index);
    nodes[parent].children.push(index);
    true
}

struct Queued {
    rows: Vec<DbCloneForwardRow>,
    cell: Cell,
    parent: usize,
    is_indirect: bool,
}

struct Build<'a, 'b> {
    lookups: &'b mut Lookups<'a>,
    schema: Arc<ViewSchema>,
    existing: Option<ExistingTree>,
    nodes: Vec<Node>,
    nodes_by_key: HashMap<Cell, usize>,
    /// `refsToUse`. Only its membership is ever read, so the order of insertion is not kept.
    refs: HashSet<Cell>,
    queue: VecDeque<Queued>,
}

impl Build<'_, '_> {
    /// `addNewChildNode`'s add step: see [`add_unique`].
    fn add_unique(&mut self, parent: usize, candidate: Node) -> bool {
        add_unique(&mut self.nodes, &mut self.nodes_by_key, parent, candidate)
    }

    /// `addNewChildNode`.
    fn add_new_child_node(&mut self, rows: Vec<DbCloneForwardRow>, cell: Cell, parent: usize, is_indirect: bool) {
        let child = Node {
            name: node_name(&cell.0, &cell.1, &cell.2),
            table: cell.0.clone(),
            column: cell.1.clone(),
            value: cell.2.clone(),
            indirect: None,
            children: Vec::new(),
        };
        if !self.add_unique(parent, child) {
            return;
        }
        let child_index = self.nodes.len() - 1;
        self.refs.insert(cell.clone());
        if !is_indirect {
            self.queue.push_back(Queued { rows, cell, parent: child_index, is_indirect: false });
        }
    }

    /// `addNewCellFromReference`.
    fn add_new_cell_from_reference(
        &mut self,
        parent: usize,
        table: &str,
        column: &str,
        value: &[u16],
        is_indirect: bool,
    ) -> Result<(), CommandError> {
        if is_ignored_table(table) {
            return Ok(());
        }
        let Some(result) = self.lookups.forward(table, column, value, None, false)? else { return Ok(()) };
        if result.rows.is_empty() {
            return Ok(());
        }
        let cell: Cell = (table.to_string(), column.to_string(), value.to_vec());
        if !is_indirect {
            self.add_new_child_node(result.rows, cell, parent, false);
            return Ok(());
        }
        // Indirect expansion starts from the first matching row of the winning file.
        let row = result.rows[0].clone();
        let schema = self.schema.clone();
        let referenced = schema.refs().references().get(table).map_or(&[][..], Vec::as_slice);
        if referenced.is_empty() {
            self.add_new_child_node(vec![row], cell, parent, true);
            return Ok(());
        }
        for referenced_column in referenced {
            let Some(key_cell) = row.cells.iter().find(|cell| cell.column_name == *referenced_column) else { return Ok(()) };
            if key_cell.value.0.is_empty() {
                return Ok(());
            }
            let remapped = key_cell.value.0.clone();
            let remapped_cell: Cell = (table.to_string(), referenced_column.clone(), remapped.clone());
            // Recorded before the lookup, even when the lookup finds nothing.
            if !self.refs.insert(remapped_cell.clone()) {
                continue;
            }
            // The remap can point at other rows of the same physical file, so it stays on that pack and file.
            let found = self.lookups.forward(table, referenced_column, &remapped, Some((&result.pack_path, &result.file_name)), false)?;
            if let Some(found) = found.filter(|found| !found.rows.is_empty()) {
                self.add_new_child_node(found.rows, remapped_cell, parent, false);
            }
        }
        Ok(())
    }

    /// `addRefsRecursively` for one queued entry (the queue replaces the recursion).
    fn expand(&mut self, queued: Queued) -> Result<(), CommandError> {
        let Queued { rows, cell: (table, column, value), parent, is_indirect } = queued;
        if is_ignored_table(&table) {
            return Ok(());
        }
        let schema = self.schema.clone();
        for row in &rows {
            if is_indirect {
                let references = schema.refs().referenced_by().get(&table).and_then(|columns| columns.get(&column));
                for (ref_table, ref_column) in references.map_or(&[][..], Vec::as_slice) {
                    if is_ignored_table(ref_table) {
                        continue;
                    }
                    if let Some(existing) = &self.existing {
                        let parent_name = &self.nodes[parent].name;
                        if existing.parent_table.get(parent_name).is_some_and(|table| table == ref_table) {
                            continue;
                        }
                    }
                    self.add_new_cell_from_reference(parent, ref_table, ref_column, &value, true)?;
                }
                continue;
            }
            for cell in &row.cells {
                let Some(reference) = cell.reference.as_ref().filter(|reference| reference.len() >= 2) else { continue };
                if cell.column_name == column {
                    continue;
                }
                if is_ignored_table(&reference[0]) {
                    continue;
                }
                self.add_new_cell_from_reference(parent, &reference[0], &reference[1], &cell.value.0, false)?;
            }
        }
        Ok(())
    }

    /// The nodes in `getUniqueDBCloneNodes` order (breadth first from `root`, one per key) that are not indirect.
    fn unique_direct_nodes(&self, root: usize) -> Vec<usize> {
        let mut pending = vec![root];
        let mut seen: HashSet<Cell> = HashSet::new();
        let mut direct = Vec::new();
        let mut at = 0;
        while at < pending.len() {
            let current = pending[at];
            at += 1;
            if !seen.insert(self.nodes[current].key()) {
                continue;
            }
            if self.nodes[current].indirect != Some(true) {
                direct.push(current);
            }
            pending.extend_from_slice(&self.nodes[current].children);
        }
        direct
    }

    /// The tree below `root` as a flat pre-order list.
    fn flatten(&self, root: usize) -> Vec<DbCloneTreeWireNode> {
        let mut out = Vec::with_capacity(self.nodes.len());
        let mut stack = vec![(root, None::<u32>)];
        while let Some((index, parent)) = stack.pop() {
            let node = &self.nodes[index];
            let position = out.len() as u32;
            out.push(DbCloneTreeWireNode {
                name: JsTextOwned(node.name.clone()),
                table_name: node.table.clone(),
                column_name: node.column.clone(),
                value: JsTextOwned(node.value.clone()),
                is_indirect_ref: node.indirect,
                parent,
            });
            stack.extend(node.children.iter().rev().map(|&child| (child, Some(position))));
        }
        out
    }
}

/// `db_clone_tree`: `buildDBReferenceTreeInternal`.
pub(crate) fn build_tree(shared: &Shared, args: &DbCloneTreeArgs) -> Result<Option<Vec<DbCloneTreeWireNode>>, CommandError> {
    let existing = ExistingTree::new(&args.existing_tree)?;
    if is_ignored_table(&args.db_name) {
        return Ok(None);
    }
    let game = game_of(&args.game)?;
    let schema = view_schema(&args.schema_path)?;
    let ctx = Context {
        game: &args.game,
        schema_path: &args.schema_path,
        pack_path: &args.pack_path,
        data_folder: &args.data_folder,
        db_pack_name: &args.db_pack_name,
        vanilla_index: &args.vanilla_pack_index,
    };
    let mut lookups = open_lookups(shared, ctx, schema.clone())?;
    if lookups.data_folder.is_none() || !schema.tables.contains_key(&args.db_name) {
        return Ok(None);
    }

    let query = if args.row >= 0 && args.col >= 0 {
        DbCloneForwardQuery::Row { row: args.row as usize, column: args.col as usize }
    } else {
        DbCloneForwardQuery::Key {
            columns: schema.refs().references().get(&args.db_name).cloned().unwrap_or_default(),
            value: JsTextOwned(args.selected_nodes.first().map_or_else(Vec::new, |node| node.value.0.clone())),
            first_row_only: true,
        }
    };
    let root_result = forward_rows(
        shared,
        game,
        &DbCloneForwardRowsArgs {
            pack_paths: vec![args.pack_path.clone()],
            schema_path: args.schema_path.clone(),
            table_name: args.db_name.clone(),
            subname: Some(args.db_subname.clone().unwrap_or_default()),
            file_name: None,
            query,
        },
    )?;
    let Some(root_result) = root_result else { return Ok(None) };
    let Some(root_row) = root_result.rows.first() else { return Ok(None) };
    if root_row.cells.is_empty() {
        return Ok(None);
    }
    let Some(root_cell) = root_row.cells.get(root_row.match_column_index) else { return Ok(None) };
    let root_column = root_cell.column_name.clone();
    let root_value = root_cell.value.0.clone();

    let wrapper = Node {
        name: root_column.encode_utf16().collect(),
        table: String::new(),
        column: String::new(),
        value: Vec::new(),
        indirect: None,
        children: vec![1],
    };
    let root = Node {
        name: node_name(&args.db_name, &root_column, &root_value),
        table: args.db_name.clone(),
        column: root_column.clone(),
        value: root_value.clone(),
        indirect: None,
        children: Vec::new(),
    };
    let mut nodes_by_key = HashMap::new();
    nodes_by_key.insert(root.key(), 1);
    let mut build = Build {
        lookups: &mut lookups,
        schema: schema.clone(),
        existing,
        nodes: vec![wrapper, root],
        nodes_by_key,
        refs: HashSet::new(),
        queue: VecDeque::new(),
    };

    if args.selected_nodes.is_empty() {
        for cell in &root_row.cells {
            let Some(reference) = cell.reference.as_ref().filter(|reference| reference.len() >= 2) else { continue };
            if is_ignored_table(&reference[0]) {
                continue;
            }
            build.add_new_cell_from_reference(1, &reference[0], &reference[1], &cell.value.0, false)?;
        }
    } else {
        let selected = &args.selected_nodes[0];
        // The start row is the first match in the root's winning file.
        let start = build.lookups.forward(
            &args.db_name,
            &selected.column_name,
            &selected.value.0,
            Some((&args.pack_path, &root_result.file_name)),
            true,
        )?;
        if let Some(start) = start.filter(|start| !start.rows.is_empty()) {
            build.queue.push_back(Queued { rows: start.rows, cell: cell_of(selected), parent: 1, is_indirect: true });
        }
    }
    build.refs.insert((args.db_name.clone(), root_column, root_value));
    build.refs.extend(args.existing_refs.iter().map(cell_of));

    while let Some(queued) = build.queue.pop_front() {
        build.expand(queued)?;
    }

    let mut known = build.refs.clone();
    for direct in build.unique_direct_nodes(1) {
        let selected = build.nodes[direct].key();
        for found in indirect_references(build.lookups, &selected, &known)? {
            let candidate = Node {
                name: found.name.0,
                table: found.table_name,
                column: found.column_name,
                value: found.value.0,
                indirect: Some(true),
                children: Vec::new(),
            };
            let key = candidate.key();
            if build.add_unique(direct, candidate) {
                known.insert(key);
            }
        }
    }
    Ok(Some(build.flatten(0)))
}
