//! Tests of the DB Clone orchestrator over small synthetic packs, schemas and vanilla files in temp dirs.
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use whmm_core::db::FieldType;
use whmm_core::pack::PackGame;

use super::execute::*;
use super::output::{db_header_bytes, encode_cell_text};
use crate::backend::Shared;
use crate::packs::base64;
use crate::packs::tests::{backend, build_pack, loc_file, temp_dir, Entry};
use crate::{Backend, CommandError, EventSink};

const STAMP: &str = "010125_120000";

pub(super) fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

pub(super) fn entry(name: &str, payload: Vec<u8>) -> Entry {
    Entry { name: Box::leak(name.to_string().into_boxed_str()), payload }
}

pub(super) fn cell(field_type: &str, text: &str) -> Vec<u8> {
    encode_cell_text(&FieldType::from_name(field_type), &units(text)).unwrap()
}

/// A version 0 table file; every row is a list of encoded cells.
pub(super) fn table(rows: &[Vec<Vec<u8>>]) -> Vec<u8> {
    let mut out = db_header_bytes(Some(0), rows.len()).unwrap();
    for row in rows {
        for cell in row {
            out.extend_from_slice(cell);
        }
    }
    out
}

fn s8(text: &str) -> Vec<u8> {
    cell("StringU8", text)
}

pub(super) fn fld(name: &str, field_type: &str, key: bool, reference: Option<(&str, &str)>) -> Value {
    json!({"name": name, "field_type": field_type, "is_key": key, "default_value": "", "is_filename": false,
           "is_reference": reference.map(|(t, c)| json!([t, c])), "description": "", "ca_order": 0, "is_bitwise": 0, "enum_values": {}})
}

pub(super) fn def(fields: Vec<Value>, localised: &[&str], key_order: Option<Vec<i64>>) -> Value {
    let mut version = json!({"version": 0, "fields": fields});
    if !localised.is_empty() {
        version["localised_fields"] = json!(localised.iter().map(|name| json!({"name": name})).collect::<Vec<_>>());
    }
    if let Some(order) = key_order {
        version["localised_key_order"] = json!(order);
    }
    json!([version])
}

fn write_schema(dir: &std::path::Path) -> String {
    let definitions = json!({
        "a_tables": def(vec![fld("key", "StringU8", true, None), fld("weight", "I32", false, None), fld("big", "I64", false, None), fld("ratio", "F32", false, None)], &["title"], None),
        "b_tables": def(vec![fld("id", "StringU8", true, None), fld("a_key", "StringU8", false, Some(("a", "key"))), fld("n", "I32", false, None)], &[], None),
        "c_tables": def(vec![fld("key", "StringU8", true, None), fld("b_id", "StringU8", false, Some(("b", "id"))), fld("y_ref", "StringU8", false, Some(("a", "key")))], &[], None),
        "d_tables": def(vec![fld("key", "StringU8", true, None), fld("cb", "StringU8", false, Some(("c", "b_id"))), fld("a_ref", "StringU8", false, Some(("a", "key")))], &[], None),
        "names_tables": def(vec![fld("id", "I32", false, None), fld("a_key", "StringU8", false, Some(("a", "key"))), fld("cb", "StringU8", false, Some(("c", "b_id")))], &[], None),
        "e_tables": def(vec![fld("k1", "StringU8", true, None), fld("k2", "StringU8", true, None), fld("t", "I32", false, None)], &["one", "two"], Some(vec![1, 0])),
        "f_tables": def(vec![fld("name", "StringU8", true, Some(("a", "key")))], &["d"], None),
        "g_tables": def(vec![fld("x", "StringU8", false, None), fld("y", "StringU8", false, Some(("a", "key")))], &["d"], None),
        "h_tables": def(vec![fld("key", "StringU8", true, None)], &["d"], Some(vec![5])),
        "u_tables": def(vec![fld("text", "StringU16", true, None)], &[], None),
        "w_tables": def(vec![fld("key", "StringU8", true, None), fld("v", "I64", false, None)], &[], None),
    });
    let path = dir.join("schema_wh3.json.zst");
    std::fs::write(&path, whmm_core::zstd_codec::compress(json!({ "definitions": definitions }).to_string().as_bytes(), 3).unwrap()).unwrap();
    path.to_string_lossy().into_owned()
}

/// The `vanillaPackIndex` argument for a file `index_bytes` wrote (its identity is the one fixed there).
pub(super) fn index_arg(path: &str) -> serde_json::Value {
    json!({
        "identity": { "game": "wh3", "dataFolder": "d", "manifestSize": 1, "manifestMtimeMs": 2, "packCount": 2 },
        "path": path,
    })
}

/// A WVPI with one checkpoint: `(path, pack id)` entries and the pack names.
pub(super) fn index_bytes(entries: &[(&str, u16)], names: &[&str]) -> Vec<u8> {
    let identity = r#"{"game":"wh3","dataFolder":"d","manifestSize":1,"manifestMtimeMs":2,"packCount":2}"#;
    let mut sorted: Vec<(&str, u16)> = entries.to_vec();
    sorted.sort();
    let mut block = Vec::new();
    let mut previous = "";
    for (path, _) in &sorted {
        let shared = previous.bytes().zip(path.bytes()).take_while(|(a, b)| a == b).count();
        block.push(shared as u8);
        block.push((path.len() - shared) as u8);
        block.extend(&path.as_bytes()[shared..]);
        previous = path;
    }
    let names = names.join("\n");
    let mut bytes = Vec::new();
    for word in [0x5756_5049u32, 2, identity.len() as u32, sorted.len() as u32, block.len() as u32, 4, sorted.len() as u32 * 2, names.len() as u32] {
        bytes.extend(word.to_le_bytes());
    }
    bytes.extend(identity.as_bytes());
    bytes.extend(&block);
    bytes.extend(0u32.to_le_bytes());
    for (_, id) in &sorted {
        bytes.extend(id.to_le_bytes());
    }
    bytes.extend(names.as_bytes());
    whmm_core::zstd_codec::compress(&bytes, 1).unwrap()
}

struct Fx {
    dir: std::path::PathBuf,
    data: String,
    schema: String,
    pack: String,
    b: Backend,
}

impl Fx {
    fn path(&self, name: &str) -> String {
        self.dir.join(name).to_string_lossy().into_owned()
    }

    fn shared(&self) -> &Shared {
        &self.b.shared
    }

    fn data_file(&self, name: &str) -> String {
        std::path::Path::new(&self.data).join(name).to_string_lossy().into_owned()
    }
}

