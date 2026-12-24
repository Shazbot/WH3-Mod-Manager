// Frozen fixtures: the Vitest writers of the recorded TypeScript answers under `test/` were removed with Electron
// (tag `last-electron`). Do not edit a golden to make a test pass.
//! The save paths' serialisation: the rows the app builds become the bytes the TypeScript serialiser wrote for them
//! (`test/fixtures/rustSaveSerialisationGolden.json`, `packWriteGeneratedGolden.json`), and an imported RPFM TSV is
//! saved with its rows.
use serde_json::{json, Value};

use crate::packs::tests::{backend, call, temp_dir};
use crate::parity_support::{fixtures_root, read_json};
use crate::s24_test_support::base64_decode;

fn base64(bytes: &[u8]) -> String {
    let mut out = String::new();
    whmm_core::db::base64_encode(bytes, &mut out);
    out
}

async fn packed_bytes(b: &crate::Backend, path: &str, game: &str, name: &str) -> Vec<u8> {
    let answer = call(b, "pack_read_file", json!({"path": path, "game": game, "fileName": name, "wantBytes": true})).await.unwrap();
    base64_decode(answer["bytesBase64"].as_str().unwrap_or_else(|| panic!("{name}: {answer}")))
}

#[tokio::test]
async fn staged_tables_and_locs_are_the_bytes_the_typescript_serialiser_wrote() {
    let golden = read_json(&fixtures_root().join("rustSaveSerialisationGolden.json"));
    let cases = golden.as_array().unwrap();
    assert_eq!(cases.len(), 8, "a case was added or lost");
    let b = backend();
    let mut files = 0;
    for (index, case) in cases.iter().enumerate() {
        let path = format!("memory://save-{index}");
        for file in case["files"].as_array().unwrap() {
            let name = file["name"].as_str().unwrap();
            let kind = if name.ends_with(".loc") { "upsertLoc" } else { "upsertDb" };
            let operation = json!({"kind": kind, "name": name, "schemaFields": file["schemaFields"],
                "tableSchema": file["tableSchema"], "version": file["version"]});
            call(&b, "pack_stage", json!({"path": path, "game": "wh3", "operations": [operation]})).await.unwrap();
            let expected = base64_decode(file["bytes"].as_str().unwrap());
            assert_eq!(packed_bytes(&b, &path, "wh3", name).await, expected, "{}: {name}", case["name"]);
            files += 1;
        }
    }
    assert_eq!(files, 8);
}

#[tokio::test]
async fn generated_packs_are_the_ones_the_typescript_writer_wrote() {
    let golden = read_json(&fixtures_root().join("packWriteGeneratedGolden.json"));
    let dir = temp_dir("generated-golden");
    let b = backend();
    // Names as JSON text: one holds a lone surrogate.
    let entries: Vec<String> = [
        (r#""script\\z.lua""#, &[1u8, 2, 255][..]),
        (r#""script\\é.lua""#, b""),
        (r#""script\\z.lua""#, b"second"),
        (r#""script\\\ue000.lua""#, b"private"),
        (r#""script\\\ud800.lua""#, b"surrogate"),
        (r#""script\\😀.lua""#, b"astral"),
    ]
    .iter()
    .map(|(name, bytes)| format!(r#"{{"name":{name},"bytesBase64":"{}"}}"#, base64(bytes)))
    .collect();
    let mut seen = 0;
    for (key, game, files) in [("new", "wh3", entries.join(",")), ("replacement", "rome2", entries.join(",")), ("empty", "wh3", String::new())] {
        let target = dir.join(format!("{key}.pack"));
        let path = target.to_string_lossy().into_owned();
        if key == "replacement" {
            std::fs::write(&target, b"an earlier pack").unwrap();
        }
        let args = format!(r#"{{"path":{},"game":"{game}","files":[{files}]}}"#, Value::from(path.clone()));
        b.call("pack_write_generated", &args, None).await.unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), base64_decode(golden[key].as_str().unwrap()), "{key}");
        seen += 1;
    }
    assert_eq!(seen, golden.as_object().unwrap().len());
    std::fs::remove_dir_all(dir).unwrap();
}

/// `test/packImportSave.node.test.ts`: what an import stages survives the save with its rows, not as an empty file.
#[tokio::test]
async fn an_imported_tsv_is_saved_with_its_rows() {
    let dir = temp_dir("import-save");
    let field = |name: &str, ty: &str, key: bool| {
        json!({"name": name, "field_type": ty, "is_key": key, "default_value": "", "is_filename": false, "is_reference": [],
            "description": "", "ca_order": 0, "is_bitwise": 0, "enum_values": {}})
    };
    let definitions = json!({"definitions": {"example_tables": [{"version": 3, "fields": [
        field("key", "StringU8", true), field("amount", "I32", false), field("enabled", "Boolean", false)]}]}});
    let schema = dir.join("schema_wh3.json.zst");
    std::fs::write(&schema, whmm_core::zstd_codec::compress(definitions.to_string().as_bytes(), 3).unwrap()).unwrap();
    let pack = dir.join("Imported.pack").to_string_lossy().into_owned();
    let b = backend();
    call(&b, "pack_create_empty", json!({"path": pack, "game": "wh3"})).await.unwrap();

    let table = "key\tamount\tenabled\n#example_tables;3;db/example_tables/data__\nunit_a\t17\ttrue\nunit_b\t4\tfalse";
    let loc = "key\ttext\ttooltip\n#Loc;1;text/db/mymod.LOC\ngreeting\tHello\tfalse";
    let items: Vec<Value> = [("data__.tsv", "db\\example_tables\\data__", table), ("mymod.LOC.tsv", "text\\db\\mymod.LOC", loc)]
        .iter()
        .map(|(file, pack_path, contents)| {
            let disk = dir.join(file);
            std::fs::write(&disk, contents).unwrap();
            json!({"diskPath": disk, "packFilePath": pack_path, "isRpfmTsv": true})
        })
        .collect();
    let answer = b.app().viewer_apply_import_files_text(pack.clone(), &Value::from(items).to_string(), schema.to_str().unwrap()).await.unwrap();
    let answer: Value = serde_json::from_str(&answer).unwrap();
    assert_eq!(answer["success"], true, "{answer}");
    assert_eq!(answer["importedCount"], 2);
    call(&b, "pack_save", json!({"path": pack, "game": "wh3"})).await.unwrap();

    // A new backend, so the bytes come from the saved file and not from the staging.
    let saved = backend();
    let mut expected = vec![0xfc, 0xfd, 0xfe, 0xff, 3, 0, 0, 0, 1, 2, 0, 0, 0];
    for (key, amount, enabled) in [(b"unit_a", 17i32, 1u8), (b"unit_b", 4, 0)] {
        expected.extend([6, 0]);
        expected.extend(key);
        expected.extend(amount.to_le_bytes());
        expected.push(enabled);
    }
    assert_eq!(packed_bytes(&saved, &pack, "wh3", "db\\example_tables\\data__").await, expected);
    // The upper-case target is written as a `.loc`, with the loc preamble.
    let loc = packed_bytes(&saved, &pack, "wh3", "text\\db\\mymod.loc").await;
    let units = |text: &str| [(text.len() as u16).to_le_bytes().to_vec(), text.encode_utf16().flat_map(u16::to_le_bytes).collect()].concat();
    let expected = [vec![0xff, 0xfe, b'L', b'O', b'C', 0, 1, 0, 0, 0, 1, 0, 0, 0], units("greeting"), units("Hello"), vec![0]].concat();
    assert_eq!(loc, expected);
    std::fs::remove_dir_all(dir).unwrap();
}
