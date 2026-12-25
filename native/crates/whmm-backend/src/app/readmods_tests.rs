//! Tests of `readMods` (the analysis of the packs' indexes) and of the customizable mods map.
use std::path::{Path, PathBuf};
use std::sync::Arc;

use whmm_core::json::Json;

use super::readmods::{PackAnalysis, ReadModArg};
use super::state::test_support::*;
use super::state::AppState;

/// A WH3 pack that lists `names` and holds no data.
fn pack_bytes(names: &[&str]) -> Vec<u8> {
    let mut index = Vec::new();
    for name in names {
        index.extend_from_slice(&0i32.to_le_bytes());
        index.push(0);
        index.extend_from_slice(name.as_bytes());
        index.push(0);
    }
    let mut bytes = b"PFH5".to_vec();
    for value in [0i32, 0, 0, names.len() as i32, index.len() as i32] {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    bytes.extend_from_slice(&[0; 4]);
    bytes.extend_from_slice(&index);
    bytes
}

struct Fixture {
    state: Arc<AppState>,
    recorder: Arc<Recorder>,
    dir: PathBuf,
}

const UPDATES: &str = r#"[
  {"timestamp": "malformed", "version": "bad", "files": [{"regex": "^db[/\\\\]main_units_tables[/\\\\]", "reason": "Must not match."}]},
  {"timestamp": "1700000000", "version": "5.0", "files": [{"regex": "^db[/\\\\]main_units_tables[/\\\\]", "reason": "Renamed."}, {"regex": "(", "reason": "Not a regex."}]},
  {"timestamp": "1680000000", "version": "3.0", "files": [{"regex": "^animations[/\\\\].*\\.animpack$", "reason": "Remake."}, {"regex": "^db[/\\\\]main_units_tables[/\\\\]", "reason": "Renamed."}]},
  {"timestamp": "1670000000", "files": [{"regex": "^script[/\\\\]", "reason": "No version."}]},
  {"timestamp": "1660000000"}
]"#;

/// A flow cache with an entry for two games, as the launch run stores it; returns its path.
fn write_launch_cache(user_data: &Path) -> PathBuf {
    let cache = br#"{"version":17,"byGame":{"wh3":{"signatureHash":"a"},"wh2":{"signatureHash":"b"}}}"#;
    let path = user_data.join("flow-execution-cache.bin");
    std::fs::write(&path, whmm_core::zstd_codec::compress(cache, 1).unwrap()).unwrap();
    path
}

fn cached_games(cache: &Path) -> Vec<String> {
    let bytes = whmm_core::zstd_codec::decompress_complete(&std::fs::read(cache).unwrap()).unwrap();
    let cache: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let mut games: Vec<String> = cache["byGame"].as_object().unwrap().keys().cloned().collect();
    games.sort();
    games
}

#[tokio::test]
async fn a_written_pack_drops_only_the_current_games_cached_flow_outputs() {
    let fixture = Fixture::new("launch-cache");
    let cache = write_launch_cache(&fixture.dir);
    let pack = fixture.write("a.pack", &["db\\units_tables\\a"]);
    // A new save-as and a launch's bookkeeping keep the entry.
    fixture.state.forget_pack(&pack).await;
    assert_eq!(cached_games(&cache), ["wh2", "wh3"]);
    fixture.state.forget_written_pack(&pack).await;
    assert_eq!(cached_games(&cache), ["wh2"]);
}

#[tokio::test]
async fn a_launch_cache_that_cannot_be_cleared_does_not_fail_the_write() {
    let fixture = Fixture::new("launch-cache-blocked");
    let cache = write_launch_cache(&fixture.dir);
    let pack = fixture.write("a.pack", &["db\\units_tables\\a"]);
    // Readable, but it cannot be replaced.
    #[cfg(windows)]
    let held = {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new().read(true).share_mode(1).open(&cache).unwrap()
    };
    #[cfg(unix)]
    let held = {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fixture.dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        fixture.dir.clone()
    };
    fixture.state.forget_written_pack(&pack).await;
    assert_eq!(cached_games(&cache), ["wh2", "wh3"]);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&held, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    drop(held);
}

impl Fixture {
    fn new(tag: &str) -> Self {
        let dir = temp_dir(tag);
        let recorder = Arc::new(Recorder::default());
        let state = Arc::new(AppState::new(recorder.clone()));
        state.init_with(facts(&dir), true, true).unwrap();
        state.send_api_exists().unwrap();
        std::fs::create_dir_all(dir.join("data")).unwrap();
        let data = dir.join("data").to_string_lossy().into_owned();
        state.txn(|tx| {
            let mut all = tx.get("gamesToGameFolderPaths").and_then(Json::as_obj).cloned().unwrap();
            let mut paths = all.get("wh3").and_then(Json::as_obj).cloned().unwrap();
            paths.insert("dataFolder", data.as_str().into());
            all.insert("wh3", Json::Obj(paths));
            tx.set("gamesToGameFolderPaths", Json::Obj(all));
            tx.set("gameUpdates", Json::parse(UPDATES).unwrap());
        });
        Self { state, recorder, dir }
    }