/// The standard tables: a, b, c, d and names in the mod pack; gamma, a duplicate c row and a names row in db.pack;
/// the vanilla loc file.
fn fixture(tag: &str, mod_extra: Vec<Entry>, vanilla_extra: Vec<Entry>, loc_rows: &[(&str, &str)]) -> Fx {
    let dir = temp_dir(&format!("clone-{tag}"));
    let data_dir = dir.join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let schema = write_schema(&dir);
    // The unchanged ratio keeps its exact bytes: a NaN with a payload that a re-encode would not produce.
    let nan_payload = vec![0x01, 0x00, 0xc0, 0x7f];
    let mut mod_entries = vec![
        entry("db\\a_tables\\data__", table(&[
            vec![s8("alpha"), cell("I32", "7"), cell("I64", "9007199254740993"), nan_payload],
            vec![s8("other"), cell("I32", "8"), cell("I64", "1"), cell("F32", "2")],
        ])),
        entry("db\\b_tables\\data__", table(&[vec![s8("b1"), s8("alpha"), cell("I32", "5")], vec![s8("bX"), s8("other"), cell("I32", "6")]])),
        entry("db\\c_tables\\data__", table(&[vec![s8("c1"), s8("b1"), s8("alpha")]])),
        entry("db\\d_tables\\data__", table(&[vec![s8("d1"), s8("b1"), s8("other")]])),
        entry("db\\names_tables\\data__", table(&[
            vec![cell("I32", "30"), s8("alpha"), s8("zz")],
            vec![cell("I32", "20"), s8("other"), s8("b1")],
        ])),
    ];
    mod_entries.extend(mod_extra);
    let mut vanilla_entries = vec![
        entry("db\\a_tables\\data__", table(&[vec![s8("gamma"), cell("I32", "1"), cell("I64", "2"), cell("F32", "3")]])),
        entry("db\\c_tables\\data__", table(&[vec![s8("c1"), s8("b1"), s8("zeta")]])),
        entry("db\\names_tables\\data__", table(&[vec![cell("I32", "31"), s8("x"), s8("y")]])),
    ];
    vanilla_entries.extend(vanilla_extra);
    std::fs::write(data_dir.join("db.pack"), build_pack(&vanilla_entries)).unwrap();
    std::fs::write(data_dir.join("local_en.pack"), build_pack(&[entry("text\\db\\vanilla.loc", loc_file(loc_rows))])).unwrap();
    let pack = dir.join("mod.pack");
    std::fs::write(&pack, build_pack(&mod_entries)).unwrap();
    Fx {
        data: data_dir.to_string_lossy().into_owned(),
        schema,
        pack: pack.to_string_lossy().into_owned(),
        dir,
        b: backend(),
    }
}

fn simple_fixture(tag: &str) -> Fx {
    fixture(tag, vec![], vec![], &[("a_title_alpha", "Alpha Title")])
}

/// A node of the clone tree.
struct N {
    table: &'static str,
    column: &'static str,
    value: &'static str,
    indirect: bool,
    parent: Option<u32>,
}

fn n(table: &'static str, column: &'static str, value: &'static str, indirect: bool, parent: Option<u32>) -> N {
    N { table, column, value, indirect, parent }
}

fn node_name(node: &N) -> String {
    format!("{} {} : {}", node.table, node.column, node.value)
}

/// Arguments selecting every node of `nodes`, with the given `(node index, rename)` pairs.
fn args(fx: &Fx, nodes: &[N], renames: &[(usize, &str)]) -> Value {
    let names: Vec<String> = nodes.iter().map(node_name).collect();
    json!({
        "packPath": fx.pack, "game": "wh3", "schemaPath": fx.schema, "dataFolder": fx.data, "dbPackName": "db.pack",
        "vanillaPackIndex": null, "vanillaLocCachePath": null,
        "selectedNames": names,
        "selectedNodes": nodes.iter().zip(&names).map(|(node, name)| json!({
            "lookupName": name, "name": name, "tableName": node.table, "columnName": node.column, "value": node.value, "isIndirectRef": node.indirect
        })).collect::<Vec<_>>(),
        "tree": nodes.iter().zip(&names).map(|(node, name)| json!({
            "name": name, "tableName": node.table, "columnName": node.column, "value": node.value, "isIndirectRef": node.indirect, "parent": node.parent
        })).collect::<Vec<_>>(),
        "renameValues": renames.iter().map(|(index, value)| json!([names[*index], value])).collect::<Vec<_>>(),
        "defaultRenameValues": [],
        "isAppendSave": false, "savePackedFileName": "", "savePackFileName": "", "destination": "pack", "timestamp": STAMP,
    })
}

#[derive(Default)]
struct Rec {
    events: RefCell<Vec<String>>,
    polls: Cell<usize>,
    cancel_poll: Cell<Option<usize>>,
    cancel_on: RefCell<Option<String>>,
    flag: Cell<bool>,
}

impl Rec {
    fn cancel_on(prefix: &str) -> Self {
        let rec = Rec::default();
        *rec.cancel_on.borrow_mut() = Some(prefix.to_string());
        rec
    }

    fn cancel_at_poll(poll: usize) -> Self {
        let rec = Rec::default();
        rec.cancel_poll.set(Some(poll));
        rec
    }

    fn events(&self) -> Vec<String> {
        self.events.borrow().clone()
    }
}

impl Reporter for Rec {
    fn progress(&self, stage: &'static str, message: Option<&str>, current: Option<usize>, total: Option<usize>) {
        let show = |n: Option<usize>| n.map_or("-".to_string(), |n| n.to_string());
        let line = format!("{stage}|{}|{}|{}", message.unwrap_or("-"), show(current), show(total));
        if self.cancel_on.borrow().as_deref().is_some_and(|prefix| line.starts_with(prefix)) {
            self.flag.set(true);
        }
        self.events.borrow_mut().push(line);
    }

    fn cancelled(&self) -> bool {
        self.polls.set(self.polls.get() + 1);
        if self.cancel_poll.get() == Some(self.polls.get()) {
            self.flag.set(true);
        }
        self.flag.get()
    }
}

fn run(fx: &Fx, args: &Value, rec: &Rec) -> Result<DbCloneExecuteResult, CommandError> {
    let parsed: DbCloneExecuteArgs = serde_json::from_str(&args.to_string()).unwrap();
    execute_db_clone(fx.shared(), &parsed, rec)
}

fn run_ok(fx: &Fx, args: &Value) -> Value {
    let result = run(fx, args, &Rec::default()).unwrap();
    serde_json::from_str(&serde_json::to_string(&result).unwrap()).unwrap()
}

fn read_pack(fx: &Fx, path: &str) -> BTreeMap<String, Vec<u8>> {
    let pack = fx.shared().packs.open(path, PackGame::Wh3).unwrap();
    pack.entries().iter().enumerate().map(|(i, e)| (e.name.clone(), pack.reader().read_payload(i, 1 << 30).unwrap())).collect()
}

fn base(name: &str) -> String {
    format!("{name}dbclone_{STAMP}_")
}

fn out_pack(fx: &Fx) -> String {
    fx.data_file(&format!("dbclone_{STAMP}.pack"))
}

fn no_output(fx: &Fx) -> bool {
    !std::path::Path::new(&out_pack(fx)).exists()
}

/// a alpha -> beta, b b1 -> b2.
fn simple_nodes() -> Vec<N> {
    vec![n("a_tables", "key", "alpha", false, None), n("b_tables", "id", "b1", false, Some(0))]
}

fn nan_payload() -> Vec<u8> {
    vec![0x01, 0x00, 0xc0, 0x7f]
}

fn expected_a() -> Vec<u8> {
    table(&[vec![s8("beta"), cell("I32", "7"), cell("I64", "9007199254740993"), nan_payload()]])
}

fn expected_b() -> Vec<u8> {
    table(&[vec![s8("b2"), s8("beta"), cell("I32", "5")]])
}

fn error_of(result: &Value) -> (&str, Option<&str>) {
    assert_eq!(result["status"], "error", "{result}");
    (result["error"].as_str().unwrap(), result["message"].as_str())
}

// ---------------------------------------------------------------------------------------------------------------

