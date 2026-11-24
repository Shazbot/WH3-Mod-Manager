//! End-to-end tests of the compat engine on small hand-built packs written to a temp directory.
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use whmm_compat::result::{CheckType, PackCollisions};
use whmm_compat::{run, run_with_stats, CompatInput, Report};
use whmm_core::db::Schema;
use whmm_core::pack::PackGame;

const SCHEMA: &str = r#"{"definitions": {
  "units_tables": [{"version":0,"fields":[
    {"name":"key","field_type":"StringU8","is_key":true},{"name":"cost","field_type":"I32","is_key":false}]}],
  "names_tables": [{"version":0,"fields":[
    {"name":"id","field_type":"I32","is_key":false},{"name":"name","field_type":"StringU8","is_key":false}]}],
  "technologies_tables": [{"version":0,"fields":[{"name":"unique_index","field_type":"I32","is_key":false}]}],
  "multi_tables": [{"version":0,"fields":[
    {"name":"a","field_type":"StringU8","is_key":true},{"name":"b","field_type":"StringU8","is_key":true}]}],
  "optional_tables": [{"version":0,"fields":[
    {"name":"k","field_type":"OptionalStringU8","is_key":true}]}]
}}"#;

enum Cell<'a> {
    I(i32),
    S(&'a str),
    Opt(Option<&'a str>),
}

fn table(rows: &[Vec<Cell>]) -> Vec<u8> {
    let mut out = vec![0xfc, 0xfd, 0xfe, 0xff];
    out.extend_from_slice(&0i32.to_le_bytes());
    out.push(1);
    out.extend_from_slice(&(rows.len() as i32).to_le_bytes());
    for row in rows {
        for cell in row {
            match cell {
                Cell::I(n) => out.extend_from_slice(&n.to_le_bytes()),
                Cell::S(s) => {
                    out.extend_from_slice(&(s.len() as u16).to_le_bytes());
                    out.extend_from_slice(s.as_bytes());
                }
                Cell::Opt(None) => out.push(0),
                Cell::Opt(Some(s)) => {
                    out.push(1);
                    out.extend_from_slice(&(s.len() as u16).to_le_bytes());
                    out.extend_from_slice(s.as_bytes());
                }
            }
        }
    }
    out
}

fn pack_bytes(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut index = Vec::new();
    for (name, payload) in files {
        index.extend_from_slice(&(payload.len() as i32).to_le_bytes());
        index.push(0); // not compressed
        index.extend_from_slice(name.as_bytes());
        index.push(0);
    }
    let mut out = Vec::new();
    out.extend_from_slice(b"PFH5");
    out.extend_from_slice(&3i32.to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
    out.extend_from_slice(&(files.len() as i32).to_le_bytes());
    out.extend_from_slice(&(index.len() as i32).to_le_bytes());
    out.extend_from_slice(&[0xff, 0xff, 0xff, 0x7f]);
    out.extend_from_slice(&index);
    for (_, payload) in files {
        out.extend_from_slice(payload);
    }
    out
}

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!("whmm-compat-test-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        std::fs::create_dir_all(&dir).unwrap();
        Dir(dir)
    }
    fn pack(&self, name: &str, files: &[(&str, Vec<u8>)]) -> String {
        let path = self.0.join(name);
        std::fs::write(&path, pack_bytes(files)).unwrap();
        path.to_string_lossy().into_owned()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

type Event = (usize, usize, String, String, CheckType);

#[derive(Default)]
struct Recorder {
    events: Mutex<Vec<Event>>,
    cancel: bool,
}

impl Report for Recorder {
    fn progress(&self, current_index: usize, max_index: usize, first: &str, second: &str, kind: CheckType) {
        self.events.lock().unwrap().push((current_index, max_index, first.into(), second.into(), kind));
    }
    fn cancelled(&self) -> bool {
        self.cancel
    }
}

fn check(mods: &[String], vanilla: &[String], checking_vanilla: bool) -> PackCollisions {
    let input = CompatInput {
        mod_pack_paths: mods.to_vec(),
        vanilla_pack_paths: vanilla.to_vec(),
        game: PackGame::Wh3,
        schema: Arc::new(Schema::from_json_bytes(SCHEMA.as_bytes()).unwrap()),
        vanilla_db_cache_path: None,
        is_compat_checking_vanilla_packs: checking_vanilla,
        all_vanilla_pack_names: None,
        analysis_cache_path: None,
        app_version: None,
    };
    run(&input, &Recorder::default()).unwrap()
}

fn json(result: &PackCollisions) -> serde_json::Value {
    serde_json::to_value(result).unwrap()
}

#[test]
fn file_collisions_between_mods_only() {
    let dir = Dir::new();
    let a = dir.pack("a.pack", &[("x\\same.txt", vec![1, 2]), ("x\\diff.txt", vec![1]), ("x\\a.rpfm_reserved", vec![])]);
    let b = dir.pack("b.pack", &[("x\\same.txt", vec![3, 4]), ("x\\diff.txt", vec![1, 2, 3]), ("x\\a.rpfm_reserved", vec![])]);
    let v = dir.pack("data.pack", &[("x\\same.txt", vec![9])]);
    let result = check(&[a, b], &[v], false);
    let c = &result.pack_file_collisions;
    assert_eq!(c.len(), 4);
    assert_eq!((c[0].first_pack_name.as_str(), c[0].second_pack_name.as_str(), c[0].file_name.as_str()), ("a.pack", "b.pack", "x\\diff.txt"));
    assert!(!c[0].are_same_size);
    assert_eq!((c[1].first_pack_name.as_str(), c[1].second_pack_name.as_str()), ("b.pack", "a.pack"));
    assert_eq!(c[2].file_name, "x\\same.txt");
    assert!(c[2].are_same_size);
}

#[test]
fn table_collisions_on_single_key_tables() {
    let dir = Dir::new();
    let rows_a = table(&[vec![Cell::S("k1"), Cell::I(1)], vec![Cell::S("k2"), Cell::I(2)]]);
    let rows_b = table(&[vec![Cell::S("k2"), Cell::I(3)], vec![Cell::S("k3"), Cell::I(4)]]);
    let multi = table(&[vec![Cell::S("a"), Cell::S("b")]]);
    let a = dir.pack("a.pack", &[("db\\units_tables\\one", rows_a.clone()), ("db\\multi_tables\\m", multi.clone())]);
    let b = dir.pack("b.pack", &[("db\\units_tables\\two", rows_b), ("db\\multi_tables\\m", multi)]);
    let v = dir.pack("data.pack", &[("x", vec![])]);
    let result = check(&[a, b], &[v], false);
    let c = &result.pack_table_collisions;
    assert_eq!(c.len(), 2, "{c:?}");
    assert_eq!((c[0].first_pack_name.as_str(), c[0].second_pack_name.as_str()), ("a.pack", "b.pack"));
    assert_eq!((c[0].file_name.as_str(), c[0].second_file_name.as_str()), ("db\\units_tables\\one", "db\\units_tables\\two"));
    assert_eq!((c[0].key.as_str(), c[0].value.as_str()), ("key", "k2"));
    assert_eq!((c[1].first_pack_name.as_str(), c[1].file_name.as_str()), ("b.pack", "db\\units_tables\\two"));
}

#[test]
fn table_key_text_follows_the_legacy_field_layout() {
    // An empty StringU8 key is its length, a present optional key is the byte length of its text.
    let dir = Dir::new();
    let a = dir.pack("a.pack", &[("db\\units_tables\\x", table(&[vec![Cell::S(""), Cell::I(1)]])), ("db\\optional_tables\\x", table(&[vec![Cell::Opt(Some("hello"))]]))]);
    let b = dir.pack("b.pack", &[("db\\units_tables\\y", table(&[vec![Cell::S("0"), Cell::I(1)]])), ("db\\optional_tables\\y", table(&[vec![Cell::Opt(Some("world"))]]))]);
    let result = check(&[a, b], &[], false);
    let values: Vec<_> = result.pack_table_collisions.iter().map(|c| (c.file_name.clone(), c.value.clone())).collect();
    assert!(values.contains(&("db\\units_tables\\x".to_string(), "0".to_string())), "{values:?}");
    assert!(values.contains(&("db\\optional_tables\\x".to_string(), "5".to_string())), "{values:?}");
}

#[test]
fn unique_id_collisions_across_and_within_packs() {
    let dir = Dir::new();
    let a = dir.pack(
        "a.pack",
        &[(
            "db\\names_tables\\a",
            table(&[vec![Cell::I(10), Cell::S("x")], vec![Cell::I(20), Cell::S("y")], vec![Cell::I(20), Cell::S("dup")]]),
        )],
    );
    let b = dir.pack("b.pack", &[("db\\names_tables\\b", table(&[vec![Cell::I(20), Cell::S("z")], vec![Cell::I(30), Cell::S("w")]]))]);
    let result = check(&[a, b], &[], false);
    let v = json(&result);
    let ids = &v["uniqueIdsCollisions"];
    let a_list = ids["a.pack"].as_array().unwrap();
    assert_eq!(a_list.len(), 2, "{ids}");
    // Same pack duplicate first (value 20 twice in a.pack), then the cross-pack one.
    assert!(a_list[0].get("secondPackName").is_none());
    assert_eq!(a_list[0]["fieldName"], "id");
    assert_eq!(a_list[0]["value"]["value"], "20");
    assert_eq!(a_list[0]["value"]["tableRow"], serde_json::json!(["20", "y"]));
    assert_eq!(a_list[1]["secondPackName"], "b.pack");
    assert_eq!(ids["b.pack"].as_array().unwrap().len(), 1);
    assert_eq!(ids["b.pack"][0]["valueTwo"]["packName"], "a.pack");
}

#[test]
fn technologies_duplicates_in_db_pack_are_ignored() {
    let dir = Dir::new();
    let dup = table(&[vec![Cell::I(1)], vec![Cell::I(1)]]);
    let v = dir.pack("db.pack", &[("db\\technologies_tables\\t", dup.clone())]);
    let m = dir.pack("m.pack", &[("db\\technologies_tables\\t", dup)]);
    // db.pack only has the table loaded when a mod references it; the mod's own duplicate is still reported.
    let result = check(&[m], &[v], false);
    let ids = json(&result)["uniqueIdsCollisions"].clone();
    assert_eq!(ids["m.pack"].as_array().unwrap().len(), 1);
    assert!(ids.get("db.pack").is_none());
}

#[test]
fn script_listener_collisions_and_removals() {
    let dir = Dir::new();
    let lua_a = b"core:add_listener('Own', 'ev', true, f, true)\ncore:add_listener('Own', 'ev', true, f, true)\ncore:add_listener(\"Same\", \"ev\", true, f, true)\ncore:remove_listener('Same')";
    let lua_b = b"x = 1\ncore:add_listener( \"Same\" , 'ev', true, f, true)";
    let a = dir.pack("a.pack", &[("script\\campaign\\mod\\x.lua", lua_a.to_vec())]);
    let b = dir.pack("b.pack", &[("script\\campaign\\mod\\x.lua", lua_b.to_vec())]);
    let result = check(&[a, b], &[], false);
    let v = json(&result);
    let a_list = v["scriptListenerCollisions"]["a.pack"].as_array().unwrap();
    // The in-pack duplicate of "Own" and the cross-pack "Same" (b has fewer listeners, so it is the one searched;
    // the search is a binary search over a's unsorted list, which only works here because it happens to be sorted).
    assert_eq!(a_list.len(), 2, "{v}");
    assert_eq!(a_list[0]["value"]["value"], "Own");
    assert_eq!(a_list[0]["hasRemoveListener"], false);
    assert_eq!(a_list[1]["value"]["value"], "Same");
    assert_eq!(a_list[1]["hasRemoveListener"], true);
    assert_eq!(a_list[1]["secondPackName"], "b.pack");
    // The searched (shorter) list is b's, so `value` is b's listener and `valueTwo` the one at the same index in a.
    assert_eq!(a_list[1]["value"]["packName"], "b.pack");
    assert_eq!(a_list[1]["value"]["position"], 6);
    // Quirk of the TypeScript code: `valueTwo` is the element at the loop index, not the one the search found.
    assert_eq!(a_list[1]["valueTwo"]["value"], "Own");
    assert_eq!(a_list[1]["valueTwo"]["position"], 0);
    assert_eq!(v["scriptListenerCollisions"]["b.pack"].as_array().unwrap().len(), 1);
}

#[test]
fn xml_and_lua_errors_are_reported_per_file() {
    let dir = Dir::new();
    let a = dir.pack(
        "a.pack",
        &[
            ("ui\\bad.xml", b"<a><b></a>".to_vec()),
            ("ui\\good.xml", b"<a><b/></a>".to_vec()),
            ("script\\bad.lua", b"local x = = 1".to_vec()),
            ("script\\good.lua", b"local x = 1".to_vec()),
        ],
    );
    let result = check(&[a], &[], false);
    let v = json(&result);
    let errors = &v["packFileAnalysisErrors"]["a.pack"];
    assert_eq!(errors.as_object().unwrap().len(), 2, "{errors}");
    assert_eq!(errors["ui\\bad.xml"][0]["lineNum"], 1);
    assert!(errors["ui\\bad.xml"][0]["msg"].as_str().unwrap().contains("closing tag"));
    assert!(errors["script\\bad.lua"][0].get("lineNum").is_none());
    assert!(errors["script\\bad.lua"][0]["msg"].as_str().unwrap().starts_with("[1:"));
    assert!(v.get("xmlFallbackFiles").is_none());
}

#[test]
fn missing_file_references_are_filtered_by_other_packs() {
    let dir = Dir::new();
    let vmd = b"<VARIANT_MESH><SLOT model=\"Models/Own.rigid\"/><SLOT model=\"models\\missing.rigid\"/><SLOT model=\"models\\elsewhere.rigid\"/></VARIANT_MESH>";
    let a = dir.pack("a.pack", &[("variantmeshes\\x.variantmeshdefinition", vmd.to_vec()), ("models\\own.rigid", vec![1])]);
    let b = dir.pack("b.pack", &[("models\\elsewhere.rigid", vec![1])]);
    let result = check(&[a, b], &[], false);
    let v = json(&result);
    let refs = v["missingFileRefs"]["a.pack"]["variantmeshes\\x.variantmeshdefinition"].as_array().unwrap();
    assert_eq!(refs.len(), 1, "{v}");
    assert_eq!(refs[0]["reference"], "models\\missing.rigid");
    assert_eq!(refs[0]["packName"], "a.pack");
}

#[test]
fn vanilla_scripts_are_only_analysed_on_request() {
    let dir = Dir::new();
    let m = dir.pack("m.pack", &[("x", vec![])]);
    let v = dir.pack("data.pack", &[("script\\bad.lua", b"local x = = 1".to_vec())]);
    assert!(check(std::slice::from_ref(&m), std::slice::from_ref(&v), false).pack_file_analysis_errors.is_empty());
    assert_eq!(check(&[m], &[v], true).pack_file_analysis_errors.len(), 1);
}

#[test]
fn progress_has_the_three_stages_in_order_and_cancellation_stops() {
    let dir = Dir::new();
    let a = dir.pack("a.pack", &[("x", vec![1])]);
    let b = dir.pack("b.pack", &[("x", vec![1])]);
    let input = CompatInput {
        mod_pack_paths: vec![a, b],
        vanilla_pack_paths: vec![],
        game: PackGame::Wh3,
        schema: Arc::new(Schema::from_json_bytes(SCHEMA.as_bytes()).unwrap()),
        vanilla_db_cache_path: None,
        is_compat_checking_vanilla_packs: false,
        all_vanilla_pack_names: None,
        analysis_cache_path: None,
        app_version: None,
    };
    let recorder = Recorder::default();
    run(&input, &recorder).unwrap();
    let events = recorder.events.lock().unwrap();
    let kinds: Vec<CheckType> = events.iter().map(|e| e.4).collect();
    let first_files = kinds.iter().position(|k| *k == CheckType::Files).unwrap();
    let first_table = kinds.iter().position(|k| *k == CheckType::TableKeys).unwrap();
    assert!(kinds[..first_files].iter().all(|k| *k == CheckType::MissingKeys));
    assert!(first_files < first_table);
    assert!(events.iter().any(|e| e.4 == CheckType::Files && e.0 == 1 && e.1 == 1 && e.2 == "b.pack"));
    drop(events);
    let cancelled = Recorder { cancel: true, ..Default::default() };
    assert_eq!(run(&input, &cancelled).unwrap_err(), whmm_compat::CompatError::Cancelled);
}

#[test]
fn a_broken_mod_pack_is_checked_as_empty_and_reported() {
    let dir = Dir::new();
    let path = dir.0.join("broken.pack");
    std::fs::write(&path, b"not a pack").unwrap();
    let good = dir.pack("good.pack", &[("x", vec![1])]);
    let result = check(&[path.to_string_lossy().into_owned(), good], &[], false);
    assert_eq!(result.load_warnings.len(), 1);
    assert!(result.load_warnings[0].contains("broken.pack"));
    assert!(result.pack_file_collisions.is_empty());
}

fn cache_input(mods: &[String], vanilla: &[String], checking_vanilla: bool, cache: &std::path::Path) -> CompatInput {
    CompatInput {
        mod_pack_paths: mods.to_vec(),
        vanilla_pack_paths: vanilla.to_vec(),
        game: PackGame::Wh3,
        schema: Arc::new(Schema::from_json_bytes(SCHEMA.as_bytes()).unwrap()),
        vanilla_db_cache_path: None,
        is_compat_checking_vanilla_packs: checking_vanilla,
        all_vanilla_pack_names: None,
        analysis_cache_path: Some(cache.to_string_lossy().into_owned()),
        app_version: Some("test".to_string()),
    }
}

fn cache_fixture(dir: &Dir) -> (Vec<String>, Vec<String>) {
    let a = dir.pack(
        "a.pack",
        &[
            ("ui\\bad.xml", b"<a><b></a>".to_vec()),
            ("script\\bad.lua", b"local x = = 1".to_vec()),
            ("script\\l.lua", b"core:add_listener(\"same_name\", \"A\", true, function() end, true)".to_vec()),
            ("ui\\ref.wsmodel", b"<m><material>missing/file.xml.material</material></m>".to_vec()),
        ],
    );
    let b = dir.pack("b.pack", &[("script\\l.lua", b"core:add_listener(\"same_name\", \"B\", true, function() end, true)".to_vec())]);
    let v = dir.pack("data.pack", &[("script\\v.lua", b"local y = = 2".to_vec())]);
    (vec![a, b], vec![v])
}

#[test]
fn analysis_cache_results_equal_the_uncached_run_and_the_second_run_hits() {
    let dir = Dir::new();
    let (mods, vanilla) = cache_fixture(&dir);
    let cache = dir.0.join("analysis.bin");
    let uncached = json(&check(&mods, &vanilla, true));
    let input = cache_input(&mods, &vanilla, true, &cache);
    let (cold, cold_stats) = run_with_stats(&input, &Recorder::default()).unwrap();
    assert_eq!((cold_stats.analysis_cache_hits, cold_stats.analysis_cache_misses), (0, 3));
    assert!(cold_stats.analysis_cache_written && cache.is_file());
    let (warm, warm_stats) = run_with_stats(&input, &Recorder::default()).unwrap();
    assert_eq!((warm_stats.analysis_cache_hits, warm_stats.analysis_cache_misses), (3, 0));
    assert!(!warm_stats.analysis_cache_written);
    assert_eq!(json(&cold), uncached);
    assert_eq!(json(&warm), uncached);
    assert_eq!(serde_json::to_string(&warm).unwrap(), serde_json::to_string(&check(&mods, &vanilla, true)).unwrap());
    // the content really is in there
    assert!(!uncached["packFileAnalysisErrors"].as_object().unwrap().is_empty());
    assert!(!uncached["missingFileRefs"].as_object().unwrap().is_empty());
}

#[test]
fn analysis_cache_skips_vanilla_packs_unless_requested() {
    let dir = Dir::new();
    let (mods, vanilla) = cache_fixture(&dir);
    let cache = dir.0.join("analysis.bin");
    let input = cache_input(&mods, &vanilla, false, &cache);
    let (_, cold) = run_with_stats(&input, &Recorder::default()).unwrap();
    assert_eq!((cold.analysis_cache_hits, cold.analysis_cache_misses), (0, 2));
    let (_, warm) = run_with_stats(&input, &Recorder::default()).unwrap();
    assert_eq!((warm.analysis_cache_hits, warm.analysis_cache_misses), (2, 0));
    // turning vanilla scripts on adds the vanilla pack, the mods still hit
    let with_vanilla = cache_input(&mods, &vanilla, true, &cache);
    let (_, third) = run_with_stats(&with_vanilla, &Recorder::default()).unwrap();
    assert_eq!((third.analysis_cache_hits, third.analysis_cache_misses), (2, 1));
}

#[test]
fn analysis_cache_misses_when_a_pack_changes() {
    let dir = Dir::new();
    let (mods, vanilla) = cache_fixture(&dir);
    let cache = dir.0.join("analysis.bin");
    let input = cache_input(&mods, &vanilla, false, &cache);
    run_with_stats(&input, &Recorder::default()).unwrap();
    // same size, new mtime
    let file = std::fs::OpenOptions::new().write(true).open(&mods[1]).unwrap();
    file.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(3600)).unwrap();
    drop(file);
    let (_, touched) = run_with_stats(&input, &Recorder::default()).unwrap();
    assert_eq!((touched.analysis_cache_hits, touched.analysis_cache_misses), (1, 1));
    // new size: the stale analysis must not leak into the result
    std::fs::write(&mods[0], pack_bytes(&[("ui\\bad.xml", b"<a></a>".to_vec())])).unwrap();
    let (changed, stats) = run_with_stats(&input, &Recorder::default()).unwrap();
    assert_eq!((stats.analysis_cache_hits, stats.analysis_cache_misses), (1, 1));
    assert!(changed.pack_file_analysis_errors.is_empty());
    assert_eq!(json(&changed), json(&check(&mods, &vanilla, false)));
}

#[test]
fn analysis_cache_is_not_written_on_cancel_or_error_and_bad_files_are_ignored() {
    let dir = Dir::new();
    let (mods, vanilla) = cache_fixture(&dir);
    let cache = dir.0.join("analysis.bin");
    let input = cache_input(&mods, &vanilla, true, &cache);
    let cancelled = Recorder { cancel: true, ..Default::default() };
    assert_eq!(run_with_stats(&input, &cancelled).unwrap_err(), whmm_compat::CompatError::Cancelled);
    assert!(!cache.exists(), "a cancelled run must not write the cache");
    let missing = cache_input(&[mods[0].clone(), "nope.pack".to_string()], &vanilla, true, &cache);
    assert!(run_with_stats(&missing, &Recorder::default()).is_err());
    assert!(!cache.exists(), "a failed run must not write the cache");
    // a corrupt cache file is replaced, never an error
    std::fs::write(&cache, b"garbage").unwrap();
    let (result, stats) = run_with_stats(&input, &Recorder::default()).unwrap();
    assert_eq!((stats.analysis_cache_hits, stats.analysis_cache_misses, stats.analysis_cache_written), (0, 3, true));
    assert_eq!(json(&result), json(&check(&mods, &vanilla, true)));
    let (_, warm) = run_with_stats(&input, &Recorder::default()).unwrap();
    assert_eq!(warm.analysis_cache_hits, 3);
    // another app version reads as empty
    let mut other = cache_input(&mods, &vanilla, true, &cache);
    other.app_version = Some("other".to_string());
    let (_, stats) = run_with_stats(&other, &Recorder::default()).unwrap();
    assert_eq!((stats.analysis_cache_hits, stats.analysis_cache_misses), (0, 3));
}