    fn data(&self) -> PathBuf {
        self.dir.join("data")
    }

    fn write(&self, name: &str, names: &[&str]) -> String {
        let path = self.data().join(name);
        std::fs::write(&path, pack_bytes(names)).unwrap();
        path.to_string_lossy().into_owned()
    }

    fn write_vanilla(&self) {
        self.write("data.pack", &["db\\units_tables\\data__", "db\\land_units_tables\\data__", "script\\lib.lua", "text\\db\\vanilla.loc"]);
        self.write("db.pack", &["db\\main_units_tables\\data__"]);
    }

    fn sent(&self, channel: &str) -> Vec<serde_json::Value> {
        self.recorder
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(|event| event.1 == channel && event.0 == "window:main")
            .map(|event| serde_json::from_str(&event.2).unwrap())
            .collect()
    }

    async fn read(&self, mods: &[(&str, Option<f64>, Option<f64>)]) -> Vec<String> {
        let mods = mods.iter().map(|(path, changed, local)| ReadModArg { path: (*path).to_owned(), name: name_of(path), last_changed: *changed, last_changed_local: *local }).collect();
        self.state.read_mods(mods, true, false).await
    }

    fn finish(self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn name_of(path: &str) -> String {
    Path::new(path).file_name().unwrap().to_string_lossy().into_owned()
}

#[tokio::test]
async fn overwritten_files_are_the_live_tables_and_scripts_a_vanilla_pack_holds() {
    let fixture = Fixture::new("rm-overwritten");
    fixture.write_vanilla();
    let over = fixture.write(
        "over.pack",
        &["db\\units_tables\\data__", "script\\own.lua", "script\\lib.lua", "text\\db\\vanilla.loc", "db\\new_tables\\data__", "unusedtables\\units_tables\\data__", "db\\main_units_tables\\data__"],
    );
    let plain = fixture.write("plain.pack", &["db\\new_tables\\data__", "ui\\a.png"]);
    fixture.read(&[(&over, None, None), (&plain, None, None)]).await;
    let overwritten = fixture.sent("setOverwrittenDataPackedFiles");
    assert_eq!(overwritten.len(), 1);
    // Same filename order as `readPack`/`appendPacksData`; the loc, spare table and unknown table are not candidates.
    assert_eq!(overwritten[0], serde_json::json!({ "over.pack": ["db\\main_units_tables\\data__", "db\\units_tables\\data__", "script\\lib.lua"] }));
    assert_eq!(fixture.sent("setPacksDataRead"), vec![serde_json::json!([over, plain])]);
    assert!(fixture.sent("setOutdatedPackFiles").is_empty(), "no stamp: nothing outdated");
    fixture.finish();
}

#[tokio::test]
async fn the_vanilla_names_follow_the_vanilla_packs_on_disk() {
    let fixture = Fixture::new("rm-vanilla-stamp");
    fixture.write("data.pack", &["script\\lib.lua"]);
    let first = fixture.write("first.pack", &["script\\lib.lua"]);
    fixture.read(&[(&first, None, None)]).await;
    assert_eq!(fixture.sent("setOverwrittenDataPackedFiles").last().unwrap()["first.pack"], serde_json::json!(["script\\lib.lua"]));
    // The vanilla pack changes (another size): the next pack is compared with the new names.
    fixture.write("data.pack", &["script\\other.lua", "script\\padding_so_the_size_differs.lua"]);
    let second = fixture.write("second.pack", &["script\\lib.lua", "script\\other.lua"]);
    fixture.read(&[(&second, None, None)]).await;
    assert_eq!(fixture.sent("setOverwrittenDataPackedFiles").last().unwrap()["second.pack"], serde_json::json!(["script\\other.lua"]));
    fixture.finish();
}

#[tokio::test]
async fn outdated_packs_name_the_patches_since_their_last_change() {
    let fixture = Fixture::new("rm-outdated");
    let old = fixture.write("old.pack", &["db\\main_units_tables\\data__", "animations\\x\\a.animpack", "script\\a.lua"]);
    let recent = fixture.write("recent.pack", &["db\\main_units_tables\\data__"]);
    let local_only = fixture.write("local.pack", &["db\\main_units_tables\\data__", "animations\\x\\a.animpack", "script\\a.lua"]);
    let zero = fixture.write("zero.pack", &["db\\main_units_tables\\data__", "animations\\x\\a.animpack", "script\\a.lua"]);
    let unstamped = fixture.write("unstamped.pack", &["db\\main_units_tables\\data__"]);
    // The patches are from 2022-12 (no version), 2023-04 (3.0) and 2023-11 (5.0); the first one is the oldest listed.
    fixture
        .read(&[
            (&old, Some(1_577_836_800_000.0), None),
            (&recent, Some(1_690_000_000_000.0), None),
            // `lastChanged` 0 is falsy: `lastChangedLocal` stands in for it.
            (&local_only, None, Some(1_577_836_800_000.0)),
            (&zero, Some(0.0), Some(1_577_836_800_000.0)),
            (&unstamped, None, None),
        ])
        .await;
    let outdated = fixture.sent("setOutdatedPackFiles");
    assert_eq!(outdated.len(), 1);
    let all = &outdated[0];
    // Newest patch first (the list is sorted so), each reason once, `undefined` for a patch without a version, and the
    // rule with the invalid regex is skipped.
    let expected_old = serde_json::json!(["5.0: Renamed.", "3.0: Remake.", "3.0: Renamed.", "undefined: No version."]);
    assert_eq!(all["old.pack"], expected_old);
    assert!(!all["old.pack"].as_array().unwrap().iter().any(|reason| reason == "bad: Must not match."));
    assert_eq!(all["local.pack"], expected_old);
    assert_eq!(all["zero.pack"], expected_old);
    // Changed in 2023-07: only the 2023-11 patch is newer.
    assert_eq!(all["recent.pack"], serde_json::json!(["5.0: Renamed."]));
    assert!(all.get("unstamped.pack").is_none());
    fixture.finish();
}

#[tokio::test]
async fn only_wh3_has_patch_rules() {
    let fixture = Fixture::new("rm-outdated-wh2");
    std::fs::create_dir_all(fixture.dir.join("wh2data")).unwrap();
    let old = fixture.write("old.pack", &["db\\main_units_tables\\data__"]);
    fixture.state.txn(|tx| {
        tx.set("currentGame", "wh2".into());
    });
    fixture.read(&[(&old, Some(1_577_836_800_000.0), None)]).await;
    assert!(fixture.sent("setOutdatedPackFiles").is_empty());
    fixture.finish();
}

#[tokio::test]
async fn a_pack_is_analysed_once_until_it_is_forgotten_or_the_game_is_left() {
    let fixture = Fixture::new("rm-once");
    fixture.write_vanilla();
    let over = fixture.write("over.pack", &["script\\lib.lua"]);
    let paths = fixture.read(&[(&over, None, None)]).await;
    assert_eq!(paths, vec![over.clone()]);
    fixture.read(&[(&over, None, None)]).await;
    assert_eq!(fixture.sent("setPacksDataRead").len(), 1, "analysed once");
    assert_eq!(fixture.sent("setOverwrittenDataPackedFiles").len(), 1);
    // The pack changed on disk: forgotten, analysed again.
    fixture.state.forget_pack(&over).await;
    fixture.read(&[(&over, None, None)]).await;
    assert_eq!(fixture.sent("setPacksDataRead").len(), 2);
    // Leaving the game forgets every pack; the maps stay.
    fixture.state.analysis.forget_all();
    fixture.read(&[(&over, None, None)]).await;
    assert_eq!(fixture.sent("setPacksDataRead").len(), 3);
    assert_eq!(fixture.state.analysis.maps().0.len(), 1);
    fixture.finish();
}

#[test]
fn invalidating_a_pack_or_clearing_for_a_game_switch_rejects_an_in_flight_analysis() {
    let analysis = PackAnalysis::default();
    let (clear, path) = analysis.test_snapshot("a.pack");
    assert!(analysis.test_is_current("a.pack", clear, path));
    analysis.forget("a.pack");
    assert!(!analysis.test_is_current("a.pack", clear, path));

    let (clear, path) = analysis.test_snapshot("a.pack");
    analysis.forget_all();
    assert!(!analysis.test_is_current("a.pack", clear, path));
}

#[tokio::test]
async fn collision_reads_emit_progress_from_the_shared_rust_handler() {
    let fixture = Fixture::new("rm-progress");
    let pack = fixture.write("progress.pack", &["db\\units_tables\\data__"]);
    fixture
        .state
        .read_mods(
            vec![ReadModArg { path: pack.clone(), name: "Progress Mod".to_owned(), last_changed: None, last_changed_local: None }],
            false,
            false,
        )
        .await;
    assert_eq!(fixture.sent("setCurrentlyReadingMod"), vec![serde_json::json!("Progress Mod")]);
    assert_eq!(fixture.sent("setLastModThatWasRead"), vec![serde_json::json!("Progress Mod")]);
    fixture.finish();
}

#[tokio::test]
async fn a_pack_that_cannot_be_read_is_skipped_and_tried_again() {
    let fixture = Fixture::new("rm-unreadable");
    let broken = fixture.data().join("broken.pack").to_string_lossy().into_owned();
    std::fs::write(&broken, b"not a pack").unwrap();
    let missing = fixture.data().join("missing.pack").to_string_lossy().into_owned();
    let good = fixture.write("good.pack", &["db\\new_tables\\data__"]);
    let paths = fixture.read(&[(&broken, None, None), (&missing, None, None), (&good, None, None)]).await;
    // The TypeScript side is still told to read all of them (it skips what it cannot read as before).
    assert_eq!(paths.len(), 3);
    assert_eq!(fixture.sent("setPacksDataRead"), vec![serde_json::json!([good])]);
    std::fs::write(&broken, pack_bytes(&["db\\new_tables\\data__"])).unwrap();
    fixture.read(&[(&broken, None, None)]).await;
    assert_eq!(fixture.sent("setPacksDataRead").last().unwrap(), &serde_json::json!([broken]));
    fixture.finish();
}

#[tokio::test]
async fn packs_current_in_the_customizable_cache_are_not_read() {
    let fixture = Fixture::new("rm-cache");
    let customizable = fixture.write("custom.pack", &["db\\units_tables\\data__", "whmmflows\\f.json"]);
    let other = fixture.write("other.pack", &["db\\new_tables\\data__"]);
    let tables = vec!["units_tables".to_owned()];
    fixture.state.get_customizable_mods(vec![customizable.clone()], tables.clone()).await;
    let read = |mods: Vec<ReadModArg>, can_use| {
        let state = fixture.state.clone();
        async move { state.read_mods(mods, true, can_use).await }
    };
    let arg = |path: &str| ReadModArg { path: path.to_owned(), name: name_of(path), last_changed: None, last_changed_local: None };
    // `custom.pack` is in the cache, `other.pack` is not: only that one is read and analysed.
    let paths = read(vec![arg(&customizable), arg(&other)], true).await;
    assert_eq!(paths, vec![other.clone()]);
    assert_eq!(fixture.sent("setPacksDataRead"), vec![serde_json::json!([other])]);
    // `other.pack` is in the cache now too (it was not scanned: no record); scan it, then everything is current.
    fixture.state.get_customizable_mods(vec![customizable.clone(), other.clone()], tables).await;
    let paths = read(vec![arg(&customizable), arg(&other)], true).await;
    assert!(paths.is_empty());
    // Without the cache every pack is read.
    let paths = read(vec![arg(&customizable), arg(&other)], false).await;
    assert_eq!(paths.len(), 2);
    assert_eq!(fixture.sent("setPacksDataRead").len(), 2, "custom.pack was analysed now, other.pack before");
    fixture.finish();
}

#[tokio::test]
async fn the_customizable_map_is_sent_when_it_changes_and_when_the_renderer_starts_over() {
    let fixture = Fixture::new("cm-send");
    let tables = vec!["units_tables".to_owned(), "factions_tables".to_owned()];
    let first = fixture.write("a.pack", &["db\\units_tables\\data__"]);
    let second = fixture.write("b.pack", &["db\\factions_tables\\data__", "whmmflows\\f.json"]);
    let nothing = fixture.write("c.pack", &["ui\\a.png"]);
    let all = vec![second.clone(), nothing.clone(), first.clone()];
    fixture.state.get_customizable_mods(all.clone(), tables.clone()).await;
    let sent = fixture.sent("setCustomizableMods");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0][&first], serde_json::json!(["db\\units_tables\\"]));
    assert_eq!(sent[0][&second], serde_json::json!(["db\\factions_tables\\", "whmmflows\\"]));
    assert!(sent[0].get(&nothing).is_none());
    // Nothing changed: not sent again, whatever the order of the request.
    fixture.state.get_customizable_mods(vec![first.clone(), second.clone(), nothing.clone()], tables.clone()).await;
    assert_eq!(fixture.sent("setCustomizableMods").len(), 1);
    // The renderer reloads and holds an empty map again: the next answer sends it all.
    fixture.state.send_api_exists().unwrap();
    fixture.state.get_customizable_mods(all.clone(), tables.clone()).await;
    assert_eq!(fixture.sent("setCustomizableMods").len(), 2);
    // The pack loses its table: its entry goes, the others stay.
    std::fs::write(&first, pack_bytes(&["ui\\a.png"])).unwrap();
    fixture.state.get_customizable_mods(all.clone(), tables.clone()).await;
    let sent = fixture.sent("setCustomizableMods");
    assert_eq!(sent.len(), 3);
    assert!(sent[2].get(&first).is_none() && sent[2].get(&second).is_some());
    // An empty request changes nothing.
    fixture.state.get_customizable_mods(vec![], tables).await;
    assert_eq!(fixture.state.customizable.last_request_paths().len(), 3);
    fixture.finish();
}

