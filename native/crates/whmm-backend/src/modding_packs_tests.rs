// Frozen fixtures: the Vitest writers of the recorded TypeScript answers under `test/` were removed with Electron
// (tag `last-electron`). Do not edit a golden to make a test pass.
//! Replays test/fixtures/s24ModdingPacksGolden.json (S24-0, produced by the TypeScript `moddingFolderPacks.ts` and the
//! addon-backed pack writer). Output pack bytes are compared by sha256.
//!
//! Intentional differences from the frozen TypeScript, each asserted explicitly below:
//! - D-TSV-INT-RANGE: `tsv-overflowing-cell-converts-but-the-pack-write-throws` fails at conversion with
//!   `RPFM TSV value 2147483648 is out of range for I32 column amount in <tsv path>` (the TS threw a Node
//!   `RangeError` from the pack writer); no pack is written either way.
//! - D-APPEND-ORDER / D-COLLATION: `enabled-mod-with-the-same-name-is-appended-to-and-duplicates-replaced` and
//!   `entries-are-sorted-in-a-new-pack` use only ASCII names, so their bytes are unchanged (asserted, not skipped);
//!   the order only differs for non-ASCII names, which the folder-order test below pins.
//! - D-LOG-TEXT: Node's `scandir` / `open` text is reproduced for ENOENT and ENOTDIR, so no difference to assert.
use std::cell::Cell;
use std::fs;
use std::path::Path;

use serde_json::{json, Value};
use whmm_core::sha256::sha256_hex;

use super::*;
use crate::rpfm_tsv::tests::schema_for;
use crate::s24_test_support::*;

const FIXTURE: &str = include_str!("../../../../test/fixtures/s24ModdingPacksGolden.json");
const TSV_FIXTURE: &str = include_str!("../../../../test/fixtures/s24RpfmTsvGolden.json");

fn fixture() -> Value {
    let value: Value = serde_json::from_str(FIXTURE).unwrap();
    assert_eq!(value["schema"], "s24-modding-packs/1");
    value
}

fn utf16_sorted(mut names: Vec<String>) -> Vec<String> {
    names.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    names
}

/// The .pack entries as the fixture lists them: `[{name, size}]` or `{notAPack: message}`.
fn pack_entries(path: &Path, game: PackGame, root: &Path) -> Value {
    match PackReader::open(&path.to_string_lossy(), game, DEFAULT_MAX_INDEX_BYTES) {
        // The TS reader lists a pack's files sorted by name; the file's physical order is pinned by the sha256.
        Ok(reader) => {
            let mut entries: Vec<_> = reader.index().entries.iter().collect();
            entries.sort_by(|a, b| a.name.encode_utf16().cmp(b.name.encode_utf16()));
            Value::Array(entries.iter().map(|entry| json!({ "name": entry.name, "size": entry.file_size })).collect())
        }
        Err(error) => json!({ "notAPack": normalize_root_paths(&error.0, root) }),
    }
}