#[test]
fn simple_clone_to_a_pack_writes_exact_bytes_loc_and_the_ordered_progress() {
    let fx = simple_fixture("simple-pack");
    let a = args(&fx, &simple_nodes(), &[(0, "beta"), (1, "b2")]);
    let rec = Rec::default();
    let result = run(&fx, &a, &rec).unwrap();
    assert_eq!(result.status, DbCloneStatus::Done);
    assert_eq!(result.output_pack_path.as_deref(), Some(out_pack(&fx).as_str()));
    assert_eq!(result.message.as_ref().map(|m| String::from_utf16(&m.0).unwrap()).as_deref(), Some("Clone completed"));
    assert!(result.error.is_none() && result.generated_files.is_none());
    let files = read_pack(&fx, &out_pack(&fx));
    assert_eq!(files.keys().cloned().collect::<Vec<_>>(), [format!("db\\a_tables\\dbclone_{STAMP}_"), format!("db\\b_tables\\dbclone_{STAMP}_"), format!("text\\db\\dbclone_{STAMP}_.loc")]);
    assert_eq!(files[&base("db\\a_tables\\")], expected_a());
    assert_eq!(files[&base("db\\b_tables\\")], expected_b());
    assert_eq!(files[&format!("text\\db\\dbclone_{STAMP}_.loc")], loc_file(&[("a_title_beta", "Alpha Title")]));
    assert_eq!(rec.events(), [
        "validating|Preparing clone|-|-",
        "validating|Checking key collisions|0|2",
        "validating|Checking a_tables.key|1|2",
        "validating|Checking b_tables.id|2|2",
        "discovering_indirect|Discovering indirect references|0|2",
        "discovering_indirect|Processing a_tables.key|1|2",
        "discovering_indirect|Processing b_tables.id|2|2",
        "cloning|Cloning a_tables|1|2",
        "cloning|Cloning b_tables|2|2",
        "localizing|Generating localization keys|0|2",
        "localizing|Generating localization keys|1|2",
        "localizing|Generating localization keys|2|2",
        "localizing|Building localization rows|-|-",
        "writing|Writing pack file|-|-",
    ]);
}

#[test]
fn the_same_clone_to_memory_returns_generated_files_with_raw_values_and_bytes() {
    let fx = simple_fixture("simple-memory");
    let mut a = args(&fx, &simple_nodes(), &[(0, "beta"), (1, "b2")]);
    a["destination"] = json!("memory");
    let rec = Rec::default();
    let result = run(&fx, &a, &rec).unwrap();
    assert!(no_output(&fx));
    let json: Value = serde_json::from_str(&serde_json::to_string(&result).unwrap()).unwrap();
    assert_eq!(json["status"], "done");
    assert_eq!(json["message"], "Generated rows are ready in the Buildings tab");
    assert!(json.get("outputPackPath").is_none());
    assert_eq!(rec.events().last().unwrap(), "writing|Preparing generated rows for the Buildings tab|-|-");
    let files = json["generatedFiles"].as_array().unwrap();
    assert_eq!(files.iter().map(|f| f["name"].as_str().unwrap()).collect::<Vec<_>>(), [format!("db\\a_tables\\dbclone_{STAMP}_"), format!("db\\b_tables\\dbclone_{STAMP}_"), format!("text\\db\\dbclone_{STAMP}_.loc")]);
    let a_file = &files[0];
    assert_eq!((a_file["kind"].clone(), a_file["version"].clone()), (json!("db"), json!(0)));
    assert_eq!(a_file["fileSize"], expected_a().len());
    assert!(a_file["tableSchema"].as_str().unwrap().contains("\"localised_fields\""));
    let cells: Vec<(&str, &str, &str)> = a_file["cells"].as_array().unwrap().iter().map(|c| (c["name"].as_str().unwrap(), c["value"].as_str().unwrap(), c["bytesBase64"].as_str().unwrap())).collect();
    assert_eq!(cells, [
        ("key", "beta", base64(&s8("beta")).as_str()),
        ("weight", "7", base64(&cell("I32", "7")).as_str()),
        // The resolved text of a 64-bit cell is a JS number (2^53 + 1 shows as 2^53); the bytes stay exact.
        ("big", "9007199254740992", base64(&cell("I64", "9007199254740993")).as_str()),
        ("ratio", "NaN", base64(&nan_payload()).as_str()),
    ]);
    let b_cells: Vec<&str> = files[1]["cells"].as_array().unwrap().iter().map(|c| c["value"].as_str().unwrap()).collect();
    assert_eq!(b_cells, ["b2", "beta", "5"]);
    let loc = &files[2];
    assert_eq!((loc["kind"].clone(), loc["version"].clone()), (json!("loc"), json!(1)));
    assert!(loc.get("tableSchema").is_none());
    assert_eq!(loc["fileSize"], loc_file(&[("a_title_beta", "Alpha Title")]).len());
    let loc_cells: Vec<(&str, &str)> = loc["cells"].as_array().unwrap().iter().map(|c| (c["name"].as_str().unwrap(), c["value"].as_str().unwrap())).collect();
    assert_eq!(loc_cells, [("key", "a_title_beta"), ("text", "Alpha Title"), ("tooltip", "false")]);
    // The cell bytes are slices of the encoded loc file.
    let loc_bytes = loc_file(&[("a_title_beta", "Alpha Title")]);
    let joined: Vec<u8> = loc["cells"].as_array().unwrap().iter().flat_map(|c| whmm_core::db::base64_decode(c["bytesBase64"].as_str().unwrap()).unwrap()).collect();
    assert_eq!(&loc_bytes[loc_bytes.len() - joined.len()..], joined.as_slice());
}

#[tokio::test]
async fn append_save_renames_colliding_entries_and_a_replace_save_rewrites_the_pack() {
    let fx = simple_fixture("append");
    let mut a = args(&fx, &simple_nodes(), &[(0, "beta"), (1, "b2")]);
    // A viewer edit staged on the source pack is ignored by the clone and still staged afterwards.
    let staged = table(&[vec![s8("alpha"), cell("I32", "99"), cell("I64", "99"), cell("F32", "99")]]);
    let stage = json!({"path": fx.pack, "game": "wh3", "operations": [{"kind": "upsertBytes", "name": "db\\a_tables\\data__", "bytesBase64": base64(&staged)}]});
    fx.b.call("pack_stage", &stage.to_string(), None).await.unwrap();

    a["isAppendSave"] = json!(true);
    assert_eq!(run_ok(&fx, &a)["status"], "done");
    assert_eq!(run_ok(&fx, &a)["status"], "done");
    let files = read_pack(&fx, &out_pack(&fx));
    assert_eq!(files.len(), 6, "{:?}", files.keys());
    assert_eq!(files[&base("db\\a_tables\\")], expected_a());
    assert_eq!(files[&format!("{}_", base("db\\a_tables\\"))], expected_a());
    assert!(files.contains_key(&format!("text\\db\\dbclone_{STAMP}__.loc")));

    a["isAppendSave"] = json!(false);
    assert_eq!(run_ok(&fx, &a)["status"], "done");
    assert_eq!(read_pack(&fx, &out_pack(&fx)).len(), 3);

    let state = fx.b.call("pack_stage", &json!({"path": fx.pack, "game": "wh3", "operations": []}).to_string(), None).await.unwrap();
    let state: Value = serde_json::from_str(&state).unwrap();
    assert_eq!(state["upserts"][0]["name"], "db\\a_tables\\data__");
    assert_eq!(state["upserts"][0]["size"], staged.len());
}

