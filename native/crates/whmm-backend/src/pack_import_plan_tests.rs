// Frozen fixtures: the Vitest writers of the recorded TypeScript answers under `test/` were removed with Electron
// (tag `last-electron`). Do not edit a golden to make a test pass.
//! Replays test/fixtures/s24PackImportPlanGolden.json (S24-0, produced by the TypeScript `packImportPlan.ts`).
//!
//! Intentional differences from the frozen TypeScript, each asserted explicitly below:
//! - D-COLLATION: `folder-walk-order-non-ascii` lists e, f, Z, ä, é (code point order after the ASCII letters) where
//!   ICU gave ä, e, é, f, Z.
//! - D-TSV-VERSION: in `tsv-metadata-variants`, `empty-version.tsv` (`#t;;db/t/x__`) is still an RPFM TSV but no
//!   longer renames itself (the TS read the empty version as 0).
//! - D-LOG-TEXT: unchanged for ENOENT/ENOTDIR (Node's `scandir` text is reproduced), so no difference to assert.
use serde_json::Value;

use super::*;
use crate::s24_test_support::*;

const FIXTURE: &str = include_str!("../../../../test/fixtures/s24PackImportPlanGolden.json");

fn fixture() -> Value {
    let value: Value = serde_json::from_str(FIXTURE).unwrap();
    assert_eq!(value["schema"], "s24-pack-import-plan/1");
    value
}

fn strings(value: &Value) -> Vec<String> {
    value.as_array().into_iter().flatten().map(|item| item.as_str().unwrap().to_owned()).collect()
}

fn describe(plan: &PackImportPlan, root: &std::path::Path) -> (Vec<Value>, Vec<Value>) {
    let items = plan
        .items
        .iter()
        .map(|item| {
            serde_json::json!({
                "diskPath": normalize_root(&item.disk_path, root),
                "packFilePath": item.pack_file_path,
                "isRpfmTsv": item.is_rpfm_tsv,
                "conflictsWith": item.conflicts_with,
            })
        })
        .collect();
    let errors = plan
        .errors
        .iter()
        .map(|error| {
            serde_json::json!({
                "diskPath": normalize_root(&error.disk_path, root),
                "message": normalize_root_paths(&error.message, root),
            })
        })
        .collect();
    (items, errors)
}

#[test]
fn cases_match_the_fixture() {
    let fixture = fixture();
    let cases = fixture["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 36);
    let mut differences = Vec::new();
    for case in cases {
        let id = case["id"].as_str().unwrap();
        let root = TempRoot::new("import");
        make_dirs(root.path(), &case["dirs"]);
        for file in case["files"].as_array().unwrap() {
            write_file(root.path(), file["path"].as_str().unwrap(), &file["content"], None);
        }
        let sources: Vec<PackImportSource> = case["sources"]
            .as_array()
            .unwrap()
            .iter()
            .map(|source| {
                let path = source["path"].as_str().unwrap();
                PackImportSource {
                    path: if source["raw"] == true {
                        path.to_owned()
                    } else {
                        root.join(path).to_string_lossy().into_owned()
                    },
                    kind: if source["kind"] == "folder" { PackImportSourceKind::Folder } else { PackImportSourceKind::File },
                }
            })
            .collect();
        let existing = ExistingPackFilePaths {
            pack: strings(&case["existing"]["pack"]),
            unsaved: strings(&case["existing"]["unsaved"]),
        };
        let plan = plan_pack_import(&sources, case["targetFolder"].as_str().unwrap(), &existing);
        let (items, errors) = describe(&plan, root.path());
        let mut want_items = case["expect"]["items"].as_array().unwrap().clone();
        let want_errors = case["expect"]["errors"].as_array().unwrap().clone();

        match id {
            "folder-walk-order-non-ascii" => {
                let order = ["e.txt", "f.txt", "Z.txt", "\u{e4}.txt", "\u{e9}.txt"];
                want_items.sort_by_key(|item| {
                    let name = item["diskPath"].as_str().unwrap().rsplit('/').next().unwrap().to_owned();
                    order.iter().position(|candidate| *candidate == name).unwrap()
                });
                differences.push(id);
            }
            "tsv-metadata-variants" => {
                let entry = want_items.iter_mut().find(|item| item["diskPath"].as_str().unwrap().ends_with("/empty-version.tsv")).unwrap();
                assert_eq!(entry["packFilePath"], "db\\t\\x__", "the fixture still freezes the TypeScript result");
                entry["packFilePath"] = Value::String("ui\\empty-version.tsv".to_owned());
                differences.push(id);
            }
            _ => {}
        }
        assert_eq!(items, want_items, "{id} items");
        assert_eq!(errors, want_errors, "{id} errors");
    }
    assert_eq!(differences, ["folder-walk-order-non-ascii", "tsv-metadata-variants"]);
}

#[test]
fn command_returns_the_plan_with_optional_conflicts_omitted() {
    let root = TempRoot::new("import-cmd");
    write_file(root.path(), "a/one.png", &serde_json::json!("x"), None);
    write_file(root.path(), "a/two.png", &serde_json::json!("x"), None);
    let backend = crate::Backend::with_commands("t", std::sync::Arc::new(crate::NullSink), commands());
    let args = serde_json::json!({
        "sources": [{ "path": root.join("a").to_string_lossy(), "kind": "folder" }],
        "targetFolder": "ui",
        "existingPackFilePaths": { "pack": ["UI/two.png"], "unsaved": [] },
    });
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let plan: Value = serde_json::from_str(&runtime.block_on(backend.call("pack_import_plan", &args.to_string(), None)).unwrap()).unwrap();
    assert_eq!(plan["items"][0]["packFilePath"], "ui\\one.png");
    assert!(plan["items"][0].get("conflictsWith").is_none());
    assert_eq!(plan["items"][1]["conflictsWith"], "pack");
    assert_eq!(plan["errors"], serde_json::json!([]));
}