#[tokio::test]
async fn forgetting_a_pack_drops_its_customizable_entry() {
    let fixture = Fixture::new("cm-forget");
    let tables = vec!["units_tables".to_owned()];
    let first = fixture.write("a.pack", &["db\\units_tables\\data__"]);
    let second = fixture.write("b.pack", &["db\\units_tables\\data__"]);
    fixture.state.get_customizable_mods(vec![first.clone(), second.clone()], tables).await;
    assert_eq!(fixture.state.customizable.current().len(), 2);
    fixture.state.forget_pack(&first).await;
    let sent = fixture.sent("setCustomizableMods");
    assert_eq!(sent.len(), 2);
    assert!(sent[1].get(&first).is_none() && sent[1].get(&second).is_some());
    assert_eq!(fixture.state.customizable.last_request_paths(), vec![second.clone()]);
    // A pack with no entry sends nothing.
    fixture.state.forget_pack(&first).await;
    assert_eq!(fixture.sent("setCustomizableMods").len(), 2);
    // Its record in the cache went too: a read of it is not skipped.
    let paths = fixture.state.read_mods(vec![ReadModArg { path: first.clone(), name: name_of(&first), last_changed: None, last_changed_local: None }], true, true).await;
    assert_eq!(paths, vec![first]);
    assert_eq!(name_of(&second), "b.pack");
    fixture.finish();
}