#[test]
fn two_passes_rename_with_propagated_values_only_and_an_existing_value_wins() {
    let nodes = || vec![
        n("a_tables", "key", "alpha", false, None),
        n("b_tables", "id", "b1", false, Some(0)),
        n("c_tables", "key", "c1", true, Some(1)),
        n("d_tables", "key", "d1", true, Some(2)),
    ];
    // (preset rename of the propagated node, expected cb of the d row)
    for (preset, expected_cb) in [(None, "b2"), (Some("preset"), "preset"), (Some(""), "b2")] {
        let fx = simple_fixture("two-pass");
        let propagated = "c_tables b_id : b1";
        let mut a = args(&fx, &nodes(), &[(0, "beta"), (1, "b2")]);
        if let Some(value) = preset {
            a["renameValues"].as_array_mut().unwrap().push(json!([propagated, value]));
        }
        PASSES.with(|passes| passes.borrow_mut().clear());
        let rec = Rec::default();
        let result = run(&fx, &a, &rec).unwrap();
        assert_eq!(result.status, DbCloneStatus::Done, "{:?}", result.error);
        // Pass one clones a, b, c, d; pass two only d.
        let cloning: Vec<String> = rec.events().into_iter().filter(|e| e.starts_with("cloning")).collect();
        assert_eq!(cloning, ["cloning|Cloning a_tables|1|4", "cloning|Cloning b_tables|2|4", "cloning|Cloning c_tables|3|4", "cloning|Cloning d_tables|4|4", "cloning|Cloning d_tables|1|1"]);
        // The second pass renames come from the propagated nodes only; the first pass renames are not in it.
        let passes = PASSES.with(|passes| passes.borrow().clone());
        assert_eq!(passes[0], ["a_tables.key:alpha=>beta", "b_tables.id:b1=>b2"]);
        let second_cb = if preset == Some("preset") { "preset" } else { "b2" };
        assert_eq!(passes[1], ["b_tables.a_key:alpha=>beta".to_string(), format!("c_tables.b_id:b1=>{second_cb}"), "c_tables.y_ref:alpha=>beta".to_string()]);
        let files = read_pack(&fx, &out_pack(&fx));
        // c: b_id follows the b rename; the duplicate vanilla c row is dropped.
        assert_eq!(files[&base("db\\c_tables\\")], table(&[vec![s8("c1"), s8("b2"), s8("beta")]]));
        // d: only the second pass changes it, through the propagated rename.
        assert_eq!(files[&base("db\\d_tables\\")], table(&[vec![s8("d1"), s8(expected_cb), s8("other")]]), "preset {preset:?}");
    }
}

#[test]
fn duplicate_rows_are_dropped_but_still_propagate_their_changes() {
    let fx = simple_fixture("dups");
    let nodes = vec![
        n("a_tables", "key", "alpha", false, None),
        n("a_tables", "key", "zeta", false, Some(0)),
        n("b_tables", "id", "b1", false, Some(0)),
        n("c_tables", "key", "c1", false, Some(2)),
    ];
    // The vanilla c row (zeta) has the identity of the mod row (alpha): b_id and key.
    let a = args(&fx, &nodes, &[(0, "beta"), (1, "omega"), (2, "b2"), (3, "c9")]);
    let result = run_ok(&fx, &a);
    assert_eq!(result["status"], "done", "{result}");
    let files = read_pack(&fx, &out_pack(&fx));
    assert_eq!(files[&base("db\\c_tables\\")], table(&[vec![s8("c9"), s8("b2"), s8("beta")]]));
    let propagated = PROPAGATED.with(|names| names.borrow().clone());
    // Both c rows are one identity: only the first is written.
    assert!(propagated.contains(&"c_tables y_ref : alpha".to_string()), "{propagated:?}");
    assert!(propagated.contains(&"c_tables y_ref : zeta".to_string()), "{propagated:?}");
}

#[test]
fn numeric_ids_are_unique_across_both_passes_and_the_last_edit_of_a_cell_wins() {
    let fx = simple_fixture("ids");
    let nodes = vec![
        n("a_tables", "key", "alpha", false, None),
        n("b_tables", "id", "b1", false, Some(0)),
        n("c_tables", "key", "c1", true, Some(1)),
        n("d_tables", "key", "d1", true, Some(2)),
        n("names_tables", "id", "20", true, Some(2)),
        n("names_tables", "id", "30", true, Some(1)),
    ];
    let a = args(&fx, &nodes, &[(0, "beta"), (1, "b2")]);
    assert_eq!(run_ok(&fx, &a)["status"], "done");
    let files = read_pack(&fx, &out_pack(&fx));
    let bytes = &files[&base("db\\names_tables\\")];
    let header = db_header_bytes(Some(0), 2).unwrap();
    assert_eq!(&bytes[..header.len()], header.as_slice());
    let rest = &bytes[header.len()..];
    let first = [s8("beta"), s8("zz")].concat();
    let second = [s8("other"), s8("b2")].concat();
    let second_start = 4 + first.len();
    assert_eq!(rest.len(), second_start + 4 + second.len());
    let id = |at: usize| i32::from_le_bytes(rest[at..at + 4].try_into().unwrap());
    // Row one comes from pass one (a_key alpha -> beta), row two from pass two (cb b1 -> b2).
    assert_eq!(&rest[4..second_start], first.as_slice());
    assert_eq!(&rest[second_start + 4..], second.as_slice());
    let ids = [id(0), id(second_start)];
    assert_ne!(ids[0], ids[1]);
    for id in ids {
        assert!(id > 0 && ![20, 30, 31].contains(&id), "{id}");
    }
}