fn run_case(case: &Value, fixture_tsv: &Value) -> Value {
    let root = TempRoot::new("modding");
    let game_id = case["game"].as_str().unwrap_or("wh3");
    let game = PackGame::from_id(game_id).unwrap();
    let modding_path = root.join("data/modding");
    let output_path = root.join("whmm_modding");
    if case["moddingPathIsFile"] == true {
        fs::create_dir_all(modding_path.parent().unwrap()).unwrap();
        fs::write(&modding_path, "not a folder").unwrap();
    } else if case["noModdingFolder"] != true {
        fs::create_dir_all(&modding_path).unwrap();
        make_dirs(&modding_path, &case["dirs"]);
        for file in case["files"].as_array().unwrap() {
            write_file(&modding_path, file["path"].as_str().unwrap(), &file["content"], None);
        }
    }
    for file in case["outputFiles"].as_array().into_iter().flatten() {
        write_file(&output_path, file["path"].as_str().unwrap(), &file["content"], None);
    }

    let mut enabled = Vec::new();
    for (index, spec) in case["enabledMods"].as_array().into_iter().flatten().enumerate() {
        let name = spec["name"].as_str().unwrap();
        let pack_path = root.join(&format!("sources/{index}_{name}"));
        fs::create_dir_all(pack_path.parent().unwrap()).unwrap();
        if spec["missingOnDisk"] != true {
            let entries: Vec<PackWriteEntry> = spec["files"]
                .as_array()
                .unwrap()
                .iter()
                .map(|file| PackWriteEntry::buffer(file["name"].as_str().unwrap(), materialize(&file["content"]), false))
                .collect();
            write_pack_sorted(&pack_path.to_string_lossy(), game, entries, &[], PackType::Mod).unwrap();
        }
        enabled.push(EnabledMod { name: name.to_owned(), path: pack_path.to_string_lossy().into_owned() });
    }

    let schema_reads = Cell::new(0);
    let set = case["schemas"].as_str().unwrap();
    let mut load = || {
        schema_reads.set(schema_reads.get() + 1);
        Ok(Arc::new(schema_for(fixture_tsv, set)))
    };
    let outcome = create_modding_folder_packs(&modding_path, &output_path, game, &enabled, &mut load);
    let mut result = serde_json::Map::new();
    match &outcome {
        Ok(packs) => {
            result.insert(
                "results".into(),
                Value::Array(
                    packs
                        .iter()
                        .map(|pack| {
                            json!({
                                "folderName": pack.folder_path.file_name().unwrap().to_string_lossy(),
                                "packName": pack.pack_name,
                                "packPath": normalize_root(&pack.pack_path.to_string_lossy(), root.path()),
                                "sourceModName": pack.source_mod_index.map(|index| enabled[index].name.clone()),
                                "sourceModIndex": pack.source_mod_index,
                            })
                        })
                        .collect(),
                ),
            );
        }
        Err(message) => {
            result.insert("error".into(), Value::String(normalize_root_paths(message, root.path())));
        }
    }
    result.insert("schemaReads".into(), json!(schema_reads.get()));
    result.insert("outputFolderExists".into(), json!(output_path.exists()));
    let mut outputs = Value::Null;
    let mut packs = Vec::new();
    if output_path.exists() {
        let names = utf16_sorted(
            fs::read_dir(&output_path).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect(),
        );
        let mut listed = Vec::new();
        for name in names {
            let full = output_path.join(&name);
            let data = fs::read(&full).unwrap();
            let described = json!({
                "name": name,
                "size": data.len(),
                "sha256": sha256_hex(&data),
                "path": normalize_root(&full.to_string_lossy(), root.path()),
            });
            if name.to_lowercase().ends_with(".pack") {
                let mut with_entries = described.clone();
                with_entries["entries"] = pack_entries(&full, game, root.path());
                packs.push(with_entries);
            }
            listed.push(described);
        }
        outputs = Value::Array(listed);
    }
    result.insert("outputs".into(), outputs);
    result.insert("packs".into(), Value::Array(packs));
    Value::Object(result)
}

