// Frozen fixtures: the Vitest writers of the recorded TypeScript answers under `test/` were removed with Electron
// (tag `last-electron`). Do not edit a golden to make a test pass.
//! Replay of `test/fixtures/compatNativeGolden.json` on the packs `compatRustSynthetic.node.test.ts` froze, plus its
//! assertions about the sections, the lexical values and the `Object.prototype` names.
use std::sync::Arc;

use whmm_core::json::Json;

use crate::golden_support::{assert_same, at, golden, items, keys, object, text, World};
use crate::{Backend, EventSink};

struct Silent;
impl EventSink for Silent {
    fn emit(&self, _name: &str, _payload_json: String) {}
}

const SECTIONS: [&str; 7] = [
    "packFileCollisions",
    "packTableCollisions",
    "uniqueIdsCollisions",
    "scriptListenerCollisions",
    "packFileAnalysisErrors",
    "missingFileRefs",
    "missingTableReferences",
];

fn count_items(value: &Json) -> usize {
    match value {
        Json::Arr(items) => items.len(),
        Json::Obj(fields) => fields.values().map(count_items).sum(),
        _ => 0,
    }
}

async fn check(backend: &Backend, world: &World, call: &Json) -> Json {
    let paths = |key: &str| Json::Arr(items(at(call, &[key])).iter().map(|p| Json::Str(world.path(text(p)))).collect());
    let args = object([
        ("modPackPaths", paths("mods")),
        ("vanillaPackPaths", paths("vanilla")),
        ("game", Json::Str("wh3".into())),
        ("schemaPath", Json::Str(world.path("schema_wh3.json.zst"))),
    ]);
    Json::parse(&backend.call("compat_check", &args.to_json_string(), None).await.unwrap()).unwrap()
}

/// `missingFileRefs.<pack>.<file>[].reference` and the like, per file.
fn per_file(result: &Json, section: &str, pack: &str, key: &str) -> Json {
    let mut out = whmm_core::json::JsonObject::new();
    for (file, list) in at(result, &[section, pack]).as_obj().unwrap().iter() {
        out.insert(file.clone(), Json::Arr(items(list).iter().map(|entry| at(entry, &[key]).clone()).collect()));
    }
    Json::Obj(out)
}

#[tokio::test(flavor = "multi_thread")]
async fn compat_check_answers_are_the_golden_ones() {
    let world = World::load("compat");
    let backend = Backend::new("1.0.0", Arc::new(Silent));
    let expected = golden("compatNativeGolden.json");
    let calls = items(at(&world.inputs, &["calls"]));
    let (mut scenarios, mut seeds) = (0, 0);
    for call in calls {
        let label = text(at(call, &["label"]));
        let result = check(&backend, &world, call).await;
        if let Some(seed) = label.strip_prefix("seed ") {
            seeds += 1;
            let frozen = at(&expected, &["seeds", seed]);
            let names: Vec<&str> = items(at(call, &["mods"])).iter().map(|p| text(p).rsplit('/').next().unwrap()).collect();
            let frozen_names: Vec<&str> = items(at(frozen, &["packs"])).iter().map(text).collect();
            assert_eq!(names, frozen_names, "{label} packs");
            for section in SECTIONS {
                let value = at(&result, &[section]);
                let hash = whmm_core::sha256::sha256_hex(value.to_json_string().as_bytes());
                assert_eq!(Json::Num(count_items(value) as f64).to_json_string(), at(frozen, &["counts", section]).to_json_string(), "{label} {section} count");
                assert_eq!(hash, text(at(frozen, &["hashes", section])), "{label} {section}: {}", value.to_json_string());
            }
            continue;
        }
        if label != "lexical" {
            scenarios += 1;
            assert_same(&result, at(&expected, &["scenarios", label]), label);
            assert!(result.get("xmlFallbackFiles").is_none(), "{label}");
        }
        match label {
            "collisions" => {
                for section in &SECTIONS[..6] {
                    assert!(count_items(at(&result, &[section])) > 0, "{section}");
                }
                assert_eq!(at(&result, &["missingTableReferences"]).to_json_string(), "{}");
                assert_eq!(at(&result, &["loadWarnings"]).to_json_string(), "[]");
            }
            "tableReferences" => {
                let refs = at(&result, &["missingTableReferences"]);
                assert_eq!(keys(refs), ["a.pack", "b.pack"]);
                let values = |pack: &str| -> Vec<String> { items(at(refs, &[pack])).iter().map(|r| text(at(r, &["value"])).to_string()).collect() };
                for value in ["ghost", "nocamp", "5", "proto_a"] {
                    assert!(values("a.pack").iter().any(|v| v == value), "{value}");
                }
                assert!(!values("a.pack").iter().any(|v| v == "cr_oldworld" || v == "late_a"));
                for value in ["Ghost", "ghost", "4"] {
                    assert!(values("b.pack").iter().any(|v| v == value), "{value}");
                }
            }
            "lexical" => {
                for (table, value) in [("units_tables", "caf\u{e9}"), ("big_tables", "9007199254740993")] {
                    let found = items(at(&result, &["packTableCollisions"]))
                        .iter()
                        .find(|c| text(at(c, &["fileName"])).contains(table) && text(at(c, &["firstPackName"])) == "lex_a.pack")
                        .expect(table);
                    assert_eq!(text(at(found, &["value"])), value);
                }
            }
            "protoXml" => {
                let errors = per_file(&result, "packFileAnalysisErrors", "proto_a.pack", "msg");
                let expected_errors = Json::parse(
                    r#"{"ui\\dup.xml":["Attribute 'hasOwnProperty' is repeated."],"ui\\proto_dup.xml":["Attribute '__proto__' is repeated."],"ui\\plain_dup.xml":["Attribute 'b' is repeated."]}"#,
                )
                .unwrap();
                crate::golden_support::assert_equal(&errors, &expected_errors, label);
                let refs = per_file(&result, "missingFileRefs", "proto_a.pack", "reference");
                let expected_refs = Json::parse(
                    r#"{"models\\sibling.wsmodel":["missing\\sibling.xml.material"],"models\\plain.wsmodel":["missing\\plain.xml.material"]}"#,
                )
                .unwrap();
                crate::golden_support::assert_equal(&refs, &expected_refs, label);
            }
            other => panic!("unknown case {other}"),
        }
    }
    assert_eq!((scenarios, seeds), (3, 20));
}