#[test]
fn every_validation_error_has_its_text_message_and_place_in_the_check_order() {
    let fx = simple_fixture("validation");
    let nodes = simple_nodes();
    let base_args = args(&fx, &nodes, &[(0, "beta"), (1, "b2")]);
    let check = |a: &Value, error: &str, message: bool| {
        let rec = Rec::default();
        let result = run(&fx, a, &rec).unwrap();
        let json: Value = serde_json::from_str(&serde_json::to_string(&result).unwrap()).unwrap();
        let (found, shown) = error_of(&json);
        assert_eq!(found, error);
        assert_eq!(shown, message.then_some(error), "{error}");
        rec.events()
    };

    let mut a = base_args.clone();
    a["packPath"] = json!(fx.path("missing.pack"));
    let events = check(&a, &format!("Could not read selected pack: {}", fx.path("missing.pack")), false);
    assert_eq!(events, ["validating|Preparing clone|-|-"]);

    let mut a = base_args.clone();
    a["dataFolder"] = Value::Null;
    check(&a, "No data folder configured for current game", false);
    // The pack is checked first, then the data folder, then the file names.
    a["packPath"] = json!(fx.path("missing.pack"));
    a["savePackedFileName"] = json!(" x");
    check(&a, &format!("Could not read selected pack: {}", fx.path("missing.pack")), false);
    a["packPath"] = json!(fx.pack);
    check(&a, "No data folder configured for current game", false);

    for (field, label) in [("savePackedFileName", "Table base name"), ("savePackFileName", "Pack file name")] {
        for (value, error) in [
            (" x", format!("{label} cannot start or end with whitespace")),
            ("x\u{a0}", format!("{label} cannot start or end with whitespace")),
            ("a..b", format!("{label} cannot include '..'")),
            ("a<b", format!("{label} contains invalid characters (< > : \" / \\ | ? * or control characters)")),
            ("a\u{1f}b", format!("{label} contains invalid characters (< > : \" / \\ | ? * or control characters)")),
            ("a\\b", format!("{label} contains invalid characters (< > : \" / \\ | ? * or control characters)")),
        ] {
            let mut a = base_args.clone();
            a[field] = json!(value);
            // A bad file name is reported before a missing rename.
            a["renameValues"] = json!([]);
            check(&a, &error, true);
        }
    }
    let mut a = base_args.clone();
    a["savePackedFileName"] = json!(" x");
    a["savePackFileName"] = json!("a..b");
    check(&a, "Table base name cannot start or end with whitespace", true);
    // U+0085 is not JS whitespace, U+FEFF is.
    assert_eq!(validate_optional_file_name("x\u{85}", "L"), None);
    assert!(validate_optional_file_name("x\u{feff}", "L").is_some());

    let mut a = base_args.clone();
    a["selectedNames"] = json!(["unknown name"]);
    check(&a, "No cloneable tables selected", true);
    let mut a = base_args.clone();
    a["selectedNodes"][0]["tableName"] = json!("start_pos_x_tables");
    a["selectedNodes"][1]["tableName"] = json!("allied_recruitment_core_units_tables");
    check(&a, "No cloneable tables selected", true);

    let mut a = base_args.clone();
    a["renameValues"] = json!([["a_tables key : alpha", "beta"]]);
    check(&a, "Missing rename value for b_tables id : b1", true);
    for value in ["", " \u{a0}\t"] {
        let mut a = base_args.clone();
        a["renameValues"] = json!([["a_tables key : alpha", value], ["b_tables id : b1", "b2"]]);
        // An empty value that is present wins over the default.
        a["defaultRenameValues"] = json!([["a_tables key : alpha", "beta"]]);
        check(&a, "Missing rename value for a_tables key : alpha", true);
    }
    let mut a = base_args.clone();
    a["renameValues"] = json!([["a_tables key : alpha", "beta"]]);
    a["defaultRenameValues"] = json!([["b_tables id : b1", "b2"]]);
    assert_eq!(run_ok(&fx, &a)["status"], "done");
    let mut a = base_args.clone();
    a["renameValues"] = json!([["a_tables key : alpha", "alpha"], ["b_tables id : b1", "b2"]]);
    check(&a, "Rename value for a_tables key : alpha must differ from original key", true);

    let nodes = vec![n("a_tables", "key", "alpha", false, None), n("a_tables", "key", "zeta", false, Some(0))];
    let a = args(&fx, &nodes, &[(0, "same"), (1, "same")]);
    check(&a, "Duplicate rename value 'same' for a_tables.key", true);

    // A key collision is found before discovery starts, in group insertion order (a first).
    let a = args(&fx, &simple_nodes(), &[(0, "gamma"), (1, "other")]);
    let events = check(&a, "Key collision: a_tables.key already contains 'gamma'", true);
    assert_eq!(events.last().unwrap(), "validating|Checking a_tables.key|1|2");
    assert!(events.iter().all(|e| !e.starts_with("discovering")));
    let a = args(&fx, &simple_nodes(), &[(0, "beta"), (1, "bX")]);
    check(&a, "Key collision: b_tables.id already contains 'bX'", true);
}

#[test]
fn a_key_collision_that_only_a_vanilla_pack_holds_is_found_through_the_routing() {
    let fx = fixture("routing", vec![], vec![], &[("a_title_alpha", "Alpha Title")]);
    // vanilla_a.pack holds db\a_tables\... and is named by the index; db.pack does not hold gamma.
    std::fs::write(
        fx.data_file("db.pack"),
        build_pack(&[entry("db\\a_tables\\data__", table(&[vec![s8("quiet"), cell("I32", "1"), cell("I64", "2"), cell("F32", "3")]]))]),
    )
    .unwrap();
    std::fs::write(
        fx.data_file("vanilla_a.pack"),
        build_pack(&[entry("db\\a_tables\\data__", table(&[vec![s8("gamma"), cell("I32", "1"), cell("I64", "2"), cell("F32", "3")]]))]),
    )
    .unwrap();
    let index = fx.dir.join("index.bin");
    std::fs::write(&index, index_bytes(&[("db\\a_tables\\data__", 0), ("db\\b_tables\\data__", 1)], &["vanilla_a.pack", "db.pack"])).unwrap();
    let nodes = || simple_nodes();
    let mut a = args(&fx, &nodes(), &[(0, "gamma"), (1, "b2")]);

    // No index path: the fallback is the data folder's db.pack, which does not hold gamma.
    assert_eq!(run_ok(&fx, &a)["status"], "done");
    // A usable index routes a_tables to vanilla_a.pack.
    a["vanillaPackIndex"] = index_arg(&index.to_string_lossy());
    let result = run_ok(&fx, &a);
    assert_eq!(error_of(&result), ("Key collision: a_tables.key already contains 'gamma'", Some("Key collision: a_tables.key already contains 'gamma'")));
    // An index that cannot be opened falls back to db.pack as well.
    a["vanillaPackIndex"] = index_arg(&fx.path("no-such-index.bin"));
    assert_eq!(run_ok(&fx, &a)["status"], "done");
    // The fallback finds a collision in db.pack itself.
    let mut a = args(&fx, &nodes(), &[(0, "quiet"), (1, "b2")]);
    assert_eq!(error_of(&run_ok(&fx, &a)).0, "Key collision: a_tables.key already contains 'quiet'");
    a["vanillaPackIndex"] = index_arg(&index.to_string_lossy());
    assert_eq!(run_ok(&fx, &a)["status"], "done");
}

/// Execute resolves the index once: every way it is not usable gives the db pack for all tables (no collision with the
/// vanilla packs), the confirmed one routes a_tables and b_tables, and a file replaced after the first lookup (here by
/// one of another identity) changes nothing for the table that follows.
#[test]
fn execute_resolves_the_index_once_and_routes_every_table_the_same_way() {
    use crate::index_test_support::{index_arg as arg, write_index};
    let fx = fixture("routing-once", vec![], vec![], &[("a_title_alpha", "Alpha Title")]);
    std::fs::write(
        fx.data_file("vanilla_a.pack"),
        build_pack(&[entry("db\\a_tables\\data__", table(&[vec![s8("gamma"), cell("I32", "1"), cell("I64", "2"), cell("F32", "3")]]))]),
    )
    .unwrap();
    std::fs::write(
        fx.data_file("vanilla_b.pack"),
        build_pack(&[entry("db\\b_tables\\data__", table(&[vec![s8("bV"), s8("x"), cell("I32", "1")]]))]),
    )
    .unwrap();
    let entries: &[(&str, u16)] = &[("db\\a_tables\\data__", 0), ("db\\b_tables\\data__", 1)];
    let names = ["vanilla_a.pack", "vanilla_b.pack"];
    let index = write_index(&fx.dir, "once-index.bin", entries, &names, 1);
    let mut a = args(&fx, &simple_nodes(), &[(0, "fresh"), (1, "bV")]);

    a["vanillaPackIndex"] = arg(Some(&index), 1);
    assert_eq!(error_of(&run_ok(&fx, &a)).0, "Key collision: b_tables.id already contains 'bV'", "the confirmed index routes b_tables");
    for unusable in [arg(Some(&index), 2), arg(None, 1), arg(Some(&fx.path("none.bin")), 1), serde_json::Value::Null] {
        a["vanillaPackIndex"] = unusable.clone();
        assert_eq!(run_ok(&fx, &a)["status"], "done", "{unusable}");
    }

    a["vanillaPackIndex"] = arg(Some(&index), 1);
    let (dir, replaced) = (fx.dir.clone(), index.clone());
    crate::vanilla_pack_cache::AFTER_RESOLVE.lock().unwrap().push((
        index.clone(),
        Box::new(move || {
            write_index(&dir, "once-index.bin", entries, &names, 2);
        }),
    ));
    let result = run_ok(&fx, &a);
    crate::vanilla_pack_cache::AFTER_RESOLVE.lock().unwrap().retain(|(path, _)| *path != replaced);
    assert_eq!(error_of(&result).0, "Key collision: b_tables.id already contains 'bV'", "b_tables still follows the first lookup");
}

