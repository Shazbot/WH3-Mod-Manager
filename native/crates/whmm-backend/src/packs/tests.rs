//! Tests of the pack model, and the pack helpers other tests use.

use std::sync::{Arc, Mutex};

use whmm_core::db::FieldType;

use super::registry::Stamp;
use super::rename::js_regex_replace;
use super::staging::{view_field_value, IncomingFieldValue};
use super::view::table_path;
use super::*;
use crate::{Backend, NullSink};
use serde_json::{json, Value};

/// `test/stringU8Encoding.node.test.ts`: the length a cell carries is never trusted, the text decides it.
#[test]
fn edited_u8_string_cells_ignore_the_stored_length() {
    let fields = |json: &str| serde_json::from_str::<Vec<IncomingFieldValue>>(json).unwrap();
    for (ty, stored) in [
        (FieldType::StringU8, r#"[{"val":1},{"val":"Éé日"}]"#),
        (FieldType::OptionalStringU8, r#"[{"val":1},{"val":1},{"val":"Éé日"}]"#),
    ] {
        let value = view_field_value(&fields(stored), &ty).unwrap();
        let mut out = Vec::new();
        whmm_core::db::serialize_cell(&ty, &value, &mut out).unwrap();
        let text = "Éé日".as_bytes();
        let flag: &[u8] = if ty == FieldType::OptionalStringU8 { &[1] } else { &[] };
        assert_eq!(out, [flag, &[text.len() as u8, 0], text].concat());
    }
}

#[derive(Default)]
struct StagingReports(Mutex<Vec<Value>>);
impl crate::EventSink for StagingReports {
    fn emit(&self, _name: &str, _payload_json: String) {}
    fn pack_staging_changed(&self, report_json: String) {
        self.0.lock().unwrap().push(serde_json::from_str(&report_json).unwrap());
    }
}

#[tokio::test]
async fn every_staging_change_is_reported_without_contents_and_staged_tables_can_be_read() {
    let dir = temp_dir("reports");
    let schema = schema_file(&dir);
    let path = write_pack(&dir, &sample_entries(0));
    let reports = Arc::new(StagingReports::default());
    let b = Backend::new("t", reports.clone());
    let take = || std::mem::take(&mut *reports.0.lock().unwrap());
    let table = "db\\things_tables\\data__";
    let stage = |operations: Value| json!({"path": path, "game": "wh3", "operations": operations});
    let bytes = base64(&things(&[("staged", 7, 1.0, None)], 0));
    let upserts = json!([{"kind": "upsertBytes", "name": table, "bytesBase64": bytes}, {"kind": "upsertText", "name": "script\\a.lua", "text": "secret"}]);

    call(&b, "pack_stage", stage(upserts.clone())).await.unwrap();
    let first = take();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0]["path"], json!(path));
    assert_eq!(first[0]["files"].as_array().unwrap().len(), 2);
    assert!(!first[0].to_string().contains("secret") && !first[0].to_string().contains(&bytes));

    // the same name with new content is a new revision
    call(&b, "pack_stage", stage(upserts)).await.unwrap();
    assert_ne!(take()[0]["files"][0]["revision"], first[0]["files"][0]["revision"]);

    let view = call(&b, "pack_staged_view", json!({"path": path, "schemaPath": schema, "names": [table, "script\\a.lua"]}))
        .await
        .unwrap();
    let file = &view["packedFiles"][table];
    assert!(file["schemaFields"].to_string().contains("staged"), "{file}");
    assert!(file.get("tableSchema").is_some());
    assert_eq!(view["packedFiles"].as_object().unwrap().len(), 1);

    call(&b, "pack_stage", stage(json!([{"kind": "delete", "name": "script\\a.lua"}]))).await.unwrap();
    assert_eq!(take()[0]["deleted"], json!(["script\\a.lua"]));

    call(&b, "pack_save", json!({"path": path, "game": "wh3"})).await.unwrap();
    let saved = take();
    assert_eq!(saved[0]["files"], json!([]));
    assert_eq!(saved[0]["saved"]["replacedOriginal"], true);
    assert_eq!(saved[0]["saved"]["files"][0]["name"], json!(table));
    assert_eq!(saved[0]["saved"]["deleted"], json!(["script\\a.lua"]));

    for command in ["pack_discard", "pack_close"] {
        call(&b, "pack_stage", stage(json!([{"kind": "upsertText", "name": "script\\b.lua", "text": "x"}]))).await.unwrap();
        take();
        call(&b, command, json!({"path": path})).await.unwrap();
        let after = take();
        assert_eq!((after.len(), &after[0]["files"]), (1, &json!([])), "{command}");
        call(&b, command, json!({"path": path})).await.unwrap();
        assert!(take().is_empty(), "{command} with nothing staged");
    }
}

#[test]
fn bulk_rename_uses_global_javascript_replacement_tokens() {
    let regex = regress::Regex::new(r"(unit)_(?<suffix>\d+)").unwrap();
    assert_eq!(
        js_regex_replace("unit_1-unit_2", &regex, "$<suffix>-$1-$$-$&"),
        "1-unit-$-unit_1-2-unit-$-unit_2"
    );
    let optional = regress::Regex::new(r"(a)?b").unwrap();
    assert_eq!(js_regex_replace("b ab", &optional, "$1x"), "x ax");
}

pub(crate) struct Entry {
    pub(crate) name: &'static str,
    pub(crate) payload: Vec<u8>,
}

