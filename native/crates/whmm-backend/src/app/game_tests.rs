//! Flow tests of the game switch and the config read with the hooks answered by a test driver (the Electron TypeScript's role).
use std::sync::{Arc, Mutex};
use std::time::Duration;

use whmm_core::json::Json;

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
}

impl Driver {
    fn new(state: Arc<AppState>, recorder: Arc<Recorder>, hold: impl Fn(&str, &serde_json::Value) -> bool + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self { state, recorder, seen: Mutex::new(0), held: Mutex::new(Vec::new()), log: Mutex::new(Vec::new()), hold: Box::new(hold) })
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
                    self.state.hooks.done(id);
                }
            }
        }
        *seen = events.len();
    }

    fn release(&self, kind: &str) {
        let mut held = self.held.lock().unwrap();
        let (release, keep): (Vec<_>, Vec<_>) = held.drain(..).partition(|(_, held_kind, _)| held_kind == kind);
        *held = keep;
        for (id, _, _) in release {
            self.state.hooks.done(id);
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
    let mut facts = facts(&dir);
    facts.external_hooks = true;
    state.init_with(facts, true, true).unwrap();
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
    assert_eq!(driver.kinds(), ["closeHandles", "resetSessions", "gameActivating", "scan"]);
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
async fn the_newest_switch_wins_when_an_older_scan_finishes_late() {
    let (state, recorder, dir) = external_state("race-scan");
    give_folders(&state, &dir);
    let driver = Driver::new(state.clone(), recorder.clone(), |kind, payload| kind == "scan" && payload["game"] == "wh2");
    let first = {
        let state = state.clone();
        tokio::spawn(async move { state.switch_to_game("wh2").await })
    };
    driver.until("the first scan to be requested", |d| d.kinds().contains(&"scan".to_owned())).await;
    let second = {
        let state = state.clone();
        tokio::spawn(async move { state.switch_to_game("wh3").await })
    };
    driver.until("the second switch", |_| second.is_finished()).await;
    assert_eq!(state.current_game(), "wh3");
    assert!(!first.is_finished(), "the first switch still waits for its scan");
    driver.release("scan");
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
    let scans: Vec<_> = driver.log.lock().unwrap().iter().filter(|(kind, _)| kind == "scan").map(|(_, payload)| payload["game"].clone()).collect();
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
    driver.until("the scan hook", |d| d.kinds().contains(&"scan".to_owned())).await;
    driver.until("every hook", |d| d.kinds().len() >= 5).await;
    let kinds = driver.kinds();
    assert_eq!(kinds[0], "configRead", "{kinds:?}");
    for expected in ["gameActivating", "afterConfigRead", "scan"] {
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