fn loc_fixture(tag: &str, loc_rows: &[(&str, &str)], mod_extra: Vec<Entry>) -> Fx {
    fixture(tag, mod_extra, vec![], loc_rows)
}

fn loc_of(fx: &Fx) -> Vec<(String, String)> {
    let files = read_pack(fx, &out_pack(fx));
    let bytes = &files[&format!("text\\db\\dbclone_{STAMP}_.loc")];
    let table = whmm_core::db::parse_loc_table_gui(bytes).unwrap();
    table
        .rows
        .iter()
        .map(|row| {
            let text = |i: usize| match &row[i].value {
                whmm_core::db::CellValue::StringU16(units) => String::from_utf16_lossy(units),
                other => panic!("{other:?}"),
            };
            (text(0), text(1))
        })
        .collect()
}

#[test]
fn reverse_rename_ordering_uses_integer_like_keys_ascending_first() {
    // f.name is a key and a reference to a.key. "10" is renamed directly and "2" through the a.key rename; both
    // become "A". The source key is the first original in Object.entries order: "2" before "10".
    let rows = table(&[vec![s8("10")], vec![s8("2")]]);
    let fx = loc_fixture("reverse-order", &[("f_d_2", "Two"), ("f_d_10", "Ten")], vec![entry("db\\f_tables\\data__", rows)]);
    let nodes = vec![n("f_tables", "name", "10", false, None), n("a_tables", "key", "2", false, Some(0)), n("f_tables", "name", "2", true, Some(0))];
    let a = args(&fx, &nodes, &[(0, "A"), (1, "A")]);
    // The a_tables source row for key 2 does not exist; the f rows are the output.
    let result = run_ok(&fx, &a);
    assert_eq!(result["status"], "done", "{result}");
    assert_eq!(loc_of(&fx), [("f_d_A".to_string(), "Two".to_string()), ("f_d_A".to_string(), "Two".to_string())]);
    let files = read_pack(&fx, &out_pack(&fx));
    assert_eq!(files[&base("db\\f_tables\\")], table(&[vec![s8("A")], vec![s8("A")]]));
}

#[test]
fn composite_fallback_and_missing_localization_keys_and_texts() {
    let e_rows = table(&[vec![s8("a1"), s8("b1"), cell("I32", "3")]]);
    let g_rows = table(&[vec![s8("x1"), s8("alpha")]]);
    let fx = loc_fixture(
        "loc-keys",
        &[("e_one_b1a1", "One"), ("a_title_alpha", "Alpha Title"), ("g_d_", "G text")],
        vec![entry("db\\e_tables\\data__", e_rows), entry("db\\g_tables\\data__", g_rows)],
    );
    // Composite key: key order [1, 0] is k2 then k1; the row's k1 is renamed.
    let nodes = vec![n("e_tables", "k1", "a1", false, None)];
    assert_eq!(run_ok(&fx, &args(&fx, &nodes, &[(0, "a9")]))["status"], "done");
    // e_two_b1a1 is missing from every source: its text is empty.
    assert_eq!(loc_of(&fx), [("e_one_b1a9".to_string(), "One".to_string()), ("e_two_b1a9".to_string(), String::new())]);

    // Fallback to the single referenced column of a_tables (key).
    let nodes = simple_nodes();
    assert_eq!(run_ok(&fx, &args(&fx, &nodes, &[(0, "beta"), (1, "b2")]))["status"], "done");
    assert_eq!(loc_of(&fx), [("a_title_beta".to_string(), "Alpha Title".to_string())]);

    // No localisation key column at all (no key, no single referenced column): the key is just the prefix.
    let nodes = vec![n("g_tables", "x", "x1", false, None)];
    assert_eq!(run_ok(&fx, &args(&fx, &nodes, &[(0, "x2")]))["status"], "done");
    assert_eq!(loc_of(&fx), [("g_d_".to_string(), "G text".to_string())]);
}

#[test]
fn an_explicit_empty_text_in_the_mod_wins_and_a_missing_loc_pack_is_an_error_without_a_message() {
    let mod_loc = entry("text\\db\\mod.loc", loc_file(&[("a_title_alpha", "")]));
    let fx = loc_fixture("loc-empty", &[("a_title_alpha", "Alpha Title")], vec![mod_loc]);
    let a = args(&fx, &simple_nodes(), &[(0, "beta"), (1, "b2")]);
    assert_eq!(run_ok(&fx, &a)["status"], "done");
    assert_eq!(loc_of(&fx), [("a_title_beta".to_string(), String::new())]);

    // The selected pack is the data pack in another spelling: it is not looked up as a second text source, and its
    // rows are read through both spellings but written once.
    let gamma = vec![n("a_tables", "key", "gamma", false, None)];
    let mut b = args(&fx, &gamma, &[(0, "delta")]);
    // Off Windows another letter case is another file.
    let spelled = if cfg!(windows) { "DB.pack" } else { "db.pack" };
    b["packPath"] = json!(format!("{}/{spelled}", fx.data.replace('\\', "/")));
    assert_eq!(run_ok(&fx, &b)["status"], "done");
    let files = read_pack(&fx, &out_pack(&fx));
    assert_eq!(files[&base("db\\a_tables\\")], table(&[vec![s8("delta"), cell("I32", "1"), cell("I64", "2"), cell("F32", "3")]]));

    std::fs::remove_file(fx.data_file("local_en.pack")).unwrap();
    let rec = Rec::default();
    let result = run(&fx, &a, &rec).unwrap();
    let json: Value = serde_json::from_str(&serde_json::to_string(&result).unwrap()).unwrap();
    assert_eq!(error_of(&json), ("Could not read locale packs for localization keys", None));
    assert_eq!(rec.events().last().unwrap(), "localizing|Building localization rows|-|-");
}

