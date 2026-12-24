// Frozen fixtures: the Vitest writers of the recorded TypeScript answers under `test/` were removed with Electron
// (tag `last-electron`). Do not edit a golden to make a test pass.
//! `load_order_rules.rs` against `test/launch-baseline/load-order-sort-golden.json`, which
//! `test/launch-baseline/load-order-sort-cases.cjs` generates from the TypeScript (`resolveLoadOrderRules` and
//! `sortByNameAndLoadOrder`): 265 cases with cycles, contradictions, missing and disabled packs, pins and
//! punctuation-heavy names.
use super::*;
use crate::app::state::test_support::{facts, state, temp_dir};
use serde_json::Value;
use whmm_core::json::Json;

fn golden() -> Value {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../test/launch-baseline/load-order-sort-golden.json");
    serde_json::from_slice(&std::fs::read(path).expect("the sort golden")).unwrap()
}

fn json_of(value: &Value) -> Json {
    Json::parse(&value.to_string()).unwrap()
}

fn mod_names(sorted: &[Json]) -> Vec<String> {
    sorted.iter().map(mod_name).collect()
}

#[test]
fn the_rule_sort_reproduces_the_typescript_for_every_golden_case() {
    let golden = golden();
    let cases = golden["cases"].as_array().unwrap();
    assert!(cases.len() >= 250);
    let mut with_edges = 0;
    for case in cases {
        let input = &case["input"];
        let mut mods = json_of(&input["mods"]).as_arr().unwrap().clone();
        let state_json = |key: &str| json_of(&input[key]);
        let user_rules = rules_of(Some(&state_json("userRules")), None);
        let mod_rules: Vec<(String, Vec<LoadOrderRule>)> = state_json("modRules")
            .as_obj()
            .unwrap()
            .iter()
            .map(|(name, rules)| (name.clone(), rules_of(Some(rules), Some(name))))
            .collect();
        let resolved = resolve_load_order_rules(&ResolveInput {
            user_rules,
            mod_rules,
            disabled_rule_keys: strings_of(Some(&state_json("disabledRuleKeys")))
                .into_iter()
                .collect(),
            disabled_pack_names: strings_of(Some(&state_json("disabledPackNames"))),
            present_pack_names: strings_of(Some(&state_json("presentPackNames"))),
        });
        assert_eq!(
            resolved.edge_count(),
            case["edgeCount"].as_u64().unwrap() as usize,
            "edge count of {}",
            case["id"]
        );
        with_edges += usize::from(resolved.edge_count() > 0);
        // The renderer hands the mods in any order; the sort does not depend on it.
        mods.reverse();
        let sorted = sort_mods_with_edges(mods, &resolved);
        let expected: Vec<String> = case["expected"]
            .as_array()
            .unwrap()
            .iter()
            .map(|name| name.as_str().unwrap().to_owned())
            .collect();
        assert_eq!(mod_names(&sorted), expected, "order of {}", case["id"]);
    }
    assert!(
        with_edges > 150,
        "the golden exercises rules ({with_edges})"
    );
}

#[test]
fn app_state_sorting_reads_the_mirrored_rules_and_packs() {
    let (app, _recorder) = state();
    let dir = temp_dir("rules");
    app.init_with(facts(&dir), true, true).unwrap();
    let mods = |names: &[&str]| -> Vec<Json> {
        names
            .iter()
            .map(|name| json_of(&serde_json::json!({ "name": name, "isEnabled": true })))
            .collect()
    };
    // No rules: the name sort (names compare by UTF-16 code unit, so uppercase first).
    let plain = app.sort_by_name_and_load_order(mods(&["b.pack", "a.pack", "C.pack"]));
    assert_eq!(mod_names(&plain), ["C.pack", "a.pack", "b.pack"]);
    // A user rule and a rule c.pack ships; the packs come from `allMods`.
    app.txn(|tx| {
        tx.set("allMods", json_of(&serde_json::json!([{ "name": "a.pack" }, { "name": "b.pack" }, { "name": "c.pack" }])));
        tx.set(
            "loadOrderRules",
            json_of(&serde_json::json!([{ "before": "c.pack", "after": "a.pack", "subjectPackName": "c.pack" }])),
        );
    });
    let sorted = app.sort_by_name_and_load_order(mods(&["a.pack", "b.pack", "c.pack"]));
    assert_eq!(mod_names(&sorted), ["c.pack", "a.pack", "b.pack"]);
    // The same rule disabled for its pack no longer applies; a pack missing from `allMods` makes the rule inert.
    app.txn(|tx| {
        tx.set(
            "allMods",
            json_of(&serde_json::json!([{ "name": "a.pack" }, { "name": "b.pack" }])),
        );
    });
    let inert = app.sort_by_name_and_load_order(mods(&["a.pack", "b.pack", "c.pack"]));
    assert_eq!(mod_names(&inert), ["a.pack", "b.pack", "c.pack"]);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn locale_compare_orders_ascii_like_the_icu_root_collation() {
    let sorted = |mut names: Vec<&'static str>| {
        names.sort_by(|a, b| locale_compare(a, b));
        names
    };
    assert_eq!(
        sorted(vec!["b", "A", "a", "B", "1", "_", "-", " ", "z", "$"]),
        [" ", "_", "-", "$", "1", "a", "A", "b", "B", "z"]
    );
}
