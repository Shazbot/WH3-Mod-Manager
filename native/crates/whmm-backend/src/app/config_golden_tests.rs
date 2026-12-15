//! Goldens produced by the TypeScript this module replaced (`migrateAppConfig`, `buildAppConfig`, `parseUsedMods`,
//! `normalizeModSourceOrder`, `sanitizeRecentPackPaths`, `getEnabledMods`): the Rust output must be the same text,
//! byte for byte. The fixtures live in `tests/fixtures/config`.
use serde_json::Value;
use whmm_core::json::{Json, JsonObject};

use super::config::{self, BuildInputs};
use super::folders;

fn fixture(name: &str) -> Value {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures").join("config").join(name);
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// The same file parsed with ordered objects (serde_json's `Value` sorts keys).
fn ordered(name: &str) -> Json {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures").join("config").join(name);
    Json::parse(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn strings(value: &Value) -> Vec<String> {
    value.as_array().unwrap().iter().map(|item| item.as_str().unwrap().to_owned()).collect()
}

#[test]
fn migrate_matches_the_typescript_byte_for_byte() {
    let cases = fixture("migrate.json");
    assert!(cases.as_array().unwrap().len() >= 8);
    for case in cases.as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let input = Json::parse(case["input"].as_str().unwrap()).unwrap();
        let migrated = config::migrate_app_config(input).unwrap().to_json_string();
        assert_eq!(migrated, case["expected"].as_str().unwrap(), "migrate case {name}");
    }
}

#[test]
fn migrate_rejects_what_is_not_an_object() {
    for text in ["null", "5", "\"x\"", "[]"] {
        assert!(config::migrate_app_config(Json::parse(text).unwrap()).is_err(), "{text}");
    }
}

#[test]
fn build_app_config_matches_the_typescript_byte_for_byte() {
    let ordered_cases = ordered("build.json");
    for (index, case) in fixture("build.json").as_array().unwrap().iter().enumerate() {
        let name = case["name"].as_str().unwrap();
        let payload = Json::parse(case["payload"].as_str().unwrap()).unwrap();
        let state = &case["state"];
        let ordered_state = ordered_cases.as_arr().unwrap()[index].get("state").unwrap();
        let game_to_config: JsonObject = ordered_state.get("gameToConfig").and_then(Json::as_obj).cloned().unwrap_or_default();
        let folder_paths: JsonObject = ordered_state.get("gamesToGameFolderPaths").and_then(Json::as_obj).cloned().unwrap_or_default();
        let recent = strings(&state["recentPackPaths"]);
        let vanilla = strings(&state["allVanillaPackNames"]);
        let built = config::build_app_config(
            payload.get("currentGame").and_then(Json::as_str).unwrap(),
            payload.get("config").and_then(Json::as_obj).unwrap(),
            &BuildInputs {
                current_game: state["currentGame"].as_str().unwrap(),
                game_to_config: &game_to_config,
                game_folder_paths: &folder_paths,
                recent_pack_paths: &recent,
                all_vanilla_pack_names: &vanilla,
            },
        );
        assert_eq!(built.to_json_string(), case["expected"].as_str().unwrap(), "build case {name}");
    }
}

#[test]
fn small_helpers_match_the_typescript_vectors() {
    let vectors = fixture("vectors.json");
    for case in vectors["usedMods"].as_array().unwrap() {
        assert_eq!(config::parse_used_mods(case["text"].as_str().unwrap()), strings(&case["expected"]), "used mods {:?}", case["text"]);
    }
    for case in vectors["sourceOrder"].as_array().unwrap() {
        let order = folders::normalize_mod_source_order(&strings(&case["customIds"]), &strings(&case["order"]), case["canReorder"].as_bool().unwrap());
        assert_eq!(order, strings(&case["expected"]), "source order {}", case["customIds"]);
    }
    let mut vanilla = Vec::new();
    vanilla.extend(config::vanilla_pack_names());
    for case in vectors["recents"].as_array().unwrap() {
        let list = Json::parse(&case["list"].to_string()).unwrap();
        let sanitized = config::sanitize_recent_pack_paths(list.as_arr().unwrap(), &vanilla);
        assert_eq!(sanitized, strings(&case["expected"]), "recents {}", case["list"]);
    }
    for case in vectors["enabled"].as_array().unwrap() {
        let mods = Json::parse(&case["mods"].to_string()).unwrap();
        let always = Json::parse(&case["always"].to_string()).unwrap();
        let got = config::enabled_mods(mods.as_arr().unwrap(), always.as_arr().unwrap(), case["canDisable"].as_bool().unwrap());
        let expected = Json::parse(&case["expected"].to_string()).unwrap();
        assert_eq!(Json::Arr(got).to_json_string(), expected.to_json_string());
    }
}

/// Local check against a real config: `WHMM_REAL_CONFIG_DIR` holds `real-input.json` and the TypeScript's
/// `real-expected.json` (not in the repository: it holds a user's paths and mod names).
#[test]
fn a_real_config_migrates_like_the_typescript() {
    let Some(dir) = std::env::var_os("WHMM_REAL_CONFIG_DIR") else { return };
    let dir = std::path::PathBuf::from(dir);
    let input = Json::parse(&std::fs::read_to_string(dir.join("real-input.json")).unwrap()).unwrap();
    let expected = std::fs::read_to_string(dir.join("real-expected.json")).unwrap();
    assert_eq!(config::migrate_app_config(input).unwrap().to_json_string(), expected);
}
