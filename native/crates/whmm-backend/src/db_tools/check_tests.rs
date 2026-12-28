use std::path::Path;
use std::sync::atomic::AtomicBool;

use serde_json::json;
use whmm_core::pack::PackGame;
use whmm_core::vanilla_loc_cache::{build_vanilla_loc_cache, LocPackSpec};

use super::*;
use crate::db_tools::sources::ToolPack;
use crate::db_tools::ToolEnv;
use crate::packs::tests::{backend, build_pack, loc_file, temp_dir, Entry};
use crate::packs::view_schema;

/// `units_tables`: `key` and `sub` (optional) make the key; `caste` and `weapon` are references, and so is
/// `gone`, to a table no pack has.
type Unit<'a> = (&'a str, Option<&'a str>, &'a str, &'a str);

fn schema(dir: &Path) -> String {
    let field = |name: &str, ty: &str, key: bool, reference: &[&str]| {
        json!({"name": name, "field_type": ty, "is_key": key, "default_value": "", "is_filename": false,
               "is_reference": reference, "description": "", "ca_order": 0, "is_bitwise": 0, "enum_values": {}})
    };
    let list = json!([{"version": 0, "fields": [field("key", "StringU8", true, &[])]}]);
    let definitions = json!({
        "units_tables": [{
            "version": 0,
            "fields": [
                field("key", "StringU8", true, &[]), field("sub", "OptionalStringU8", true, &[]),
                field("caste", "StringU8", false, &["castes", "key"]), field("weapon", "StringU8", false, &["weapons", "key"]),
                field("gone", "StringU8", false, &["gone", "key"]),
            ],
            "localised_fields": [field("name", "StringU8", false, &[]), field("rumour", "StringU8", false, &[])],
            "localised_key_order": [0],
        }],
        "castes_tables": list, "weapons_tables": list, "gone_tables": list,
    });
    let path = dir.join("schema.json.zst");
    let text = json!({ "definitions": definitions }).to_string();
    std::fs::write(&path, whmm_core::zstd_codec::compress(text.as_bytes(), 3).unwrap()).unwrap();
    path.to_string_lossy().into_owned()
}

fn table<R>(rows: &[R], write: impl Fn(&R, &mut Vec<u8>)) -> Vec<u8> {
    let mut out = vec![0xfc, 0xfd, 0xfe, 0xff, 0, 0, 0, 0, 1];
    out.extend_from_slice(&(rows.len() as u32).to_le_bytes());
    rows.iter().for_each(|row| write(row, &mut out));
    out
}

fn text(out: &mut Vec<u8>, text: &str) {
    out.extend_from_slice(&(text.len() as u16).to_le_bytes());
    out.extend_from_slice(text.as_bytes());
}

