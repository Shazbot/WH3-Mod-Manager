//! Tests of the DB Clone tree commands over small synthetic packs and schemas in temp dirs. Every expected list is the
//! flat pre-order output, compared whole (names, order, absent flags, parents).
//!
//! Private-use characters stand for lone surrogates: U+E000 is the unit 0xD800 and U+E001 is 0xDC00 (a JSON text
//! cannot be built from a Rust `String` with a lone surrogate).
use std::collections::HashMap;

use serde_json::{json, Value};
use whmm_core::db::FieldType;

use super::execute_tests::{def, entry, fld, index_arg, index_bytes, table};
use super::output::encode_cell_text;
use super::tree::*;
use crate::pack_view::JsTextOwned;
use crate::packs::tests::{backend, build_pack, temp_dir};
use crate::Backend;

fn u(text: &str) -> Vec<u16> {
    text.chars().flat_map(|c| match c {
        '\u{E000}' => vec![0xD800],
        '\u{E001}' => vec![0xDC00],
        c => c.encode_utf16(&mut [0; 2]).to_vec(),
    }).collect()
}

fn show(units: &[u16]) -> String {
    char::decode_utf16(units.iter().copied()).map(|c| match c {
        Ok(c) => c,
        Err(e) if e.unpaired_surrogate() < 0xDC00 => '\u{E000}',
        Err(_) => '\u{E001}',
    }).collect()
}

fn s16(text: &str) -> Vec<u8> {
    encode_cell_text(&FieldType::from_name("StringU16"), &u(text)).unwrap()
}

