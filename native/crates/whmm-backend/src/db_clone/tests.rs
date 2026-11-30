use serde_json::{json, Value};
use whmm_core::db::CellValue;
use whmm_core::pack::PackGame;

use crate::pack_view::{JsTextOwned, TableData};
use crate::packs::tests::{backend, build_pack, call, schema_file, temp_dir, things, Entry};
use crate::packs::{parse_db_table_path, ReverseRefIndexCache, ReverseRefIndexKey};

#[tokio::test]
async fn db_clone_reverse_refs_preserves_pack_order_deduplicates_and_reopens_stale_sources() {
    let dir = temp_dir("db-clone-reverse-refs");
    let schema = schema_file(&dir);
    let selected_path = dir.join("selected.pack");
    let vanilla_path = dir.join("vanilla.pack");
    let corrupt_path = dir.join("corrupt-secondary.pack");
    let selected_entries = [
        Entry { name: "db\\things_tables\\data__", payload: things(&[("mod_first", 1, 0.0, None), ("duplicate", 1, 0.0, None)], 0) },
        Entry { name: "db\\things_tables\\data__2", payload: things(&[("mod_second_file", 1, 0.0, None)], 0) },
    ];
    let vanilla_entries = [
        Entry { name: "db\\things_tables\\data__", payload: things(&[("duplicate", 1, 0.0, None), ("vanilla_last", 1, 0.0, None)], 0) },
    ];
    let corrupt_entries = [Entry { name: "db\\things_tables\\data__", payload: b"not a db table".to_vec() }];
    std::fs::write(&selected_path, build_pack(&selected_entries)).unwrap();
    std::fs::write(&vanilla_path, build_pack(&vanilla_entries)).unwrap();
    std::fs::write(&corrupt_path, build_pack(&corrupt_entries)).unwrap();
    let selected_path = selected_path.to_string_lossy().into_owned();
    let vanilla_path = vanilla_path.to_string_lossy().into_owned();
    let corrupt_path = corrupt_path.to_string_lossy().into_owned();
    let missing_path = dir.join("missing.pack").to_string_lossy().into_owned();
    let b = backend();

    let args = json!({
        "packPaths": [selected_path, missing_path, corrupt_path, vanilla_path], "game": "wh3", "schemaPath": schema,
        "tableName": "things_tables", "reverseRefColumn": "n", "targetColumns": ["key"], "value": "1"
    });
    let result = call(&b, "db_clone_reverse_refs", args.clone()).await.unwrap();
    assert_eq!(result, json!([
        {"targetColumn": "key", "value": "mod_first"},
        {"targetColumn": "key", "value": "duplicate"},
        {"targetColumn": "key", "value": "mod_second_file"},
        {"targetColumn": "key", "value": "vanilla_last"}
    ]));

    let fallback = call(&b, "db_clone_reverse_refs", json!({
        "packPaths": [selected_path], "game": "wh3", "schemaPath": schema, "tableName": "things_tables",
        "reverseRefColumn": "n", "targetColumns": [], "value": "1"
    })).await.unwrap();
    assert_eq!(fallback, json!([{"targetColumn": "n", "value": "1"}]));

    let missing_selected = call(&b, "db_clone_reverse_refs", json!({
        "packPaths": [missing_path, vanilla_path], "game": "wh3", "schemaPath": schema, "tableName": "things_tables",
        "reverseRefColumn": "n", "targetColumns": ["key"], "value": "1"
    })).await.unwrap();
    assert_eq!(missing_selected, json!([]));

    // Reopening after a source-size change replaces the parsed-table and reverse-row caches.
    let replacement = [Entry { name: "db\\things_tables\\data__", payload: things(&[("fresh_after_reopen", 1, 0.0, None)], 0) }];
    std::fs::write(&selected_path, build_pack(&replacement)).unwrap();
    let reopened = call(&b, "db_clone_reverse_refs", json!({
        "packPaths": [selected_path], "game": "wh3", "schemaPath": schema, "tableName": "things_tables",
        "reverseRefColumn": "n", "targetColumns": ["key"], "value": "1"
    })).await.unwrap();
    assert_eq!(reopened, json!([{"targetColumn": "key", "value": "fresh_after_reopen"}]));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn db_clone_source_rows_keeps_pack_file_order_exact_bytes_and_column_value_order() {
    let dir = temp_dir("db-clone-source-rows");
    let schema = schema_file(&dir);
    let selected_path = dir.join("selected.pack");
    let vanilla_path = dir.join("vanilla.pack");
    std::fs::write(&selected_path, build_pack(&[
        Entry { name: "db\\things_tables\\data__2", payload: things(&[("mod_second_file", 1, 0.0, None)], 0) },
        Entry { name: "db\\things_tables\\data__", payload: things(&[("mod_first", 1, 0.0, None), ("duplicate", 1, 0.0, None)], 0) },
        Entry { name: "db\\unicode_tables\\data__", payload: {
            let mut bytes = vec![0xfc, 0xfd, 0xfe, 0xff];
            bytes.extend_from_slice(&0i32.to_le_bytes());
            bytes.push(1);
            bytes.extend_from_slice(&1u32.to_le_bytes());
            bytes.extend_from_slice(&1u16.to_le_bytes());
            bytes.extend_from_slice(&0xd800u16.to_le_bytes());
            bytes
        } },
    ])).unwrap();
    std::fs::write(&vanilla_path, build_pack(&[
        Entry { name: "db\\things_tables\\data__", payload: things(&[("duplicate", 1, 0.0, None), ("vanilla_last", 1, 0.0, None)], 0) },
    ])).unwrap();
    let selected_path = selected_path.to_string_lossy().into_owned();
    let vanilla_path = vanilla_path.to_string_lossy().into_owned();
    let b = backend();
    let paths = vec![selected_path.clone(), vanilla_path];
    let duplicate: Vec<u16> = "duplicate".encode_utf16().collect();
    let one: Vec<u16> = "1".encode_utf16().collect();
    let selection = [("key", duplicate.as_slice()), ("n", one.as_slice())];

    let rows = super::source::source_rows(&b.shared, PackGame::Wh3, &paths, &schema, "things_tables", &selection).unwrap();
    let encountered: Vec<_> = rows.iter().flat_map(|file| file.rows.iter())
        .map(|row| String::from_utf16(&row[0].value.0).unwrap()).collect();
    assert_eq!(encountered, ["mod_first", "duplicate", "mod_second_file", "duplicate", "vanilla_last"]);
    assert_eq!(rows[0].rows.len(), 2, "a row matching multiple selected values is returned once");
    assert_eq!(rows[0].rows[0][0].bytes, [9, 0, b'm', b'o', b'd', b'_', b'f', b'i', b'r', b's', b't']);
    assert_eq!(String::from_utf16(&rows[0].rows[0][0].value.0).unwrap(), "mod_first");

    let values = super::source::column_values(&b.shared, PackGame::Wh3, &paths, &schema, "things_tables", "key").unwrap();
    assert_eq!(values.iter().map(|value| String::from_utf16(&value.0).unwrap()).collect::<Vec<_>>(),
        vec!["mod_first", "duplicate", "mod_second_file", "vanilla_last"]);

    let unicode_path = vec![selected_path];
    let lone_surrogate = [0xd800];
    let unicode_selection = [("text", lone_surrogate.as_slice())];
    let unicode_rows = super::source::source_rows(&b.shared, PackGame::Wh3, &unicode_path, &schema, "unicode_tables", &unicode_selection).unwrap();
    assert_eq!(unicode_rows[0].rows[0][0].value.0, lone_surrogate);
    assert_eq!(unicode_rows[0].rows[0][0].bytes, [1, 0, 0, 0xd8]);
    let unicode_values = super::source::column_values(&b.shared, PackGame::Wh3, &unicode_path, &schema, "unicode_tables", "text").unwrap();
    assert_eq!(unicode_values[0].0, lone_surrogate);
    let _ = std::fs::remove_dir_all(dir);
}


#[tokio::test]
async fn db_clone_failed_append_keeps_destination_bytes_and_viewer_staging() {
    let dir = temp_dir("db-clone-failed-append");
    let path = dir.join("target.pack");
    let original = build_pack(&[Entry { name: "existing.bin", payload: b"original".to_vec() }]);
    std::fs::write(&path, &original).unwrap();
    let backend = backend();
    let path = path.to_string_lossy().into_owned();
    let stage = json!({"path": path, "game": "wh3", "operations": [
        {"kind": "upsertText", "name": "script\\pending.lua", "text": "pending"}
    ]});
    backend.call("pack_stage", &stage.to_string(), None).await.unwrap();

    let result = super::output::write_output(
        &backend.shared,
        PackGame::Wh3,
        &path,
        true,
        [
            Ok(("new.bin".to_string(), b"new payload".to_vec())),
            Err(crate::error::CommandError::invalid_args("raw entry unavailable")),
        ].into_iter(),
    );
    assert!(result.is_err());
    assert_eq!(std::fs::read(&path).unwrap(), original);

    let staged = backend.call("pack_stage", &json!({"path": path, "game": "wh3", "operations": []}).to_string(), None).await.unwrap();
    let staged: Value = serde_json::from_str(&staged).unwrap();
    assert_eq!(staged["upserts"][0]["name"], "script\\pending.lua");
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn db_clone_forward_rows_pins_root_and_returns_all_matches_from_first_winning_file() {
    let dir = temp_dir("db-clone-forward-rows");
    let schema = schema_file(&dir);
    let selected_path = dir.join("selected.pack");
    let vanilla_path = dir.join("vanilla.pack");
    let selected_entries = [
        Entry { name: "db\\things_tables\\data__", payload: things(&[("mod_é", 1, 0.0, None), ("duplicate", 1, 0.0, None)], 0) },
        Entry { name: "db\\things_tables\\data__2", payload: things(&[("later_file", 1, 0.0, None)], 0) },
    ];
    let vanilla_entries = [
        Entry { name: "db\\things_tables\\data__", payload: things(&[("vanilla_match", 1, 0.0, None)], 0) },
    ];
    std::fs::write(&selected_path, build_pack(&selected_entries)).unwrap();
    std::fs::write(&vanilla_path, build_pack(&vanilla_entries)).unwrap();
    let selected_path = selected_path.to_string_lossy().into_owned();
    let vanilla_path = vanilla_path.to_string_lossy().into_owned();
    let b = backend();

    let explicit_root = call(&b, "db_clone_forward_rows", json!({
        "packPaths": [selected_path], "game": "wh3", "schemaPath": schema,
        "tableName": "things_tables", "subname": "data__2",
        "query": {"kind": "row", "row": 0, "column": 0}
    })).await.unwrap();
    assert_eq!(explicit_root["fileName"], "db\\things_tables\\data__2");
    assert_eq!(explicit_root["rows"][0]["cells"][0]["value"], "later_file");

    let first_root = call(&b, "db_clone_forward_rows", json!({
        "packPaths": [selected_path], "game": "wh3", "schemaPath": schema,
        "tableName": "things_tables", "subname": "",
        "query": {"kind": "key", "columns": ["key"], "value": "mod_é", "firstRowOnly": true}
    })).await.unwrap();
    assert_eq!(first_root["fileName"], "db\\things_tables\\data__");
    assert_eq!(first_root["rows"][0]["cells"][0]["value"], "mod_é");

    let forward_matches = call(&b, "db_clone_forward_rows", json!({
        "packPaths": [selected_path, vanilla_path], "game": "wh3", "schemaPath": schema,
        "tableName": "things_tables",
        "query": {"kind": "key", "columns": ["n"], "value": "1"}
    })).await.unwrap();
    assert_eq!(forward_matches["fileName"], "db\\things_tables\\data__");
    assert_eq!(forward_matches["rows"].as_array().unwrap().len(), 2);
    assert_eq!(forward_matches["rows"][0]["cells"][0]["value"], "mod_é");
    assert_eq!(forward_matches["rows"][1]["cells"][0]["value"], "duplicate");
    assert_eq!(forward_matches["rows"][0]["cells"][1]["reference"], json!(["other_tables", "key"]));

    let missing = call(&b, "db_clone_forward_rows", json!({
        "packPaths": [selected_path], "game": "wh3", "schemaPath": schema,
        "tableName": "things_tables", "fileName": "db\\things_tables\\missing",
        "query": {"kind": "row", "row": 0, "column": 0}
    })).await.unwrap();
    assert_eq!(missing, Value::Null);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn db_clone_reverse_row_index_preserves_utf16_and_gui_i64_resolution() {
    let data = TableData {
        buf: Vec::new(),
        table: Some(whmm_core::db::ParsedTable {
            preamble: whmm_core::db::Preamble { guid: None, version: None, bytes_len: 0, row_count: 2 },
            rows: vec![
                vec![whmm_core::db::Cell { field_index: 0, range: 0..0, value: CellValue::StringU16(vec![0xd800]) }],
                vec![whmm_core::db::Cell { field_index: 0, range: 0..0, value: CellValue::I64(9_007_199_254_740_993) }],
            ],
            trailing: 0..0,
        }),
        version: None,
        guid: None,
        preamble: None,
        parse_version: Some(0),
        error: None,
    };
    let mut cache = ReverseRefIndexCache::default();
    let index = cache.get_or_build(ReverseRefIndexKey(0, 1, "ref".into()), &data, 0);
    assert_eq!(index.get(&vec![0xd800]), Some(&vec![0]));
    assert_eq!(index.get(&"9007199254740992".encode_utf16().collect::<Vec<_>>()), Some(&vec![1]));
    assert_eq!(serde_json::to_string(&JsTextOwned(vec![0xd800])).unwrap(), "\"\\ud800\"");
}

/// A large clone looks up more columns than the first cache held (16), over and over. Each index must be built once.
#[test]
fn reverse_row_indexes_of_many_columns_are_reused() {
    let data = TableData {
        buf: Vec::new(),
        table: Some(whmm_core::db::ParsedTable {
            preamble: whmm_core::db::Preamble { guid: None, version: None, bytes_len: 0, row_count: 1 },
            rows: vec![vec![whmm_core::db::Cell { field_index: 0, range: 0..0, value: CellValue::I64(1) }]],
            trailing: 0..0,
        }),
        version: None,
        guid: None,
        preamble: None,
        parse_version: Some(0),
        error: None,
    };
    let mut cache = ReverseRefIndexCache::default();
    let mut pass = || (0..200).map(|entry| cache.get_or_build(ReverseRefIndexKey(entry, 1, "ref".into()), &data, 0)).collect::<Vec<_>>();
    let (first, second) = (pass(), pass());
    assert!(first.iter().zip(&second).all(|(a, b)| std::sync::Arc::ptr_eq(a, b)));
}

/// `db_entries` must list the same files in the same order as the scan over all sorted entries it replaced.
#[test]
fn db_entries_match_the_full_scan() {
    let dir = temp_dir("db-clone-db-entries");
    let path = dir.join("entries.pack");
    let names = [
        "db\\things_tables\\zz", "db\\things_tables\\data__", "db\\things_tables\\B", "db\\things_tables\\a",
        "db\\other_tables\\data__", "db\\things_tables_extra\\data__", "text\\db\\things_tables.loc", "script\\things_tables\\a",
    ];
    let entries = names.map(|name| Entry { name, payload: things(&[("k", 1, 0.0, None)], 0) });
    std::fs::write(&path, build_pack(&entries)).unwrap();
    let pack = backend().shared.packs.open(&path.to_string_lossy(), whmm_core::pack::PackGame::Wh3).unwrap();
    for table in ["things_tables", "other_tables", "things_tables_extra", "absent_tables"] {
        let scanned: Vec<usize> = pack.sorted()
            .filter(|(_, entry)| matches!(parse_db_table_path(&entry.name), Some(("db", name, _)) if name == table))
            .map(|(index, _)| index)
            .collect();
        assert_eq!(pack.db_entries(table), scanned, "{table}");
    }
    assert_eq!(pack.db_entries("things_tables").len(), 4);
}