#[test]
fn localization_cache_hits_use_selected_precedence_and_bad_cache_falls_back_to_pack() {
    let fx = loc_fixture(
        "loc-cache-lookup",
        &[
            ("a_title_alpha", "Vanilla alpha"),
            ("a_title_cached", "Cache text"),
            ("a_title_blank", "Vanilla blank"),
        ],
        vec![entry("text\\db\\mod.loc", loc_file(&[("a_title_alpha", "Mod alpha"), ("a_title_blank", "")]))],
    );
    let vanilla_path = fx.data_file("local_en.pack");
    let cache_path = fx.dir.join("vanilla.loccache");
    let cache = whmm_core::vanilla_loc_cache::build_vanilla_loc_cache(
        PackGame::Wh3,
        &[whmm_core::vanilla_loc_cache::LocPackSpec {
            path: vanilla_path.clone(),
            entries: vec!["text\\db\\vanilla.loc".to_string()],
        }],
        Some(1),
        &std::sync::atomic::AtomicBool::new(false),
    ).unwrap();
    std::fs::write(&cache_path, cache.bytes).unwrap();

    let keys: Vec<Vec<u16>> = ["a_title_alpha", "a_title_blank", "a_title_cached", "missing"]
        .into_iter().map(|key| key.encode_utf16().collect()).collect();
    let sources = super::localization::DbCloneLocalizationSources {
        // A valid cache is usable without opening the vanilla pack.
        vanilla_pack_path: fx.data_file("missing-localization.pack"),
        vanilla_cache_path: Some(cache_path.to_string_lossy().into_owned()),
        selected_pack_path: Some(fx.pack.clone()),
    };
    let selected = super::localization::lookup_db_clone_localization(
        &fx.b.shared,
        PackGame::Wh3,
        &sources,
        keys.iter().map(Vec::as_slice),
    ).unwrap().unwrap();
    assert_eq!(selected.iter().map(|text| String::from_utf16(&text.0).unwrap()).collect::<Vec<_>>(),
        ["Mod alpha", "", "Cache text", ""]);

    let corrupt_cache = fx.dir.join("corrupt.loccache");
    std::fs::write(&corrupt_cache, b"not a cache").unwrap();
    let fallback_sources = super::localization::DbCloneLocalizationSources {
        vanilla_pack_path: vanilla_path,
        vanilla_cache_path: Some(corrupt_cache.to_string_lossy().into_owned()),
        selected_pack_path: None,
    };
    let fallback = super::localization::lookup_db_clone_localization(
        &fx.b.shared,
        PackGame::Wh3,
        &fallback_sources,
        keys.iter().map(Vec::as_slice),
    ).unwrap().unwrap();
    assert_eq!(fallback.iter().map(|text| String::from_utf16(&text.0).unwrap()).collect::<Vec<_>>(),
        ["Vanilla alpha", "Vanilla blank", "Cache text", ""]);
}

#[test]
fn an_out_of_range_localization_key_column_is_an_error() {
    let fx = loc_fixture("loc-range", &[], vec![entry("db\\h_tables\\data__", table(&[vec![s8("h1")]]))]);
    let nodes = vec![n("h_tables", "key", "h1", false, None)];
    let error = run(&fx, &args(&fx, &nodes, &[(0, "h2")]), &Rec::default()).err().expect("an error");
    assert_eq!((error.code.as_str(), error.message.as_str()), ("INVALID_ARGS", "Invalid localization key column 5 for h_tables"));
}

#[test]
fn unparsable_localisation_data_is_a_command_error() {
    let fx = loc_fixture("loc-bad", &[], vec![entry("db\\k_tables\\data__", table(&[vec![s8("k1")]]))]);
    let bad = json!({"definitions": {"k_tables": def(vec![fld("key", "StringU8", true, None)], &[], Some(vec![-1]))}});
    let path = fx.dir.join("bad_wh3.json.zst");
    std::fs::write(&path, whmm_core::zstd_codec::compress(bad.to_string().as_bytes(), 3).unwrap()).unwrap();
    let nodes = vec![n("k_tables", "key", "k1", false, None)];
    let mut a = args(&fx, &nodes, &[(0, "k2")]);
    a["schemaPath"] = json!(path.to_string_lossy());
    let error = run(&fx, &a, &Rec::default()).err().expect("an error");
    assert_eq!(error.code, "INVALID_ARGS");
    assert!(error.message.starts_with("Invalid localisation data in the schema: ") && error.message.ends_with("(table k_tables)"), "{}", error.message);
}

#[tokio::test]
async fn lone_surrogates_in_names_values_and_texts_survive_the_command_path() {
    // A StringU16 key "a" + U+D800 in the pack.
    let mut cell_bytes = 2u16.to_le_bytes().to_vec();
    for unit in [0x61u16, 0xd800] {
        cell_bytes.extend(unit.to_le_bytes());
    }
    let fx = loc_fixture("surrogates", &[], vec![entry("db\\u_tables\\data__", table(&[vec![cell_bytes]]))]);
    // `@1` stands for U+D800, `@2` for U+D801 and `@3` for U+D802 in the JSON text; serde_json::Value cannot hold them.
    let nodes = vec![n("u_tables", "text", "a@1", false, None), n("u_tables", "text", "c@1", false, Some(0))];
    let with = |renames: &[(usize, &str)]| {
        args(&fx, &nodes, renames).to_string().replace("@1", "\\ud800").replace("@2", "\\ud801").replace("@3", "\\ud802")
    };
    // A missing value: the error text keeps the lone surrogate of the node name.
    let failed = fx.b.call("db_clone_execute", &with(&[]), None).await.unwrap();
    assert!(failed.contains("\"status\":\"error\"") && failed.contains("Missing rename value for u_tables text : a\\ud800"), "{failed}");
    // Equal values with lone surrogates are reported verbatim.
    let duplicate = fx.b.call("db_clone_execute", &with(&[(0, "z@3"), (1, "z@3")]), None).await.unwrap();
    assert!(duplicate.contains("Duplicate rename value 'z\\ud802' for u_tables.text"), "{duplicate}");
    // A value with a lone surrogate renames the row; the bytes are UTF-16 units.
    let done = fx.b.call("db_clone_execute", &with(&[(0, "b@2"), (1, "d@2")]), Some("lone")).await.unwrap();
    assert!(done.contains("\"status\":\"done\""), "{done}");
    let files = read_pack(&fx, &out_pack(&fx));
    let mut expected = 2u16.to_le_bytes().to_vec();
    for unit in [0x62u16, 0xd801] {
        expected.extend(unit.to_le_bytes());
    }
    assert_eq!(files[&base("db\\u_tables\\")], table(&[vec![expected]]));
}

#[test]
fn a_bad_i64_rename_value_is_a_command_error_and_a_huge_one_wraps() {
    let fx = loc_fixture("i64", &[], vec![entry("db\\w_tables\\data__", table(&[vec![s8("w1"), cell("I64", "5")]]))]);
    let nodes = vec![n("w_tables", "v", "5", false, None)];
    let error = run(&fx, &args(&fx, &nodes, &[(0, "abc")]), &Rec::default()).err().expect("an error");
    assert_eq!((error.code.as_str(), error.message.as_str()), ("INVALID_ARGS", "Cannot convert abc to a BigInt"));
    // A huge text wraps like BigInt.asIntN(64, ...): 2^64 + 7 is 7.
    assert_eq!(run_ok(&fx, &args(&fx, &nodes, &[(0, "18446744073709551623")]))["status"], "done");
    let files = read_pack(&fx, &out_pack(&fx));
    assert_eq!(files[&base("db\\w_tables\\")], table(&[vec![s8("w1"), cell("I64", "7")]]));
}

