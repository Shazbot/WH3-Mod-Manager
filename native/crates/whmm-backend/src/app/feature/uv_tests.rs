//! The Unit Viewer and Visuals members against a fake backend (scripted answers for `unit_viewer_build` and the others) and
//! fake cache and index operations: the handle (key, quick then full build, sharing, model-gone retry), the sessions (cap,
//! mods kept, expired strings), the answers of every member, the game-switch resets and the Visuals id and pack lists.
//! These are the tests the TypeScript `unitViewer*` and `visualsSession*` adapter tests moved to.
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use super::capture::{Feature, FeatureCaptureArgs, ModArg};
use super::env::AppEnv;
use super::feature_tests::{set_game, world, Shared, World};
use super::inputs::{Fut, Ops};
use super::unit_viewer::{asset_pack_paths, handle_key, UnitViewer, EXPIRED};
use super::visuals::{mod_label, pack_lists, visuals_session_id, ExtractArgs, Visuals};
use crate::error::CommandError;
use crate::visuals_session::{open_helper_session, UnitViewerHelperSessionOpenArgs, UvHelperSessions};

struct FakeEnv {
    ops: Shared,
    calls: Mutex<Vec<(String, Value)>>,
    script: Mutex<HashMap<String, VecDeque<Result<String, CommandError>>>>,
    sessions: UvHelperSessions,
    /// Holds the full (not `cacheOnly`) builds until notified; `entered` says one is held.
    hold_full: Mutex<Option<Arc<tokio::sync::Notify>>>,
    entered: std::sync::atomic::AtomicBool,
}

impl FakeEnv {
    fn new(w: &World) -> Self {
        Self { ops: Shared(w.ops.clone()), calls: Mutex::default(), script: Mutex::default(), sessions: UvHelperSessions::default(), hold_full: Mutex::default(), entered: Default::default() }
    }

    /// The next answers of a command; the last one repeats.
    fn say(&self, name: &str, answers: Vec<Result<String, CommandError>>) {
        self.script.lock().unwrap().insert(name.to_owned(), answers.into());
    }

    fn calls_of(&self, name: &str) -> Vec<Value> {
        self.calls.lock().unwrap().iter().filter(|(called, _)| called == name).map(|(_, args)| args.clone()).collect()
    }
}

impl AppEnv for FakeEnv {
    fn ops(&self) -> &dyn Ops {
        &self.ops
    }

    fn call(&self, name: &'static str, args: Value) -> Fut<'_, Result<String, CommandError>> {
        self.calls.lock().unwrap().push((name.to_owned(), args));
        let answer = {
            let mut script = self.script.lock().unwrap();
            match script.get_mut(name) {
                Some(queue) if queue.len() > 1 => queue.pop_front(),
                Some(queue) => queue.front().cloned(),
                None => None,
            }
        };
        let hold = if name == "unit_viewer_build" && args_cache_only(&self.calls) { None } else if name == "unit_viewer_build" { self.hold_full.lock().unwrap().take() } else { None };
        Box::pin(async move {
            if let Some(gate) = hold {
                self.entered.store(true, std::sync::atomic::Ordering::SeqCst);
                gate.notified().await;
            }
            answer.unwrap_or_else(|| Err(CommandError::internal(format!("{name} was not scripted"))))
        })
    }

    fn open_uv_session(&self, open: UnitViewerHelperSessionOpenArgs, mods: Vec<ModArg>) -> Result<(), CommandError> {
        open_helper_session(&self.sessions, open, mods)
    }

    fn uv_session_mods(&self, session_id: &str) -> Option<Vec<ModArg>> {
        self.sessions.get(session_id).map(|session| session.enabled_mods.clone())
    }
}

/// Whether the call just recorded asked for a `cacheOnly` build.
fn args_cache_only(calls: &Mutex<Vec<(String, Value)>>) -> bool {
    calls.lock().unwrap().last().is_some_and(|(_, args)| args.get("cacheOnly") == Some(&json!(true)))
}

fn build_answer(ready: bool, signature: &str, generation: u32, degraded: bool) -> Result<String, CommandError> {
    Ok(json!({
        "signature": signature, "iconLoadPlan": [], "coreFromCache": false, "modelFromCache": ready && signature == "FROM-DISK",
        "ready": ready, "iconGeneration": generation, "degraded": degraded
    })
    .to_string())
}

fn gone(code: &str) -> Result<String, CommandError> {
    Err(CommandError::new(code, "The unit viewer data was rebuilt for other mods; build it again"))
}

fn a_mod(path: &str, load_order: f64, changed: f64) -> ModArg {
    ModArg { path: path.into(), name: Some(path.into()), human_name: None, load_order: Some(load_order), last_changed_local: Some(changed) }
}

fn parse(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|e| panic!("not JSON ({e}): {text}"))
}

// ---- key, asset pack paths -----------------------------------------------------------------------------------------