fn units(rows: &[Unit<'_>]) -> Vec<u8> {
    table(rows, |(key, sub, caste, weapon), out| {
        text(out, key);
        out.push(u8::from(sub.is_some()));
        if let Some(sub) = sub {
            text(out, sub);
        }
        [caste, weapon, &"x"].iter().for_each(|value| text(out, value));
    })
}

fn keys(rows: &[&str]) -> Vec<u8> {
    table(rows, |key, out| text(out, key))
}

/// Vanilla as `db.pack` in `dir`, and the pack to check.
fn env(dir: &Path, vanilla: &[Entry], current: &[Entry], loc_cache_path: Option<String>) -> ToolEnv {
    std::fs::write(dir.join("db.pack"), build_pack(vanilla)).unwrap();
    let path = dir.join("mod.pack");
    std::fs::write(&path, build_pack(current)).unwrap();
    ToolEnv {
        shared: backend().shared.clone(),
        game: PackGame::Wh3,
        schema: view_schema(&schema(dir)).unwrap(),
        data_folder: Some(dir.to_string_lossy().into_owned()),
        db_pack_name: "db.pack".into(),
        vanilla_index: None,
        packs: vec![ToolPack { path: path.to_string_lossy().into_owned(), label: String::new(), origin: PackOrigin::Current }],
        loc_cache_path,
    }
}

fn check(env: &ToolEnv, file: Option<&str>) -> CheckTablesResult {
    check_tables(&Sources::new(env), &CheckTablesArgs { file_path: file.map(str::to_owned) }).unwrap()
}

/// `kind severity file:row column=value` of every problem.
fn lines(result: &CheckTablesResult) -> Vec<String> {
    let line = |problem: &Problem| {
        let file = problem.file_path.rsplit('\\').next().unwrap();
        let (row, column) = (problem.row_index.unwrap_or(99), problem.column_name.as_deref().unwrap_or("-"));
        format!("{:?} {:?} {file}:{row} {column}={}", problem.kind, problem.severity, problem.value)
    };
    result.problems.iter().map(line).collect()
}

const VANILLA_UNITS: &[Unit<'_>] = &[("van", None, "infantry", "sword"), ("van", Some("s"), "ghost", "")];

fn vanilla() -> Vec<Entry> {
    vec![
        Entry { name: "db\\castes_tables\\data__", payload: keys(&["infantry"]) },
        Entry { name: "db\\units_tables\\data__", payload: units(VANILLA_UNITS) },
        Entry { name: "db\\weapons_tables\\data__", payload: keys(&["sword"]) },
    ]
}

#[test]
fn references_are_held_against_all_packs_and_against_what_vanilla_does() {
    let dir = temp_dir("check-references");
    let rows = [
        ("a", Some("s"), "infantry", "mod_axe"),
        // Vanilla has the broken value "ghost" itself, so another one in that column is less certain.
        ("b", Some("s"), "ghost", ""),
        ("c", Some("s"), "nope", "sword"),
        ("d", Some("s"), "infantry", "axe"),
    ];
    let mods = [
        Entry { name: "db\\units_tables\\a", payload: units(&rows) },
        Entry { name: "db\\weapons_tables\\a", payload: keys(&["mod_axe"]) },
    ];
    let result = check(&env(&dir, &vanilla(), &mods, None), None);
    assert_eq!(lines(&result), ["BrokenReference Error a:3 weapon=axe", "BrokenReference Warning a:2 caste=nope"]);
    assert_eq!(result.problems[0].reference, Some(("weapons_tables".into(), "key".into())));
    assert_eq!(result.problems[0].row_key, "d, s");
    assert_eq!(result.unchecked_columns, ["units_tables.gone"]);
    assert_eq!((result.checked_files, result.checked_rows, result.localisation_checked), (2, 5, false));

    // Half a target table proves nothing.
    let mut cut = keys(&["mod_axe", "axe"]);
    cut.truncate(cut.len() - 1);
    let mods = [Entry { name: "db\\units_tables\\a", payload: units(&rows) }, Entry { name: "db\\weapons_tables\\a", payload: cut }];
    let result = check(&env(&dir, &vanilla(), &mods, None), None);
    assert_eq!(lines(&result), ["BrokenReference Warning a:2 caste=nope", "UnreadableTable Warning a:99 -="]);
    assert_eq!(result.unchecked_columns, ["units_tables.weapon", "units_tables.gone"]);
}

#[test]
fn keys_must_be_filled_and_unique() {
    let dir = temp_dir("check-keys");
    let unit = |key: &'static str, sub: Option<&'static str>| (key, sub, "infantry", "sword");
    let mods = [
        // An empty `sub` is what vanilla does as well; an empty `key` is not.
        Entry { name: "db\\units_tables\\a", payload: units(&[unit("x", None), unit("y", None), unit("x", None), unit("", Some("s")), unit("", None)]) },
        Entry { name: "db\\units_tables\\b", payload: units(&[unit("y", None), unit("y", Some("s")), unit("van", None)]) },
    ];
    let env = env(&dir, &vanilla(), &mods, None);
    let in_a = ["DuplicateKey Error a:2 key=x", "EmptyKey Error a:3 key=", "EmptyKey Error a:4 key="];
    let result = check(&env, None);
    assert_eq!(lines(&result), [&in_a[..], &["DuplicateKey Warning b:0 key=y"]].concat());
    let other = |file: &str, row_index| Some(OtherRow { file_path: format!("db\\units_tables\\{file}"), row_index });
    assert_eq!(result.problems[0].other_row, other("a", 0));
    assert_eq!(result.problems[3].other_row, other("a", 1));

    // On its own, the first file names the row of the other one.
    let result = check(&env, Some("db/units_tables/a"));
    assert_eq!(lines(&result), [&in_a[..], &["DuplicateKey Warning a:1 key=y"]].concat());
    assert_eq!(result.problems[3].other_row, other("b", 0));
    assert_eq!(result.checked_files, 1);
    let missing = CheckTablesArgs { file_path: Some("db\\units_tables\\zzz".into()) };
    assert!(check_tables(&Sources::new(&env), &missing).is_err());
}

#[test]
fn a_table_whose_keys_repeat_in_vanilla_has_no_duplicates_and_the_list_is_capped() {
    let dir = temp_dir("check-repeats");
    let mut entries = vanilla();
    entries[1].payload = units(&[VANILLA_UNITS[0], VANILLA_UNITS[0]]);
    let rows = vec![("x", Some("s"), "infantry", "axe"); MAX_LISTED + 5];
    let result = check(&env(&dir, &entries, &[Entry { name: "db\\units_tables\\a", payload: units(&rows) }], None), None);
    assert_eq!(result.problems.len(), MAX_LISTED);
    let counts: Vec<_> = result.counts.iter().map(|count| (count.kind, count.count)).collect();
    assert_eq!(counts, [(ProblemKind::BrokenReference, MAX_LISTED + 5)]);
}

#[test]
fn a_new_row_needs_the_texts_vanilla_rows_have() {
    let dir = temp_dir("check-texts");
    let loc_pack = dir.join("local_en.pack");
    // No vanilla row has a "rumour".
    let entries = [Entry { name: "text\\v.loc", payload: loc_file(&[("units_name_van", "Vanilla")]) }];
    std::fs::write(&loc_pack, build_pack(&entries)).unwrap();
    let spec = LocPackSpec { path: loc_pack.to_string_lossy().into_owned(), entries: vec!["text\\v.loc".into()] };
    let built = build_vanilla_loc_cache(PackGame::Wh3, &[spec], None, &AtomicBool::new(false)).unwrap();
    let cache = dir.join("loc.bin");
    std::fs::write(&cache, built.bytes).unwrap();

    let unit = |key: &'static str| (key, None, "infantry", "sword");
    let mods = [
        Entry { name: "db\\units_tables\\a", payload: units(&[unit("van"), unit("named"), unit("blank"), unit("unnamed")]) },
        Entry { name: "text\\a.loc", payload: loc_file(&[("units_name_named", "Named"), ("units_name_blank", "")]) },
    ];
    let result = check(&env(&dir, &vanilla(), &mods, Some(cache.to_string_lossy().into_owned())), None);
    assert_eq!(lines(&result), ["MissingLocalisation Warning a:3 key=unnamed"]);
    assert_eq!(result.problems[0].loc_key.as_deref(), Some("units_name_unnamed"));
    assert!(result.localisation_checked);
}