#[tokio::test]
async fn invalidating_a_pack_rejects_an_in_flight_customizable_result_for_that_path() {
    let fixture = Fixture::new("cm-invalidate-race");
    let tables = vec!["units_tables".to_owned()];
    let first = fixture.write("a.pack", &["db\\units_tables\\data__"]);
    fixture.state.get_customizable_mods(vec![first.clone()], tables).await;
    let version = fixture.state.customizable.test_snapshot(&first);
    fixture.state.forget_pack(&first).await;
    assert!(!fixture.state.customizable.test_is_current(&first, version));
    assert!(fixture.state.customizable.current().get(&first).is_none());
    fixture.finish();
}

#[tokio::test]
async fn an_older_customizable_request_does_not_replace_a_newer_answer() {
    let fixture = Fixture::new("cm-stale");
    let tables = vec!["units_tables".to_owned()];
    let first = fixture.write("a.pack", &["db\\units_tables\\data__"]);
    let second = fixture.write("b.pack", &["db\\units_tables\\data__"]);
    // Two requests started together: the second one's answer is the last word, whichever finishes first.
    let (one, two) = tokio::join!(
        fixture.state.get_customizable_mods(vec![first.clone()], tables.clone()),
        fixture.state.get_customizable_mods(vec![second.clone()], tables.clone())
    );
    let _ = (one, two);
    let current = fixture.state.customizable.current();
    assert!(current.get(&second).is_some());
    assert!(current.get(&first).is_none(), "the older request's answer was dropped");
    assert_eq!(fixture.state.customizable.last_request_paths(), vec![second]);
    fixture.finish();
}

#[tokio::test]
async fn a_deleted_pack_loses_its_entry_and_its_analysis_in_every_shell() {
    let fixture = Fixture::new("cm-deleted");
    let tables = vec!["units_tables".to_owned()];
    let pack = fixture.write("a.pack", &["db\\units_tables\\data__"]);
    fixture.state.get_customizable_mods(vec![pack.clone()], tables).await;
    fixture.read(&[(&pack, None, None)]).await;
    assert_eq!(fixture.sent("setCustomizableMods").len(), 1);
    let scope = fixture.state.capture_scope();
    fixture.state.pack_deleted(&pack, false, &scope).await;
    let sent = fixture.sent("setCustomizableMods");
    assert_eq!(sent.len(), 2);
    assert!(sent[1].get(&pack).is_none());
    // Analysed again once it is back.
    fixture.read(&[(&pack, None, None)]).await;
    assert_eq!(fixture.sent("setPacksDataRead").len(), 2);
    fixture.finish();
}