#[test]
fn the_handle_key_is_deterministic_and_changes_with_each_input_that_matters() {
    let w = world("uv-key");
    let capture_of = |w: &World, mods: Vec<ModArg>| w.state.capture_feature(&FeatureCaptureArgs { feature: Feature::UnitViewer, mods }).unwrap().unwrap();
    let mods = vec![a_mod("a.pack", 1.0, 5.0), a_mod("b.pack", 2.0, 6.0)];
    let key = handle_key(&capture_of(&w, mods.clone()));
    assert_eq!(key.len(), 64);
    assert_eq!(handle_key(&capture_of(&w, mods.clone())), key, "the same inputs give the same key");
    let differs = |other: Vec<ModArg>| assert_ne!(handle_key(&capture_of(&w, other)), key);
    differs(vec![a_mod("a.pack", 1.0, 5.0)]);
    differs(vec![a_mod("a2.pack", 1.0, 5.0), a_mod("b.pack", 2.0, 6.0)]);
    differs(vec![a_mod("a.pack", 9.0, 5.0), a_mod("b.pack", 2.0, 6.0)]);
    differs(vec![a_mod("a.pack", 1.0, 99.0), a_mod("b.pack", 2.0, 6.0)]);
    differs(vec![a_mod("b.pack", 2.0, 6.0), a_mod("a.pack", 1.0, 5.0)]);
    // The English option is not part of it (a changed option does not rebuild the model: its signature covers the loc identity).
    let data = w.data();
    set_game(&w.state, "wh3", &data, &["db.pack", "local_en.pack"], Some("en"), true);
    assert_eq!(handle_key(&capture_of(&w, mods.clone())), key);
    set_game(&w.state, "wh3", &data, &["db.pack", "local_en.pack"], Some("fr"), false);
    assert_ne!(handle_key(&capture_of(&w, mods.clone())), key, "the language is");
    set_game(&w.state, "wh3", &w.dir.join("other-data").to_string_lossy(), &["db.pack"], Some("en"), false);
    assert_ne!(handle_key(&capture_of(&w, mods)), key, "the data folder is");
}

#[test]
fn the_asset_pack_paths_are_the_vanilla_packs_without_audio_movies_terrain_and_tile_then_the_mods_reversed() {
    let names: Vec<String> = ["audio_x.pack", "data.pack", "movies.pack", "movies_2.pack", "terrain.pack", "tile.pack", "variants.pack"].map(String::from).to_vec();
    let mods = vec![a_mod("C:\\m\\first.pack", 1.0, 1.0), a_mod("C:\\m\\second.pack", 2.0, 1.0)];
    assert_eq!(
        asset_pack_paths("C:\\g\\data", &names, &mods),
        vec!["C:\\g\\data\\data.pack", "C:\\g\\data\\variants.pack", "C:\\m\\second.pack", "C:\\m\\first.pack"]
    );
}

// ---- the handle and the catalog ------------------------------------------------------------------------------------