pub(crate) fn build_pack(entries: &[Entry]) -> Vec<u8> {
    let mut index = Vec::new();
    for e in entries {
        index.extend_from_slice(&(e.payload.len() as i32).to_le_bytes());
        index.push(0);
        index.extend_from_slice(e.name.as_bytes());
        index.push(0);
    }
    let mut out = Vec::new();
    out.extend_from_slice(b"PFH5");
    for n in [3i32, 0, 0, entries.len() as i32, index.len() as i32] {
        out.extend_from_slice(&n.to_le_bytes());
    }
    out.extend_from_slice(&[0xff, 0xff, 0xff, 0x7f]);
    out.extend_from_slice(&index);
    for e in entries {
        out.extend_from_slice(&e.payload);
    }
    out
}

/// `things_tables`: `key` StringU8, `n` I32, `f` F32, `opt` OptionalStringU8.
pub(crate) fn things(rows: &[(&str, i32, f32, Option<&str>)], cut: usize) -> Vec<u8> {
    let mut out = vec![0xfc, 0xfd, 0xfe, 0xff];
    out.extend_from_slice(&0i32.to_le_bytes());
    out.push(1);
    out.extend_from_slice(&(rows.len() as u32).to_le_bytes());
    for (key, n, f, opt) in rows {
        out.extend_from_slice(&(key.len() as u16).to_le_bytes());
        out.extend_from_slice(key.as_bytes());
        out.extend_from_slice(&n.to_le_bytes());
        out.extend_from_slice(&f.to_le_bytes());
        match opt {
            Some(text) => {
                out.push(1);
                out.extend_from_slice(&(text.len() as u16).to_le_bytes());
                out.extend_from_slice(text.as_bytes());
            }
            None => out.push(0),
        }
    }
    let keep = out.len() - cut;
    out.truncate(keep);
    out
}

pub(crate) fn loc_file(rows: &[(&str, &str)]) -> Vec<u8> {
    let units =
        |s: &str| -> Vec<u8> { s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect() };
    let mut out = vec![0xff, 0xfe, b'L', b'O', b'C', 0, 1, 0, 0, 0];
    out.extend_from_slice(&(rows.len() as u32).to_le_bytes());
    for (key, value) in rows {
        out.extend_from_slice(&(key.encode_utf16().count() as u16).to_le_bytes());
        out.extend_from_slice(&units(key));
        out.extend_from_slice(&(value.encode_utf16().count() as u16).to_le_bytes());
        out.extend_from_slice(&units(value));
        out.push(0);
    }
    out
}

pub(crate) fn schema_file(dir: &std::path::Path) -> String {
    let field = |name: &str, ty: &str, key: bool| {
        json!({"name": name, "field_type": ty, "is_key": key, "default_value": "", "is_filename": false,
               "is_reference": if name == "n" { json!(["other", "key"]) } else { json!([]) },
               "description": "", "ca_order": 0, "is_bitwise": 0, "enum_values": {"2": "b", "1": "a"}})
    };
    let definitions = json!({
        "things_tables": [{"version": 0, "fields": [
            field("key", "StringU8", true), field("n", "I32", false), field("f", "F32", false), field("opt", "OptionalStringU8", false)]}]
        ,"unicode_tables": [{"version": 0, "fields": [field("text", "StringU16", true)]}]
    });
    let path = dir.join("schema_wh3.json.zst");
    std::fs::write(
        &path,
        whmm_core::zstd_codec::compress(
            json!({ "definitions": definitions }).to_string().as_bytes(),
            3,
        )
        .unwrap(),
    )
    .unwrap();
    path.to_string_lossy().into_owned()
}