#[test]
fn cases_match_the_fixture() {
    let fixture = fixture();
    let tsv: Value = serde_json::from_str(TSV_FIXTURE).unwrap();
    let cases = fixture["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 33);
    let mut differences = Vec::new();
    for case in cases {
        let id = case["id"].as_str().unwrap();
        let got = run_case(case, &tsv);
        let mut want = case["expect"].clone();
        if id == "tsv-overflowing-cell-converts-but-the-pack-write-throws" {
            assert!(want["error"].as_str().unwrap().contains("is out of range"), "the fixture still freezes the TS error");
            want["error"] = json!("RPFM TSV value 2147483648 is out of range for I32 column amount in $ROOT/data/modding/Bad4/x.tsv");
            differences.push(id);
        }
        assert_eq!(got, want, "{id}");
    }
    assert_eq!(differences, ["tsv-overflowing-cell-converts-but-the-pack-write-throws"]);
}

#[test]
fn folders_and_files_sort_with_the_shared_collation() {
    // D-COLLATION / D-APPEND-ORDER: non-ASCII names sort after the ASCII letters by code point, and that order is the
    // order of the entries appended to an existing pack.
    let root = TempRoot::new("modding-order");
    let modding = root.join("modding");
    for name in ["z.txt", "\u{e9}.txt", "a.txt", "\u{e4}.txt", "B.txt"] {
        write_file(&modding, &format!("base.pack/{name}"), &json!("x"), None);
    }
    let source = root.join("source.pack");
    write_pack_sorted(
        &source.to_string_lossy(),
        PackGame::Wh3,
        vec![PackWriteEntry::buffer("keep.txt", b"k".to_vec(), false)],
        &[],
        PackType::Mod,
    )
    .unwrap();
    let enabled = [EnabledMod { name: "base.pack".to_owned(), path: source.to_string_lossy().into_owned() }];
    let output = root.join("out");
    let mut no_schema = || Err("no schema".to_owned());
    create_modding_folder_packs(&modding, &output, PackGame::Wh3, &enabled, &mut no_schema).unwrap();
    let names: Vec<String> = PackReader::open(&output.join("base.pack").to_string_lossy(), PackGame::Wh3, DEFAULT_MAX_INDEX_BYTES)
        .unwrap()
        .index()
        .entries
        .iter()
        .map(|entry| entry.name.clone())
        .collect();
    assert_eq!(names, ["keep.txt", "a.txt", "B.txt", "z.txt", "\u{e4}.txt", "\u{e9}.txt"]);
}

#[test]
fn a_failed_folder_leaves_existing_outputs_and_no_temp_files() {
    // D-WRITE-ATOMIC: the target is replaced by rename, so an existing pack survives a conversion failure and no
    // temp file stays behind.
    let root = TempRoot::new("modding-atomic");
    let modding = root.join("modding");
    write_file(&modding, "Keep/a.txt", &json!("new"), None);
    write_file(&modding, "Zbad/x.tsv", &json!("key\n#example_tables;abc;x\n"), None);
    let output = root.join("out");
    fs::create_dir_all(&output).unwrap();
    fs::write(output.join("Zbad.pack"), b"previous").unwrap();
    let tsv: Value = serde_json::from_str(TSV_FIXTURE).unwrap();
    let mut main_schema = || Ok(Arc::new(schema_for(&tsv, "main")));
    let error = create_modding_folder_packs(&modding, &output, PackGame::Wh3, &[], &mut main_schema).unwrap_err();
    assert!(error.starts_with("Invalid RPFM TSV metadata"));
    assert_eq!(fs::read(output.join("Zbad.pack")).unwrap(), b"previous");
    let mut names: Vec<String> = fs::read_dir(&output).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    assert_eq!(names, ["Keep.pack", "Zbad.pack"]);
}

#[test]
fn command_creates_packs_and_reports_source_mods() {
    let root = TempRoot::new("modding-cmd");
    let modding = root.join("modding");
    write_file(&modding, "mine.pack/a.txt", &json!("a"), None);
    let source = root.join("source.pack");
    write_pack_sorted(&source.to_string_lossy(), PackGame::Wh3, vec![PackWriteEntry::buffer("b.txt", b"b".to_vec(), false)], &[], PackType::Mod).unwrap();
    let units = |path: &Path| path.to_string_lossy().encode_utf16().collect::<Vec<u16>>();
    let args = json!({
        "moddingPathUnits": units(&modding),
        "outputPathUnits": units(&root.join("out")),
        "game": "wh3",
        "enabledMods": [{ "name": "mine.pack", "pathUnits": units(&source) }],
    });
    let backend = crate::Backend::with_commands("t", Arc::new(crate::NullSink), commands());
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let got: Value = serde_json::from_str(&runtime.block_on(backend.call("modding_folder_packs_create", &args.to_string(), None)).unwrap()).unwrap();
    assert_eq!(got["packs"][0]["packName"], "mine.pack");
    assert_eq!(got["packs"][0]["sourceModIndex"], 0);
    let missing = json!({ "moddingPathUnits": units(&modding), "outputPathUnits": units(&root.join("out2")), "game": "nope", "enabledMods": [] });
    assert_eq!(runtime.block_on(backend.call("modding_folder_packs_create", &missing.to_string(), None)).unwrap_err().code, "INVALID_ARGS");
}
