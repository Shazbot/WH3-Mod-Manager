//! Tables whose schema version has a field type the codec cannot decode (`OptionalStringU16`, or the object type
//! `SequenceU32`, whose version `ViewSchema::from_json` drops) stay read-only, reject edits and keep their bytes.
use std::collections::BTreeMap;

use serde_json::{json, Value};
use whmm_core::pack::PackGame;

use crate::db_clone::source::source_rows;
use crate::packs::tests::{backend, build_pack, call, temp_dir, Entry};

fn header(version: i32, rows: u32) -> Vec<u8> {
    let mut out = vec![0xfc, 0xfd, 0xfe, 0xff];
    out.extend_from_slice(&version.to_le_bytes());
    out.push(1);
    out.extend_from_slice(&rows.to_le_bytes());
    out
}

fn s8(text: &str) -> Vec<u8> {
    let mut out = (text.len() as u16).to_le_bytes().to_vec();
    out.extend_from_slice(text.as_bytes());
    out
}

fn opt16(text: &str) -> Vec<u8> {
    let units: Vec<u8> = text.encode_utf16().flat_map(|unit| unit.to_le_bytes()).collect();
    let mut out = vec![1];
    out.extend_from_slice(&(text.encode_utf16().count() as u16).to_le_bytes());
    out.extend_from_slice(&units);
    out
}

fn fld(name: &str, field_type: Value, key: bool) -> Value {
    json!({"name": name, "field_type": field_type, "is_key": key, "default_value": "", "is_filename": false,
           "is_reference": [], "description": "", "ca_order": 0, "is_bitwise": 0, "enum_values": {}})
}

fn schema(dir: &std::path::Path) -> String {
    let sequence = || json!({"SequenceU32": {"fields": [{"name": "x", "field_type": "F32"}]}});
    let definitions = json!({
        "things_tables": [{"version": 0, "fields": [fld("key", json!("StringU8"), true), fld("n", json!("I32"), false)]}],
        "farms_tables": [{"version": 0, "fields": [fld("key", json!("StringU8"), true), fld("n", json!("I32"), false), fld("opt", json!("OptionalStringU16"), false)]}],
        "sound_events_tables": [{"version": 0, "fields": [fld("key", json!("OptionalStringU16"), false)]}],
        // newest version supported, the older one dropped by the Rust parser; no version 0 to fall back to
        "models_building_tables": [
            {"version": 8, "fields": [fld("key", json!("StringU8"), true), fld("n", json!("I32"), false)]},
            {"version": 3, "fields": [fld("key", json!("StringU8"), true), fld("n", json!("I32"), false), fld("lines", sequence(), false)]},
        ],
        // a version 0 exists: the dropped version 3 must not fall back to it
        "models_alt_tables": [
            {"version": 1, "fields": [fld("key", json!("StringU8"), true)]},
            {"version": 3, "fields": [fld("key", json!("StringU8"), true), fld("lines", sequence(), false)]},
            {"version": 0, "fields": [fld("key", json!("StringU8"), true), fld("n", json!("I32"), false)]},
        ],
    });
    let path = dir.join("schema_wh3.json.zst");
    std::fs::write(&path, whmm_core::zstd_codec::compress(json!({ "definitions": definitions }).to_string().as_bytes(), 3).unwrap()).unwrap();
    path.to_string_lossy().into_owned()
}

struct Unsupported {
    name: &'static str,
    payload: Vec<u8>,
    /// The parse error must contain this.
    error: &'static str,
}

fn unsupported() -> Vec<Unsupported> {
    let farms = [header(0, 2), s8("a"), 5i32.to_le_bytes().to_vec(), opt16("t1"), s8("b"), 6i32.to_le_bytes().to_vec(), opt16("")].concat();
    let sound = [header(0, 2), opt16("one"), opt16("two")].concat();
    // arbitrary row bytes that a version 8 or version 0 layout would decode into garbage
    let model_rows = [s8("m1"), 7i32.to_le_bytes().to_vec(), vec![2, 0, 0, 0, 0, 0, 0x80, 0x3f, 0, 0, 0, 0]].concat();
    vec![
        Unsupported { name: "db\\farms_tables\\data__", payload: farms, error: "Unsupported DB field type OptionalStringU16" },
        Unsupported { name: "db\\sound_events_tables\\data__", payload: sound, error: "Unsupported DB field type OptionalStringU16" },
        Unsupported { name: "db\\models_building_tables\\data__", payload: [header(3, 1), model_rows.clone()].concat(), error: "No supported schema version 3" },
        Unsupported { name: "db\\models_alt_tables\\data__", payload: [header(3, 1), model_rows].concat(), error: "No supported schema version 3" },
    ]
}

fn entries() -> Vec<Entry> {
    let mut entries: Vec<Entry> = unsupported().into_iter().map(|u| Entry { name: u.name, payload: u.payload }).collect();
    entries.push(Entry { name: "db\\things_tables\\data__", payload: things_table() });
    entries.push(Entry { name: "script\\a.lua", payload: b"print(1)".to_vec() });
    entries
}

fn things_table() -> Vec<u8> {
    [header(0, 1), s8("k"), 1i32.to_le_bytes().to_vec()].concat()
}

