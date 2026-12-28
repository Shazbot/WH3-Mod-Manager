//! Flow tests of the game switch, the config read and the scan, paused and observed at the points of `test_hooks.rs`.
use std::sync::{Arc, Mutex};
use std::time::Duration;

use whmm_core::json::{Json, JsonObject};

use super::state::test_support::*;
use super::state::AppState;

type HoldRule = Box<dyn Fn(&str, &serde_json::Value) -> bool + Send + Sync>;

/// Answers `app_hook` events of the recorder: a hook whose `hold` returns true waits until `release`d.
struct Driver {
    state: Arc<AppState>,
    recorder: Arc<Recorder>,
    seen: Mutex<usize>,
    held: Mutex<Vec<(u64, String, serde_json::Value)>>,
    log: Mutex<Vec<(String, serde_json::Value)>>,
    hold: HoldRule,
    /// What a hook of a kind answers with (JSON), when it should answer something.
    answers: Mutex<Vec<(String, String)>>,
}

impl Driver {
    fn new(state: Arc<AppState>, recorder: Arc<Recorder>, hold: impl Fn(&str, &serde_json::Value) -> bool + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self { state, recorder, seen: Mutex::new(0), held: Mutex::new(Vec::new()), log: Mutex::new(Vec::new()), hold: Box::new(hold), answers: Mutex::new(Vec::new()) })
    }

    /// Looks at new hook events, answers or holds them.
    fn pump(&self) {
        let events = self.recorder.0.lock().unwrap().clone();
        let mut seen = self.seen.lock().unwrap();
        for event in events.iter().skip(*seen) {
            if event.0 == "event" && event.1 == "app_hook" {
                let body: serde_json::Value = serde_json::from_str(&event.2).unwrap();
                let (id, kind, payload) = (body["id"].as_u64().unwrap(), body["kind"].as_str().unwrap().to_owned(), body["payload"].clone());
                self.log.lock().unwrap().push((kind.clone(), payload.clone()));
                if (self.hold)(&kind, &payload) {
                    self.held.lock().unwrap().push((id, kind, payload));
                } else {
                    self.state.hooks.done_with(id, self.answer_for(&kind));
                }
            }
        }
        *seen = events.len();
    }

    fn answer_for(&self, kind: &str) -> Option<String> {
        self.answers.lock().unwrap().iter().find(|(answered, _)| answered == kind).map(|(_, answer)| answer.clone())
    }

    fn answer_with(&self, kind: &str, json: &str) {
        self.answers.lock().unwrap().push((kind.to_owned(), json.to_owned()));
    }

    fn release(&self, kind: &str) {
        let mut held = self.held.lock().unwrap();
        let (release, keep): (Vec<_>, Vec<_>) = held.drain(..).partition(|(_, held_kind, _)| held_kind == kind);
        *held = keep;
        for (id, held_kind, _) in release {
            self.state.hooks.done_with(id, self.answer_for(&held_kind));
        }
    }

    async fn until(&self, what: &str, condition: impl Fn(&Driver) -> bool) {
        for _ in 0..500 {
            self.pump();
            if condition(self) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("timed out waiting for {what}: {:?}", self.log.lock().unwrap());
    }

    fn kinds(&self) -> Vec<String> {
        self.log.lock().unwrap().iter().map(|(kind, _)| kind.clone()).collect()
    }
}

fn external_state(tag: &str) -> (Arc<AppState>, Arc<Recorder>, std::path::PathBuf) {
    let dir = temp_dir(tag);
    let recorder = Arc::new(Recorder::default());
    let state = Arc::new(AppState::new(recorder.clone()));
    let facts = facts(&dir);
    state.init_with(facts, true, true).unwrap();
    state.hooks.set_enabled(true);
    state.send_api_exists().unwrap();
    (state, recorder, dir)
}

/// Two games with complete folders (real temp folders, so nothing is discovered).
fn give_folders(state: &Arc<AppState>, dir: &std::path::Path) {
    state.txn(|tx| {
        let mut all = tx.get("gamesToGameFolderPaths").and_then(Json::as_obj).cloned().unwrap();
        for game in ["wh3", "wh2"] {
            let root = dir.join(game);
            std::fs::create_dir_all(root.join("data")).unwrap();
            std::fs::create_dir_all(root.join("content")).unwrap();
            let mut paths = all.get(game).and_then(Json::as_obj).cloned().unwrap();
            paths.insert("gamePath", root.to_string_lossy().as_ref().into());
            paths.insert("dataFolder", root.join("data").to_string_lossy().as_ref().into());
            paths.insert("contentFolder", root.join("content").to_string_lossy().as_ref().into());
            all.insert(game, Json::Obj(paths));
        }
        tx.set("gamesToGameFolderPaths", Json::Obj(all));
    });
}

fn windows(recorder: &Recorder, channel: &str) -> Vec<String> {
    recorder.0.lock().unwrap().iter().filter(|event| event.1 == channel && event.0.starts_with("window:")).map(|event| event.2.clone()).collect()
}