pub(crate) fn temp_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("whmm-packs-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

pub(crate) fn write_pack(dir: &std::path::Path, entries: &[Entry]) -> String {
    let path = dir.join("m.pack");
    std::fs::write(&path, build_pack(entries)).unwrap();
    path.to_string_lossy().into_owned()
}

pub(crate) fn sample_entries(cut: usize) -> Vec<Entry> {
    vec![
        Entry {
            name: "db\\things_tables\\data__",
            payload: things(
                &[
                    ("a", 1, 1.5, Some("x")),
                    ("b", -2, 0.25, None),
                    ("c", 3, 2.0, Some("")),
                ],
                cut,
            ),
        },
        Entry {
            name: "db\\things_tables\\data__2",
            payload: things(&[("z", 9, 1.0, None)], 0),
        },
        Entry {
            name: "text\\db\\mod.loc",
            payload: loc_file(&[("k1", "one"), ("k2", "two \u{1f600}")]),
        },
        Entry {
            name: "script\\a.lua",
            payload: b"print(1)".to_vec(),
        },
    ]
}

pub(crate) async fn call(
    b: &Backend,
    name: &str,
    args: Value,
) -> Result<Value, crate::CommandError> {
    b.call(name, &args.to_string(), None)
        .await
        .map(|t| serde_json::from_str(&t).unwrap())
}

pub(crate) fn backend() -> Backend {
    Backend::new("t", Arc::new(NullSink))
}

#[tokio::test]
async fn bulk_rename_keeps_staged_source_stamp_stale() {
    let dir = temp_dir("bulk-rename");
    let schema = schema_file(&dir);
    let path = write_pack(&dir, &sample_entries(0));
    let b = backend();
    call(&b, "pack_stage", json!({
        "path": path,
        "game": "wh3",
        "schemaPath": schema,
        "operations": [{"kind": "upsertText", "name": "script\\staged.lua", "text": "staged"}]
    })).await.unwrap();

    let renamed = call(
        &b,
        "pack_bulk_rename",
        json!({
            "path": path,
            "searchPattern": "a",
            "replaceTarget": "b",
            "useRegex": false
        }),
    )
    .await
    .unwrap();
    assert!(renamed["renamedCount"].as_u64().unwrap() >= 1);
    assert!(std::path::Path::new(renamed["backupPath"].as_str().unwrap()).exists());
    let files = call(&b, "pack_files_list", json!({"path": path, "game": "wh3"}))
        .await
        .unwrap();
    assert!(
        files
            .as_array()
            .unwrap()
            .iter()
            .any(|name| name == "script\\b.lub"),
        "files: {files:?}"
    );
    assert!(!files
        .as_array()
        .unwrap()
        .iter()
        .any(|name| name == "script\\a.lua"));
    let stale_save = call(&b, "pack_save", json!({"path": path, "game": "wh3"}))
        .await
        .unwrap_err();
    assert_eq!(stale_save.code, "PACK_SOURCE_CHANGED");
}

/// The viewer shows the failure and reads the pack again when it is opened again, so nothing may remember it.
#[tokio::test]
async fn view_of_a_missing_pack_fails_until_the_pack_is_back() {
    let dir = temp_dir("view-missing");
    let schema = schema_file(&dir);
    let pack = write_pack(&dir, &sample_entries(0));
    let away = format!("{pack}.away");
    std::fs::rename(&pack, &away).unwrap();
    let b = backend();
    let args = json!({"path": pack, "game": "wh3", "schemaPath": schema});
    assert!(call(&b, "pack_view", args.clone()).await.is_err());
    std::fs::rename(&away, &pack).unwrap();
    assert_eq!(call(&b, "pack_view", args).await.unwrap()["packName"], "m.pack");
}

#[tokio::test]
async fn view_selectors_and_shape() {
    let dir = temp_dir("view");
    let schema = schema_file(&dir);
    let pack = write_pack(&dir, &sample_entries(0));
    let b = backend();
    let opened = call(&b, "pack_open", json!({"path": pack, "game": "wh3"}))
        .await
        .unwrap();
    assert_eq!(opened["packName"], "m.pack");
    assert_eq!(opened["tables"].as_array().unwrap().len(), 4);

    // no selector, no locs: the file list only
    let view = call(
        &b,
        "pack_view",
        json!({"path": pack, "game": "wh3", "schemaPath": schema}),
    )
    .await
    .unwrap();
    assert_eq!(view["packedFiles"], json!({}));
    assert_eq!(view["tables"][0], "db\\things_tables\\data__");

    // a DBTable selector is a prefix match: both data__ files
    let view = call(
        &b,
        "pack_view",
        json!({"path": pack, "game": "wh3", "schemaPath": schema, "selector": {"kind": "table", "dbName": "things_tables", "dbSubname": "data__"}}),
    )
    .await
    .unwrap();
    let files = view["packedFiles"].as_object().unwrap();
    assert_eq!(
        files.keys().collect::<Vec<_>>(),
        ["db\\things_tables\\data__", "db\\things_tables\\data__2"]
    );
    let first = &view["packedFiles"]["db\\things_tables\\data__"];
    assert_eq!(first["version"], 0);
    assert_eq!(
        first["dbPreamble"],
        json!([0xfc, 0xfd, 0xfe, 0xff, 0, 0, 0, 0, 1])
    );
    let cells = first["schemaFields"].as_array().unwrap();
    assert_eq!(cells.len(), 12);
    assert_eq!(
        cells[0],
        json!({"name": "key", "resolvedKeyValue": "a", "type": "StringU8", "fields": [{"type": "Int16", "val": 1}, {"type": "String", "val": "a"}], "isKey": true})
    );
    assert_eq!(cells[2]["resolvedKeyValue"], "1.500");
    assert_eq!(
        cells[3]["fields"],
        json!([{"type": "Int8", "val": 1}, {"type": "Int16", "val": 1}, {"type": "String", "val": "x"}])
    );
    assert_eq!(cells[7]["fields"], json!([{"type": "Int8", "val": 0}]));
    // present but empty: resolves through the length cell
    assert_eq!(cells[11]["resolvedKeyValue"], "0");
    // the schema as JSON: array-index keys of enum_values first, is_reference suffixed
    assert_eq!(
        first["tableSchema"]["fields"][1]["is_reference"],
        json!(["other_tables", "key"])
    );
    assert!(first.get("parseError").is_none() && first.get("readOnly").is_none());

    // a file selector is exact
    let view = call(
        &b,
        "pack_view",
        json!({"path": pack, "game": "wh3", "schemaPath": schema, "selector": {"kind": "file", "fileName": "db\\things_tables\\data__"}}),
    )
    .await
    .unwrap();
    assert_eq!(view["packedFiles"].as_object().unwrap().len(), 1);

    let export_view = call(
        &b,
        "pack_view",
        json!({"path": pack, "game": "wh3", "schemaPath": schema, "selector": {"kind": "files", "fileNames": ["db\\things_tables\\data__", "db\\missing_tables\\unknown", "text\\db\\mod.loc"]}, "tsvExport": true}),
    ).await.unwrap();
    assert_eq!(export_view["tables"], json!([]));
    assert_eq!(
        export_view["packedFiles"]
            .as_object()
            .unwrap()
            .keys()
            .collect::<Vec<_>>(),
        ["db\\things_tables\\data__", "text\\db\\mod.loc"]
    );
    assert_eq!(
        export_view["packedFiles"]["text\\db\\mod.loc"]["schemaFields"]
            .as_array()
            .unwrap()
            .len(),
        6
    );

    // locs
    let view = call(
        &b,
        "pack_view",
        json!({"path": pack, "game": "wh3", "schemaPath": schema, "getLocs": true}),
    )
    .await
    .unwrap();
    let loc = &view["packedFiles"]["text\\db\\mod.loc"];
    assert_eq!(loc["schemaFields"].as_array().unwrap().len(), 6);
    assert_eq!(loc["schemaFields"][4]["resolvedKeyValue"], "two \u{1f600}");
    assert_eq!(loc["tableSchema"]["fields"][2]["field_type"], "Boolean");
    assert!(loc.get("version").is_none());

    // a selected file with no schema: the view is null, like `getPackViewData` returning undefined
    let view = call(
        &b,
        "pack_view",
        json!({"path": pack, "game": "wh3", "schemaPath": schema, "selector": {"kind": "file", "fileName": "script\\a.lua"}}),
    )
    .await
    .unwrap();
    assert!(view.is_null());
}

#[tokio::test]
async fn a_partial_table_keeps_its_complete_rows_and_is_read_only() {
    let dir = temp_dir("partial");
    let schema = schema_file(&dir);
    // cut into the third row's optional string
    let pack = write_pack(&dir, &sample_entries(2));
    let b = backend();
    let view = call(
        &b,
        "pack_view",
        json!({"path": pack, "game": "wh3", "schemaPath": schema, "selector": {"kind": "file", "fileName": "db\\things_tables\\data__"}}),
    )
    .await
    .unwrap();
    let file = &view["packedFiles"]["db\\things_tables\\data__"];
    assert_eq!(file["schemaFields"].as_array().unwrap().len(), 8);
    assert_eq!(file["readOnly"], true);
    assert!(file["parseError"].as_str().unwrap().contains("Truncated"));
    // the intact neighbour is untouched
    let view = call(
        &b,
        "pack_view",
        json!({"path": pack, "game": "wh3", "schemaPath": schema, "selector": {"kind": "file", "fileName": "db\\things_tables\\data__2"}}),
    )
    .await
    .unwrap();
    assert!(view["packedFiles"]["db\\things_tables\\data__2"]
        .get("readOnly")
        .is_none());
}

#[tokio::test]
async fn the_registry_reopens_a_changed_file_and_keeps_an_unchanged_one() {
    let dir = temp_dir("stale");
    let schema = schema_file(&dir);
    let path = write_pack(&dir, &sample_entries(0));
    let b = backend();
    let args = json!({"path": path, "game": "wh3", "schemaPath": schema, "selector": {"kind": "file", "fileName": "db\\things_tables\\data__"}});
    call(&b, "pack_view", args.clone()).await.unwrap();
    let first = b
        .shared
        .packs
        .open(&path, PackGame::from_id("wh3").unwrap())
        .unwrap();
    assert_eq!(first.cached_tables(), 1);
    call(&b, "pack_view", args.clone()).await.unwrap();
    let again = b
        .shared
        .packs
        .open(&path, PackGame::from_id("wh3").unwrap())
        .unwrap();
    assert!(
        Arc::ptr_eq(&first, &again),
        "an unchanged file keeps its open pack and parsed tables"
    );

    // the file changes (a longer table): the next command sees the new rows
    let mut entries = sample_entries(0);
    entries[0].payload = things(
        &[
            ("a", 1, 1.5, None),
            ("b", 2, 2.5, None),
            ("c", 3, 3.5, None),
            ("d", 4, 4.5, None),
        ],
        0,
    );
    std::fs::write(&path, build_pack(&entries)).unwrap();
    let view = call(&b, "pack_view", args.clone()).await.unwrap();
    assert_eq!(
        view["packedFiles"]["db\\things_tables\\data__"]["schemaFields"]
            .as_array()
            .unwrap()
            .len(),
        16
    );
    let reopened = b
        .shared
        .packs
        .open(&path, PackGame::from_id("wh3").unwrap())
        .unwrap();
    assert!(!Arc::ptr_eq(&first, &reopened));
    assert_eq!(
        reopened.cached_tables(),
        1,
        "the old parsed tables are gone"
    );

    // invalidate and close
    assert_eq!(
        call(&b, "pack_invalidate", json!({"path": path}))
            .await
            .unwrap()["closed"],
        true
    );
    let view = call(&b, "pack_view", args).await.unwrap();
    assert_eq!(view["packedFiles"].as_object().unwrap().len(), 1);
    assert_eq!(b.shared.packs.len(), 1);
    assert_eq!(
        call(&b, "pack_close", json!({"path": path})).await.unwrap()["closed"],
        true
    );
    assert_eq!(
        call(&b, "pack_close", json!({"path": path})).await.unwrap()["closed"],
        false
    );
    assert_eq!(b.shared.packs.len(), 0);
    // a missing file is an error and leaves nothing open
    std::fs::remove_file(&path).unwrap();
    assert!(call(&b, "pack_open", json!({"path": path, "game": "wh3"}))
        .await
        .is_err());
}

#[test]
fn close_and_invalidate_detach_slots_from_in_flight_opens() {
    let dir = temp_dir("detached-slot");
    let path = write_pack(&dir, &sample_entries(0));
    let game = PackGame::Wh3;
    for invalidate in [false, true] {
        let registry = PackRegistry::default();
        let old = registry.open(&path, game).unwrap();
        let slot = registry.slot(&path).unwrap();
        let mut state = slot.lock().unwrap();
        state.staging.deleted.push("script\\a.lua".to_string());
        let reader = state.reader.clone();
        drop(state);

        let mut in_flight = reader.lock().unwrap();
        assert!(if invalidate {
            registry.invalidate(&path)
        } else {
            registry.remove(&path)
        });
        *in_flight = Some(old.clone());
        drop(in_flight);

        let current = registry.open(&path, game).unwrap();
        assert!(!Arc::ptr_eq(&old, &current));
        assert_eq!(
            registry.staging(&path).unwrap().deleted.len(),
            usize::from(invalidate)
        );
    }
}

#[tokio::test]
async fn files_list_read_file_and_rows_for_save() {
    let dir = temp_dir("rows");
    let schema = schema_file(&dir);
    let pack = write_pack(&dir, &sample_entries(2));
    let b = backend();
    let list = call(&b, "pack_files_list", json!({"path": pack, "game": "wh3"}))
        .await
        .unwrap();
    assert_eq!(list[3], "text\\db\\mod.loc");

    let memory_path = "memory://copy-target";
    call(
        &b,
        "pack_stage",
        json!({
            "path": memory_path,
            "game": "wh3",
            "schemaPath": schema,
            "operations": [
                {"kind": "upsertBytes", "name": "text\\copied.txt", "bytesBase64": "Y29weQ=="},
                {"kind": "upsertText", "name": "script\\staged.lua", "text": "staged"}
            ]
        }),
    )
    .await
    .unwrap();
    assert_eq!(
        call(
            &b,
            "pack_files_list",
            json!({"path": memory_path, "game": "wh3"})
        )
        .await
        .unwrap(),
        json!(["text\\copied.txt", "script\\staged.lua"])
    );
    let memory_file = call(&b, "pack_read_file", json!({"path": memory_path, "game": "wh3", "fileName": "text\\copied.txt", "wantBytes": true})).await.unwrap();
    assert_eq!(memory_file["found"], true);
    assert_eq!(memory_file["bytesBase64"], "Y29weQ==");

    let file = call(&b, "pack_read_file", json!({"path": pack, "game": "wh3", "fileName": "SCRIPT/A.lua", "wantBytes": true, "wantText": true})).await.unwrap();
    assert_eq!(file["found"], true);
    assert_eq!(file["name"], "script\\a.lua");
    assert_eq!(file["text"], "print(1)");
    assert_eq!(file["bytesBase64"], "cHJpbnQoMSk=");
    let missing = call(
        &b,
        "pack_read_file",
        json!({"path": pack, "game": "wh3", "fileName": "nope"}),
    )
    .await
    .unwrap();
    assert_eq!(missing["found"], false);

    let rows = call(&b, "pack_rows_for_save", json!({"path": pack, "game": "wh3", "schemaPath": schema, "tables": ["things_tables"], "includeLocs": true})).await.unwrap();
    assert_eq!(rows["fileNames"].as_array().unwrap().len(), 4);
    // data__ is partial (two complete rows), data__2 has one
    let things = rows["rowsByTable"]["things_tables"].as_array().unwrap();
    assert_eq!(things.len(), 3);
    assert_eq!(
        things[0],
        json!({"key": "a", "n": "1", "f": "1.500", "opt": "x"})
    );
    assert_eq!(things[1]["opt"], "");
    let loc = rows["rowsByTable"]["__loc__"].as_array().unwrap();
    assert_eq!(loc[0], json!({"key": "k1", "text": "one", "tooltip": "0"}));
    let no_locs = call(&b, "pack_rows_for_save", json!({"path": pack, "game": "wh3", "schemaPath": schema, "tables": ["things_tables"], "includeLocs": false})).await.unwrap();
    assert!(no_locs["rowsByTable"].get("__loc__").is_none());
}

#[tokio::test]
async fn generated_write_reopens_and_keeps_staging_conflicted() {
    let dir = temp_dir("generated-write");
    let target = dir.join("generated.pack");
    let path = target.to_string_lossy().into_owned();
    let b = backend();
    let generated = |bytes: &str| json!({"path": path, "game": "wh3", "files": [{"name": "a.txt", "bytesBase64": bytes}]});
    let read = json!({"path": path, "game": "wh3", "fileName": "a.txt", "wantBytes": true});
    call(&b, "pack_write_generated", generated("b2xk"))
        .await
        .unwrap();
    let stamp = stamp_of(&path).unwrap();
    assert_eq!(
        call(&b, "pack_read_file", read.clone()).await.unwrap()["bytesBase64"],
        "b2xk"
    );
    call(
        &b,
        "pack_stage",
        json!({"path": path, "game": "wh3", "operations": [
            {"kind": "upsertText", "name": "pending.txt", "text": "pending"}
        ]}),
    )
    .await
    .unwrap();
    let staging = call(&b, "pack_staging", json!({"path": path}))
        .await
        .unwrap();
    let old_bytes = std::fs::read(&target).unwrap();
    let old_reader = b.shared.packs.open(&path, PackGame::Wh3).unwrap();
    for bad_file in [
        json!({"name": "bad.txt", "bytesBase64": "YQ==junk"}),
        json!({"name": "bad.txt", "bytesBase64": "YQ!"}),
        json!({"name": "bad.txt"}),
    ] {
        let args = json!({"path": path, "game": "wh3", "files": [
            {"name": "ok.txt", "bytesBase64": ""}, bad_file
        ]});
        assert_eq!(
            call(&b, "pack_write_generated", args)
                .await
                .unwrap_err()
                .code,
            "INVALID_ARGS"
        );
    }
    let missing = dir.join("missing").join("output.pack");
    assert!(call(
        &b,
        "pack_write_generated",
        json!({"path": missing, "game": "wh3", "files": []})
    )
    .await
    .is_err());
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        let _lock = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&target)
            .unwrap();
        assert_eq!(
            call(&b, "pack_write_generated", generated("bmV3"))
                .await
                .unwrap_err()
                .code,
            "PACK_TARGET_LOCKED"
        );
    }
    assert_eq!(std::fs::read(&target).unwrap(), old_bytes);
    assert!(Arc::ptr_eq(
        &old_reader,
        &b.shared.packs.open(&path, PackGame::Wh3).unwrap()
    ));
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    assert_eq!(
        call(&b, "pack_staging", json!({"path": path}))
            .await
            .unwrap(),
        staging
    );

    call(&b, "pack_write_generated", generated("bmV3"))
        .await
        .unwrap();
    std::fs::OpenOptions::new()
        .write(true)
        .open(&target)
        .unwrap()
        .set_times(std::fs::FileTimes::new().set_modified(stamp.modified().unwrap()))
        .unwrap();
    // Same size and time, but another file.
    assert_ne!(stamp_of(&path).unwrap(), stamp);
    assert_eq!(
        call(&b, "pack_read_file", read).await.unwrap()["bytesBase64"],
        "bmV3"
    );
    assert_eq!(
        call(&b, "pack_staging", json!({"path": path}))
            .await
            .unwrap(),
        staging
    );
    assert_eq!(
        call(&b, "pack_save", json!({"path": path, "game": "wh3"}))
            .await
            .unwrap_err()
            .code,
        "PACK_SOURCE_CHANGED"
    );
    call(&b, "pack_discard", json!({"path": path}))
        .await
        .unwrap();
    call(
        &b,
        "pack_stage",
        json!({"path": path, "game": "wh3", "operations": [
            {"kind": "upsertText", "name": "pending.txt", "text": "fresh"}
        ]}),
    )
    .await
    .unwrap();
    call(&b, "pack_save", json!({"path": path, "game": "wh3"}))
        .await
        .unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn stamps_compare_file_ids_only_when_both_are_known() {
    let stamp = |ino| Stamp { dev: 1, ino, size: 10, mtime_ns: 5 };
    assert_eq!(stamp(7), stamp(7));
    assert_ne!(stamp(7), stamp(8));
    assert_eq!(stamp(0), stamp(8));
    assert_eq!(stamp(7), stamp(0));
    assert_ne!(stamp(0), Stamp { size: 11, ..stamp(0) });
    assert_ne!(stamp(0), Stamp { mtime_ns: 6, ..stamp(0) });
}