#[test]
fn a_cancel_in_any_phase_stops_before_anything_is_written() {
    let fx = simple_fixture("cancel");
    let a = args(&fx, &simple_nodes(), &[(0, "beta"), (1, "b2")]);
    for prefix in [
        "validating|Preparing clone",
        "validating|Checking key collisions",
        "validating|Checking a_tables.key",
        "discovering_indirect|Discovering",
        "discovering_indirect|Processing a_tables.key",
        "cloning|Cloning a_tables",
        "cloning|Cloning b_tables",
        "localizing|Generating localization keys|0",
        "localizing|Generating localization keys|1",
        "localizing|Building localization rows",
    ] {
        let rec = Rec::cancel_on(prefix);
        let result = run(&fx, &a, &rec).unwrap();
        assert_eq!(result.status, DbCloneStatus::Canceled, "{prefix}");
        assert_eq!(result.error.as_ref().map(|e| String::from_utf16(&e.0).unwrap()).as_deref(), Some("Canceled"));
        assert_eq!(result.message.as_ref().map(|e| String::from_utf16(&e.0).unwrap()).as_deref(), Some("Canceled"));
        assert!(rec.events().last().unwrap().starts_with(prefix), "{prefix}: {:?}", rec.events());
        assert!(!rec.events().iter().any(|e| e.starts_with("writing")), "{prefix}");
        assert!(no_output(&fx), "{prefix}");
    }

    // Count the polls of a full run: the last two are the check right before the write and the one after it.
    let counting = Rec::default();
    assert_eq!(run(&fx, &a, &counting).unwrap().status, DbCloneStatus::Done);
    std::fs::remove_file(out_pack(&fx)).unwrap();
    let total = counting.polls.get();

    let before_write = Rec::cancel_at_poll(total - 1);
    let result = run(&fx, &a, &before_write).unwrap();
    assert_eq!(result.status, DbCloneStatus::Canceled);
    assert!(no_output(&fx));
    assert!(!before_write.events().iter().any(|e| e.starts_with("writing")));

    // A cancel that lands when "writing" is reported is too late: the pack is written and the result says so.
    let writing = Rec::cancel_on("writing|Writing pack file");
    let result = run(&fx, &a, &writing).unwrap();
    assert_eq!(result.status, DbCloneStatus::Canceled);
    assert_eq!(result.error.as_ref().map(|e| String::from_utf16(&e.0).unwrap()).as_deref(), Some("Canceled (too late to stop writing)"));
    assert_eq!(result.message.as_ref().map(|e| String::from_utf16(&e.0).unwrap()).as_deref(), Some("Canceled after write started"));
    assert!(result.output_pack_path.is_none());
    assert_eq!(read_pack(&fx, &out_pack(&fx)).len(), 3);
}

#[derive(Default)]
struct Recorder(Mutex<Vec<(String, String)>>);

impl EventSink for Recorder {
    fn emit(&self, name: &str, payload_json: String) {
        self.0.lock().unwrap().push((name.to_string(), payload_json));
    }
}

#[tokio::test]
async fn the_command_emits_progress_events_with_the_request_id_and_cancels_through_the_backend() {
    let fx = simple_fixture("command");
    let recorder = Arc::new(Recorder::default());
    let b = Backend::new("t", recorder.clone());
    let a = args(&fx, &simple_nodes(), &[(0, "beta"), (1, "b2")]);
    let text = b.call("db_clone_execute", &a.to_string(), Some("req-7")).await.unwrap();
    let result: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(result["status"], "done");
    assert_eq!(result["outputPackPath"], out_pack(&fx));
    let events: Vec<Value> = recorder.0.lock().unwrap().iter().filter(|(name, _)| name == "db_clone_progress").map(|(_, json)| serde_json::from_str(json).unwrap()).collect();
    assert_eq!(events.len(), 14);
    assert!(events.iter().all(|e| e["requestId"] == "req-7"));
    assert_eq!(events[0], json!({"requestId": "req-7", "stage": "validating", "message": "Preparing clone"}));
    assert_eq!(events[2], json!({"requestId": "req-7", "stage": "validating", "message": "Checking a_tables.key", "current": 1, "total": 2}));
}

#[test]
fn the_tree_may_be_thousands_of_levels_deep_and_bad_parents_are_rejected() {
    let fx = simple_fixture("tree");
    let nodes = simple_nodes();
    let mut a = args(&fx, &nodes, &[(0, "beta"), (1, "b2")]);
    // 5000 filler levels below the root: nothing recurses over the tree.
    let mut tree = a["tree"].as_array().unwrap().clone();
    let mut parent = 1;
    for level in 0..5000 {
        tree.push(json!({"name": format!("x_tables key : deep{level}"), "tableName": "x_tables", "columnName": "key", "value": format!("deep{level}"), "isIndirectRef": true, "parent": parent}));
        parent = tree.len() - 1;
    }
    a["tree"] = json!(tree);
    assert_eq!(run_ok(&fx, &a)["status"], "done");

    for (bad_parent, text) in [(json!(2), "which is out of range"), (json!(99), "which is out of range"), (json!(1), "which does not come before it")] {
        let mut a = args(&fx, &nodes, &[(0, "beta"), (1, "b2")]);
        a["tree"][1]["parent"] = bad_parent;
        let error = run(&fx, &a, &Rec::default()).err().expect("an error");
        assert_eq!(error.code, "INVALID_ARGS");
        assert!(error.message.contains(text), "{}", error.message);
    }
    // A parent that comes after the child.
    let mut a = args(&fx, &nodes, &[(0, "beta"), (1, "b2")]);
    a["tree"][0]["parent"] = json!(1);
    let error = run(&fx, &a, &Rec::default()).err().expect("an error");
    assert!(error.message.contains("node 0 has parent 1, which does not come before it"), "{}", error.message);
}

#[test]
fn forty_indirect_children_under_one_indirect_node_are_visited_once_in_pre_order() {
    // The TypeScript doubles its list per indirect child and overflows the stack at 17; Rust walks once.
    const VALUES: [&str; 40] = [
        "k00", "k01", "k02", "k03", "k04", "k05", "k06", "k07", "k08", "k09", "k10", "k11", "k12", "k13", "k14", "k15", "k16", "k17", "k18", "k19",
        "k20", "k21", "k22", "k23", "k24", "k25", "k26", "k27", "k28", "k29", "k30", "k31", "k32", "k33", "k34", "k35", "k36", "k37", "k38", "k39",
    ];
    let d_rows: Vec<Vec<Vec<u8>>> = VALUES.iter().map(|value| vec![s8(value), s8("b1"), s8("other")]).collect();
    let fx = fixture("many-indirect", vec![entry("db\\d_tables\\data__2", table(&d_rows))], vec![], &[("a_title_alpha", "Alpha Title")]);
    let mut nodes: Vec<N> = vec![
        n("a_tables", "key", "alpha", false, None),
        n("b_tables", "id", "b1", false, Some(0)),
        n("c_tables", "key", "c1", true, Some(1)),
    ];
    for value in VALUES {
        nodes.push(n("d_tables", "key", value, true, Some(2)));
    }
    let a = args(&fx, &nodes, &[(0, "beta"), (1, "b2")]);
    let rec = Rec::default();
    let result = run(&fx, &a, &rec).unwrap();
    assert_eq!(result.status, DbCloneStatus::Done, "{:?}", result.error);
    // One second pass over d_tables only, with every child once.
    let cloning: Vec<String> = rec.events().into_iter().filter(|e| e.starts_with("cloning|")).collect();
    assert_eq!(cloning.last().unwrap(), "cloning|Cloning d_tables|1|1");
    let files = read_pack(&fx, &out_pack(&fx));
    let expected: Vec<Vec<Vec<u8>>> = VALUES.iter().map(|value| vec![s8(value), s8("b2"), s8("other")]).collect();
    assert_eq!(files[&base("db\\d_tables\\")], table(&expected));
}