type Fields<'a> = &'a [(&'a str, Option<(&'a str, &'a str)>)];
type Rows<'a> = &'a [&'a [&'a str]];
type Files<'a> = &'a [(&'a str, &'a str, Rows<'a>)];

fn pack_bytes(files: Files) -> Vec<u8> {
    let entries: Vec<_> = files.iter().map(|(table_name, sub, rows)| {
        let rows: Vec<Vec<Vec<u8>>> = rows.iter().map(|row| row.iter().map(|cell| s16(cell)).collect()).collect();
        entry(&format!("db\\{table_name}\\{sub}"), table(&rows))
    }).collect();
    build_pack(&entries)
}

struct W {
    dir: std::path::PathBuf,
    data: String,
    schema: String,
    pack: String,
    b: Backend,
}

impl W {
    fn path(&self, name: &str) -> String {
        self.dir.join(name).to_string_lossy().into_owned()
    }
}

/// The tables in the order given (the order of the schema file, which decides the order of the reference lists);
/// every field is a `StringU16`, a reference is `(table without _tables, column)`.
fn world(tag: &str, tables: &[(&str, Fields)], mod_files: Files, db_files: Files) -> W {
    let dir = temp_dir(&format!("tree-{tag}"));
    let data = dir.join("data");
    std::fs::create_dir_all(&data).unwrap();
    let definitions: Vec<String> = tables.iter().map(|(name, fields)| {
        let fields = fields.iter().map(|(field, reference)| fld(field, "StringU16", false, *reference)).collect();
        format!("{}:{}", Value::String(name.to_string()), def(fields, &[], None))
    }).collect();
    let schema = dir.join("schema_wh3.json.zst");
    let text = format!("{{\"definitions\":{{{}}}}}", definitions.join(","));
    std::fs::write(&schema, whmm_core::zstd_codec::compress(text.as_bytes(), 3).unwrap()).unwrap();
    std::fs::write(data.join("db.pack"), pack_bytes(db_files)).unwrap();
    let pack = dir.join("mod.pack");
    std::fs::write(&pack, pack_bytes(mod_files)).unwrap();
    W {
        data: data.to_string_lossy().into_owned(),
        schema: schema.to_string_lossy().into_owned(),
        pack: pack.to_string_lossy().into_owned(),
        dir,
        b: backend(),
    }
}

#[derive(Debug, PartialEq, Clone)]
struct Out {
    name: String,
    table: String,
    column: String,
    value: String,
    indirect: Option<bool>,
    parent: Option<u32>,
}

fn out(nodes: &[DbCloneTreeWireNode]) -> Vec<Out> {
    nodes.iter().map(|node| Out {
        name: show(&node.name.0),
        table: node.table_name.clone(),
        column: node.column_name.clone(),
        value: show(&node.value.0),
        indirect: node.is_indirect_ref,
        parent: node.parent,
    }).collect()
}

fn o(parent: u32, table: &str, column: &str, value: &str) -> Out {
    Out { name: format!("{table} {column} : {value}"), table: table.into(), column: column.into(), value: value.into(), indirect: None, parent: Some(parent) }
}

/// An indirect node.
fn oi(parent: u32, table: &str, column: &str, value: &str) -> Out {
    Out { indirect: Some(true), ..o(parent, table, column, value) }
}

/// An indirect node of the indirect-references command (it has no parent).
fn oi_free(table: &str, column: &str, value: &str) -> Out {
    Out { parent: None, ..oi(0, table, column, value) }
}

/// The wrapper node above the root: named after the root column, no table, column or value.
fn wrap(column: &str) -> Out {
    Out { name: column.into(), table: String::new(), column: String::new(), value: String::new(), indirect: None, parent: None }
}

/// The inputs of a tree call; `tree` and `refs` are the cells of `existingTree` / `existingRefs`.
struct Q {
    db: &'static str,
    subname: Option<&'static str>,
    row: i32,
    col: i32,
    refs: Vec<[&'static str; 3]>,
    sel: Vec<[&'static str; 3]>,
    tree: Vec<Value>,
}

fn q(db: &'static str, row: i32, col: i32) -> Q {
    Q { db, subname: None, row, col, refs: vec![], sel: vec![], tree: vec![] }
}

fn cell_json(cell: &[&str; 3]) -> Value {
    json!({"tableName": cell[0], "columnName": cell[1], "value": cell[2]})
}

fn tree_node(name: &str, table: &str, parent: Option<u32>) -> Value {
    json!({"name": name, "tableName": table, "columnName": "key", "value": "", "parent": parent})
}

/// A JSON text for `args`, with the private-use stand-ins written as surrogate escapes.
fn text(args: &Value) -> String {
    args.to_string().replace('\u{E000}', "\\ud800").replace('\u{E001}', "\\udc00")
}

fn tree_args(w: &W, q: &Q) -> Value {
    json!({
        "packPath": w.pack, "game": "wh3", "schemaPath": w.schema, "dataFolder": w.data, "dbPackName": "db.pack",
        "vanillaPackIndex": null, "dbName": q.db, "dbSubname": q.subname, "row": q.row, "col": q.col,
        "existingRefs": q.refs.iter().map(cell_json).collect::<Vec<_>>(),
        "selectedNodes": q.sel.iter().map(cell_json).collect::<Vec<_>>(),
        "existingTree": q.tree,
    })
}

fn run_args(w: &W, args: &Value) -> Result<Option<Vec<DbCloneTreeWireNode>>, crate::CommandError> {
    let args: DbCloneTreeArgs = serde_json::from_str(&text(args)).unwrap();
    build_tree(&w.b.shared, &args)
}

fn tree(w: &W, q: &Q) -> Option<Vec<Out>> {
    run_args(w, &tree_args(w, q)).unwrap().map(|nodes| out(&nodes))
}

fn indirect_args(w: &W, selected: [&str; 3], refs: &[[&str; 3]]) -> Value {
    json!({
        "packPath": w.pack, "game": "wh3", "schemaPath": w.schema, "dataFolder": w.data, "dbPackName": "db.pack",
        "vanillaPackIndex": null, "selectedNode": cell_json(&selected), "existingRefs": refs.iter().map(cell_json).collect::<Vec<_>>(),
    })
}

fn run_indirect(w: &W, args: &Value) -> Result<Vec<DbCloneTreeWireNode>, crate::CommandError> {
    let args: DbCloneIndirectRefsArgs = serde_json::from_str(&text(args)).unwrap();
    build_indirect_refs(&w.b.shared, &args)
}

fn indirect(w: &W, selected: [&str; 3], refs: &[[&str; 3]]) -> Vec<Out> {
    out(&run_indirect(w, &indirect_args(w, selected, refs)).unwrap())
}

const KEY: Option<(&str, &str)> = None;

/// a -> b, c; b -> d; c -> d; e -> a: the common graph.
fn w1_tables() -> Vec<(&'static str, Fields<'static>)> {
    vec![
        ("a_tables", &[("key", KEY), ("b", Some(("b", "key"))), ("c", Some(("c", "key")))]),
        ("b_tables", &[("key", KEY), ("d", Some(("d", "key")))]),
        ("c_tables", &[("key", KEY), ("d", Some(("d", "key")))]),
        ("d_tables", &[("key", KEY)]),
        ("e_tables", &[("key", KEY), ("a_ref", Some(("a", "key")))]),
    ]
}

fn simple_world(tag: &str) -> W {
    world(tag, &w1_tables(), &[
        ("a_tables", "data__", &[&["a1", "b1", "c1"]]),
        ("b_tables", "data__", &[&["b1", "d1"]]),
        ("c_tables", "data__", &[&["c1", "d1"]]),
        ("d_tables", "data__", &[&["d1"]]),
        ("e_tables", "data__", &[&["e1", "a1"]]),
    ], &[])
}

/// A world with a row `a3` whose key equals the referenced value `b1`, so a selection of `b_tables.key = b1` can start
/// in `a_tables`.
fn selection_world(tag: &str) -> W {
    world(tag, &w1_tables(), &[
        ("a_tables", "data__", &[&["a1", "b1", "c1"], &["a2", "b1", "c2"], &["b1", "b9", "c1"]]),
        ("b_tables", "data__", &[&["b1", "d1"]]),
        ("c_tables", "data__", &[&["c1", "d1"], &["c2", "d2"]]),
        ("d_tables", "data__", &[&["d1"], &["d2"]]),
        ("e_tables", "data__", &[&["e1", "a1"], &["e2", "a2"]]),
    ], &[])
}

const SEL: [&str; 3] = ["b_tables", "key", "b1"];

#[test]
fn direct_tree_is_first_in_first_out_and_final_phase_adds_indirect_nodes() {
    let w = simple_world("fifo");
    // a1 queues b1 then c1; b1 is expanded first, so d1 hangs under b1 (a LIFO queue would put it under c1).
    assert_eq!(tree(&w, &q("a_tables", 0, 0)), Some(vec![
        wrap("key"),
        o(0, "a_tables", "key", "a1"),
        o(1, "b_tables", "key", "b1"),
        o(2, "d_tables", "key", "d1"),
        o(1, "c_tables", "key", "c1"),
        // e1 references a1; e_tables has no referenced column, so the node is the referencing column.
        oi(1, "e_tables", "a_ref", "a1"),
    ]));
}

#[test]
fn root_can_be_any_column_and_its_first_pass_follows_its_own_column() {
    let w = simple_world("rootcol");
    // Column 1 (`b`) is the root cell: wrapper and root are named after it.
    let tree = tree(&w, &q("a_tables", 0, 1)).unwrap();
    assert_eq!(tree[0], wrap("b"));
    assert_eq!(tree[1], o(0, "a_tables", "b", "b1"));
    assert_eq!(&tree[2..4], &[o(1, "b_tables", "key", "b1"), o(2, "d_tables", "key", "d1")]);
}

#[test]
fn same_column_is_skipped_below_the_root_but_not_in_the_roots_first_pass() {
    let w = world("samecol", &[
        ("a_tables", &[("key", KEY), ("b", Some(("b", "key")))]),
        ("b_tables", &[("key", Some(("d", "key")))]),
        ("d_tables", &[("key", KEY)]),
    ], &[
        ("a_tables", "data__", &[&["a1", "b1"]]),
        ("b_tables", "data__", &[&["b1"]]),
        ("d_tables", "data__", &[&["b1"]]),
    ], &[]);
    // b1's own key cell references d_tables.key, but a node's own column is not followed.
    assert_eq!(tree(&w, &q("a_tables", 0, 0)), Some(vec![
        wrap("key"), o(0, "a_tables", "key", "a1"), o(1, "b_tables", "key", "b1"), oi(2, "a_tables", "b", "b1"),
    ]));
    // As the root, the same cell is followed (no skip in the first pass).
    assert_eq!(tree(&w, &q("b_tables", 0, 0)), Some(vec![
        wrap("key"),
        o(0, "b_tables", "key", "b1"),
        o(1, "d_tables", "key", "b1"),
        oi(1, "a_tables", "b", "b1"),
    ]));
}

#[test]
fn the_four_root_and_start_combinations() {
    let w = selection_world("combos");
    let mut selected = q("a_tables", 2, 0);
    selected.sel = vec![SEL];
    // Direct root (a3, named after its key `b1`) with a selection: the root's first pass is skipped, the start row is
    // the first `a_tables.key = b1` row and the indirect expansion remaps `a_tables.b = b1` to a1 (`a_tables.key`).
    let expected = vec![
        wrap("key"),
        o(0, "a_tables", "key", "b1"),
        o(1, "a_tables", "key", "a1"),
        o(2, "b_tables", "key", "b1"),
        o(3, "d_tables", "key", "d1"),
        oi(3, "a_tables", "key", "a2"),
        o(2, "c_tables", "key", "c1"),
        oi(2, "e_tables", "a_ref", "a1"),
    ];
    assert_eq!(tree(&w, &selected), Some(expected.clone()));
    // Key mode (either coordinate below zero) finds the same root through the selected value.
    for (row, col) in [(-1, -1), (-1, 0), (0, -1)] {
        let mut key_mode = q("a_tables", row, col);
        key_mode.sel = vec![SEL];
        assert_eq!(tree(&w, &key_mode), Some(expected.clone()), "row {row} col {col}");
    }
    // Key mode without a selection looks up the empty string.
    assert_eq!(tree(&w, &q("a_tables", -1, -1)), None);
    // Direct root a1 with the selection: a1's own ref was recorded before the queue ran, so the remap to a1 is skipped
    // and only the final phase adds a node.
    let mut root_a1 = q("a_tables", 0, 0);
    root_a1.sel = vec![SEL];
    assert_eq!(tree(&w, &root_a1), Some(vec![wrap("key"), o(0, "a_tables", "key", "a1"), oi(1, "e_tables", "a_ref", "a1")]));
}

#[test]
fn an_indirect_start_without_referenced_columns_adds_a_node_that_is_not_flagged_and_not_queued() {
    let w = selection_world("indirectflag");
    let mut query = q("a_tables", -1, -1);
    query.sel = vec![["a_tables", "key", "a2"]];
    // e_tables has no referenced column: the e2 row becomes a node itself (no isIndirectRef) and is not expanded.
    assert_eq!(tree(&w, &query), Some(vec![wrap("key"), o(0, "a_tables", "key", "a2"), o(1, "e_tables", "a_ref", "a2")]));
}

fn empty_key_world(tag: &str, t_row: &[&str; 3]) -> W {
    world(tag, &[
        ("s_tables", &[("key", KEY)]),
        ("t_tables", &[("k1", KEY), ("k2", KEY), ("rs", Some(("s", "key")))]),
        ("u_tables", &[("uk", KEY), ("ru", Some(("s", "key")))]),
        ("w_tables", &[("wk1", Some(("t", "k1"))), ("wk2", Some(("t", "k2"))), ("wu", Some(("u", "uk")))]),
    ], &[
        ("s_tables", "data__", &[&["sv"]]),
        ("t_tables", "data__", &[t_row]),
        ("u_tables", "data__", &[&["u1", "sv"]]),
    ], &[])
}

#[test]
fn an_empty_key_cell_ends_only_that_reference_lookup() {
    let mut query = q("s_tables", 0, 0);
    query.sel = vec![["s_tables", "key", "sv"]];
    // k1 is added, k2 is empty and ends the T lookup; the next reference (U) still runs.
    let w = empty_key_world("emptykey", &["t1k1", "", "sv"]);
    assert_eq!(tree(&w, &query), Some(vec![
        wrap("key"),
        o(0, "s_tables", "key", "sv"),
        o(1, "t_tables", "k1", "t1k1"),
        o(1, "u_tables", "uk", "u1"),
        // the final phase finds the empty k2 value of the T row (reverse lookups do not skip empty values)
        oi(1, "t_tables", "k2", ""),
    ]));
    // An empty first key ends the lookup before the non-empty second one is looked at.
    let w = empty_key_world("emptykey2", &["", "t1k2", "sv"]);
    let result = tree(&w, &query).unwrap();
    assert_eq!(&result[..3], &[wrap("key"), o(0, "s_tables", "key", "sv"), o(1, "u_tables", "uk", "u1")]);
    assert!(!result.contains(&o(1, "t_tables", "k2", "t1k2")));
    // A reference already used continues with the next column.
    let w = empty_key_world("emptykey3", &["t1k1", "t1k2", "sv"]);
    query.refs = vec![["t_tables", "k1", "t1k1"]];
    let result = tree(&w, &query).unwrap();
    assert!(result.contains(&o(1, "t_tables", "k2", "t1k2")));
    assert!(!result.contains(&o(1, "t_tables", "k1", "t1k1")));
}

fn remap_tables() -> Vec<(&'static str, Fields<'static>)> {
    vec![
        ("s_tables", &[("key", KEY)]),
        ("t_tables", &[("k", KEY), ("z", Some(("z", "key"))), ("r", Some(("s", "key"))), ("r2", Some(("s", "key")))]),
        ("w_tables", &[("wk", Some(("t", "k")))]),
        ("z_tables", &[("key", KEY)]),
    ]
}

#[test]
fn a_remap_is_pinned_to_the_winning_file_and_to_the_winning_pack() {
    let mut query = q("s_tables", 0, 0);
    query.sel = vec![["s_tables", "key", "sv"]];
    // File competition: data__a also has k = x but does not match `r`; the remap must stay on data__b.
    let w = world("pinfile", &remap_tables(), &[
        ("s_tables", "data__", &[&["sv"]]),
        ("t_tables", "data__a", &[&["x", "za", "other", "other"]]),
        ("t_tables", "data__b", &[&["x", "zb", "sv", "other"]]),
        ("z_tables", "data__", &[&["za"], &["zb"]]),
    ], &[]);
    let result = tree(&w, &query).unwrap();
    assert!(result.contains(&o(2, "z_tables", "key", "zb")), "{result:?}");
    assert!(!result.iter().any(|node| node.value == "za"), "{result:?}");
    // Pack competition: the mod pack has k = x too, but db.pack wins `r`, so the remap stays in db.pack.
    let w = world("pinpack", &remap_tables(), &[
        ("s_tables", "data__", &[&["sv"]]),
        ("t_tables", "data__", &[&["x", "zm", "other", "other"]]),
        ("z_tables", "data__", &[&["zm"], &["zv"]]),
    ], &[("t_tables", "data__", &[&["x", "zv", "sv", "other"]])]);
    let result = tree(&w, &query).unwrap();
    assert!(result.contains(&o(2, "z_tables", "key", "zv")), "{result:?}");
    assert!(!result.iter().any(|node| node.value == "zm"), "{result:?}");
}

#[test]
fn a_remap_that_finds_nothing_still_counts_as_used() {
    // T has two columns named `k`. The remap reads the first (x), but a lookup compares the last (q), so the first
    // remap finds nothing. The second reference (r2, in data__b, last k = x) would find a row if the first remap had
    // not been recorded, and the final phase would report (t, k, x) as an indirect node.
    let tables: Vec<(&str, Fields)> = vec![
        ("s_tables", &[("key", KEY)]),
        ("t_tables", &[("k", KEY), ("k", KEY), ("r", Some(("s", "key"))), ("r2", Some(("s", "key")))]),
        ("w_tables", &[("wk", Some(("t", "k")))]),
    ];
    let w = world("remapnothing", &tables, &[
        ("s_tables", "data__", &[&["sv"]]),
        ("t_tables", "data__a", &[&["x", "q", "sv", "no"]]),
        ("t_tables", "data__b", &[&["x", "x", "no", "sv"]]),
    ], &[]);
    let mut query = q("s_tables", 0, 0);
    query.sel = vec![["s_tables", "key", "sv"]];
    assert_eq!(tree(&w, &query), Some(vec![
        wrap("key"),
        o(0, "s_tables", "key", "sv"),
        // only the reverse lookup of `r` reports a value: the last k of its row
        oi(1, "t_tables", "k", "q"),
    ]));
}

#[test]
fn duplicate_rows_and_duplicate_references_repeat_work_in_order() {
    let w = world("duprows", &[
        ("a_tables", &[("key", KEY), ("x", Some(("x", "key")))]),
        ("x_tables", &[("key", KEY), ("z", Some(("z", "key"))), ("z2", Some(("z", "key")))]),
        ("z_tables", &[("key", KEY)]),
    ], &[
        ("a_tables", "data__", &[&["a1", "x1"]]),
        // the lookup returns both rows; the second row's z2 repeats z1 of the first row
        ("x_tables", "data__", &[&["x1", "z1", "z1"], &["x1", "z2", "z1"]]),
        ("z_tables", "data__", &[&["z1"], &["z2"]]),
    ], &[]);
    let result = tree(&w, &q("a_tables", 0, 0)).unwrap();
    assert_eq!(&result[..5], &[
        wrap("key"),
        o(0, "a_tables", "key", "a1"),
        o(1, "x_tables", "key", "x1"),
        o(2, "z_tables", "key", "z1"),
        o(2, "z_tables", "key", "z2"),
    ]);
}

#[test]
fn cycles_and_self_references_add_nothing_twice() {
    let w = world("cycles", &[("c_tables", &[("key", KEY), ("next", Some(("c", "key")))])], &[
        ("c_tables", "data__", &[&["c1", "c2"], &["c2", "c1"], &["c3", "c3"]]),
    ], &[]);
    assert_eq!(tree(&w, &q("c_tables", 0, 0)), Some(vec![wrap("key"), o(0, "c_tables", "key", "c1"), o(1, "c_tables", "key", "c2")]));
    assert_eq!(tree(&w, &q("c_tables", 2, 0)), Some(vec![wrap("key"), o(0, "c_tables", "key", "c3")]));
}

#[test]
fn nodes_with_the_same_name_but_different_keys_are_both_kept() {
    // (t, x, "y : z") and (t, "x : y", "z") are both named "t_tables x : y : z".
    let tables: Vec<(&str, Fields)> = vec![
        ("a_tables", &[("key", KEY), ("p", Some(("t", "x"))), ("q", Some(("t", "x : y")))]),
        ("t_tables", &[("x", KEY), ("x : y", KEY)]),
    ];
    let w = world("collide", &tables, &[
        ("a_tables", "data__", &[&["a1", "y : z", "z"]]),
        ("t_tables", "data__", &[&["y : z", "z"]]),
    ], &[]);
    let result = tree(&w, &q("a_tables", 0, 0)).unwrap();
    let direct: Vec<_> = result.iter().filter(|node| node.table == "t_tables" && node.indirect.is_none()).collect();
    assert_eq!(direct.len(), 2);
    assert_eq!((direct[0].column.as_str(), direct[1].column.as_str()), ("x", "x : y"));
    assert_eq!(direct[0].name, direct[1].name);
    assert_eq!(direct[0].parent, Some(1));
    assert_eq!(direct[1].parent, Some(1));
}

fn ignored_world(tag: &str) -> W {
    world(tag, &[
        ("a_tables", &[("key", KEY), ("sp", Some(("start_pos_x", "key"))), ("al", Some(("allied_recruitment_core_units", "key")))]),
        ("start_pos_x_tables", &[("key", KEY), ("a_ref", Some(("a", "key")))]),
        ("allied_recruitment_core_units_tables", &[("key", KEY)]),
    ], &[
        ("a_tables", "data__", &[&["a1", "s1", "al1"]]),
        ("start_pos_x_tables", "data__", &[&["s1", "a1"]]),
        ("allied_recruitment_core_units_tables", "data__", &[&["al1"]]),
    ], &[])
}

#[test]
fn ignored_tables_are_skipped_everywhere() {
    let w = ignored_world("ignored");
    // Root first pass: the references to both ignored tables are skipped; the final phase skips the ignored
    // referencing table (start_pos_x.a_ref).
    assert_eq!(tree(&w, &q("a_tables", 0, 0)), Some(vec![wrap("key"), o(0, "a_tables", "key", "a1")]));
    // The selected root table itself.
    assert_eq!(tree(&w, &q("start_pos_x_tables", 0, 0)), None);
    assert_eq!(tree(&w, &q("allied_recruitment_core_units_tables", 0, 0)), None);
    // An ignored table of the selection: the queued entry is dropped when it is expanded.
    let mut query = q("a_tables", 0, 0);
    query.sel = vec![["start_pos_x_tables", "key", "a1"]];
    assert_eq!(tree(&w, &query), Some(vec![wrap("key"), o(0, "a_tables", "key", "a1")]));
    // Indirect expansion over a reference whose table is ignored.
    query.sel = vec![["a_tables", "key", "a1"]];
    assert_eq!(tree(&w, &query), Some(vec![wrap("key"), o(0, "a_tables", "key", "a1")]));
    // The indirect command.
    assert_eq!(indirect(&w, ["start_pos_x_tables", "key", "s1"], &[]), vec![]);
    assert_eq!(indirect(&w, ["a_tables", "key", "a1"], &[]), vec![]);
}

#[test]
fn early_exits_come_in_the_order_of_the_typescript() {
    let w = simple_world("exits");
    // An ignored table exits before the schema is read; any other table needs it.
    let mut args = tree_args(&w, &q("start_pos_x_tables", 0, 0));
    args["schemaPath"] = json!(w.path("missing-schema.zst"));
    assert!(run_args(&w, &args).unwrap().is_none());
    args["dbName"] = json!("a_tables");
    assert!(run_args(&w, &args).is_err());
    // A missing data folder (null or empty) exits before the table is looked up.
    for folder in [json!(null), json!("")] {
        let mut args = tree_args(&w, &q("a_tables", 0, 0));
        args["dataFolder"] = folder;
        assert!(run_args(&w, &args).unwrap().is_none());
    }
    assert_eq!(tree(&w, &q("not_a_table_tables", 0, 0)), None);
    // No root row, no cell at the column, a subname that does not exist, or a selected pack that is missing.
    assert_eq!(tree(&w, &q("a_tables", 5, 0)), None);
    assert_eq!(tree(&w, &q("a_tables", 0, 9)), None);
    let mut subname = q("a_tables", 0, 0);
    subname.subname = Some("data__nope");
    assert_eq!(tree(&w, &subname), None);
    subname.subname = Some("data__");
    assert!(tree(&w, &subname).is_some());
    let mut args = tree_args(&w, &q("a_tables", 0, 0));
    args["packPath"] = json!(w.path("absent.pack"));
    assert!(run_args(&w, &args).unwrap().is_none());
    // The root is searched in the selected pack only: a row that exists only in db.pack gives nothing.
    let w = world("rootonly", &w1_tables(), &[("a_tables", "data__", &[&["a1", "b1", "c1"]])], &[("b_tables", "data__", &[&["b1", "d1"]])]);
    assert_eq!(tree(&w, &q("b_tables", 0, 0)), None);
}

#[test]
fn vanilla_lookups_fall_back_to_the_db_pack_or_follow_the_index() {
    let db_files: Files = &[("b_tables", "data__", &[&["b1", "d1"]]), ("d_tables", "data__", &[&["d1"]])];
    let w = world("fallback", &w1_tables(), &[("a_tables", "data__", &[&["a1", "b1", "c1"]])], db_files);
    let result = tree(&w, &q("a_tables", 0, 0)).unwrap();
    assert_eq!(&result[..4], &[wrap("key"), o(0, "a_tables", "key", "a1"), o(1, "b_tables", "key", "b1"), o(2, "d_tables", "key", "d1")]);
    // With an index that routes b and d to extra.pack only, db.pack is not consulted for them.
    std::fs::write(w.dir.join("data").join("extra.pack"), pack_bytes(&[("b_tables", "data__", &[&["b1", "dx"]]), ("d_tables", "data__", &[&["dx"]])])).unwrap();
    let index = w.path("index.bin");
    std::fs::write(&index, index_bytes(&[("db\\b_tables\\data__", 0), ("db\\d_tables\\data__", 0)], &["extra.pack", "db.pack"])).unwrap();
    let mut args = tree_args(&w, &q("a_tables", 0, 0));
    args["vanillaPackIndex"] = index_arg(&index);
    let routed = out(&run_args(&w, &args).unwrap().unwrap());
    assert_eq!(&routed[..4], &[wrap("key"), o(0, "a_tables", "key", "a1"), o(1, "b_tables", "key", "b1"), o(2, "d_tables", "key", "dx")]);
}

/// The routing world of `vanilla_lookups_fall_back_to_the_db_pack_or_follow_the_index`: with the index, b and d are read
/// from extra.pack (d1 becomes dx); without a confirmed index from db.pack.
fn routing_world(tag: &str) -> (W, String) {
    let db_files: Files = &[("b_tables", "data__", &[&["b1", "d1"]]), ("d_tables", "data__", &[&["d1"]])];
    let w = world(tag, &w1_tables(), &[("a_tables", "data__", &[&["a1", "b1", "c1"]])], db_files);
    std::fs::write(w.dir.join("data").join("extra.pack"), pack_bytes(&[("b_tables", "data__", &[&["b1", "dx"]]), ("d_tables", "data__", &[&["dx"]])])).unwrap();
    let index = crate::index_test_support::write_index(
        &w.dir,
        "index.bin",
        &[("db\\b_tables\\data__", 0), ("db\\d_tables\\data__", 0)],
        &["extra.pack", "db.pack"],
        1,
    );
    (w, index)
}

/// Every way an index is not usable gives the db pack for the WHOLE command (tree and indirect refs), and the
/// confirmed index the routed packs: right, wrong identity, no path, missing file, none possible.
#[test]
fn an_index_that_is_not_confirmed_routes_every_table_to_the_db_pack() {
    use crate::index_test_support::index_arg as arg;
    let (w, index) = routing_world("routing-matrix");
    let missing = w.dir.join("none.bin").to_string_lossy().into_owned();
    let tree_with = |arg: Value| {
        let mut args = tree_args(&w, &q("a_tables", 0, 0));
        args["vanillaPackIndex"] = arg;
        out(&run_args(&w, &args).unwrap().unwrap())
    };
    let indirect_with = |arg: Value| {
        let mut args = indirect_args(&w, ["d_tables", "key", "dx"], &[]);
        args["vanillaPackIndex"] = arg;
        out(&run_indirect(&w, &args).unwrap())
    };
    let (routed_tree, fallback_tree) = (tree_with(arg(Some(&index), 1)), tree_with(Value::Null));
    let (routed_refs, fallback_refs) = (indirect_with(arg(Some(&index), 1)), indirect_with(Value::Null));
    assert_eq!(routed_tree[3], o(2, "d_tables", "key", "dx"));
    assert_eq!(fallback_tree[3], o(2, "d_tables", "key", "d1"));
    assert!(!routed_refs.is_empty() && fallback_refs.is_empty(), "{routed_refs:?}");
    for unusable in [arg(Some(&index), 2), arg(None, 1), arg(Some(&missing), 1)] {
        assert_eq!(tree_with(unusable.clone()), fallback_tree, "{unusable}");
        assert_eq!(indirect_with(unusable.clone()), fallback_refs, "{unusable}");
    }
}

/// The index is resolved once per command: a file replaced after that first lookup (here by one of another identity)
/// changes nothing for the tables that follow, so one command never mixes the index and the fallback.
#[test]
fn a_file_replaced_in_the_middle_of_a_command_does_not_mix_the_index_and_the_fallback() {
    use crate::index_test_support::{index_arg as arg, write_index};
    let (w, index) = routing_world("routing-replaced");
    let hook = |dir: std::path::PathBuf| -> crate::vanilla_pack_cache::ResolveHook {
        Box::new(move || {
            write_index(&dir, "index.bin", &[("db\\b_tables\\data__", 0), ("db\\d_tables\\data__", 0)], &["extra.pack", "db.pack"], 2);
        })
    };
    crate::vanilla_pack_cache::AFTER_RESOLVE.lock().unwrap().push((index.clone(), hook(w.dir.clone())));
    let mut args = tree_args(&w, &q("a_tables", 0, 0));
    args["vanillaPackIndex"] = arg(Some(&index), 1);
    let tree_result = out(&run_args(&w, &args).unwrap().unwrap());
    crate::vanilla_pack_cache::AFTER_RESOLVE.lock().unwrap().retain(|(path, _)| *path != index);
    assert_eq!(tree_result[2], o(1, "b_tables", "key", "b1"));
    assert_eq!(tree_result[3], o(2, "d_tables", "key", "dx"), "b and d were both routed by the index of the first lookup");
}

/// The same for indirect refs: one command routes two tables (b and c both refer to d), both through the index of the
/// first lookup, whatever happens to the file after it.
#[test]
fn a_file_replaced_in_the_middle_of_indirect_refs_does_not_mix_the_index_and_the_fallback() {
    use crate::index_test_support::{index_arg as arg, write_index};
    let (w, _) = routing_world("routing-replaced-indirect");
    std::fs::write(
        w.dir.join("data").join("extra.pack"),
        pack_bytes(&[("b_tables", "data__", &[&["b1", "dx"]]), ("c_tables", "data__", &[&["c1", "dx"]]), ("d_tables", "data__", &[&["dx"]])]),
    )
    .unwrap();
    let entries: &[(&str, u16)] = &[("db\\b_tables\\data__", 0), ("db\\c_tables\\data__", 0), ("db\\d_tables\\data__", 0)];
    let names = ["extra.pack", "db.pack"];
    let index = write_index(&w.dir, "index.bin", entries, &names, 1);
    let ask = || {
        let mut args = indirect_args(&w, ["d_tables", "key", "dx"], &[]);
        args["vanillaPackIndex"] = arg(Some(&index), 1);
        out(&run_indirect(&w, &args).unwrap())
    };
    let confirmed = ask();
    let tables: std::collections::BTreeSet<&str> = confirmed.iter().map(|node| node.table.as_str()).collect();
    assert!(tables.contains("b_tables") && tables.contains("c_tables"), "two tables were routed: {confirmed:?}");

    let dir = w.dir.clone();
    crate::vanilla_pack_cache::AFTER_RESOLVE.lock().unwrap().push((
        index.clone(),
        Box::new(move || {
            write_index(&dir, "index.bin", entries, &names, 2);
        }),
    ));
    let replaced = ask();
    crate::vanilla_pack_cache::AFTER_RESOLVE.lock().unwrap().retain(|(path, _)| *path != index);
    assert_eq!(replaced, confirmed, "the tables after the first lookup follow the index of the first lookup");
}

#[test]
fn pack_path_lists_differ_in_how_they_remove_duplicates() {
    let selected = "C:\\mods\\A.pack";
    let vanilla = ["c:/MODS/a.pack".to_string(), "C:\\data\\db.pack".to_string(), "C:\\data\\db.pack".to_string()];
    // Forward: anything that is the selected pack in another spelling goes; vanilla duplicates stay.
    assert_eq!(forward_pack_paths(selected, &vanilla), [selected, "C:\\data\\db.pack", "C:\\data\\db.pack"]);
    // Reverse: only exact duplicates go.
    assert_eq!(reverse_pack_paths(selected, &vanilla), [selected, "c:/MODS/a.pack", "C:\\data\\db.pack"]);
    assert_eq!(forward_pack_paths(selected, &[]), [selected]);
    assert_eq!(reverse_pack_paths(selected, &[selected.to_string()]), [selected]);
}

#[test]
fn existing_tree_decides_which_indirect_references_are_skipped() {
    let w = selection_world("existing");
    let mut query = q("a_tables", 2, 0);
    query.sel = vec![SEL];
    let full = tree(&w, &query).unwrap();
    let skipped = vec![wrap("key"), o(0, "a_tables", "key", "b1")];
    let root_name = "a_tables key : b1";
    // The parent of the node named like the build's parent has the table of the reference (a_tables): skipped.
    query.tree = vec![tree_node("", "", None), tree_node("p", "a_tables", Some(0)), tree_node(root_name, "x_tables", Some(1))];
    assert_eq!(tree(&w, &query), Some(skipped.clone()));
    // A different table: not skipped. A name that is not in the tree: not skipped.
    query.tree = vec![tree_node("", "", None), tree_node("p", "x_tables", Some(0)), tree_node(root_name, "a_tables", Some(1))];
    assert_eq!(tree(&w, &query), Some(full.clone()));
    query.tree = vec![tree_node("", "", None), tree_node("other", "a_tables", Some(0))];
    assert_eq!(tree(&w, &query), Some(full.clone()));
    // The root is its own parent: a root of that name and of the reference's table skips.
    query.tree = vec![tree_node(root_name, "a_tables", None)];
    assert_eq!(tree(&w, &query), Some(skipped.clone()));
    query.tree = vec![tree_node(root_name, "x_tables", None)];
    assert_eq!(tree(&w, &query), Some(full.clone()));
    // The first match in the search order wins (depth first, children in list order), not the first in the list:
    // idx 1 A(x), idx 2 B(a), idx 3 name under B, idx 4 name under A. Depth first reaches idx 4 (under A) first.
    query.tree = vec![
        tree_node("", "", None),
        tree_node("A", "x_tables", Some(0)),
        tree_node("B", "a_tables", Some(0)),
        tree_node(root_name, "t", Some(2)),
        tree_node(root_name, "t", Some(1)),
    ];
    assert_eq!(tree(&w, &query), Some(full.clone()));
    // ...and with the parents swapped the depth-first first match is under the a_tables parent.
    query.tree[1] = tree_node("A", "a_tables", Some(0));
    query.tree[2] = tree_node("B", "x_tables", Some(0));
    assert_eq!(tree(&w, &query), Some(skipped));
    // Only the indirect expansion reads it: the direct build of the same root ignores it.
    let direct_w = simple_world("existing-direct");
    let mut direct = q("a_tables", 0, 0);
    let without = tree(&direct_w, &direct);
    direct.tree = vec![tree_node("a_tables key : a1", "b_tables", None)];
    assert_eq!(tree(&direct_w, &direct), without);
}

#[test]
fn existing_tree_must_be_a_valid_pre_order_list() {
    let w = simple_world("existing-invalid");
    for bad in [
        vec![tree_node("r", "", Some(0))],
        vec![tree_node("r", "", None), tree_node("a", "", None)],
        vec![tree_node("r", "", None), tree_node("a", "", Some(1))],
    ] {
        let mut query = q("a_tables", 0, 0);
        query.tree = bad;
        assert!(run_args(&w, &tree_args(&w, &query)).is_err());
    }
}

#[test]
fn existing_refs_filter_the_final_phase_but_not_direct_nodes() {
    let w = selection_world("existingrefs");
    let mut query = q("a_tables", 2, 0);
    query.sel = vec![SEL];
    query.refs = vec![["a_tables", "key", "a2"], ["c_tables", "key", "c1"], ["e_tables", "a_ref", "a1"]];
    // a2 and the e node are filtered out of the final phase; c1 is still a direct node.
    assert_eq!(tree(&w, &query), Some(vec![
        wrap("key"),
        o(0, "a_tables", "key", "b1"),
        o(1, "a_tables", "key", "a1"),
        o(2, "b_tables", "key", "b1"),
        o(3, "d_tables", "key", "d1"),
        o(2, "c_tables", "key", "c1"),
    ]));
}

fn reverse_world(tag: &str) -> W {
    world(tag, &[
        ("s_tables", &[("key", KEY)]),
        ("t1_tables", &[("tk", KEY), ("c", Some(("s", "key")))]),
        ("t2_tables", &[("uk", KEY), ("c", Some(("s", "key")))]),
        ("w_tables", &[("a", Some(("t1", "tk"))), ("b", Some(("t2", "uk")))]),
    ], &[
        ("t1_tables", "data__", &[&["m1", "sv"], &["m2", "sv"], &["m1", "sv"], &["no", "other"]]),
        ("t2_tables", "data__", &[&["n1", "sv"]]),
    ], &[("t1_tables", "data__", &[&["v1", "sv"], &["m2", "sv"]])])
}

#[test]
fn indirect_refs_follow_the_schema_order_pack_order_and_existing_refs() {
    let w = reverse_world("indirect");
    // References of s_tables.key: (t1, c) then (t2, c); rows in the mod pack then db.pack; duplicates once.
    assert_eq!(indirect(&w, ["s_tables", "key", "sv"], &[]), vec![
        oi_free("t1_tables", "tk", "m1"), oi_free("t1_tables", "tk", "m2"), oi_free("t1_tables", "tk", "v1"),
        oi_free("t2_tables", "uk", "n1"),
    ]);
    assert_eq!(indirect(&w, ["s_tables", "key", "sv"], &[["t1_tables", "tk", "m2"], ["t2_tables", "uk", "n1"]]), vec![
        oi_free("t1_tables", "tk", "m1"), oi_free("t1_tables", "tk", "v1"),
    ]);
    // No match, an unknown column or table: nothing.
    assert_eq!(indirect(&w, ["s_tables", "key", "nothing"], &[]), vec![]);
    assert_eq!(indirect(&w, ["s_tables", "other", "sv"], &[]), vec![]);
    assert_eq!(indirect(&w, ["zz_tables", "key", "sv"], &[]), vec![]);
    // A missing data folder (null or empty) gives nothing even for a known reference.
    for folder in [json!(null), json!("")] {
        let mut args = indirect_args(&w, ["s_tables", "key", "sv"], &[]);
        args["dataFolder"] = folder;
        assert_eq!(run_indirect(&w, &args).unwrap().len(), 0);
    }
    // Ignored table: nothing, even with an unreadable schema.
    let mut args = indirect_args(&w, ["start_pos_x_tables", "key", "sv"], &[]);
    args["schemaPath"] = json!(w.path("missing.zst"));
    assert_eq!(run_indirect(&w, &args).unwrap().len(), 0);
    args["selectedNode"]["tableName"] = json!("s_tables");
    assert!(run_indirect(&w, &args).is_err());
}

#[test]
fn indirect_refs_drop_a_node_named_like_an_earlier_one() {
    let tables: Vec<(&str, Fields)> = vec![
        ("s_tables", &[("key", KEY)]),
        ("t_tables", &[("r", Some(("s", "key"))), ("x", KEY), ("x : y", KEY)]),
        ("w_tables", &[("p", Some(("t", "x"))), ("q", Some(("t", "x : y")))]),
    ];
    let w = world("indirectnames", &tables, &[("t_tables", "data__", &[&["sv", "y : z", "z"]])], &[]);
    // (t, x, "y : z") and (t, "x : y", "z") are named alike: only the first stays.
    assert_eq!(indirect(&w, ["s_tables", "key", "sv"], &[]), vec![oi_free("t_tables", "x", "y : z")]);
}

#[test]
fn an_indirect_node_is_upgraded_in_place_by_a_direct_candidate() {
    let node = |value: &str, indirect: Option<bool>| Node {
        name: u(value), table: "t".into(), column: "c".into(), value: u(value), indirect, children: vec![],
    };
    let mut nodes = vec![node("root", None), node("other", None)];
    let mut by_key: HashMap<Cell, usize> = HashMap::new();
    by_key.insert(nodes[0].key(), 0);
    // First path: indirect under the root.
    assert!(add_unique(&mut nodes, &mut by_key, 0, node("d", Some(true))));
    // Second path: direct under `other`: not added, upgraded to false, still a child of the root only.
    assert!(!add_unique(&mut nodes, &mut by_key, 1, node("d", None)));
    assert_eq!(nodes[2].indirect, Some(false));
    assert_eq!(nodes[0].children, vec![2]);
    assert!(nodes[1].children.is_empty());
    // An upgraded node is not upgraded again, a direct (unset) node never becomes false, an indirect candidate never upgrades.
    assert!(!add_unique(&mut nodes, &mut by_key, 1, node("d", None)));
    assert_eq!(nodes[2].indirect, Some(false));
    assert!(add_unique(&mut nodes, &mut by_key, 0, node("e", None)));
    assert!(!add_unique(&mut nodes, &mut by_key, 0, node("e", Some(true))));
    assert_eq!(nodes[3].indirect, None);
    assert!(add_unique(&mut nodes, &mut by_key, 0, node("f", Some(true))));
    assert!(!add_unique(&mut nodes, &mut by_key, 0, node("f", Some(true))));
    assert_eq!(nodes[4].indirect, Some(true));
}

#[test]
fn the_absent_flag_stays_absent_on_the_wire() {
    let nodes: Vec<DbCloneTreeWireNode> = serde_json::from_str(r#"[
        {"name":"a","tableName":"t","columnName":"c","value":"v","parent":null},
        {"name":"b","tableName":"t","columnName":"c","value":"v","isIndirectRef":false,"parent":0},
        {"name":"c","tableName":"t","columnName":"c","value":"v","isIndirectRef":true,"parent":0},
        {"name":"d","tableName":"t","columnName":"c","value":"v","isIndirectRef":null}
    ]"#).unwrap();
    assert_eq!(nodes.iter().map(|node| node.is_indirect_ref).collect::<Vec<_>>(), [None, Some(false), Some(true), None]);
    let json = serde_json::to_string(&nodes).unwrap();
    assert_eq!(json.matches("isIndirectRef").count(), 2);
    assert!(json.contains(r#""isIndirectRef":false"#) && json.contains(r#""isIndirectRef":true"#));
    assert!(json.starts_with(r#"[{"name":"a","tableName":"t","columnName":"c","value":"v","parent":null}"#));
}

#[tokio::test]
async fn lone_surrogates_and_non_ascii_values_survive_the_wire() {
    let w = world("units", &[
        ("a_tables", &[("key", KEY), ("b", Some(("b", "key")))]),
        ("b_tables", &[("key", KEY), ("c", Some(("c", "key")))]),
        ("c_tables", &[("key", KEY)]),
    ], &[
        ("a_tables", "data__", &[&["a\u{E000}", "b\u{E000}"], &["\u{E001}x", "b\u{E001}"]]),
        ("b_tables", "data__", &[&["b\u{E000}", "日本ü"], &["b\u{E001}", "日本x"]]),
        ("c_tables", "data__", &[&["日本ü"], &["日本x"]]),
    ], &[]);
    let args = text(&tree_args(&w, &q("a_tables", 0, 0)));
    let reply = w.b.call("db_clone_tree", &args, None).await.unwrap();
    let nodes: Option<Vec<DbCloneTreeWireNode>> = serde_json::from_str(&reply).unwrap();
    let result = out(&nodes.unwrap());
    assert_eq!(&result[..5], &[
        wrap("key"),
        o(0, "a_tables", "key", "a\u{E000}"),
        o(1, "b_tables", "key", "b\u{E000}"),
        o(2, "c_tables", "key", "日本ü"),
        // exact units: the b cell with a lone trail surrogate is another value
        oi(2, "a_tables", "b", "b\u{E000}"),
    ]);
    assert!(reply.contains("a\\ud800") && !reply.contains("\\udc00"));
    let shifted = tree(&w, &q("a_tables", 1, 0)).unwrap();
    assert_eq!(&shifted[..3], &[wrap("key"), o(0, "a_tables", "key", "\u{E001}x"), o(1, "b_tables", "key", "b\u{E001}")]);
    // The indirect command takes the same text.
    assert_eq!(indirect(&w, ["c_tables", "key", "日本ü"], &[]), vec![oi_free("b_tables", "key", "b\u{E000}")]);
}

#[tokio::test]
async fn trees_a_thousand_levels_deep_cross_the_json_wire_in_both_directions() {
    const DEPTH: usize = 1_500;
    let keys: Vec<String> = (0..=DEPTH).map(|i| format!("c{i}")).collect();
    let nexts: Vec<String> = (0..=DEPTH).map(|i| if i == DEPTH { String::new() } else { format!("c{}", i + 1) }).collect();
    let rows: Vec<Vec<&str>> = keys.iter().zip(&nexts).map(|(k, n)| vec![k.as_str(), n.as_str()]).collect();
    let row_refs: Vec<&[&str]> = rows.iter().map(Vec::as_slice).collect();
    let w = world("deep", &[("c_tables", &[("key", KEY), ("next", Some(("c", "key")))])], &[("c_tables", "data__", &row_refs)], &[]);
    let args = text(&tree_args(&w, &q("c_tables", 0, 0)));
    let reply = w.b.call("db_clone_tree", &args, None).await.unwrap();
    let nodes: Vec<DbCloneTreeWireNode> = serde_json::from_str::<Option<Vec<DbCloneTreeWireNode>>>(&reply).unwrap().unwrap();
    // wrapper, root and DEPTH more levels: every node is the child of the one before it.
    assert_eq!(nodes.len(), DEPTH + 2);
    assert!(nodes.iter().enumerate().all(|(i, node)| node.parent == i.checked_sub(1).map(|p| p as u32) && node.is_indirect_ref.is_none()));
    assert_eq!(show(&nodes[DEPTH + 1].value.0), format!("c{DEPTH}"));

    // That list as `existingTree`: the node named like the root (c5) hangs under c4, a c_tables node, so the
    // reference (c_tables.next) is skipped and the final phase reports c4 as an indirect node instead.
    let mut query = q("c_tables", -1, -1);
    query.sel = vec![["c_tables", "key", "c5"]];
    let plain = tree(&w, &query).unwrap();
    assert_eq!(plain, vec![wrap("key"), o(0, "c_tables", "key", "c5"), o(1, "c_tables", "key", "c4"), oi(2, "c_tables", "key", "c3")]);
    let skipped = vec![wrap("key"), o(0, "c_tables", "key", "c5"), oi(1, "c_tables", "key", "c4")];
    let mut args = tree_args(&w, &query);
    args["existingTree"] = serde_json::to_value(&nodes).unwrap();
    assert_eq!(out(&run_args(&w, &args).unwrap().unwrap()), skipped);
    // Only the deepest node has the name: found at depth 1,500 without recursion.
    let mut deep = nodes.clone();
    for (i, node) in deep.iter_mut().enumerate() {
        node.name = JsTextOwned(u(&format!("x{i}")));
    }
    deep[DEPTH].name = JsTextOwned(u("c_tables key : c5"));
    args["existingTree"] = serde_json::to_value(&deep).unwrap();
    assert_eq!(out(&run_args(&w, &args).unwrap().unwrap()), skipped);
    // The same through the command and its JSON text.
    let reply = w.b.call("db_clone_tree", &text(&args), None).await.unwrap();
    let nodes: Vec<DbCloneTreeWireNode> = serde_json::from_str::<Option<Vec<DbCloneTreeWireNode>>>(&reply).unwrap().unwrap();
    assert_eq!(out(&nodes), skipped);
}

// -- Coverage that the retired `db_clone_reverse_refs` / `db_clone_forward_rows` command tests used to give. --------

#[tokio::test]
async fn staged_viewer_edits_do_not_change_the_reverse_lookups() {
    let w = reverse_world("staged");
    let before = indirect(&w, ["s_tables", "key", "sv"], &[]);
    let stage = json!({"path": w.pack, "game": "wh3", "operations": [{"kind": "delete", "name": "db\\t1_tables\\data__"}]});
    w.b.call("pack_stage", &stage.to_string(), None).await.unwrap();
    assert_eq!(indirect(&w, ["s_tables", "key", "sv"], &[]), before);
    assert_eq!(tree(&w, &q("t1_tables", 0, 0)).unwrap()[1], o(0, "t1_tables", "tk", "m1"));
}

#[test]
fn a_replaced_pack_and_a_replaced_schema_are_read_again() {
    let w = reverse_world("reopen");
    let first = indirect(&w, ["s_tables", "key", "sv"], &[]);
    assert_eq!(first.len(), 4);
    // The pack changes size: parsed tables and reverse indexes of the old one must not be reused.
    std::fs::write(&w.pack, pack_bytes(&[("t1_tables", "data__", &[&["fresh", "sv"]])])).unwrap();
    assert_eq!(indirect(&w, ["s_tables", "key", "sv"], &[]), vec![oi_free("t1_tables", "tk", "fresh"), oi_free("t1_tables", "tk", "v1"), oi_free("t1_tables", "tk", "m2")]);
    // The schema loses the reference of t1.c: the lookup follows the new schema without the old graph.
    let other = world("reopen-schema", &[
        ("s_tables", &[("key", KEY)]),
        ("t1_tables", &[("tk", KEY), ("c", KEY)]),
        ("t2_tables", &[("uk", KEY), ("c", Some(("s", "key")))]),
    ], &[], &[]);
    std::fs::copy(&other.schema, &w.schema).unwrap();
    assert_eq!(indirect(&w, ["s_tables", "key", "sv"], &[]), vec![]);
}

#[test]
fn a_truncated_table_keeps_its_complete_rows() {
    let w = reverse_world("partial");
    let rows: Vec<Vec<Vec<u8>>> = [["complete", "sv"], ["truncated", "sv"]].iter().map(|r| r.iter().map(|c| s16(c)).collect()).collect();
    let mut bytes = table(&rows);
    bytes.truncate(bytes.len() - 3);
    std::fs::write(&w.pack, build_pack(&[entry("db\\t1_tables\\data__", bytes)])).unwrap();
    assert_eq!(indirect(&w, ["s_tables", "key", "sv"], &[]), vec![oi_free("t1_tables", "tk", "complete"), oi_free("t1_tables", "tk", "v1"), oi_free("t1_tables", "tk", "m2")]);
}
