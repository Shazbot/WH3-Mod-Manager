use serde_json::{json, Value};
use whmm_core::db::CellValue;
use whmm_core::pack::PackGame;

use super::source::{forward_rows, reverse_refs, DbCloneForwardQuery, DbCloneForwardRowsArgs};
use crate::pack_view::{JsTextOwned, TableData};
use crate::packs::tests::{backend, build_pack, schema_file, temp_dir, things, Entry};
use crate::packs::{parse_db_table_path, ReverseRefIndexCache, ReverseRefIndexKey};

fn text(value: &str) -> Vec<u16> {
    value.encode_utf16().collect()
}

/// `reverse_refs` as strings: `(column, value)` pairs in result order.
fn reverse_pairs(result: Vec<super::source::DbCloneReverseRef>) -> Vec<(String, String)> {
    result.into_iter().map(|r| (r.target_column, String::from_utf16(&r.value.0).unwrap())).collect()
}
fn pairs(items: &[(&str, &str)]) -> Vec<(String, String)> {
    items.iter().map(|(c, v)| (c.to_string(), v.to_string())).collect()
}

#[test]
fn reverse_refs_preserves_pack_order_deduplicates_and_reopens_stale_sources() {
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
    let key = vec!["key".to_string()];
    let run = |paths: &[&String], targets: &[String]| {
        let paths: Vec<String> = paths.iter().map(|p| (*p).clone()).collect();
        reverse_pairs(reverse_refs(&b.shared, PackGame::Wh3, &paths, &schema, "things_tables", "n", targets, &text("1")).unwrap())
    };

    // A missing and an unparsable secondary pack are skipped; a repeated value is listed once, in pack order.
    assert_eq!(
        run(&[&selected_path, &missing_path, &corrupt_path, &vanilla_path], &key),
        pairs(&[("key", "mod_first"), ("key", "duplicate"), ("key", "mod_second_file"), ("key", "vanilla_last")])
    );
    // No target columns: the reverse column's own value.
    assert_eq!(run(&[&selected_path], &[]), pairs(&[("n", "1")]));
    // A missing selected pack is an empty result, whatever follows it.
    assert_eq!(run(&[&missing_path, &vanilla_path], &key), pairs(&[]));

    // Reopening after a source-size change replaces the parsed-table and reverse-row caches.
    let replacement = [Entry { name: "db\\things_tables\\data__", payload: things(&[("fresh_after_reopen", 1, 0.0, None)], 0) }];
    std::fs::write(&selected_path, build_pack(&replacement)).unwrap();
    assert_eq!(run(&[&selected_path], &key), pairs(&[("key", "fresh_after_reopen")]));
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

#[test]
fn forward_rows_pins_root_and_returns_all_matches_from_first_winning_file() {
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
    let args = |paths: &[&String], subname: Option<&str>, file_name: Option<&str>, query: DbCloneForwardQuery| DbCloneForwardRowsArgs {
        pack_paths: paths.iter().map(|p| (*p).clone()).collect(),
        schema_path: schema.clone(),
        table_name: "things_tables".into(),
        subname: subname.map(str::to_string),
        file_name: file_name.map(str::to_string),
        query,
    };
    let key = |column: &str, value: &str, first_row_only: bool| DbCloneForwardQuery::Key {
        columns: vec![column.to_string()],
        value: JsTextOwned(text(value)),
        first_row_only,
    };
    let value_of = |text: &JsTextOwned| String::from_utf16(&text.0).unwrap();

    let explicit_root = forward_rows(&b.shared, PackGame::Wh3, &args(&[&selected_path], Some("data__2"), None, DbCloneForwardQuery::Row { row: 0, column: 0 })).unwrap().unwrap();
    assert_eq!(explicit_root.file_name, "db\\things_tables\\data__2");
    assert_eq!(value_of(&explicit_root.rows[0].cells[0].value), "later_file");

    let first_root = forward_rows(&b.shared, PackGame::Wh3, &args(&[&selected_path], Some(""), None, key("key", "mod_é", true))).unwrap().unwrap();
    assert_eq!(first_root.file_name, "db\\things_tables\\data__");
    assert_eq!(value_of(&first_root.rows[0].cells[0].value), "mod_é");

    let forward_matches = forward_rows(&b.shared, PackGame::Wh3, &args(&[&selected_path, &vanilla_path], None, None, key("n", "1", false))).unwrap().unwrap();
    assert_eq!(forward_matches.file_name, "db\\things_tables\\data__");
    assert_eq!(forward_matches.rows.len(), 2);
    assert_eq!(value_of(&forward_matches.rows[0].cells[0].value), "mod_é");
    assert_eq!(value_of(&forward_matches.rows[1].cells[0].value), "duplicate");
    assert_eq!(forward_matches.rows[0].cells[1].reference, Some(vec!["other_tables".to_string(), "key".to_string()]));

    // A key that only the vanilla pack has is found there; a missing selected pack is a miss, whatever follows.
    let vanilla_match = forward_rows(&b.shared, PackGame::Wh3, &args(&[&selected_path, &vanilla_path], None, None, key("key", "vanilla_match", false))).unwrap().unwrap();
    assert_eq!(vanilla_match.pack_path, vanilla_path);
    let missing_path = dir.join("absent.pack").to_string_lossy().into_owned();
    assert!(forward_rows(&b.shared, PackGame::Wh3, &args(&[&missing_path, &vanilla_path], None, None, key("key", "vanilla_match", false))).unwrap().is_none());
    // A pinned file confines the search to it, and a row past the end is a miss.
    let pinned = forward_rows(&b.shared, PackGame::Wh3, &args(&[&selected_path, &vanilla_path], None, Some("db\\things_tables\\data__2"), key("key", "mod_é", true))).unwrap();
    assert!(pinned.is_none());
    assert!(forward_rows(&b.shared, PackGame::Wh3, &args(&[&selected_path], Some("data__"), None, DbCloneForwardQuery::Row { row: 99, column: 0 })).unwrap().is_none());

    let missing = forward_rows(&b.shared, PackGame::Wh3, &args(&[&selected_path], None, Some("db\\things_tables\\missing"), DbCloneForwardQuery::Row { row: 0, column: 0 })).unwrap();
    assert!(missing.is_none());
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

/// The retired TypeScript `isDBCloneSourceRowSelected` rule: a checked node selects its own source row, not every
/// sibling that shares a referenced value, and a selector of another column or value selects nothing.
#[test]
fn source_rows_select_only_the_rows_of_the_selected_cells() {
    let dir = temp_dir("db-clone-selection");
    let schema = schema_file(&dir);
    let path = dir.join("selected.pack");
    std::fs::write(&path, build_pack(&[
        Entry { name: "db\\things_tables\\data__", payload: things(&[("checked", 1, 0.0, None), ("sibling", 1, 0.0, None)], 0) },
    ])).unwrap();
    let paths = vec![path.to_string_lossy().into_owned()];
    let b = backend();
    let rows = |column: &str, value: &str| {
        let value = text(value);
        let found = super::source::source_rows(&b.shared, PackGame::Wh3, &paths, &schema, "things_tables", &[(column, value.as_slice())]).unwrap();
        found.iter().flat_map(|file| file.rows.iter()).map(|row| String::from_utf16(&row[0].value.0).unwrap()).collect::<Vec<_>>()
    };
    assert_eq!(rows("key", "checked"), ["checked"]);
    assert_eq!(rows("n", "1"), ["checked", "sibling"]);
    assert!(rows("n", "checked").is_empty());
    assert!(rows("key", "unknown").is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

/// What the retired `dbCloneWrite` tests (`test/dbCloneSave.node.test.ts`) pinned for the pack output, on the plain
/// `write_output`: a missing destination is created, a replace save leaves only the destination, an append adds
/// suffixes before the extension, keeps the earlier entries and the viewer's staged edits (so a later viewer save sees
/// the source changed), and a rejected entry leaves the target and its directory untouched.
#[tokio::test]
async fn write_output_creates_replaces_and_appends_like_the_retired_write_command() {
    let dir = temp_dir("db-clone-write-output");
    let b = backend();
    let target = dir.join("cloned.pack").to_string_lossy().into_owned();
    let payload = |name: &str, bytes: &[u8]| Ok::<_, crate::error::CommandError>((name.to_string(), bytes.to_vec()));
    let names = |path: &str| -> Vec<String> {
        let pack = b.shared.packs.open(path, PackGame::Wh3).unwrap();
        pack.entries().iter().map(|entry| entry.name.clone()).collect()
    };

    // A missing destination is created (append or not), entries sorted by the pack name order.
    super::output::write_output(&b.shared, PackGame::Wh3, &target, true, [payload("text\\db\\a.loc", b"loc"), payload("db\\t_tables\\data__", b"table")].into_iter()).unwrap();
    assert_eq!(names(&target), ["db\\t_tables\\data__", "text\\db\\a.loc"]);

    // Stage a viewer edit, then append colliding names: suffixes go before the extension, old entries stay in place and the new ones follow.
    let stage = json!({"path": target, "game": "wh3", "operations": [{"kind": "upsertText", "name": "script\\pending.lua", "text": "pending"}]});
    let staged = b.call("pack_stage", &stage.to_string(), None).await.unwrap();
    super::output::write_output(&b.shared, PackGame::Wh3, &target, true, [payload("text\\db\\a.loc", b"loc2"), payload("db\\t_tables\\data__", b"table2")].into_iter()).unwrap();
    assert_eq!(names(&target), ["db\\t_tables\\data__", "text\\db\\a.loc", "db\\t_tables\\data___", "text\\db\\a_.loc"]);
    assert_eq!(b.call("pack_stage", &json!({"path": target, "game": "wh3", "operations": []}).to_string(), None).await.unwrap(), staged);
    let save = b.call("pack_save", &json!({"path": target, "game": "wh3"}).to_string(), None).await;
    assert!(format!("{:?}", save.unwrap_err()).contains("PACK_SOURCE_CHANGED"));

    // A rejected entry (invalid name) leaves the target and the directory as they were.
    let before = std::fs::read(&target).unwrap();
    assert!(super::output::write_output(&b.shared, PackGame::Wh3, &target, true, [payload("invalid\0name", b"x")].into_iter()).is_err());
    assert_eq!(std::fs::read(&target).unwrap(), before);

    // A replace save keeps only the new entries, and no temporary file stays behind.
    super::output::write_output(&b.shared, PackGame::Wh3, &target, false, [payload("db\\t_tables\\data__", b"only")].into_iter()).unwrap();
    assert_eq!(names(&target), ["db\\t_tables\\data__"]);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    let _ = std::fs::remove_dir_all(dir);
}

/// The DB file header the retired write command built: version, row count and the cells, and a row count that does
/// not fit the header is an `INVALID_ARGS` error that writes nothing.
#[test]
fn db_file_payload_has_the_header_for_version_and_row_count() {
    let cells = vec![7u8; 16];
    let (name, bytes) = super::output::db_file_payload("db\\t_tables\\data__".into(), Some(12), 2, [cells.as_slice()]).unwrap();
    assert_eq!(name, "db\\t_tables\\data__");
    assert_eq!(&bytes[..13], [0xfc, 0xfd, 0xfe, 0xff, 12, 0, 0, 0, 1, 2, 0, 0, 0]);
    assert_eq!(&bytes[13..], &cells[..]);
    assert!(super::output::db_header_bytes(Some(12), 0x8000_0000).is_err());
}

// -- The retired `test/dbCloneSourceRows.node.test.ts` command tests, now on the plain functions. -------------------

fn batch(name: &str, version: Option<i32>, column_count: u32, cell_count: usize, cell_bytes: usize) -> super::output::DbCloneOutputBatch {
    super::output::DbCloneOutputBatch { name: name.into(), version, column_count, cell_count, cell_bytes }
}

#[test]
fn group_output_groups_in_encounter_order_with_the_first_emitted_schema() {
    let batches = [batch("a", None, 1, 0, 0), batch("b", None, 2, 2, 11), batch("a", Some(7), 3, 3, 16), batch("b", Some(10), 1, 3, 16), batch("a", None, 3, 6, 36)];
    let groups = super::output::group_output(&batches).unwrap();
    let shape: Vec<_> = groups.iter().map(|g| (g.batch_indexes.clone(), g.row_count, g.file_size)).collect();
    assert_eq!(shape, [(vec![1, 3], 2, 32), (vec![2, 4], 3, 65)]);
    assert!(super::output::group_output(&[batch("a", None, 0, 1, 1)]).is_err());
}

#[test]
fn an_empty_localization_file_and_an_oversized_cell() {
    let empty = super::localization::encode_db_clone_localization(Vec::new(), true).unwrap();
    assert_eq!(empty.bytes, [0xff, 0xfe, 0x4c, 0x4f, 0x43, 0, 1, 0, 0, 0, 0, 0, 0, 0]);
    assert!(empty.row_cell_offsets.is_empty());
    let huge = JsTextOwned(vec![b'x' as u16; 65536]);
    let error = super::localization::encode_db_clone_localization(vec![[JsTextOwned(text("key")), huge]], false).err().unwrap();
    assert_eq!(error.code, "INVALID_ARGS");
}

#[test]
fn clone_edits_encode_with_the_db_byte_layouts() {
    use whmm_core::db::FieldType;
    let encode = |field: &str, value: &str| super::output::encode_cell_text(&FieldType::from_name(field), &text(value)).unwrap();
    assert_eq!(encode("Boolean", "1"), [1]);
    assert_eq!(encode("I16", "-1"), [0xff, 0xff]);
    assert_eq!(encode("I32", "-1"), [0xff; 4]);
    assert_eq!(encode("I64", "9007199254740993"), 9_007_199_254_740_993i64.to_le_bytes());
    assert_eq!(encode("F32", "-0"), (-0.0f32).to_le_bytes());
    assert_eq!(encode("F64", "Infinity"), f64::INFINITY.to_le_bytes());
    assert!(f64::from_le_bytes(encode("F64", "NaN").try_into().unwrap()).is_nan());
    assert_eq!(encode("F64", "NaN"), [0, 0, 0, 0, 0, 0, 0xf8, 0x7f]); // the old typeToBuffer's bytes for "invalid"
    // The old TypeScript wrote it with DataView.setInt32 (big endian), unlike the little-endian I32: 0x01020304.
    assert_eq!(encode("ColourRGB", "16909060"), [1, 2, 3, 4]);
    // Strings: U8 is the UTF-8 text (a lone surrogate becomes U+FFFD), U16 keeps the code units, optional adds a flag.
    assert_eq!(encode("StringU8", "é"), [2, 0, 0xc3, 0xa9]);
    // The old typeToBuffer gave [5, 0, 0xc3, 0xa9, 0xef, 0xbf, 0xbd] for "é\ud800" (the old TypeScript `typeToBuffer` of `12cb250a^`, run).
    assert_eq!(
        super::output::encode_cell_text(&FieldType::from_name("StringU8"), &[0xe9, 0xd800]).unwrap(),
        [5, 0, 0xc3, 0xa9, 0xef, 0xbf, 0xbd]
    );
    assert_eq!(encode("StringU16", "é"), [1, 0, 0xe9, 0]);
    assert_eq!(super::output::encode_cell_text(&FieldType::from_name("StringU16"), &[0xe9, 0xd800]).unwrap(), [2, 0, 0xe9, 0, 0, 0xd8]);
    assert_eq!(encode("OptionalStringU8", ""), [0]);
    assert_eq!(encode("OptionalStringU8", "é"), [1, 2, 0, 0xc3, 0xa9]);
    let too_long = super::output::encode_cell_text(&FieldType::from_name("StringU16"), &vec![b'a' as u16; 65536]).unwrap_err();
    assert_eq!(too_long.code, "INVALID_ARGS");
}

#[test]
fn allocated_ids_are_distinct_across_schema_versions_and_passes_and_can_run_out() {
    use whmm_core::db::FieldType;
    let types: Vec<FieldType> = (0..12).flat_map(|_| ["I16", "I32", "I64", "F32", "F64"]).map(FieldType::from_name).collect();
    let mut occupied = super::ids::occupied_keys([text("0.000").as_slice(), text("1").as_slice()].into_iter());
    let first = super::ids::allocate_ids("t_tables", "number", &types, &mut occupied).unwrap();
    let second = super::ids::allocate_ids("t_tables", "number", &types, &mut occupied).unwrap();
    let keys: std::collections::HashSet<_> = first.iter().chain(&second).map(|id| super::ids::numeric_id_key(&id.value).to_string()).collect();
    assert_eq!(first.len() + second.len(), 2 * types.len());
    assert_eq!(keys.len(), 2 * types.len());
    assert!(!keys.contains("0") && !keys.contains("1"));
    let mut full = super::ids::occupied_keys((0..256).map(|v| text(&format!("{v}.000"))).collect::<Vec<_>>().iter().map(Vec::as_slice));
    let error = super::ids::allocate_ids("t_tables", "number", &[FieldType::from_name("Boolean")], &mut full).unwrap_err();
    assert_eq!(error.code, "PACK_DB_CLONE_ID_EXHAUSTED");
}

#[test]
fn composite_localization_keys_are_planned_and_duplicate_outputs_are_preserved() {
    use super::localization::{plan_db_clone_localization, DbCloneLocalizationFile};
    // The old command test's data. A lone surrogate is not valid UTF-8, so texts are built from code units.
    let units = |value: &str, lone: bool| -> Vec<u16> {
        let mut units: Vec<u16> = value.encode_utf16().collect();
        if lone {
            units.push(0xd800);
        }
        units
    };
    let plain = |value: &str| JsTextOwned(units(value, false));
    let lone = |value: &str| JsTextOwned(units(value, true));
    let files = vec![
        DbCloneLocalizationFile {
            table_name: "clone_tables".into(),
            fields: vec!["label".into(), "tooltip".into()],
            key_column_rewrites: vec![Some(vec![[lone("first"), lone("renamed")], [plain("second"), lone("renamed")]]), None],
            rows: vec![vec![lone("renamed"), plain("suffix")], vec![plain("unmapped"), plain("suffix")]],
        },
        DbCloneLocalizationFile {
            table_name: "clone_tables".into(),
            fields: vec!["label".into()],
            key_column_rewrites: vec![Some(vec![[plain("later"), lone("renamed")]]), None],
            rows: vec![vec![lone("renamed"), plain("suffix")]],
        },
    ];
    let planned: Vec<(Vec<u16>, Vec<u16>)> =
        plan_db_clone_localization(files).unwrap().into_iter().map(|key| (key.output.0, key.source.0)).collect();
    // `prefix` + `middle` (with a lone surrogate after it when `lone_middle`) + `tail`.
    let key = |prefix: &str, middle: &str, lone_middle: bool, tail: &str| -> Vec<u16> {
        [units(&format!("{prefix}{middle}"), lone_middle), tail.encode_utf16().collect()].concat()
    };
    let expected = vec![
        (key("clone_label_", "renamed", true, "suffix"), key("clone_label_", "later", false, "suffix")),
        (key("clone_label_", "unmapped", false, "suffix"), key("clone_label_", "", false, "suffix")),
        (key("clone_tooltip_", "renamed", true, "suffix"), key("clone_tooltip_", "first", true, "suffix")),
        (key("clone_tooltip_", "unmapped", false, "suffix"), key("clone_tooltip_", "", false, "suffix")),
        (key("clone_label_", "renamed", true, "suffix"), key("clone_label_", "later", false, "suffix")),
    ];
    assert_eq!(planned, expected);
}

#[test]
fn source_rows_and_column_values_read_only_the_tables_db_files_of_every_pack() {
    let dir = temp_dir("db-clone-indexed-tables");
    let schema = schema_file(&dir);
    let row = |key: &str| things(&[(key, 1, 0.0, None)], 0);
    let first = dir.join("first.pack");
    let second = dir.join("second.pack");
    std::fs::write(&first, build_pack(&[
        Entry { name: "script\\db\\things_tables\\data__", payload: row("not_under_db") },
        Entry { name: "db\\things_tables\\b", payload: row("b") },
        Entry { name: "db\\Things_tables\\c", payload: row("other_case") },
        Entry { name: "db\\things_tables_extra\\data__", payload: row("other_table") },
        Entry { name: "text\\unrelated.loc", payload: b"unrelated".to_vec() },
        Entry { name: "db\\things_tables\\a", payload: row("a") },
    ])).unwrap();
    std::fs::write(&second, build_pack(&[Entry { name: "db\\things_tables\\a", payload: row("z") }])).unwrap();
    let paths = [first, second].map(|path| path.to_string_lossy().into_owned()).to_vec();
    let b = backend();
    let one = text("1");
    let selection = [("n", one.as_slice())];
    let found = |table: &str| {
        let rows = super::source::source_rows(&b.shared, PackGame::Wh3, &paths, &schema, table, &selection).unwrap();
        let keys: Vec<String> = rows.iter().flat_map(|file| &file.rows).map(|row| String::from_utf16(&row[0].value.0).unwrap()).collect();
        let values = super::source::column_values(&b.shared, PackGame::Wh3, &paths, &schema, table, "key").unwrap();
        (keys, values.iter().map(|value| String::from_utf16(&value.0).unwrap()).collect::<Vec<_>>())
    };
    let expected: Vec<String> = ["a", "b", "z"].map(String::from).to_vec();
    assert_eq!(found("things_tables"), (expected.clone(), expected));
    assert_eq!(found("unicode_tables"), (Vec::new(), Vec::new()), "a table none of the packs has");
    let _ = std::fs::remove_dir_all(dir);
}