#[tokio::test]
async fn a_catalog_builds_from_the_disk_model_first_then_fully_and_opens_a_session_with_its_mods() {
    let w = world("uv-catalog");
    let env = FakeEnv::new(&w);
    env.say("unit_viewer_build", vec![build_answer(false, "", 0, false), build_answer(true, "SIG", 7, false)]);
    env.say("unit_viewer_catalog", vec![Ok(r#"{"groups":[],"statIcons":{}}"#.into())]);
    let mods = vec![a_mod("a.pack", 1.0, 5.0), a_mod("b.pack", 2.0, 6.0)];
    let uv = UnitViewer { state: &w.state, env: &env };
    let text = uv.catalog(mods.clone()).await;
    let answer = parse(&text);
    assert_eq!(answer["success"], true);
    let session = answer["sessionId"].as_str().unwrap().to_owned();
    assert_eq!(session.len(), 36);
    assert!(text.starts_with(&format!(r#"{{"success":true,"sessionId":"{session}","groups":[]"#)), "{text}");
    // The quick build asks no index; the full one resolves it once; the helper session resolves it again, after the build.
    assert_eq!(w.ops.order(), ["loc", "db", "loc", "index", "open", "prefixes", "select", "index", "open"]);
    let builds = env.calls_of("unit_viewer_build");
    assert_eq!(builds.len(), 2);
    assert_eq!(builds[0]["cacheOnly"], true);
    assert_eq!(builds[0]["vanillaPackIndex"], Value::Null);
    assert!(builds[1].get("cacheOnly").is_none());
    for build in &builds {
        assert_eq!(build["game"], "wh3");
        // The mods go in the reverse of the sorted order; a mod without a field leaves it out.
        assert_eq!(build["mods"][0]["path"], "b.pack");
        assert_eq!(build["mods"][1]["path"], "a.pack");
        assert!(build["modelCachePath"].as_str().unwrap().ends_with("unit-viewer\\model-cache-wh3.bin"), "{build}");
        assert!(build["cachePath"].as_str().unwrap().ends_with("unit-viewer\\core-cache-wh3.bin"));
    }
    assert_eq!(env.calls_of("unit_viewer_catalog"), vec![json!({ "signature": "SIG", "iconGeneration": 7 })]);
    // The session remembers the mods; the asset packs are the vanilla ones then the mods reversed.
    let kept = env.uv_session_mods(&session).expect("the session is open");
    assert_eq!(kept, mods);
    assert_eq!(w.state.feature.unit_viewer.current().unwrap().handle.icon_generation, 7);
}

#[tokio::test]
async fn a_disk_model_hit_does_no_index_work_and_a_good_handle_answers_without_building() {
    let w = world("uv-hit");
    let env = FakeEnv::new(&w);
    env.say("unit_viewer_build", vec![build_answer(true, "FROM-DISK", 3, false)]);
    env.say("unit_viewer_parts", vec![Ok(r#"{"units":{}}"#.into())]);
    let uv = UnitViewer { state: &w.state, env: &env };
    let mods = vec![a_mod("a.pack", 1.0, 5.0)];
    assert_eq!(uv.parts(mods.clone()).await, r#"{"success":true,"units":{}}"#);
    assert_eq!(w.ops.order(), ["loc"], "a hit on the quick build asks for no index and no DB cache");
    assert_eq!(uv.parts(mods.clone()).await, r#"{"success":true,"units":{}}"#);
    assert_eq!(env.calls_of("unit_viewer_build").len(), 1, "a good handle is returned untouched");
    assert_eq!(w.ops.order(), ["loc"]);
    // Other mods are another key: they build again.
    uv.parts(vec![a_mod("a.pack", 1.0, 6.0)]).await;
    assert_eq!(env.calls_of("unit_viewer_build").len(), 2);
}

#[tokio::test]
async fn a_model_the_backend_lost_is_rebuilt_once_and_the_call_repeated() {
    let w = world("uv-gone");
    let env = FakeEnv::new(&w);
    env.say("unit_viewer_build", vec![build_answer(true, "S1", 1, false), build_answer(true, "S2", 2, false)]);
    env.say("unit_viewer_parts", vec![gone("UNIT_VIEWER_MODEL_STALE"), Ok(r#"{"units":{"u":1}}"#.into())]);
    let uv = UnitViewer { state: &w.state, env: &env };
    let text = uv.parts(vec![a_mod("a.pack", 1.0, 5.0)]).await;
    assert_eq!(text, r#"{"success":true,"units":{"u":1}}"#);
    assert_eq!(env.calls_of("unit_viewer_build").len(), 2, "rebuilt once");
    let signatures: Vec<Value> = env.calls_of("unit_viewer_parts").iter().map(|args| args["signature"].clone()).collect();
    assert_eq!(signatures, vec![json!("S1"), json!("S2")]);
    // Gone again after the rebuild: the failure is the answer (no third try).
    env.say("unit_viewer_build", vec![build_answer(true, "S3", 3, false)]);
    env.say("unit_viewer_parts", vec![gone("UNIT_VIEWER_MODEL_MISSING")]);
    let failed = parse(&uv.parts(vec![a_mod("a.pack", 1.0, 5.0)]).await);
    assert_eq!(failed["success"], false);
    assert!(failed["error"].as_str().unwrap().contains("rebuilt for other mods"));
    // Any other failure is not retried.
    let before = env.calls_of("unit_viewer_build").len();
    env.say("unit_viewer_parts", vec![Err(CommandError::internal("disk"))]);
    assert_eq!(parse(&uv.parts(vec![a_mod("a.pack", 1.0, 5.0)]).await)["error"], "disk");
    assert_eq!(env.calls_of("unit_viewer_build").len(), before);
}

#[tokio::test]
async fn only_warhammer_3_has_a_unit_viewer() {
    let w = world("uv-game");
    let env = FakeEnv::new(&w);
    let uv = UnitViewer { state: &w.state, env: &env };
    set_game(&w.state, "wh2", &w.data(), &["db.pack"], Some("en"), false);
    assert_eq!(parse(&uv.parts(vec![]).await), json!({ "success": false, "error": "Unit Viewer is available only for Warhammer 3" }));
    set_game(&w.state, "wh3", "", &["db.pack"], Some("en"), false);
    assert_eq!(parse(&uv.catalog(vec![]).await), json!({ "success": false, "error": "Warhammer 3 data folder is not configured" }));
    assert!(env.calls.lock().unwrap().is_empty());
}

// ---- the scenarios of the TypeScript `featureInputCaptureIpc` that belonged to the Unit Viewer --------------------------

#[tokio::test]
async fn a_capture_stays_one_games_state_while_the_game_is_switched_in_every_await() {
    let w = world("uv-capture");
    let env = FakeEnv::new(&w);
    env.say("unit_viewer_build", vec![build_answer(false, "", 0, false), build_answer(true, "S1", 1, false)]);
    env.say("unit_viewer_parts", vec![Ok("{}".into())]);
    // The app switches games in the first thing the build awaits (the quick prepare), after the capture was taken.
    let (state, dir) = (w.state.clone(), w.dir.clone());
    let switched = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = switched.clone();
    w.ops.on(move |_| {
        if !flag.swap(true, std::sync::atomic::Ordering::SeqCst) {
            set_game(&state, "rome2", &dir.join("other-data").to_string_lossy(), &["other.pack", "local_fr.pack"], Some("fr"), true);
        }
    });
    let uv = UnitViewer { state: &w.state, env: &env };
    assert_eq!(uv.parts(vec![a_mod("original.pack", 1.0, 1.0)]).await, r#"{"success":true}"#);
    assert!(switched.load(std::sync::atomic::Ordering::SeqCst));
    let builds = env.calls_of("unit_viewer_build");
    assert_eq!(builds.len(), 2);
    let all = serde_json::to_string(&builds).unwrap();
    assert!(!all.contains("other-data") && !all.contains("rome2") && !all.contains("\"fr\""), "game B leaked into a build: {all}");
    for build in &builds {
        assert_eq!(build["game"], "wh3");
        assert_eq!(build["language"], "en");
        assert!(build["dbPackPath"].as_str().unwrap().contains("data-a"));
    }
    assert_eq!(builds[1]["vanillaPackIndex"]["identity"]["game"], "wh3");
    // The DB cache reader belongs to the current game: game A is no longer current, so the packs are read instead.
    assert!(builds[1].get("vanillaDbCachePath").is_none());
}

#[tokio::test]
async fn a_call_waiting_in_the_queue_keeps_the_capture_it_took_when_it_was_made() {
    let w = world("uv-queue");
    let env = FakeEnv::new(&w);
    env.say("unit_viewer_build", vec![build_answer(false, "", 0, false), build_answer(true, "S1", 1, false), build_answer(false, "", 0, false), build_answer(true, "S2", 2, false)]);
    env.say("unit_viewer_parts", vec![Ok("{}".into())]);
    let gate = Arc::new(tokio::sync::Notify::new());
    *env.hold_full.lock().unwrap() = Some(gate.clone());
    let uv = UnitViewer { state: &w.state, env: &env };
    let (first, second, _) = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        tokio::join!(uv.parts(vec![a_mod("first.pack", 1.0, 1.0)]), uv.parts(vec![a_mod("second.pack", 2.0, 2.0)]), async {
            while !env.entered.load(std::sync::atomic::Ordering::SeqCst) {
                tokio::task::yield_now().await;
            }
            // The second call was made (and captured game A) while the first holds the queue; now the game changes.
            w.switch_to_b();
            for _ in 0..20 {
                tokio::task::yield_now().await;
            }
            gate.notify_one();
        })
    })
    .await
    .expect("the queued calls never finished");
    assert_eq!((first.as_str(), second.as_str()), (r#"{"success":true}"#, r#"{"success":true}"#));
    let builds = env.calls_of("unit_viewer_build");
    assert_eq!(builds.len(), 4);
    let all = serde_json::to_string(&builds).unwrap();
    assert!(!all.contains("other-data") && !all.contains("rome2"), "game B leaked into a build: {all}");
    let full: Vec<&Value> = builds.iter().filter(|build| build.get("cacheOnly").is_none()).collect();
    assert_eq!(full.len(), 2);
    assert_eq!(full[0]["mods"][0]["path"], "first.pack");
    assert_eq!(full[1]["mods"][0]["path"], "second.pack", "each build got its own call's mods");
    assert!(full.iter().all(|build| build["game"] == "wh3"));
}

#[tokio::test]
async fn a_degraded_handle_only_makes_the_cheap_check_and_is_rebuilt_once_a_new_number_confirms_it() {
    let w = world("uv-degraded");
    *w.ops.confirmation.lock().unwrap() = None;
    let env = FakeEnv::new(&w);
    env.say(
        "unit_viewer_build",
        vec![build_answer(false, "", 0, false), build_answer(true, "S1", 1, true), build_answer(false, "", 0, false), build_answer(true, "S2", 2, false)],
    );
    env.say("unit_viewer_parts", vec![Ok("{}".into())]);
    let uv = UnitViewer { state: &w.state, env: &env };
    let mods = vec![a_mod("original.pack", 1.0, 1.0)];
    let full_builds = || env.calls_of("unit_viewer_build").iter().filter(|build| build.get("cacheOnly").is_none()).count();
    uv.parts(mods.clone()).await;
    assert_eq!(full_builds(), 1);
    assert!(w.state.feature.unit_viewer.current().unwrap().handle.degraded.degraded);
    // Not confirmed now: nothing to rebuild for, so the call reuses the handle after the check (stats only, no prepare).
    let before = w.ops.order().len();
    uv.parts(mods.clone()).await;
    assert_eq!(w.ops.order().len(), before, "no cache or index work for a reuse");
    assert_eq!(full_builds(), 1);
    // Another build confirms the index with a number this handle's build did not have.
    *w.ops.confirmation.lock().unwrap() = Some(5);
    let request = w.state.capture_index_request().unwrap();
    assert!(w.state.resolve_index(&w.ops_shared(), &request, true).await.confirmation.is_some());
    uv.parts(mods.clone()).await;
    assert_eq!(full_builds(), 2, "rebuilt once");
    uv.parts(mods).await;
    assert_eq!(full_builds(), 2);
    assert!(!w.state.feature.unit_viewer.current().unwrap().handle.degraded.degraded);
}

// ---- sessions ------------------------------------------------------------------------------------------------------

#[test]
fn two_unit_viewer_sessions_are_kept_with_their_mods_and_the_oldest_goes() {
    let sessions = UvHelperSessions::default();
    let open = |id: &str, path: &str| {
        let args = UnitViewerHelperSessionOpenArgs {
            session_id: id.into(),
            game: "wh3".into(),
            asset_pack_paths: vec![],
            vanilla_pack_names: vec![],
            data_folder: String::new(),
            vanilla_pack_index: None,
        };
        open_helper_session(&sessions, args, vec![a_mod(path, 1.0, 1.0)]).unwrap();
    };
    open("one", "1.pack");
    open("two", "2.pack");
    open("three", "3.pack");
    assert_eq!(sessions.ids(), ["two", "three"]);
    assert!(sessions.get("one").is_none(), "an evicted session has expired");
    assert_eq!(sessions.get("two").unwrap().enabled_mods[0].path, "2.pack");
}

#[tokio::test]
async fn details_rebuild_a_lost_model_from_the_session_mods_and_hand_out_session_urls() {
    let w = world("uv-details");
    w.state.txn(|tx| tx.inner.facts.as_mut().unwrap().asset_url_base = "http://whmm.localhost/".into());
    let env = FakeEnv::new(&w);
    env.say("unit_viewer_build", vec![build_answer(true, "S1", 1, false)]);
    env.say("unit_viewer_catalog", vec![Ok("{}".into())]);
    let uv = UnitViewer { state: &w.state, env: &env };
    let mods = vec![a_mod("a.pack", 1.0, 5.0)];
    let session = parse(&uv.catalog(mods.clone()).await)["sessionId"].as_str().unwrap().to_owned();
    // The backend lost the model: the first details call says so, the repeat works.
    env.say("unit_viewer_details", vec![gone("UNIT_VIEWER_MODEL_MISSING"), Ok(r#"{"unit":{"zeta":1,"alpha":[1,2]},"iconPaths":["ui\\a.png","ui\\b.png","ui\\gone.png"]}"#.into())]);
    env.say("unit_viewer_assets_resolve", vec![Ok(r#"{"resolved":["ui\\a.png","ui\\b.png"],"expired":false}"#.into())]);
    let text = uv.details(&session, "u1").await;
    assert_eq!(
        text,
        format!(
            r#"{{"success":true,"unit":{{"zeta":1,"alpha":[1,2]}},"icons":{{"ui\\a.png":"http://whmm.localhost/unit-asset/{session}/ui%5Ca.png","ui\\b.png":"http://whmm.localhost/unit-asset/{session}/ui%5Cb.png"}}}}"#
        ),
        "the unit text is spliced untouched (key order kept) and the icons keep the resolve order"
    );
    assert_eq!(env.calls_of("unit_viewer_build").len(), 2, "rebuilt from the mods the catalog was built for");
    assert_eq!(env.calls_of("unit_viewer_build")[1]["mods"][0]["path"], "a.pack");
    assert_eq!(env.calls_of("unit_viewer_assets_resolve")[0]["warm"], false);
    // An unknown unit, an unknown session and a session that expired while resolving.
    env.say("unit_viewer_details", vec![Ok("null".into())]);
    assert_eq!(parse(&uv.details(&session, "nope").await), json!({ "success": false, "error": "Unit nope was not found" }));
    assert_eq!(parse(&uv.details("unknown", "u1").await), json!({ "success": false, "error": EXPIRED }));
    env.say("unit_viewer_details", vec![Ok(r#"{"unit":{},"iconPaths":[]}"#.into())]);
    env.say("unit_viewer_assets_resolve", vec![Ok(r#"{"resolved":[],"expired":true}"#.into())]);
    assert_eq!(parse(&uv.details(&session, "u1").await), json!({ "success": false, "error": EXPIRED }));
}

#[tokio::test]
async fn details_urls_follow_the_asset_url_base_of_the_shell() {
    let w = world("uv-base");
    let electron = w.state.asset_url_base();
    let tauri = "http://whmm.localhost";
    assert_eq!(whmm_features::asset_url::unit_asset_url_with(&electron, "session", "unit\\icon.png"), "whmm://unit-asset/session/unit%5Cicon.png");
    assert_eq!(whmm_features::asset_url::unit_asset_url_with(tauri, "session", "unit\\icon.png"), "http://whmm.localhost/unit-asset/session/unit%5Cicon.png");
    assert_eq!(w.state.asset_url_base(), "");
}

#[tokio::test]
async fn prewarm_dedupes_and_answers_the_expired_strings() {
    let w = world("uv-prewarm");
    let env = FakeEnv::new(&w);
    let uv = UnitViewer { state: &w.state, env: &env };
    assert_eq!(parse(&uv.prewarm("unknown", vec!["a".into()]).await), json!({ "success": false, "error": EXPIRED }));
    env.say("unit_viewer_build", vec![build_answer(true, "S1", 1, false)]);
    env.say("unit_viewer_catalog", vec![Ok("{}".into())]);
    let session = parse(&uv.catalog(vec![a_mod("a.pack", 1.0, 5.0)]).await)["sessionId"].as_str().unwrap().to_owned();
    env.say("unit_viewer_assets_resolve", vec![Ok(r#"{"resolved":["a","b"],"expired":false}"#.into())]);
    assert_eq!(uv.prewarm(&session, vec!["a".into(), "b".into(), "a".into()]).await, r#"{"success":true,"resolved":["a","b"]}"#);
    let asked = env.calls_of("unit_viewer_assets_resolve");
    assert_eq!(asked[0], json!({ "sessionId": session, "paths": ["a", "b"], "warm": true }));
    env.say("unit_viewer_assets_resolve", vec![Ok(r#"{"resolved":[],"expired":true}"#.into())]);
    assert_eq!(parse(&uv.prewarm(&session, vec!["a".into()]).await)["error"], EXPIRED);
    env.say("unit_viewer_assets_resolve", vec![Err(CommandError::internal("pack gone"))]);
    assert_eq!(parse(&uv.prewarm(&session, vec!["a".into()]).await)["error"], "pack gone");
}

#[tokio::test]
async fn the_helpers_forward_the_backend_and_keep_the_handlers_fallbacks() {
    let w = world("uv-helpers");
    let env = FakeEnv::new(&w);
    let uv = UnitViewer { state: &w.state, env: &env };
    env.say("unit_viewer_bin_clips", vec![Ok(r#"{"success":true,"clips":["a"],"standingClip":"a","fragmentPath":"f"}"#.into())]);
    assert_eq!(uv.bin_clips("s", "table", json!("ground")).await, r#"{"success":true,"clips":["a"],"standingClip":"a","fragmentPath":"f"}"#);
    assert_eq!(env.calls_of("unit_viewer_bin_clips")[0], json!({ "sessionId": "s", "tableName": "table", "profile": "ground" }));
    env.say("unit_viewer_bin_clips", vec![Ok(r#"{"success":false,"error":""}"#.into())]);
    assert_eq!(parse(&uv.bin_clips("s", "table", json!("ground")).await)["error"], "Failed to read animation table");
    env.say("unit_viewer_skeleton_anim", vec![Ok(r#"{"success":false,"error":"Unit Viewer session expired"}"#.into())]);
    assert_eq!(parse(&uv.skeleton_anim("s", "x.anim").await)["error"], EXPIRED);
    env.say("unit_viewer_skeleton_anim", vec![Err(CommandError::internal("bad"))]);
    assert_eq!(parse(&uv.skeleton_anim("s", "x.anim").await)["error"], "bad");
    env.say("unit_viewer_vmd_catalog", vec![Ok(r#"{"success":true,"catalog":{}}"#.into())]);
    assert_eq!(uv.vmd_catalog("s", "p").await, r#"{"success":true,"catalog":{}}"#);
    env.say("unit_viewer_vmd_catalog", vec![Ok(r#"{"success":false}"#.into())]);
    assert_eq!(parse(&uv.vmd_catalog("s", "p").await)["error"], "Failed to resolve unit appearances");
}

// ---- Visuals -------------------------------------------------------------------------------------------------------

#[test]
fn the_visuals_session_id_is_stable_for_the_same_mod_set_and_differs_with_every_input() {
    let paths = |list: &[&str]| list.iter().map(|path| (*path).to_owned()).collect::<Vec<_>>();
    let id = visuals_session_id("wh3", "en", &paths(&["b.pack", "a.pack"]));
    assert!(id.starts_with("visuals_") && id.len() == 8 + 64, "{id}");
    assert_eq!(id, visuals_session_id("wh3", "en", &paths(&["a.pack", "b.pack"])), "the order of the mods does not matter");
    for other in [
        visuals_session_id("wh2", "en", &paths(&["a.pack", "b.pack"])),
        visuals_session_id("wh3", "fr", &paths(&["a.pack", "b.pack"])),
        visuals_session_id("wh3", "en", &paths(&["a.pack"])),
    ] {
        assert_ne!(other, id);
    }
    // JavaScript sorts by UTF-16 code unit: an astral character sorts before U+FF61, unlike its UTF-8 bytes.
    let astral = "\u{1F600}.pack";
    let halfwidth = "\u{FF61}.pack";
    assert_eq!(visuals_session_id("wh3", "en", &paths(&[halfwidth, astral])), visuals_session_id("wh3", "en", &paths(&[astral, halfwidth])));
    let canonical = json!({ "enabledModPaths": [astral, halfwidth], "game": "wh3", "language": "en" }).to_string();
    assert_eq!(id_of(&canonical), visuals_session_id("wh3", "en", &paths(&[halfwidth, astral])));
}

fn id_of(canonical: &str) -> String {
    format!("visuals_{}", whmm_core::sha256::sha256_hex(canonical.as_bytes()))
}

#[test]
fn a_mods_label_is_its_trimmed_human_name_or_its_file_name_without_pack() {
    let mod_with = |path: &str, human: Option<&str>| ModArg { path: path.into(), name: None, human_name: human.map(String::from), load_order: None, last_changed_local: None };
    assert_eq!(mod_label(&mod_with("C:\\m\\a.pack", Some("  Nice Mod  "))), "Nice Mod");
    assert_eq!(mod_label(&mod_with("C:\\m\\a.pack", Some("   "))), "a");
    assert_eq!(mod_label(&mod_with("C:\\m\\Big.PACK", None)), "Big");
    assert_eq!(mod_label(&mod_with("C:\\m\\readme", None)), "readme");
}

#[test]
fn the_visuals_pack_lists_are_the_existing_variants_in_collator_order_then_data_pack() {
    let names: Vec<String> = ["data.pack", "variants2.pack", "Variants.pack", "variants_b.pack", "other.pack"].map(String::from).to_vec();
    let exists = |path: &str| !path.ends_with("variants_b.pack");
    let (vanilla, mods) = pack_lists("C:\\d", &names, &[a_mod("m1.pack", 1.0, 1.0), a_mod("m2.pack", 2.0, 1.0)], exists);
    assert_eq!(vanilla, ["C:\\d\\Variants.pack", "C:\\d\\variants2.pack", "C:\\d\\data.pack"]);
    assert_eq!(mods, ["m1.pack", "m2.pack"]);
    let (vanilla, _) = pack_lists("C:\\d", &names, &[], |_| false);
    assert!(vanilla.is_empty());
}

#[tokio::test]
async fn the_units_data_errors_are_the_handlers_texts() {
    let w = world("vis-errors");
    let env = FakeEnv::new(&w);
    let visuals = Visuals { state: &w.state, env: &env };
    set_game(&w.state, "wh3", "", &["db.pack"], Some("en"), false);
    assert_eq!(parse(&visuals.units_data(vec![]).await), json!({ "success": false, "error": "Data folder is not configured for the current game" }));
    set_game(&w.state, "wh3", &w.data(), &["db.pack"], Some("en"), false);
    // No localisation pack in the manifest: the loc cache cannot be built.
    *w.ops.loc_path.lock().unwrap() = false;
    assert_eq!(
        parse(&visuals.units_data(vec![]).await),
        json!({ "success": false, "error": "The vanilla localisation cache could not be built for the visuals tab" })
    );
    assert!(env.calls.lock().unwrap().is_empty(), "nothing is asked of the backend");
}

#[tokio::test]
async fn the_units_data_builds_the_list_from_the_caches_and_opens_the_session_with_prefill() {
    let w = world("vis-units");
    let env = FakeEnv::new(&w);
    env.say("visuals_units", vec![Ok(r#"{"units":[{"unitKey":"u"}]}"#.into())]);
    env.say("visuals_session_open", vec![Ok(r#"{"success":true,"prefilled":false}"#.into())]);
    let visuals = Visuals { state: &w.state, env: &env };
    let mods = vec![
        ModArg { path: "C:\\m\\one.pack".into(), name: None, human_name: Some(" One ".into()), load_order: None, last_changed_local: None },
        a_mod("C:\\m\\two.pack", 2.0, 1.0),
    ];
    let text = visuals.units_data(mods).await;
    let session = visuals_session_id("wh3", "en", &["C:\\m\\one.pack".to_owned(), "C:\\m\\two.pack".to_owned()]);
    assert_eq!(text, format!(r#"{{"success":true,"sessionId":"{session}","units":[{{"unitKey":"u"}}]}}"#));
    let units = &env.calls_of("visuals_units")[0];
    assert_eq!(units["game"], "wh3");
    assert_eq!(units["mods"], json!([{ "path": "C:\\m\\one.pack", "label": "One" }, { "path": "C:\\m\\two.pack", "label": "two" }]));
    assert!(units["cachePath"].as_str().unwrap().ends_with("visuals\\units-cache-wh3.bin"));
    assert!(units["vanillaDbCachePath"].as_str().unwrap().ends_with("vanilla-db-cache-wh3.bin"));
    assert!(units["vanillaLocCachePath"].as_str().unwrap().ends_with("vanilla-loc-cache-wh3.bin"));
    assert!(units["dbPackPath"].as_str().unwrap().ends_with("data-a\\db.pack"));
    let open = &env.calls_of("visuals_session_open")[0];
    assert_eq!(open["sessionId"], json!(session));
    assert_eq!(open["prefill"], true);
    assert_eq!(open["modPackPaths"], json!(["C:\\m\\one.pack", "C:\\m\\two.pack"]));
    assert!(open["cachePath"].as_str().unwrap().ends_with("visuals\\files-cache-wh3.bin"));
}

#[tokio::test]
async fn search_forwards_a_success_logs_the_diagnostics_once_per_session_and_a_reset_forgets_them() {
    let w = world("vis-search");
    let env = FakeEnv::new(&w);
    env.say("visuals_search", vec![Ok(r#"{"success":true,"total":0,"results":[]}"#.into())]);
    env.say("visuals_session_diagnostics", vec![Ok(r#"{"success":true,"diagnostics":["skipped x"]}"#.into())]);
    let visuals = Visuals { state: &w.state, env: &env };
    assert_eq!(visuals.search("s", "q", None, None).await, r#"{"success":true,"total":0,"results":[]}"#);
    assert_eq!(env.calls_of("visuals_search")[0], json!({ "sessionId": "s", "query": "q", "offset": 0, "limit": 1000 }));
    // What the renderer sent goes through as it came (numeric strings and nulls included).
    visuals.search("s", "q", Some(json!("5")), Some(Value::Null)).await;
    assert_eq!(env.calls_of("visuals_search")[1], json!({ "sessionId": "s", "query": "q", "offset": "5", "limit": null }));
    assert_eq!(env.calls_of("visuals_session_diagnostics").len(), 1, "once per session");
    w.state.feature.reset_sessions();
    visuals.search("s", "q", None, None).await;
    assert_eq!(env.calls_of("visuals_session_diagnostics").len(), 2, "a game switch that reset the sessions asks again");
    env.say("visuals_search", vec![Ok(r#"{"success":false,"error":"Visuals session expired or missing"}"#.into())]);
    assert_eq!(parse(&visuals.search("other", "", None, None).await), json!({ "success": false, "error": "Visuals session expired or missing" }));
    assert_eq!(env.calls_of("visuals_session_diagnostics").len(), 2, "a failure logs nothing");
    env.say("visuals_search", vec![Err(CommandError::internal("pack unreadable"))]);
    assert_eq!(parse(&visuals.search("s", "", None, None).await)["error"], "pack unreadable");
}

#[tokio::test]
async fn read_vmd_extract_and_the_catalog_keep_the_handlers_shapes_and_defaults() {
    let w = world("vis-others");
    let env = FakeEnv::new(&w);
    let visuals = Visuals { state: &w.state, env: &env };
    env.say("visuals_read_vmd", vec![Ok(r#"{"success":true,"text":"<x/>","resolved":{"packPath":"p","fileName":"f"}}"#.into())]);
    assert_eq!(visuals.read_vmd("s", "f").await, r#"{"success":true,"text":"<x/>","resolved":{"packPath":"p","fileName":"f"}}"#);
    env.say("visuals_read_vmd", vec![Ok(r#"{"success":false}"#.into())]);
    assert_eq!(parse(&visuals.read_vmd("s", "f").await)["error"], "Failed to read variantmeshdefinition");
    env.say("visuals_vmd_catalog", vec![Ok(r#"{"success":false}"#.into())]);
    assert_eq!(parse(&visuals.vmd_catalog("s", "p").await)["error"], "Failed to resolve Visuals appearances");
    env.say("visuals_extract", vec![Ok(r#"{"success":true,"writtenCount":2,"skipped":[{"name":"a","reason":"b"}]}"#.into())]);
    let args = ExtractArgs {
        session_id: "s".into(),
        output_directory: Some("C:\\out".into()),
        file_paths: Some(json!(["a"])),
        preserve_folders: None,
        preferred_pack_path: None,
        exclude_common_textures: None,
        recursive: None,
    };
    assert_eq!(visuals.extract(args.clone()).await, r#"{"success":true,"writtenCount":2,"skipped":[{"name":"a","reason":"b"}]}"#);
    let sent = &env.calls_of("visuals_extract")[0];
    assert_eq!((&sent["preserveFolders"], &sent["excludeCommonTextures"], &sent["recursive"]), (&json!(true), &json!(false), &json!(false)));
    env.say("visuals_extract", vec![Ok(r#"{"success":false,"error":"No output directory selected"}"#.into())]);
    assert_eq!(visuals.extract(args.clone()).await, r#"{"success":false,"writtenCount":0,"skipped":[],"error":"No output directory selected"}"#);
    env.say("visuals_extract", vec![Err(CommandError::internal("boom"))]);
    assert_eq!(visuals.extract(args).await, r#"{"success":false,"writtenCount":0,"skipped":[],"error":"boom"}"#);
    env.say("asset_editor_open", vec![Ok(r#"{"success":true,"resolved":{"packPath":"p","fileName":"f"}}"#.into())]);
    assert_eq!(visuals.open_in_asset_editor("s", "f", "new", None).await, r#"{"success":true,"resolved":{"packPath":"p","fileName":"f"}}"#);
}

// ---- resets --------------------------------------------------------------------------------------------------------

#[tokio::test]
async fn closing_the_handles_drops_the_unit_viewer_handle_and_the_icons() {
    let w = world("uv-close");
    let env = FakeEnv::new(&w);
    env.say("unit_viewer_build", vec![build_answer(true, "S1", 1, false)]);
    env.say("unit_viewer_parts", vec![Ok("{}".into())]);
    let uv = UnitViewer { state: &w.state, env: &env };
    uv.parts(vec![a_mod("a.pack", 1.0, 5.0)]).await;
    w.state.feature.icons.register([("ui\\a.png".to_owned(), vec![1, 2, 3], "image/png".to_owned())]);
    assert!(w.state.feature.unit_viewer.current().is_some());
    assert!(w.state.feature.icons.get("ui\\a.png").is_some());
    let generation = w.state.feature.icons.generation();
    w.state.feature.close_handles();
    assert!(w.state.feature.unit_viewer.current().is_none(), "the handle goes on every game switch, like Buildings and Ancillaries");
    assert!(w.state.feature.icons.get("ui\\a.png").is_none(), "every registered icon belongs to the game being left");
    assert!(w.state.feature.icons.generation() > generation);
    // The next call builds again.
    uv.parts(vec![a_mod("a.pack", 1.0, 5.0)]).await;
    assert_eq!(env.calls_of("unit_viewer_build").len(), 2);
}

#[test]
fn a_members_wire_text_is_its_json_text_itself_not_a_string_holding_it() {
    let text = r#"{"success":true,"units":[{"name":"q\"x\\y","é":1}]}"#;
    assert_eq!(serde_json::to_string(&super::commands::JsonText(text.to_owned())).unwrap(), text);
    assert!(serde_json::to_string(&super::commands::JsonText("{not json".to_owned())).is_err());
}