#[tokio::test]
async fn a_switch_runs_the_hooks_in_order_and_publishes_the_game() {
    let (state, recorder, dir) = external_state("switch");
    give_folders(&state, &dir);
    let driver = Driver::new(state.clone(), recorder.clone(), |_, _| false);
    let running = {
        let state = state.clone();
        tokio::spawn(async move { state.switch_to_game("wh2").await })
    };
    let waiting = driver.clone();
    waiting.until("the switch", |_| running.is_finished()).await;
    assert_eq!(driver.kinds(), ["closeHandles", "resetSessions", "gameActivating", "steamWorker", "scanTail"]);
    assert_eq!(state.current_game(), "wh2");
    assert_eq!(windows(&recorder, "setCurrentGame").len(), 1);
    assert!(windows(&recorder, "setCurrentGame")[0].starts_with(r#"{"game":"wh2","currentPreset""#));
    let folder_events = windows(&recorder, "setAppFolderPaths");
    assert_eq!(folder_events.len(), 1);
    assert!(folder_events[0].contains(r#""gamePath":"#));
    // Switching to the same game again keeps the sessions.
    let again = {
        let state = state.clone();
        tokio::spawn(async move { state.switch_to_game("wh2").await })
    };
    driver.until("the second switch", |_| again.is_finished()).await;
    assert_eq!(driver.kinds().iter().filter(|kind| *kind == "resetSessions").count(), 1);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_switch_moves_the_cache_generation_and_cancels_the_cache_ensures_before_the_close_handles_hook() {
    let (state, recorder, dir) = external_state("cache-generation");
    give_folders(&state, &dir);
    let driver = Driver::new(state.clone(), recorder.clone(), |kind, _| kind == "closeHandles");
    let ensure = crate::backend::CancelToken::new();
    let _in_flight = state.feature.register_inflight(ensure.clone());
    assert_eq!(state.feature.cache_generation(), 0);
    let running = {
        let state = state.clone();
        tokio::spawn(async move { state.switch_to_game("wh2").await })
    };
    driver.until("the closeHandles hook", |driver| driver.kinds().iter().any(|kind| kind == "closeHandles")).await;
    // Rust's half of closeHandles is done while TypeScript's is still pending.
    assert_eq!(state.feature.cache_generation(), 1);
    assert!(ensure.is_cancelled(), "the ensure Rust has in flight is cancelled");
    driver.release("closeHandles");
    driver.until("the switch", |_| running.is_finished()).await;
    assert_eq!(state.feature.cache_generation(), 1, "one switch moves it once");
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn every_switch_drops_the_unit_viewer_handle_and_the_icons_but_the_sessions_go_only_on_a_change() {
    use crate::app::feature::handles::{DegradedState, EnsureEnv};
    use crate::app::feature::unit_viewer::UnitViewerHandle;
    let (state, recorder, dir) = external_state("uv-switch");
    give_folders(&state, &dir);
    let driver = Driver::new(state.clone(), recorder.clone(), |_, _| false);
    let (now, confirmed) = (|| 0.0, || None);
    let env = EnsureEnv { now: &now, confirmed_now: &confirmed, confirmed_captured: &confirmed };
    let store = || async {
        state
            .feature
            .unit_viewer
            .ensure("k", &env, (), |()| async {
                Ok(UnitViewerHandle { key: "k".into(), signature: "S".into(), icon_generation: 1, degraded: DegradedState::of(false, None, 0.0) })
            })
            .await
            .unwrap();
        state.feature.icons.register([("ui\\a.png".to_owned(), vec![1].into(), "image/png".to_owned())]);
        state.feature.forget_diagnosed("visuals_x");
        assert!(state.feature.mark_diagnosed("visuals_x"));
    };
    store().await;
    // The same game again: the handle and the icons go (Buildings and Ancillaries always did), the sessions stay.
    let again = {
        let state = state.clone();
        tokio::spawn(async move { state.switch_to_game("wh3").await })
    };
    driver.until("the same-game switch", |_| again.is_finished()).await;
    assert!(state.feature.unit_viewer.current().is_none(), "the Unit Viewer handle goes on every switch");
    assert!(state.feature.icons.get("ui\\a.png").is_none());
    assert!(!state.feature.mark_diagnosed("visuals_x"), "the sessions of an unchanged game and folder are kept");
    // Another game: the sessions go too.
    store().await;
    let other = {
        let state = state.clone();
        tokio::spawn(async move { state.switch_to_game("wh2").await })
    };
    driver.until("the game switch", |_| other.is_finished()).await;
    assert!(state.feature.unit_viewer.current().is_none());
    assert!(state.feature.mark_diagnosed("visuals_x"), "a changed game resets the sessions (and what they logged)");
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn the_newest_switch_wins_when_an_older_scan_finishes_late() {
    let (state, recorder, dir) = external_state("race-scan");
    give_folders(&state, &dir);
    let driver = Driver::new(state.clone(), recorder.clone(), |kind, payload| kind == "scanTail" && payload["game"] == "wh2");
    let first = {
        let state = state.clone();
        tokio::spawn(async move { state.switch_to_game("wh2").await })
    };
    driver.until("the first scan to be requested", |d| d.kinds().contains(&"scanTail".to_owned())).await;
    let second = {
        let state = state.clone();
        tokio::spawn(async move { state.switch_to_game("wh3").await })
    };
    driver.until("the second switch", |_| second.is_finished()).await;
    assert_eq!(state.current_game(), "wh3");
    assert!(!first.is_finished(), "the first switch still waits for its scan");
    driver.release("scanTail");
    driver.until("the first switch", |_| first.is_finished()).await;
    // Only the newest request published its game and folders.
    let published = windows(&recorder, "setCurrentGame");
    assert_eq!(published.len(), 1, "{published:?}");
    assert!(published[0].starts_with(r#"{"game":"wh3""#));
    assert_eq!(state.current_game(), "wh3");
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn an_older_switch_that_has_not_activated_never_brings_its_game_back() {
    let (state, recorder, dir) = external_state("race-reset");
    give_folders(&state, &dir);
    let driver = Driver::new(state.clone(), recorder.clone(), |kind, payload| kind == "resetSessions" && payload["game"] == "wh2");
    let first = {
        let state = state.clone();
        tokio::spawn(async move { state.switch_to_game("wh2").await })
    };
    driver.until("the first reset", |d| d.kinds().contains(&"resetSessions".to_owned())).await;
    let second = {
        let state = state.clone();
        tokio::spawn(async move { state.switch_to_game("wh3").await })
    };
    driver.until("the second switch", |_| second.is_finished()).await;
    driver.release("resetSessions");
    driver.until("the first switch", |_| first.is_finished()).await;
    assert_eq!(state.current_game(), "wh3", "the older request must not activate its game");
    let scans: Vec<_> = driver.log.lock().unwrap().iter().filter(|(kind, _)| kind == "scanTail").map(|(_, payload)| payload["game"].clone()).collect();
    assert_eq!(scans, ["wh3"]);
    assert_eq!(windows(&recorder, "setCurrentGame").len(), 1);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn reading_a_config_applies_it_answers_the_renderer_and_starts_the_scan() {
    let (state, recorder, dir) = external_state("read");
    let game_root = dir.join("g");
    std::fs::create_dir_all(game_root.join("data")).unwrap();
    std::fs::create_dir_all(game_root.join("content")).unwrap();
    let config = serde_json::json!({
        "configVersion": 3,
        "currentGame": "wh2",
        "currentLanguage": "de",
        "moddersPrefix": "mp_",
        "isUsingEnglishLocalizations": true,
        "recentPackPaths": ["D:\\a.pack", "data.pack"],
        "gameFolderPaths": { "wh2": {
            "gamePath": game_root.to_string_lossy(),
            "dataFolder": game_root.join("data").to_string_lossy(),
            "contentFolder": game_root.join("content").to_string_lossy(),
            "customModFolders": [{ "id": "c1", "path": "X" }],
            "modSourceOrder": ["workshop"]
        } },
        "games": { "wh2": { "currentPreset": { "name": "p", "mods": [{ "name": "a.pack" }], "version": 2 } } },
    });
    std::fs::write(dir.join("config.json"), config.to_string()).unwrap();
    let driver = Driver::new(state.clone(), recorder.clone(), |_, _| false);
    let reading = {
        let state = state.clone();
        tokio::spawn(async move { state.read_app_config().await })
    };
    driver.until("the read", |_| reading.is_finished()).await;
    driver.until("the scan hook", |d| d.kinds().contains(&"scanTail".to_owned())).await;
    driver.until("every hook", |d| d.kinds().len() >= 5).await;
    let kinds = driver.kinds();
    assert_eq!(kinds[0], "configRead", "{kinds:?}");
    for expected in ["gameActivating", "afterConfigRead", "scanTail"] {
        assert!(kinds.iter().any(|kind| kind == expected), "{expected} in {kinds:?}");
    }
    assert_eq!(kinds.iter().filter(|kind| *kind == "gameActivating").count(), 2, "{kinds:?}");
    assert_eq!(state.current_game(), "wh2");
    let from_config = windows(&recorder, "fromAppConfig");
    assert_eq!(from_config.len(), 1);
    let renderer: serde_json::Value = serde_json::from_str(&from_config[0]).unwrap();
    assert_eq!(renderer["currentGame"], "wh2");
    assert_eq!(renderer["currentPreset"]["name"], "p");
    assert_eq!(renderer["appFolderPaths"]["modSourceOrder"], serde_json::json!(["data", "c1", "workshop"]), "the source order is normalised");
    assert_eq!(renderer["recentPackPaths"], serde_json::json!(["D:\\a.pack"]));
    assert_eq!(windows(&recorder, "setCurrentLanguage"), [r#""de""#]);
    assert_eq!(windows(&recorder, "failedReadingConfig").len(), 0);
    let snapshot = state.snapshot();
    assert_eq!(snapshot.changes.get("moddersPrefix"), Some(&Json::from("mp_")));
    assert_eq!(snapshot.changes.get("isUsingEnglishLocalizations"), Some(&Json::Bool(true)));
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_missing_config_is_the_first_run_flow() {
    let (state, recorder, dir) = external_state("first-run");
    let driver = Driver::new(state.clone(), recorder.clone(), |_, _| false);
    let reading = {
        let state = state.clone();
        tokio::spawn(async move { state.read_app_config().await })
    };
    driver.until("the read", |_| reading.is_finished()).await;
    assert_eq!(windows(&recorder, "failedReadingConfig").len(), 1);
    assert_eq!(windows(&recorder, "fromAppConfig").len(), 0);
    assert!(!windows(&recorder, "setCurrentGame").is_empty(), "first run tells the renderer the game");
    assert!(!state.config_io.is_blocked());
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn saving_applies_the_payload_and_writes_the_merged_config() {
    let (state, _recorder, dir) = external_state("save");
    give_folders(&state, &dir);
    state.txn(|tx| {
        tx.inner.has_read_config = true;
    });
    let payload = serde_json::json!({
        "currentGame": "wh3",
        "config": {
            "configVersion": 3, "currentGame": "wh3", "moddersPrefix": "x_", "isCompatCheckingVanillaPacks": true, "isShowingSkillDbKeys": true,
            "isRigidModelV2CompressionEnabled": false, "compressModsOnUpload": false,
            "isUsingEnglishLocalizations": 1, "skillTreesDisplayMode": "docked", "technologyTreesDisplayMode": "window",
            "currentPreset": { "name": "n", "mods": [{ "name": "a.pack" }], "version": 2 },
            "presets": [], "modUserData": {}, "loadOrderRules": [{ "a": 1 }], "disabledModLoadOrderRules": [], "loadOrderRuleDisabledPacks": [],
            "recentPackPaths": ["C:\\z.pack"]
        }
    })
    .to_string();
    let since = state.changes_since(0).version;
    let delta = state.save_config_sync(&payload, since).unwrap();
    for key in ["isCompatCheckingVanillaPacks", "isShowingSkillDbKeys", "isUsingEnglishLocalizations", "skillTreesDisplayMode", "loadOrderRules", "recentPackPaths", "gameToConfig", "isRigidModelV2CompressionEnabled"] {
        assert!(delta.changes.contains_key(key), "{key} is in the delta: {:?}", delta.changes.keys().collect::<Vec<_>>());
    }
    assert_eq!(delta.changes.get("skillTreesDisplayMode"), Some(&Json::from("docked")));
    assert_eq!(delta.changes.get("isRigidModelV2CompressionEnabled"), Some(&Json::Bool(false)));
    assert_eq!(delta.changes.get("compressModsOnUpload"), Some(&Json::Bool(false)));
    assert_eq!(delta.changes.get("isUsingEnglishLocalizations"), Some(&Json::Bool(true)));
    state.config_io.flush(&state);
    let written = std::fs::read_to_string(dir.join("config.json")).unwrap();
    let parsed = Json::parse(&written).unwrap();
    assert_eq!(parsed.get("moddersPrefix"), Some(&Json::from("x_")));
    assert_eq!(parsed.get("games").and_then(|games| games.get("wh3")).and_then(|game| game.get("currentPreset")).and_then(|preset| preset.get("name")), Some(&Json::from("n")));
    // A payload with no mods must not replace a config that had some.
    let empty = serde_json::json!({ "currentGame": "wh3", "config": { "configVersion": 3, "currentGame": "wh3", "currentPreset": { "name": "n", "mods": [], "version": 2 } } }).to_string();
    state.save_config_sync(&empty, 0).unwrap();
    state.config_io.flush(&state);
    assert_eq!(std::fs::read_to_string(dir.join("config.json")).unwrap(), written, "the guard kept the config with mods");
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn nothing_is_written_before_the_config_was_read() {
    let (state, _recorder, dir) = external_state("no-write");
    let payload = serde_json::json!({ "currentGame": "wh3", "config": { "currentGame": "wh3", "currentPreset": { "name": "n", "mods": [{ "name": "a" }], "version": 2 } } }).to_string();
    state.save_config_sync(&payload, 0).unwrap();
    state.config_io.flush(&state);
    assert!(!dir.join("config.json").exists());
    std::fs::remove_dir_all(dir).unwrap();
}

// ---- The mod scan ----------------------------------------------------------------------------------------------

/// Puts a pack in a game's data folder and a Workshop item (`<id>/<name>.pack`) in its content folder.
fn put_mods(dir: &std::path::Path, game: &str, data_packs: &[&str], workshop: &[(&str, &str)]) {
    for name in data_packs {
        std::fs::write(dir.join(game).join("data").join(name), b"x").unwrap();
    }
    for (id, name) in workshop {
        let folder = dir.join(game).join("content").join(id);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join(name), b"x").unwrap();
    }
}

fn names_of(recorder: &Recorder, channel: &str) -> Vec<String> {
    recorder.0.lock().unwrap().iter().filter(|event| event.1 == channel).map(|event| event.2.clone()).collect()
}

fn listed_names(state: &Arc<AppState>) -> Vec<String> {
    state.read(|inner| inner.fields.get("allMods").and_then(Json::as_arr).cloned().unwrap_or_default())
        .iter()
        .map(|mod_| mod_.get("name").and_then(Json::as_str).unwrap_or_default().to_owned())
        .collect()
}

#[tokio::test]
async fn a_scan_publishes_the_mods_and_runs_the_tail_for_its_run() {
    let (state, recorder, dir) = external_state("scan-publish");
    give_folders(&state, &dir);
    put_mods(&dir, "wh3", &["a.pack"], &[("11", "w.pack")]);
    let driver = Driver::new(state.clone(), recorder.clone(), |_, _| false);
    let scan = {
        let state = state.clone();
        tokio::spawn(async move { state.scan_mods(None).await })
    };
    driver.until("the scan", |_| scan.is_finished()).await;
    let mut names = listed_names(&state);
    names.sort();
    assert_eq!(names, ["a.pack", "w.pack"]);
    assert_eq!(names_of(&recorder, "modsPopulated").len(), 1);
    assert!(names_of(&recorder, "setPackHeaderData").len() == 1 && names_of(&recorder, "setModLoadOrderRules").len() == 1);
    let tails: Vec<_> = driver.log.lock().unwrap().iter().filter(|(kind, _)| kind == "scanTail").map(|(_, payload)| payload.clone()).collect();
    assert_eq!(tails.len(), 1);
    assert_eq!(tails[0]["game"], "wh3");
    assert_eq!(tails[0]["runId"], 1);
    assert_eq!(state.read(|inner| inner.fields.get("scanRunId").cloned()), Some(Json::Num(1.0)));
    std::fs::remove_dir_all(dir).unwrap();
}

/// `test/headerCustomizableParity.node.test.ts`: the page gets only the headers that change something (movie, startpos
/// or dependencies), and the load order rules keyed by the mod's name.
#[tokio::test]
async fn a_scan_sends_the_telling_headers_and_the_rules_by_mod_name() {
    use whmm_core::pack::PackGame;
    use whmm_core::pack_write::{write_raw_pack, PackWriteEntry, PackWriteMetadata};
    let (state, recorder, dir) = external_state("scan-headers");
    give_folders(&state, &dir);
    put_mods(&dir, "wh3", &["plain.pack", "movie.pack", "ruled.pack"], &[]);
    for (name, byte_mask, entry) in [
        ("plain.pack", 3, ("script\\a.lua", "x")),
        ("movie.pack", 4, ("script\\a.lua", "x")),
        ("ruled.pack", 3, ("whmm\\load_order.whmm", "BEFORE\tplain.pack")),
    ] {
        let path = dir.join("wh3").join("data").join(name);
        assert!(path.is_file(), "{}", path.display());
        let metadata = PackWriteMetadata {
            game: PackGame::Wh3, byte_mask, ref_file_count: 0, header_buffer: [255, 255, 255, 127],
            dependencies: Vec::new(), dependency_bytes: None, trailing_bytes: None, pack_type: None,
        };
        write_raw_pack(&path.to_string_lossy(), &[PackWriteEntry::buffer(entry.0, entry.1.into(), false)], &metadata).unwrap();
    }
    let driver = Driver::new(state.clone(), recorder.clone(), |_, _| false);
    let scan = {
        let state = state.clone();
        tokio::spawn(async move { state.scan_mods(None).await })
    };
    driver.until("the scan", |_| scan.is_finished()).await;
    let headers = names_of(&recorder, "setPackHeaderData");
    assert!(headers[0].contains("movie.pack") && !headers[0].contains("plain.pack") && !headers[0].contains("ruled.pack"), "{headers:?}");
    let rules: serde_json::Value = serde_json::from_str(&names_of(&recorder, "setModLoadOrderRules")[0]).unwrap();
    let text = rules.to_string();
    assert!(text.contains(r#""ruled.pack":[{"#) && !text.contains(r#""plain.pack":["#), "{text}");
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn only_the_newest_scan_publishes_and_older_callers_wait_for_it() {
    let (state, recorder, dir) = external_state("scan-newest");
    give_folders(&state, &dir);
    put_mods(&dir, "wh3", &["a.pack"], &[]);
    // The first run waits at its Steam worker request, before it publishes.
    let held = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let hold = held.clone();
    let driver = Driver::new(state.clone(), recorder.clone(), move |kind, _| kind == "steamWorker" && hold.swap(false, std::sync::atomic::Ordering::SeqCst));
    let first = {
        let state = state.clone();
        tokio::spawn(async move { state.scan_mods(None).await })
    };
    driver.until("the first run to ask for the subscribed ids", |d| d.kinds().contains(&"steamWorker".to_owned())).await;
    put_mods(&dir, "wh3", &["b.pack"], &[]);
    let second = {
        let state = state.clone();
        tokio::spawn(async move { state.scan_mods(None).await })
    };
    driver.until("the second scan", |_| second.is_finished()).await;
    // The newer scan published; the older caller is still waiting on its own run.
    assert!(listed_names(&state).contains(&"b.pack".to_owned()));
    assert_eq!(names_of(&recorder, "modsPopulated").len(), 1);
    assert!(!first.is_finished());
    driver.release("steamWorker");
    driver.until("the first caller", |_| first.is_finished()).await;
    // The superseded run published nothing and ran no tail.
    assert_eq!(names_of(&recorder, "modsPopulated").len(), 1);
    assert_eq!(driver.kinds().iter().filter(|kind| *kind == "scanTail").count(), 1);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_caller_waits_for_a_run_that_started_while_it_waited() {
    let (state, recorder, dir) = external_state("scan-wait");
    give_folders(&state, &dir);
    let held = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let hold = held.clone();
    // The first two runs wait at the Steam worker request; the third passes.
    let driver = Driver::new(state.clone(), recorder.clone(), move |kind, _| kind == "steamWorker" && hold.fetch_add(1, std::sync::atomic::Ordering::SeqCst) < 2);
    let spawn_scan = || {
        let state = state.clone();
        tokio::spawn(async move { state.scan_mods(None).await })
    };
    let first = spawn_scan();
    driver.until("run 1", |d| d.kinds().len() >= 1).await;
    let second = spawn_scan();
    driver.until("run 2", |d| d.kinds().iter().filter(|kind| *kind == "steamWorker").count() >= 2).await;
    // Run 2 is the newest and still held: nobody has finished.
    assert!(!first.is_finished() && !second.is_finished());
    driver.release("steamWorker");
    driver.until("both callers", |_| first.is_finished() && second.is_finished()).await;
    // Only the newest run published and ran a tail.
    assert_eq!(names_of(&recorder, "modsPopulated").len(), 1);
    assert_eq!(driver.kinds().iter().filter(|kind| *kind == "scanTail").count(), 1);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn an_unsubscribed_workshop_mod_is_filtered_out_when_steam_answered() {
    let (state, recorder, dir) = external_state("scan-filter");
    state.watchers.enable_with_stability(100);
    give_folders(&state, &dir);
    put_mods(&dir, "wh3", &["a.pack"], &[("11", "kept.pack"), ("22", "dropped.pack")]);
    let driver = Driver::new(state.clone(), recorder.clone(), |_, _| false);
    driver.answer_with("steamWorker", r#"{"message":["11"]}"#);
    let scan = {
        let state = state.clone();
        tokio::spawn(async move { state.scan_mods(None).await })
    };
    driver.until("the scan", |_| scan.is_finished()).await;
    let mut names = listed_names(&state);
    names.sort();
    assert_eq!(names, ["a.pack", "kept.pack"]);
    // The unfiltered list stays with Rust for the missed-changes check (it is not part of the tail's payload).
    let tail = driver.log.lock().unwrap().iter().find(|(kind, _)| kind == "scanTail").map(|(_, payload)| payload.clone()).unwrap();
    assert!(tail.get("firstScan").is_none());
    // The re-scan after the watchers are ready compares with that list: the filtered pack is not added back, a new one is.
    std::fs::write(dir.join("wh3").join("data").join("later.pack"), b"x").unwrap();
    driver.until("the new pack", |_| listed_names(&state).contains(&"later.pack".to_owned())).await;
    for _ in 0..20 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        driver.pump();
    }
    assert!(!listed_names(&state).contains(&"dropped.pack".to_owned()));
    state.close_watchers().await;
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn the_first_run_import_is_sent_once_after_the_mods() {
    let (state, recorder, dir) = external_state("scan-import");
    give_folders(&state, &dir);
    put_mods(&dir, "wh3", &["a.pack"], &[]);
    let driver = Driver::new(state.clone(), recorder.clone(), |_, _| false);
    for import in [Some(vec!["a.pack".to_owned()]), None] {
        let scan = {
            let state = state.clone();
            tokio::spawn(async move { state.scan_mods(import).await })
        };
        driver.until("the scan", |_| scan.is_finished()).await;
    }
    let channels: Vec<String> = recorder.0.lock().unwrap().iter().map(|event| event.1.clone()).filter(|channel| channel == "modsPopulated" || channel == "importModsFromUsedMods").collect();
    assert_eq!(channels, ["modsPopulated", "importModsFromUsedMods", "modsPopulated"]);
    assert_eq!(names_of(&recorder, "importModsFromUsedMods"), [r#"["a.pack"]"#]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn an_import_is_dropped_when_the_game_changed_before_it_published() {
    let (state, recorder, dir) = external_state("scan-import-game");
    give_folders(&state, &dir);
    let held = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let hold = held.clone();
    let driver = Driver::new(state.clone(), recorder.clone(), move |kind, _| kind == "steamWorker" && hold.swap(false, std::sync::atomic::Ordering::SeqCst));
    let first = {
        let state = state.clone();
        tokio::spawn(async move { state.scan_mods(Some(vec!["a.pack".to_owned()])).await })
    };
    driver.until("the first run", |d| d.kinds().contains(&"steamWorker".to_owned())).await;
    state.txn(|tx| {
        tx.set("currentGame", "wh2".into());
    });
    let second = {
        let state = state.clone();
        tokio::spawn(async move { state.scan_mods(None).await })
    };
    driver.until("the second scan", |_| second.is_finished()).await;
    driver.release("steamWorker");
    driver.until("the first caller", |_| first.is_finished()).await;
    assert!(names_of(&recorder, "importModsFromUsedMods").is_empty());
    assert_eq!(state.read(|inner| inner.scan_pending.len()), 0);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn an_import_stays_pending_when_the_newer_scan_fails_and_goes_out_with_the_next_one() {
    let (state, recorder, dir) = external_state("scan-import-fail");
    give_folders(&state, &dir);
    put_mods(&dir, "wh3", &["a.pack"], &[]);
    let held = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let hold = held.clone();
    let driver = Driver::new(state.clone(), recorder.clone(), move |kind, _| kind == "steamWorker" && hold.swap(false, std::sync::atomic::Ordering::SeqCst));
    let first = {
        let state = state.clone();
        tokio::spawn(async move { state.scan_mods(Some(vec!["a.pack".to_owned()])).await })
    };
    driver.until("the first run", |d| d.kinds().contains(&"steamWorker".to_owned())).await;
    // The newer scan cannot list the game's data folder.
    let data = dir.join("wh3").join("data");
    let moved = dir.join("wh3").join("data-away");
    std::fs::rename(&data, &moved).unwrap();
    let second = {
        let state = state.clone();
        tokio::spawn(async move { state.scan_mods(None).await })
    };
    driver.until("the failing scan", |_| second.is_finished()).await;
    driver.release("steamWorker");
    driver.until("the first caller", |_| first.is_finished()).await;
    assert!(names_of(&recorder, "importModsFromUsedMods").is_empty());
    assert_eq!(state.read(|inner| inner.scan_pending.len()), 1);
    std::fs::rename(&moved, &data).unwrap();
    let third = {
        let state = state.clone();
        tokio::spawn(async move { state.scan_mods(None).await })
    };
    driver.until("the next scan", |_| third.is_finished()).await;
    assert_eq!(names_of(&recorder, "importModsFromUsedMods"), [r#"["a.pack"]"#]);
    assert_eq!(state.read(|inner| inner.scan_pending.len()), 0);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_switch_during_a_scan_keeps_the_old_game_from_publishing() {
    let (state, recorder, dir) = external_state("scan-switch");
    give_folders(&state, &dir);
    put_mods(&dir, "wh3", &["old.pack"], &[]);
    put_mods(&dir, "wh2", &["new.pack"], &[]);
    let held = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let hold = held.clone();
    let driver = Driver::new(state.clone(), recorder.clone(), move |kind, _| kind == "steamWorker" && hold.swap(false, std::sync::atomic::Ordering::SeqCst));
    let scan = {
        let state = state.clone();
        tokio::spawn(async move { state.scan_mods(None).await })
    };
    driver.until("the wh3 scan", |d| d.kinds().contains(&"steamWorker".to_owned())).await;
    let switch = {
        let state = state.clone();
        tokio::spawn(async move { state.switch_to_game("wh2").await })
    };
    driver.until("the switch", |_| switch.is_finished()).await;
    driver.release("steamWorker");
    driver.until("the wh3 caller", |_| scan.is_finished()).await;
    assert_eq!(listed_names(&state), ["new.pack"]);
    assert_eq!(names_of(&recorder, "modsPopulated").len(), 1);
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(windows)]
#[tokio::test]
async fn an_unrepresentable_name_is_skipped_with_a_toast_and_the_other_mods_publish() {
    use std::os::windows::ffi::OsStringExt;
    let (state, recorder, dir) = external_state("scan-skipped");
    give_folders(&state, &dir);
    put_mods(&dir, "wh3", &["good.pack"], &[]);
    let bad = std::ffi::OsString::from_wide(&[0x61, 0xD800, 0x2E, 0x70, 0x61, 0x63, 0x6B]);
    std::fs::write(dir.join("wh3").join("data").join(&bad), b"x").unwrap();
    let driver = Driver::new(state.clone(), recorder.clone(), |_, _| false);
    let scan = {
        let state = state.clone();
        tokio::spawn(async move { state.scan_mods(None).await })
    };
    driver.until("the scan", |_| scan.is_finished()).await;
    assert_eq!(listed_names(&state), ["good.pack"]);
    assert_eq!(names_of(&recorder, "modsPopulated").len(), 1);
    let toasts = names_of(&recorder, "addToast");
    assert_eq!(toasts.len(), 1);
    assert!(toasts[0].contains("1 entry in") && toasts[0].contains("was skipped.") && toasts[0].contains("data"), "{toasts:?}");
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_switch_stops_the_open_game_log_and_the_log_list_watcher() {
    let (state, recorder, dir) = external_state("switch-logs");
    give_folders(&state, &dir);
    let log = dir.join("wh3").join("script_log_010124_1200.txt");
    std::fs::write(&log, "one\n").unwrap();
    assert!(state.game_log_list().await.success);
    assert!(state.game_log_open(Some(log.to_string_lossy().into_owned())).await.success);
    assert!(state.game_logs.is_active());
    let driver = Driver::new(state.clone(), recorder.clone(), |_, _| false);
    let running = {
        let state = state.clone();
        tokio::spawn(async move { state.switch_to_game("wh2").await })
    };
    driver.until("the switch", |_| running.is_finished()).await;
    assert_eq!(state.current_game(), "wh2");
    assert!(!state.game_logs.is_active(), "the tail and the watcher of the game that was left are gone");
    // Switching to the same game again does not touch a tail opened after the switch.
    let other = dir.join("wh2").join("script_log_010124_1200.txt");
    std::fs::write(&other, "two\n").unwrap();
    assert!(state.game_log_open(Some(other.to_string_lossy().into_owned())).await.success);
    let again = {
        let state = state.clone();
        tokio::spawn(async move { state.switch_to_game("wh2").await })
    };
    driver.until("the second switch", |_| again.is_finished()).await;
    assert!(state.game_logs.is_active());
    state.stop_game_logs().await;
    std::fs::remove_dir_all(dir).unwrap();
}

// ---- Epic Games Store ------------------------------------------------------------------------------------------

/// wh3 from Steam (no `store`, with a content folder) and troy from Epic.
fn steam_wh3_and_epic_troy(dir: &std::path::Path) -> serde_json::Value {
    let wh3 = dir.join("wh3");
    let troy = dir.join("troy");
    for folder in [wh3.join("data"), wh3.join("content/123"), troy.join("data"), troy.join("mods/sub")] {
        std::fs::create_dir_all(folder).unwrap();
    }
    std::fs::write(wh3.join("content/123/workshop.pack"), b"w").unwrap();
    std::fs::write(troy.join("mods/sub/epic.pack"), b"e").unwrap();
    std::fs::write(troy.join("data/manifest.txt"), b"data.pack 1\n").unwrap();
    let text = |path: std::path::PathBuf| path.to_string_lossy().into_owned();
    serde_json::json!({
        "wh3": { "gamePath": text(wh3.clone()), "dataFolder": text(wh3.join("data")), "contentFolder": text(wh3.join("content")) },
        "troy": { "store": "epic", "gamePath": text(troy.clone()), "dataFolder": text(troy.join("data")), "contentFolder": "" },
    })
}

fn listed(state: &Arc<AppState>) -> Vec<String> {
    state.read(|inner| {
        let mods = inner.fields.get("allMods").and_then(Json::as_arr).cloned().unwrap_or_default();
        mods.iter().filter_map(|mod_| mod_.get("name").and_then(Json::as_str).map(str::to_owned)).collect()
    })
}

async fn switch(state: &Arc<AppState>, driver: &Arc<Driver>, game: &'static str) {
    let running = {
        let state = state.clone();
        tokio::spawn(async move { state.switch_to_game(game).await })
    };
    driver.until("the switch", |_| running.is_finished()).await;
}

fn set_folders(state: &Arc<AppState>, folders: &serde_json::Value) {
    let folders = Json::parse(&folders.to_string()).unwrap();
    state.txn(|tx| {
        let mut all = tx.get("gamesToGameFolderPaths").and_then(Json::as_obj).cloned().unwrap_or_default();
        for (game, paths) in folders.as_obj().unwrap().iter() {
            all.insert(game, paths.clone());
        }
        tx.set("gamesToGameFolderPaths", Json::Obj(all));
    });
}

#[tokio::test]
async fn switching_between_a_steam_and_an_epic_game_keeps_each_games_own_folders() {
    let (state, recorder, dir) = external_state("epic-switch");
    set_folders(&state, &steam_wh3_and_epic_troy(&dir));
    let driver = Driver::new(state.clone(), recorder.clone(), |_, _| false);
    for (game, pack, store) in [("wh3", "workshop.pack", None), ("troy", "epic.pack", Some("epic")), ("wh3", "workshop.pack", None), ("troy", "epic.pack", Some("epic"))] {
        switch(&state, &driver, game).await;
        assert_eq!(state.current_game(), game);
        assert_eq!(listed(&state), [pack], "{game}");
        let sent: serde_json::Value = serde_json::from_str(windows(&recorder, "setAppFolderPaths").last().unwrap()).unwrap();
        assert_eq!(sent["store"].as_str(), store, "{game}");
        assert_eq!(sent["contentFolder"] == "", store.is_some(), "{game}");
        assert_eq!(sent["gamePath"], dir.join(game).to_string_lossy().as_ref());
    }
    assert!(windows(&recorder, "requestGameFolderPaths").is_empty());
    let steam_games: Vec<_> = driver.log.lock().unwrap().iter().filter(|(kind, _)| kind == "steamWorker").map(|(_, payload)| payload["game"].clone()).collect();
    assert_eq!(steam_games, ["wh3", "wh3"], "Steam is only asked about the Steam game");
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_late_steam_answer_does_not_reach_an_epic_game() {
    let (state, recorder, dir) = external_state("epic-late");
    set_folders(&state, &steam_wh3_and_epic_troy(&dir));
    let driver = Driver::new(state.clone(), recorder.clone(), |kind, payload| kind == "steamWorker" && payload.to_string().contains("getModsData"));
    let answer = r#"{"message":{"mods":[{"publishedFileId":"123","title":"Late"}]}}"#;
    switch(&state, &driver, "wh3").await;

    // While wh3 is current the answer arrives.
    state.fetch_mod_data(vec!["123".to_owned()]);
    driver.until("the request", |d| !d.held.lock().unwrap().is_empty()).await;
    driver.answer_with("steamWorker", answer);
    driver.release("steamWorker");
    driver.until("the metadata", |_| !windows(&recorder, "setModData").is_empty()).await;

    state.fetch_mod_data(vec!["123".to_owned()]);
    driver.until("the request", |d| !d.held.lock().unwrap().is_empty()).await;
    switch(&state, &driver, "troy").await;
    driver.release("steamWorker");
    for _ in 0..100 {
        driver.pump();
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(windows(&recorder, "setModData").len(), 1, "the answer for the game left is dropped");
    // And an Epic game asks nothing.
    state.fetch_mod_data(vec!["123".to_owned()]);
    for _ in 0..20 {
        driver.pump();
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(driver.held.lock().unwrap().is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_config_with_a_steam_and_an_epic_game_survives_a_save_and_a_restart() {
    let (state, recorder, dir) = external_state("epic-round-trip");
    let folders = steam_wh3_and_epic_troy(&dir);
    let config = serde_json::json!({ "configVersion": 3, "currentGame": "troy", "gameFolderPaths": folders });
    std::fs::write(dir.join("config.json"), config.to_string()).unwrap();
    let read = |state: Arc<AppState>, driver: Arc<Driver>| async move {
        let reading = tokio::spawn(async move { state.read_app_config().await });
        driver.until("the read", |_| reading.is_finished()).await;
        driver.until("the scan", |d| d.kinds().contains(&"scanTail".to_owned())).await;
    };
    let driver = Driver::new(state.clone(), recorder.clone(), |_, _| false);
    read(state.clone(), driver.clone()).await;
    assert_eq!(state.current_game(), "troy");
    assert!(windows(&recorder, "requestGameFolderPaths").is_empty());
    assert_eq!(listed(&state), ["epic.pack"]);

    switch(&state, &driver, "wh3").await;
    let payload = serde_json::json!({
        "currentGame": "wh3",
        "config": { "configVersion": 3, "currentGame": "wh3", "currentPreset": { "name": "n", "mods": [{ "name": "workshop.pack" }], "version": 2 } }
    });
    state.save_config_sync(&payload.to_string(), 0).unwrap();
    state.config_io.flush(&state);
    let written = Json::parse(&std::fs::read_to_string(dir.join("config.json")).unwrap()).unwrap();
    let saved = |game: &str, key: &str| written.get("gameFolderPaths").and_then(|all| all.get(game)).and_then(|paths| paths.get(key)).and_then(Json::as_str).map(str::to_owned);
    assert_eq!(saved("troy", "store").as_deref(), Some("epic"));
    assert_eq!(saved("troy", "contentFolder").as_deref(), Some(""));
    assert_eq!(saved("wh3", "store"), None, "an old config stays as it was");

    let recorder = Arc::new(Recorder::default());
    let restarted = Arc::new(AppState::new(recorder.clone()));
    restarted.init_with(facts(&dir), true, true).unwrap();
    restarted.hooks.set_enabled(true);
    restarted.send_api_exists().unwrap();
    let driver = Driver::new(restarted.clone(), recorder.clone(), |_, _| false);
    read(restarted.clone(), driver.clone()).await;
    assert_eq!(restarted.current_game(), "wh3");
    assert_eq!(listed(&restarted), ["workshop.pack"]);
    switch(&restarted, &driver, "troy").await;
    assert_eq!(listed(&restarted), ["epic.pack"]);
    assert!(windows(&recorder, "requestGameFolderPaths").is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn epic_is_only_looked_at_when_steam_does_not_have_the_game() {
    let (state, _recorder, dir) = external_state("epic-steam-first");
    let program_data = dir.join("pd");
    let troy = dir.join("epic").join("Troy");
    std::fs::create_dir_all(troy.join("data")).unwrap();
    std::fs::write(troy.join("Troy.exe"), b"").unwrap();
    std::fs::write(troy.join("data/manifest.txt"), b"").unwrap();
    std::fs::create_dir_all(program_data.join("Epic/UnrealEngineLauncher")).unwrap();
    std::fs::write(
        program_data.join("Epic/UnrealEngineLauncher/LauncherInstalled.dat"),
        serde_json::json!({ "InstallationList": [{ "InstallLocation": troy.to_string_lossy(), "AppName": "a" }] }).to_string(),
    )
    .unwrap();
    // With the override set, a test sees only the Steam libraries already remembered.
    state.epic_program_data_override.set(program_data).unwrap();

    state.get_folder_paths("troy").await;
    let folders = state.folders_of("troy");
    let text = |folders: &JsonObject, key: &str| folders.get(key).and_then(Json::as_str).unwrap_or_default().to_owned();
    assert_eq!(text(&folders, "store"), "epic");
    assert_eq!(text(&folders, "contentFolder"), "");
    assert_eq!(text(&folders, "dataFolder"), troy.join("data").to_string_lossy());
    assert!(folders.get("modSourceOrder").and_then(Json::as_arr).unwrap().contains(&Json::from("epicMods")));

    state.txn(|tx| tx.set("gamesToSteamAppsFolderPaths", Json::parse(r#"{"troy":"S:\\steamapps"}"#).unwrap()));
    state.get_folder_paths("troy").await;
    let folders = state.folders_of("troy");
    assert_eq!(text(&folders, "store"), "steam");
    assert!(text(&folders, "gamePath").ends_with("Total War Troy"));
    assert!(!folders.get("modSourceOrder").and_then(Json::as_arr).unwrap().contains(&Json::from("epicMods")));
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(windows)]
#[tokio::test]
async fn a_picked_folder_sets_the_store() {
    let (state, recorder, dir) = external_state("epic-pick");
    state.epic_program_data_override.set(dir.join("pd")).unwrap();
    let epic = dir.join("games/Troy");
    let steam = dir.join("lib/steamapps/common/Troy");
    for folder in [&epic, &steam] {
        std::fs::create_dir_all(folder.join("data")).unwrap();
        std::fs::create_dir_all(folder.join(".egstore")).unwrap();
    }
    std::fs::create_dir_all(dir.join("lib/steamapps/workshop/content/1099410")).unwrap();
    state.txn(|tx| tx.set("currentGame", "troy".into()));
    let driver = Driver::new(state.clone(), recorder.clone(), |_, _| false);
    for (folder, store) in [(&epic, "epic"), (&steam, "steam"), (&epic, "epic")] {
        let running = {
            let (state, path) = (state.clone(), folder.to_string_lossy().into_owned());
            tokio::spawn(async move { state.set_game_folder(Some("troy"), &path).await })
        };
        driver.until("the pick", |_| running.is_finished()).await;
        let folders = state.folders_of("troy");
        assert_eq!(folders.get("store").and_then(Json::as_str), Some(store));
        assert_eq!(folders.get("contentFolder").and_then(Json::as_str) == Some(""), store == "epic");
        let sent: serde_json::Value = serde_json::from_str(windows(&recorder, "setAppFolderPaths").last().unwrap()).unwrap();
        assert_eq!(sent["store"], store);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// A state whose Epic data is an empty folder, so no store of this machine is searched.
fn lookup_state(tag: &str) -> (Arc<AppState>, Arc<Recorder>, std::path::PathBuf) {
    let (state, recorder, dir) = external_state(tag);
    state.epic_program_data_override.set(dir.join("pd")).unwrap();
    (state, recorder, dir)
}

#[tokio::test]
async fn installed_games_are_those_with_configured_folders_that_exist() {
    let (state, _recorder, dir) = lookup_state("installed-configured");
    give_folders(&state, &dir);
    assert_eq!(state.installed_games().await.unwrap(), ["wh3", "wh2"]);
    std::fs::remove_dir_all(dir.join("wh2")).unwrap();
    assert_eq!(state.installed_games().await.unwrap(), ["wh3"], "a configured folder that is gone is not found");
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn looking_for_installed_games_changes_and_sends_nothing() {
    let (state, recorder, dir) = lookup_state("installed-read-only");
    give_folders(&state, &dir);
    let fields = state.read(|inner| Json::Obj(inner.fields.clone()).to_json_string());
    let events = recorder.0.lock().unwrap().len();
    state.installed_games().await.unwrap();
    assert_eq!(state.read(|inner| Json::Obj(inner.fields.clone()).to_json_string()), fields);
    assert_eq!(recorder.0.lock().unwrap().len(), events);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_switch_to_a_game_whose_folder_is_gone_asks_for_it_and_stays() {
    let (state, recorder, dir) = lookup_state("switch-gone");
    give_folders(&state, &dir);
    let saved = state.folders_of("wh2");
    std::fs::remove_dir_all(dir.join("wh2")).unwrap();
    let driver = Driver::new(state.clone(), recorder.clone(), |_, _| false);
    switch(&state, &driver, "wh2").await;
    assert_eq!(state.current_game(), "wh3");
    assert_eq!(state.folders_of("wh2"), saved, "an unplugged drive keeps its folders");
    assert!(windows(&recorder, "setCurrentGame").is_empty());
    let asked = windows(&recorder, "requestGameFolderPaths");
    let asked: serde_json::Value = serde_json::from_str(&asked[0]).unwrap();
    assert_eq!(asked["game"], "wh2");
    assert_eq!(asked["folderPaths"]["gamePath"], dir.join("wh2").to_string_lossy().as_ref());
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_moved_game_is_found_again_past_the_remembered_steam_folder() {
    let (state, recorder, dir) = lookup_state("switch-moved");
    set_folders(&state, &steam_wh3_and_epic_troy(&dir));
    let troy = dir.join("moved").join("Troy");
    std::fs::create_dir_all(troy.join("data")).unwrap();
    std::fs::write(troy.join("Troy.exe"), b"").unwrap();
    std::fs::write(troy.join("data/manifest.txt"), b"").unwrap();
    std::fs::create_dir_all(dir.join("pd/Epic/UnrealEngineLauncher")).unwrap();
    std::fs::write(
        dir.join("pd/Epic/UnrealEngineLauncher/LauncherInstalled.dat"),
        serde_json::json!({ "InstallationList": [{ "InstallLocation": troy.to_string_lossy(), "AppName": "a" }] }).to_string(),
    )
    .unwrap();
    std::fs::remove_dir_all(dir.join("troy")).unwrap();
    state.txn(|tx| tx.set("gamesToSteamAppsFolderPaths", Json::parse(r#"{"troy":"S:\\steamapps"}"#).unwrap()));
    let driver = Driver::new(state.clone(), recorder.clone(), |_, _| false);
    switch(&state, &driver, "troy").await;
    assert_eq!(state.current_game(), "troy");
    assert_eq!(state.folders_of("troy").get("gamePath").and_then(Json::as_str), Some(troy.to_string_lossy().as_ref()));
    assert!(windows(&recorder, "requestGameFolderPaths").is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_folder_picked_for_another_game_leaves_the_current_games_paths_alone() {
    let (state, recorder, dir) = lookup_state("pick-other");
    give_folders(&state, &dir);
    let picked = dir.join("picked");
    let driver = Driver::new(state.clone(), recorder.clone(), |_, _| false);
    let running = {
        let (state, path) = (state.clone(), picked.to_string_lossy().into_owned());
        tokio::spawn(async move { state.set_content_folder(Some("troy"), &path).await })
    };
    driver.until("the pick", |_| running.is_finished()).await;
    assert!(windows(&recorder, "setContentFolder").is_empty());
    assert_eq!(state.current_game(), "wh3");
    let asked = windows(&recorder, "requestGameFolderPaths");
    let asked: serde_json::Value = serde_json::from_str(asked.last().unwrap()).unwrap();
    assert_eq!(asked["game"], "troy");
    assert_eq!(asked["folderPaths"]["contentFolder"], picked.to_string_lossy().as_ref());
    assert_eq!(asked["folderPaths"]["gamePath"], "");
    std::fs::remove_dir_all(dir).unwrap();
}

// ---- `--game` --------------------------------------------------------------------------------------------------

/// A config saved with `wh3`, both games' folders on disk, and an app started with `--game <game>`.
fn launch_state(tag: &str, game: &str) -> (Arc<AppState>, Arc<Recorder>, std::path::PathBuf) {
    let dir = temp_dir(tag);
    let recorder = Arc::new(Recorder::default());
    let state = Arc::new(AppState::new(recorder.clone()));
    let mut facts = facts(&dir);
    facts.start_args = vec!["--game".into(), game.into()];
    state.init_with(facts, true, true).unwrap();
    state.epic_program_data_override.set(dir.join("pd")).unwrap();
    state.hooks.set_enabled(true);
    state.send_api_exists().unwrap();
    let folders = |game: &str| {
        let root = dir.join(game);
        std::fs::create_dir_all(root.join("data")).unwrap();
        std::fs::create_dir_all(root.join("content")).unwrap();
        serde_json::json!({ "gamePath": root.to_string_lossy(), "dataFolder": root.join("data").to_string_lossy(), "contentFolder": root.join("content").to_string_lossy() })
    };
    let config = serde_json::json!({
        "configVersion": 3,
        "currentGame": "wh3",
        "gameFolderPaths": { "wh3": folders("wh3"), "wh2": folders("wh2") },
        "games": { "wh2": { "currentPreset": { "name": "two", "mods": [], "version": 2 } } },
    });
    std::fs::write(dir.join("config.json"), config.to_string()).unwrap();
    (state, recorder, dir)
}

async fn read(state: &Arc<AppState>, recorder: &Arc<Recorder>) {
    let driver = Driver::new(state.clone(), recorder.clone(), |_, _| false);
    let reading = {
        let state = state.clone();
        tokio::spawn(async move { state.read_app_config().await })
    };
    driver.until("the read", |_| reading.is_finished()).await;
}

fn last_config(recorder: &Recorder) -> serde_json::Value {
    serde_json::from_str(windows(recorder, "fromAppConfig").last().unwrap()).unwrap()
}

#[tokio::test]
async fn the_game_of_the_launch_replaces_the_saved_one_once() {
    let (state, recorder, dir) = launch_state("launch-game", "wh2");
    read(&state, &recorder).await;
    assert_eq!(state.current_game(), "wh2");
    assert_eq!(last_config(&recorder)["currentGame"], "wh2");
    assert_eq!(last_config(&recorder)["currentPreset"]["name"], "two");
    let on_disk = state.read(|inner| inner.last_accepted_config.clone()).unwrap();
    assert_eq!(on_disk.get("currentGame").and_then(Json::as_str), Some("wh3"), "change detection compares with the file");
    // A reload: the file still says wh3 here, and the argument is not used again.
    read(&state, &recorder).await;
    assert_eq!(last_config(&recorder)["currentGame"], "wh3");
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_launch_game_without_its_folder_keeps_the_saved_game_and_asks_for_it() {
    let (state, recorder, dir) = launch_state("launch-gone", "wh2");
    std::fs::remove_dir_all(dir.join("wh2")).unwrap();
    read(&state, &recorder).await;
    assert_eq!(state.current_game(), "wh3");
    assert_eq!(last_config(&recorder)["currentGame"], "wh3");
    assert_eq!(state.folders_of("wh2").get("gamePath").and_then(Json::as_str), Some(dir.join("wh2").to_string_lossy().as_ref()));
    let order: Vec<String> = recorder.0.lock().unwrap().iter().map(|event| event.1.clone()).filter(|name| name == "fromAppConfig" || name == "requestGameFolderPaths").collect();
    assert_eq!(order, ["fromAppConfig", "requestGameFolderPaths"]);
    let asked: serde_json::Value = serde_json::from_str(&windows(&recorder, "requestGameFolderPaths")[0]).unwrap();
    assert_eq!(asked["game"], "wh2");
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_first_run_tries_the_launch_game_first() {
    let (state, recorder, dir) = launch_state("launch-first-run", "wh2");
    std::fs::remove_file(dir.join("config.json")).unwrap();
    give_folders(&state, &dir);
    read(&state, &recorder).await;
    assert_eq!(state.current_game(), "wh2");
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_second_launchs_game_waits_for_the_page_and_the_latest_wins() {
    let (state, recorder, dir) = external_state("second-launch");
    let launch = |game: &str| state.request_game_from_launch(&["--game".to_owned(), game.to_owned()]);
    launch("wh2");
    launch("troy");
    state.request_game_from_launch(&[]);
    launch("nope");
    assert!(windows(&recorder, "requestShortcutGame").is_empty());
    state.set_game_requests_ready(true);
    assert_eq!(windows(&recorder, "requestShortcutGame"), [r#""troy""#]);
    launch("wh2");
    assert_eq!(windows(&recorder, "requestShortcutGame").len(), 2);
    // The page reloads.
    state.set_game_requests_ready(false);
    launch("attila");
    assert_eq!(windows(&recorder, "requestShortcutGame").len(), 2);
    state.set_game_requests_ready(true);
    assert_eq!(windows(&recorder, "requestShortcutGame").last().unwrap(), r#""attila""#);
    assert_eq!(state.current_game(), "wh3", "the backend never switches by itself");
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn the_viewer_table_options_default_load_clamped_and_reach_both_windows() {
    let (state, recorder, dir) = external_state("viewer-table");
    let options = |state: &Arc<AppState>| state.txn(|tx| super::state::viewer_table_options(tx));
    assert_eq!(
        options(&state),
        serde_json::json!({ "isViewerKeyColumnFirst": true, "isViewerKeyColumnPinned": true, "isViewerShowingNames": false, "viewerTableTextSize": 14 })
    );
    assert_eq!(windows(&recorder, "setViewerTableOptions").len(), 1, "the main window gets them when it says hello");

    give_folders(&state, &dir);
    let config = serde_json::json!({ "configVersion": 3, "currentGame": "wh3", "isViewerKeyColumnPinned": false, "isViewerShowingNames": true, "viewerTableTextSize": 40 });
    std::fs::write(dir.join("config.json"), config.to_string()).unwrap();
    let driver = Driver::new(state.clone(), recorder.clone(), |_, _| false);
    let reading = {
        let state = state.clone();
        tokio::spawn(async move { state.read_app_config().await })
    };
    driver.until("the read", |_| reading.is_finished()).await;
    assert_eq!(
        options(&state),
        serde_json::json!({ "isViewerKeyColumnFirst": true, "isViewerKeyColumnPinned": false, "isViewerShowingNames": true, "viewerTableTextSize": 18 })
    );

    let before = windows(&recorder, "setViewerTableOptions").len();
    let change = Json::parse(r#"{ "isViewerKeyColumnFirst": false, "isViewerShowingNames": false, "viewerTableTextSize": 3 }"#).unwrap();
    state.set_viewer_table_options(change.as_obj().unwrap());
    let sent: Vec<serde_json::Value> = windows(&recorder, "setViewerTableOptions")[before..]
        .iter()
        .map(|payload| serde_json::from_str(payload).unwrap())
        .collect();
    let expected = serde_json::json!({ "isViewerKeyColumnFirst": false, "isViewerKeyColumnPinned": false, "isViewerShowingNames": false, "viewerTableTextSize": 12 });
    assert_eq!(sent, [expected.clone(), expected], "to the main window and the viewer");
    std::fs::remove_dir_all(dir).unwrap();
}
