use std::path::Path;

use serde_json::json;
use whmm_core::pack::PackGame;

use super::*;
use crate::db_tools::sources::ToolPack;
use crate::db_tools::ToolEnv;
use crate::packs::tests::{backend, build_pack, schema_file, temp_dir, things, Entry};
use crate::packs::view_schema;

type Things<'a> = &'a [(&'a str, i32, f32, Option<&'a str>)];

fn file(name: &'static str, rows: Things<'_>) -> Entry {
    Entry { name, payload: things(rows, 0) }
}

fn pack(dir: &Path, label: &str, origin: PackOrigin, entries: &[Entry]) -> ToolPack {
    let path = dir.join(label);
    std::fs::write(&path, build_pack(entries)).unwrap();
    ToolPack { path: path.to_string_lossy().into_owned(), label: label.to_owned(), origin }
}

fn compare(schema_path: &str, table: &str, file_path: &str, packs: Vec<ToolPack>) -> CompareTableResult {
    let env = ToolEnv {
        shared: backend().shared.clone(),
        game: PackGame::Wh3,
        schema: view_schema(schema_path).unwrap(),
        data_folder: None,
        db_pack_name: "db.pack".to_owned(),
        vanilla_index: None,
        packs,
        loc_cache_path: None,
    };
    let args = CompareTableArgs { table: table.to_owned(), file_path: file_path.to_owned() };
    compare_table(&Sources::new(&env), &args).unwrap()
}

fn changed(row: usize, cells: &[(usize, &str)]) -> ChangedRow {
    let cells = cells.iter().map(|&(col, vanilla)| ChangedCell { col, vanilla: vanilla.to_owned() }).collect();
    ChangedRow { row, cells }
}

fn overridden(packs: &[&str], file_path: &str, is_certain: bool, rows: &[usize]) -> Override {
    let pack_labels = packs.iter().map(|label| (*label).to_owned()).collect();
    Override { pack_labels, file_path: file_path.to_owned(), is_certain, rows: rows.to_vec() }
}

#[test]
fn reports_new_and_changed_rows_with_exact_vanilla_values() {
    let dir = temp_dir("compare-changes");
    let vanilla = file(
        "db\\things_tables\\data__",
        &[("a", 1, 0.12345, None), ("b", 2, 2.0, Some("x")), ("c", 3, 3.0, None)],
    );
    let own = file(
        "db\\things_tables\\!mod",
        // An empty optional string is the absent one; `b` is repeated and both rows are compared.
        &[("c", 3, 3.0, Some("")), ("b", 5, 2.0, None), ("n", 1, 1.0, None), ("a", 1, 0.1234, None), ("b", 2, 2.0, Some("x"))],
    );
    let packs = vec![
        pack(&dir, "mod.pack", PackOrigin::Current, &[own]),
        pack(&dir, "db.pack", PackOrigin::Vanilla, &[vanilla]),
    ];
    let result = compare(&schema_file(&dir), "things_tables", "db/things_tables/!mod", packs);
    assert!(result.has_keys);
    assert_eq!(result.new_rows, [2]);
    assert_eq!(result.changed_rows, [changed(1, &[(1, "2"), (3, "x")]), changed(3, &[(2, "0.12345")])]);
    // `!mod` sorts before `data__`, so every row counts.
    assert_eq!(result.overrides, []);
}

#[test]
fn compares_with_the_vanilla_file_the_game_uses_and_never_with_a_mod() {
    let dir = temp_dir("compare-winner");
    let packs = vec![
        pack(&dir, "mod.pack", PackOrigin::Current, &[file("db\\things_tables\\!mod", &[("a", 2, 1.0, None)])]),
        pack(&dir, "other.pack", PackOrigin::EnabledMod, &[file("db\\things_tables\\a", &[("a", 9, 1.0, None)])]),
        pack(
            &dir,
            "db.pack",
            PackOrigin::Vanilla,
            &[
                file("db\\things_tables\\data__", &[("a", 2, 1.0, None)]),
                file("db\\things_tables\\DATA_A", &[("a", 1, 1.0, None)]),
            ],
        ),
    ];
    let result = compare(&schema_file(&dir), "things_tables", "db\\things_tables\\!mod", packs);
    // `_` sorts before `a` once the names are lower case, but after the upper case `A`.
    assert_eq!((result.changed_rows.len(), result.new_rows.len()), (0, 0));
}

#[test]
fn a_repeated_vanilla_key_is_compared_with_the_most_similar_row() {
    let dir = temp_dir("compare-repeated");
    let vanilla = file("db\\things_tables\\data__", &[("a", 1, 1.0, None), ("a", 2, 2.0, None)]);
    let own = file("db\\things_tables\\!mod", &[("a", 2, 2.0, None), ("a", 2, 7.0, None)]);
    let packs = vec![
        pack(&dir, "mod.pack", PackOrigin::Current, &[own]),
        pack(&dir, "db.pack", PackOrigin::Vanilla, &[vanilla]),
    ];
    let result = compare(&schema_file(&dir), "things_tables", "db\\things_tables\\!mod", packs);
    assert_eq!(result.changed_rows, [changed(1, &[(2, "2")])]);
}