#[tokio::test]
async fn a_same_size_same_time_replacement_is_refused_and_keeps_the_edits() {
    let dir = temp_dir("replaced-base");
    let target = dir.join("base.pack");
    let path = target.to_string_lossy().into_owned();
    let other = dir.join("other.pack");
    let b = backend();
    for (pack, bytes) in [(&target, "b2xk"), (&other, "bmV3")] {
        let files = json!([{"name": "a.txt", "bytesBase64": bytes}]);
        call(&b, "pack_write_generated", json!({"path": pack, "game": "wh3", "files": files}))
            .await
            .unwrap();
    }
    let original = std::fs::metadata(&target).unwrap();
    let replacement = std::fs::OpenOptions::new().write(true).open(&other).unwrap();
    replacement.set_times(std::fs::FileTimes::new().set_modified(original.modified().unwrap())).unwrap();
    drop(replacement);
    assert_eq!(std::fs::metadata(&other).unwrap().len(), original.len());

    let stage = json!({"path": path, "game": "wh3", "operations": [
        {"kind": "upsertText", "name": "pending.txt", "text": "pending"}
    ]});
    call(&b, "pack_stage", stage).await.unwrap();
    let staging = call(&b, "pack_staging", json!({"path": path})).await.unwrap();
    let reader = b.shared.packs.open(&path, PackGame::Wh3).unwrap();
    std::fs::rename(&other, &target).unwrap();
    let replaced_bytes = std::fs::read(&target).unwrap();

    let reopened = b.shared.packs.open(&path, PackGame::Wh3).unwrap();
    assert!(!Arc::ptr_eq(&reader, &reopened), "the reader cache reopens");
    let save_as = dir.join("copy.pack");
    for args in [
        json!({"path": path, "game": "wh3"}),
        json!({"path": path, "game": "wh3", "destination": save_as}),
    ] {
        assert_eq!(call(&b, "pack_save", args).await.unwrap_err().code, "PACK_SOURCE_CHANGED");
    }
    assert!(!save_as.exists());
    assert_eq!(std::fs::read(&target).unwrap(), replaced_bytes);
    assert_eq!(call(&b, "pack_staging", json!({"path": path})).await.unwrap(), staging);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_hard_link_to_the_pack_does_not_refuse_the_save_or_save_as() {
    let dir = temp_dir("hard-linked-base");
    let target = dir.join("base.pack");
    let path = target.to_string_lossy().into_owned();
    let b = backend();
    let files = json!([{"name": "a.txt", "bytesBase64": "b2xk"}]);
    call(&b, "pack_write_generated", json!({"path": path, "game": "wh3", "files": files}))
        .await
        .unwrap();
    let save_as = dir.join("copy.pack");
    for (link, args) in [
        ("one.pack", json!({"path": path, "game": "wh3", "destination": save_as})),
        ("two.pack", json!({"path": path, "game": "wh3"})),
    ] {
        let stage = json!({"path": path, "game": "wh3", "operations": [
            {"kind": "upsertText", "name": "pending.txt", "text": "pending"}
        ]});
        call(&b, "pack_stage", stage).await.unwrap();
        std::fs::hard_link(&target, dir.join(link)).unwrap();
        call(&b, "pack_save", args).await.unwrap();
    }
    assert!(save_as.is_file());
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn committed_flow_writes_are_atomic_and_leave_pending_staging() {
    let dir = temp_dir("committed-flow");
    let path = dir.join("new.pack").to_string_lossy().into_owned();
    let b = backend();
    assert_eq!(
        call(
            &b,
            "pack_create_empty",
            json!({"path": path.clone(), "game": "wh3"})
        )
        .await
        .unwrap()["savedPath"],
        path
    );
    assert_eq!(
        call(
            &b,
            "pack_create_empty",
            json!({"path": path.clone(), "game": "wh3"})
        )
        .await
        .unwrap_err()
        .code,
        "PACK_TARGET_EXISTS"
    );
    let first = call(
        &b,
        "pack_write_committed_flow",
        json!({"path": path.clone(), "game": "wh3", "name": "flows\\a.json", "text": "first"}),
    )
    .await
    .unwrap();
    assert_eq!(first["alreadyExists"], false);
    call(
        &b,
        "pack_write_committed_flow",
        json!({"path": path.clone(), "game": "wh3", "name": "flows\\b.json", "text": "other"}),
    )
    .await
    .unwrap();
    let collision = call(&b, "pack_write_committed_flow", json!({"path": path.clone(), "game": "wh3", "name": "FLOWS/a.json", "text": "collision"})).await.unwrap();
    assert_eq!(collision["alreadyExists"], true);
    assert_eq!(collision["flowName"], "flows\\a.json");
    call(&b, "pack_stage", json!({"path": path.clone(), "game": "wh3", "operations": [{"kind": "upsertText", "name": "flows\\pending.json", "text": "pending"}]})).await.unwrap();
    call(&b, "pack_write_committed_flow", json!({"path": path.clone(), "game": "wh3", "name": "flows\\a.json", "text": "replacement", "overwriteExisting": true})).await.unwrap();
    let staging = call(&b, "pack_staging", json!({"path": path.clone()}))
        .await
        .unwrap();
    assert_eq!(staging["upserts"][0]["name"], "flows\\pending.json");
    let saved = call(&b, "pack_read_file", json!({"path": path.clone(), "game": "wh3", "fileName": "flows\\a.json", "wantText": true})).await.unwrap();
    assert_eq!(saved["text"], "replacement");
    let other = call(
        &b,
        "pack_read_file",
        json!({"path": path, "game": "wh3", "fileName": "flows\\b.json", "wantText": true}),
    )
    .await
    .unwrap();
    assert_eq!(other["text"], "other");
    std::fs::remove_dir_all(dir).unwrap();
}

/// `test/packViewParity.node.test.ts`: tables of other versions, damaged loc files and UTF-16 text.
#[tokio::test]
async fn other_versions_damaged_locs_and_wide_text_are_shown_as_far_as_they_go() {
    let dir = temp_dir("odd");
    let schema = schema_file(&dir);
    let mut newer = vec![0xfc, 0xfd, 0xfe, 0xff, 9, 0, 0, 0, 1, 0, 0, 0, 0];
    newer[9] = 0;
    let mut cut = loc_file(&[("k1", "one"), ("k2", "two"), ("k3", "three")]);
    cut.truncate(cut.len() - 5);
    let mut bad_marker = loc_file(&[("k", "v")]);
    bad_marker[2] = b'X';
    let wide: Vec<u8> = [0xff, 0xfe].into_iter().chain("wide text".encode_utf16().flat_map(u16::to_le_bytes)).collect();
    let pack = write_pack(
        &dir,
        &[
            Entry { name: "db\\things_tables\\newer", payload: newer },
            Entry { name: "text\\db\\cut.loc", payload: cut },
            Entry { name: "text\\db\\bad.loc", payload: bad_marker },
            Entry { name: "ui\\text.txt", payload: wide },
            Entry { name: "ui\\surrogate.txt", payload: vec![0xff, 0xfe, 0x61, 0, 0, 0xd8, 0x62, 0, 0x43] },
        ],
    );
    let b = backend();
    let view = call(&b, "pack_view", json!({"path": pack, "game": "wh3", "schemaPath": schema, "selector": {"kind": "file", "fileName": "db\\things_tables\\newer"}})).await.unwrap();
    assert!(view.is_null() || view["packedFiles"]["db\\things_tables\\newer"]["schemaFields"].as_array().is_none_or(Vec::is_empty), "{view}");
    let view = call(&b, "pack_view", json!({"path": pack, "game": "wh3", "schemaPath": schema, "getLocs": true})).await.unwrap();
    for (name, cells) in [("text\\db\\cut.loc", 6), ("text\\db\\bad.loc", 0)] {
        let file = &view["packedFiles"][name];
        assert_eq!(file["readOnly"], true, "{name}: {file}");
        assert!(file["parseError"].is_string(), "{name}");
        assert_eq!(file["schemaFields"].as_array().map_or(0, Vec::len), cells, "{name}");
    }
    let read = call(&b, "pack_read_file", json!({"path": pack, "game": "wh3", "fileName": "UI/Text.txt", "wantText": true, "wantBytes": true})).await.unwrap();
    assert_eq!((&read["found"], &read["name"], &read["text"]), (&json!(true), &json!("ui\\text.txt"), &json!("wide text")));
    assert_eq!(read["bytesBase64"], json!(base64(&[0xff, 0xfe].into_iter().chain("wide text".encode_utf16().flat_map(u16::to_le_bytes)).collect::<Vec<u8>>())));
    // A lone surrogate stays one, so the answer is not valid UTF-8 JSON for serde: compare the text.
    let surrogate = b.call("pack_read_file", &json!({"path": pack, "game": "wh3", "fileName": "ui\\surrogate.txt", "wantText": true}).to_string(), None).await.unwrap();
    assert!(surrogate.contains(r#""a\ud800b""#), "{surrogate}");
    let missing = call(&b, "pack_read_file", json!({"path": pack, "game": "wh3", "fileName": "nope.txt"})).await.unwrap();
    assert_eq!(missing, json!({"found": false}));
}

/// `test/readPackBadIndex.node.test.ts`: a pack whose index does not fit is refused by name; its neighbour is read.
#[tokio::test]
async fn a_pack_whose_index_does_not_fit_is_refused_with_its_name() {
    let dir = temp_dir("bad-index");
    let good = build_pack(&sample_entries(0));
    let patched = |delta: i32| {
        let mut bytes = good.clone();
        let size = i32::from_le_bytes(bytes[20..24].try_into().unwrap()) + delta;
        bytes[20..24].copy_from_slice(&size.to_le_bytes());
        bytes
    };
    let b = backend();
    std::fs::write(dir.join("good.pack"), &good).unwrap();
    for (name, bytes) in [("large", patched(3)), ("small", patched(-3)), ("short", good[..good.len() - 2].to_vec())] {
        let path = dir.join(format!("{name}.pack"));
        std::fs::write(&path, bytes).unwrap();
        let error = call(&b, "pack_open", json!({"path": path, "game": "wh3"})).await.unwrap_err();
        assert!(error.message.contains(&format!("{name}.pack: ")) && error.message.contains("Invalid pack "), "{}", error.message);
    }
    let opened = call(&b, "pack_open", json!({"path": dir.join("good.pack"), "game": "wh3"})).await.unwrap();
    assert_eq!(opened["tables"].as_array().unwrap().len(), 4);
}

/// `test/packViewParity.node.test.ts`: the view through the vanilla DB cache, and every case that falls back to the pack.
#[tokio::test]
async fn the_view_uses_the_vanilla_db_cache_only_for_its_own_source_and_schema() {
    let dir = temp_dir("view-cache");
    let schema = schema_file(&dir);
    for sub in ["data", "user"] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
    }
    let source = dir.join("data").join("db.pack");
    std::fs::write(&source, build_pack(&sample_entries(0))).unwrap();
    let age = |path: &std::path::Path, seconds: u64| {
        let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
        file.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(seconds)).unwrap();
    };
    // A db.pack modified within the last 2 s counts as being written.
    age(&source, 3600);
    let b = backend();
    call(&b, "vanilla_db_cache_ensure", json!({"game": "wh3", "dataFolder": dir.join("data"), "dbPackName": "db.pack", "schemaPath": schema, "userDataPath": dir.join("user"), "generation": 1})).await.unwrap();
    let cache = dir.join("user").join("vanilla-db-cache-wh3.bin");
    assert!(cache.is_file());
    let view = |path: std::path::PathBuf, schema: String, cache: Option<std::path::PathBuf>| {
        let b = b.clone();
        async move {
            let mut args = json!({"path": path, "game": "wh3", "schemaPath": schema, "selector": {"kind": "table", "dbName": "things_tables", "dbSubname": "data__"}});
            if let Some(cache) = cache {
                args["vanillaDbCachePath"] = json!(cache);
            }
            call(&b, "pack_view", args).await.unwrap()
        }
    };
    let cells = |view: &Value, name: &str| view["packedFiles"][name]["schemaFields"].as_array().unwrap().len();
    let direct = view(source.clone(), schema.clone(), None).await;
    assert_eq!((cells(&direct, "db\\things_tables\\data__"), cells(&direct, "db\\things_tables\\data__2")), (12, 4));
    // From the cache: the one exact table has its rows, the prefix sibling stays index-only.
    let cached = view(source.clone(), schema.clone(), Some(cache.clone())).await;
    assert_eq!(cached["packedFiles"]["db\\things_tables\\data__"]["schemaFields"], direct["packedFiles"]["db\\things_tables\\data__"]["schemaFields"]);
    assert_eq!(cells(&cached, "db\\things_tables\\data__2"), 0);

    // Another source pack.
    let other = dir.join("other.pack");
    std::fs::copy(&source, &other).unwrap();
    assert_eq!(view(other.clone(), schema.clone(), Some(cache.clone())).await, view(other, schema.clone(), None).await);
    // A truncated cache.
    let corrupt = dir.join("corrupt.bin");
    let bytes = std::fs::read(&cache).unwrap();
    std::fs::write(&corrupt, &bytes[..bytes.len() - 1]).unwrap();
    assert_eq!(view(source.clone(), schema.clone(), Some(corrupt)).await, direct);
    // A schema with another key layout.
    let text = whmm_core::zstd_codec::decompress(&std::fs::read(&schema).unwrap()).unwrap();
    let mut changed: Value = serde_json::from_slice(&text).unwrap();
    changed["definitions"]["things_tables"][0]["fields"][0]["is_key"] = json!(false);
    let mismatched = dir.join("mismatched.json.zst");
    std::fs::write(&mismatched, whmm_core::zstd_codec::compress(changed.to_string().as_bytes(), 3).unwrap()).unwrap();
    let mismatched = mismatched.to_string_lossy().into_owned();
    assert_eq!(view(source.clone(), mismatched.clone(), Some(cache.clone())).await, view(source.clone(), mismatched, None).await);
    // The source was written again since the cache was built.
    age(&source, 1800);
    assert_eq!(view(source.clone(), schema.clone(), Some(cache)).await, view(source.clone(), schema, None).await);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn table_paths_and_array_index_keys() {
    assert_eq!(
        parse_db_table_path("db\\x_tables\\data__"),
        Some(("db", "x_tables", "data__"))
    );
    assert_eq!(
        parse_db_table_path("unusedtables\\x_tables\\a\\b"),
        Some(("unusedtables", "x_tables", "a\\b"))
    );
    assert_eq!(parse_db_table_path("db\\x_tables"), None);
    assert_eq!(parse_db_table_path("db\\\\a"), None);
    assert_eq!(table_path("t", "s", None), "db\\t\\s");
    assert_eq!(table_path("db", "x.loc", Some("text")), "text\\db\\x.loc");
    assert_eq!(table_path("db", "x.loc", Some("")), "db\\x.loc");
    assert_eq!(
        crate::pack_view::LOC_VERSION_JSON
            .matches("StringU16")
            .count(),
        2
    );
}