fn read_pack(b: &crate::Backend, path: &str) -> BTreeMap<String, Vec<u8>> {
    let pack = b.shared.packs.open(path, PackGame::Wh3).unwrap();
    pack.entries().iter().enumerate().map(|(i, e)| (e.name.clone(), pack.reader().read_payload(i, 1 << 30).unwrap())).collect()
}

#[tokio::test]
async fn unsupported_versions_are_read_only_reject_edits_and_survive_a_save() {
    let dir = temp_dir("unsupported");
    let schema = schema(&dir);
    let pack = dir.join("m.pack").to_string_lossy().into_owned();
    std::fs::write(&pack, build_pack(&entries())).unwrap();
    let b = backend();
    let original = read_pack(&b, &pack);

    for table in unsupported() {
        // view: an error, read-only, and no decoded cells
        let view = call(&b, "pack_view", json!({"path": pack, "game": "wh3", "schemaPath": schema, "selector": {"kind": "file", "fileName": table.name}})).await.unwrap();
        if table.name.contains("models_alt") {
            // the dropped version 3 does not fall back to version 0 or 1: the viewer gets no view of the file
            assert!(view.is_null(), "{view}");
            let staged = call(&b, "pack_stage", json!({"path": pack, "game": "wh3", "schemaPath": schema, "operations": [{
                "kind": "upsertDb", "name": table.name, "schemaFields": [], "version": 3,
                "tableSchema": {"version": 0, "fields": [fld("key", json!("StringU8"), true), fld("n", json!("I32"), false)]}}]})).await;
            let message = format!("{:?}", staged.expect_err("an edit of a version the schema cannot parse was staged"));
            assert!(message.contains("Cannot edit"), "{message}");
            continue;
        }
        let file = &view["packedFiles"][table.name];
        assert_eq!(file["readOnly"], true, "{}", table.name);
        assert!(file["parseError"].as_str().unwrap().contains(table.error), "{}: {}", table.name, file["parseError"]);
        assert_eq!(file["schemaFields"].as_array().unwrap().len(), 0, "{}", table.name);

        // edit: staging the table (as the viewer would send it) is rejected and nothing is staged
        let staged = call(&b, "pack_stage", json!({"path": pack, "game": "wh3", "schemaPath": schema, "operations": [{
            "kind": "upsertDb", "name": table.name, "schemaFields": [], "tableSchema": file["tableSchema"],
            "version": file["version"], "dbPreamble": file["dbPreamble"]}]})).await;
        let message = format!("{:?}", staged.expect_err(&format!("{}: an edit of an unsupported table was staged", table.name)));
        assert!(message.contains("Cannot edit"), "{}: {message}", table.name);
        let state = call(&b, "pack_staging", json!({"path": pack, "game": "wh3"})).await.unwrap();
        assert_eq!(state["upserts"].as_array().map_or(0, Vec::len), 0, "{}", table.name);

        // rows for save: none
        let rows = call(&b, "pack_rows_for_save", json!({"path": pack, "game": "wh3", "schemaPath": schema,
            "tables": [table.name.split('\\').nth(1).unwrap()], "includeLocs": false})).await.unwrap();
        let by_table = rows["rowsByTable"].as_object().unwrap();
        assert!(by_table.values().all(|rows| rows.as_array().unwrap().is_empty()), "{}: {rows}", table.name);
    }

    // a change to another file, staged and saved: the unsupported entries are byte-identical
    call(&b, "pack_stage", json!({"path": pack, "game": "wh3", "operations": [{"kind": "upsertText", "name": "script\\a.lua", "text": "print(2)"}]})).await.unwrap();
    let out = dir.join("out.pack").to_string_lossy().into_owned();
    call(&b, "pack_save", json!({"path": pack, "game": "wh3", "destination": out})).await.unwrap();
    let saved = read_pack(&b, &out);
    assert_eq!(saved["script\\a.lua"], b"print(2)");
    for table in unsupported() {
        assert_eq!(saved[table.name], table.payload, "{} changed on save", table.name);
        assert_eq!(saved[table.name], original[table.name]);
    }
    assert_eq!(saved["db\\things_tables\\data__"], things_table());
}

#[test]
fn db_clone_source_rows_never_emit_rows_of_an_unsupported_table() {
    let dir = temp_dir("unsupported-clone");
    let schema = schema(&dir);
    let pack = dir.join("m.pack").to_string_lossy().into_owned();
    std::fs::write(&pack, build_pack(&entries())).unwrap();
    let b = backend();
    let a: Vec<u16> = "a".encode_utf16().collect();
    let m1: Vec<u16> = "m1".encode_utf16().collect();
    let one: Vec<u16> = "one".encode_utf16().collect();
    let cases: [(&str, &str, &[u16]); 4] = [
        ("farms_tables", "key", &a),
        ("sound_events_tables", "key", &one),
        ("models_building_tables", "key", &m1),
        ("models_alt_tables", "key", &m1),
    ];
    for (table, column, value) in cases {
        let rows = source_rows(&b.shared, PackGame::Wh3, &[pack.clone()], &schema, table, &[(column, value)]).unwrap();
        assert!(rows.is_empty(), "{table} emitted source rows");
    }
}