#[test]
fn names_the_winning_file_and_leaves_equal_names_open() {
    let dir = temp_dir("compare-overrides");
    let row = |key| (key, 1, 1.0, None);
    let packs = vec![
        pack(
            &dir,
            "mod.pack",
            PackOrigin::Current,
            &[
                file("db\\things_tables\\mine", &[row("a"), row("b"), row("c"), row("d"), row("e")]),
                file("db\\things_tables\\Extra", &[row("a")]),
            ],
        ),
        pack(
            &dir,
            "one.pack",
            PackOrigin::EnabledMod,
            &[
                file("db\\things_tables\\MINE", &[row("b"), row("c")]),
                file("db\\things_tables\\zz", &[row("d")]),
                file("db\\things_tables\\first", &[row("e")]),
            ],
        ),
        pack(&dir, "two.pack", PackOrigin::Open, &[file("db\\things_tables\\first", &[row("e")])]),
        pack(&dir, "db.pack", PackOrigin::Vanilla, &[file("db\\things_tables\\data__", &[row("a"), row("c")])]),
    ];
    let mut result = compare(&schema_file(&dir), "things_tables", "db\\things_tables\\mine", packs);
    result.overrides.sort_by_key(|item| item.rows[0]);
    assert_eq!(
        result.overrides,
        [
            overridden(&["db.pack"], "db\\things_tables\\data__", true, &[0, 2]),
            overridden(&["one.pack"], "db\\things_tables\\MINE", false, &[1]),
            overridden(&["one.pack", "two.pack"], "db\\things_tables\\first", true, &[4]),
        ]
    );
}

/// Version 0 and 1 of one table: 1 inserts a column before `cost`, turns `cost` from I32 into F32 and `flag` stays.
/// `keyless_tables` has no key.
fn versions_schema(dir: &Path) -> String {
    let field = |name: &str, ty: &str, key: bool| json!({"name": name, "field_type": ty, "is_key": key, "default_value": ""});
    let definitions = json!({
        "units_tables": [
            {"version": 0, "fields": [field("key", "StringU8", true), field("cost", "I32", false), field("flag", "Boolean", false)]},
            {"version": 1, "fields": [
                field("key", "StringU8", true), field("extra", "I32", false), field("cost", "F32", false), field("flag", "Boolean", false)]},
            {"version": 2, "fields": [field("key", "StringU8", true), field("cost", "I32", true), field("flag", "Boolean", false)]},
        ],
        "keyless_tables": [{"version": 0, "fields": [field("cost", "I32", false)]}],
    });
    let path = dir.join("schema_wh3.json.zst");
    let text = json!({ "definitions": definitions }).to_string();
    std::fs::write(&path, whmm_core::zstd_codec::compress(text.as_bytes(), 3).unwrap()).unwrap();
    path.to_string_lossy().into_owned()
}

fn versioned(version: i32, rows: &[Vec<u8>]) -> Vec<u8> {
    let mut out = vec![0xfc, 0xfd, 0xfe, 0xff];
    out.extend_from_slice(&version.to_le_bytes());
    out.push(1);
    out.extend_from_slice(&(rows.len() as u32).to_le_bytes());
    out.extend(rows.concat());
    out
}

/// A row of version 0 (or 2, which stores the same).
fn old_row(key: &str, cost: i32, flag: u8) -> Vec<u8> {
    [&(key.len() as u16).to_le_bytes()[..], key.as_bytes(), &cost.to_le_bytes(), &[flag]].concat()
}

fn new_row(key: &str, extra: i32, cost: f32, flag: u8) -> Vec<u8> {
    let key_length = (key.len() as u16).to_le_bytes();
    [&key_length[..], key.as_bytes(), &extra.to_le_bytes(), &cost.to_le_bytes(), &[flag]].concat()
}

#[test]
fn matches_columns_by_name_across_versions() {
    let dir = temp_dir("compare-versions");
    let schema = versions_schema(&dir);
    let run = |own: Vec<u8>, vanilla: Vec<u8>| {
        let packs = vec![
            pack(&dir, "mod.pack", PackOrigin::Current, &[Entry { name: "db\\units_tables\\!mod", payload: own }]),
            pack(&dir, "db.pack", PackOrigin::Vanilla, &[Entry { name: "db\\units_tables\\data__", payload: vanilla }]),
        ];
        compare(&schema, "units_tables", "db\\units_tables\\!mod", packs)
    };

    // `extra` is not in the vanilla version, so it is no difference; 10 and 10.0 are the same cost.
    let result = run(
        versioned(1, &[new_row("a", 5, 10.0, 1), new_row("b", 5, 10.5, 0)]),
        versioned(0, &[old_row("a", 10, 1), old_row("b", 10, 1)]),
    );
    assert_eq!(result.changed_rows, [changed(1, &[(2, "10"), (3, "true")])]);

    // With another key the rows cannot be matched: that does not make them new.
    let result = run(versioned(0, &[old_row("a", 10, 1)]), versioned(2, &[old_row("a", 10, 1)]));
    assert_eq!((result.new_rows.len(), result.unknown_rows.as_slice()), (0, &[0][..]));
    assert_eq!(result.skipped_files.len(), 1);
}

#[test]
fn a_table_without_key_fields_is_not_compared() {
    let dir = temp_dir("compare-keyless");
    let schema = versions_schema(&dir);
    let own = Entry { name: "db\\keyless_tables\\mod", payload: versioned(0, &[7i32.to_le_bytes().to_vec()]) };
    let packs = vec![pack(&dir, "mod.pack", PackOrigin::Current, &[own])];
    let result = compare(&schema, "keyless_tables", "db\\keyless_tables\\mod", packs);
    assert!(!result.has_keys && result.new_rows.is_empty() && result.unknown_rows.is_empty());
}
