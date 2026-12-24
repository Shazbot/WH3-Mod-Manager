// Frozen fixtures: the Vitest writers of the recorded TypeScript answers under `test/` were removed with Electron
// (tag `last-electron`). Do not edit a golden to make a test pass.
//! The feature inputs layer against a fake set of cache and index operations: capture reads once, prepare runs in the
//! documented order, `cache_only` does no index work, a game switch at any await changes none of a build's arguments,
//! confirmations are trusted only while their file and request are what was confirmed, and the cache generation moves.
//! These are the tests the TypeScript `featureInputCaptureIpc` scenarios moved to (their seams were TypeScript modules
//! that no longer decide anything).
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use whmm_core::json::Json;

use super::capture::{Feature, FeatureCapture, FeatureCaptureArgs, IndexRequest, ModArg};
use super::confirm::{compute_vanilla_pack_paths, stamp_of};
use super::inputs::{Fut, Ops};
use crate::app::state::test_support::{facts, state, temp_dir, Recorder};
use crate::app::state::AppState;
use crate::backend::CancelToken;
use crate::error::CommandError;
use crate::index_test_support::bump_mtime;
use crate::vanilla_cache::{VanillaDbCacheEnsureArgs, VanillaDbCacheEnsureResult, VanillaDbCacheEnsureStatus};
use crate::vanilla_loc_store::{
    LocFileOrder, VanillaLocCacheEnsureArgs, VanillaLocCacheEnsureResult, VanillaLocCacheEnsureStatus,
};
use crate::vanilla_pack_cache::{PackIndexIdentityArgs, VanillaPackIndexEnsureArgs, VanillaPackIndexEnsureResult};

type Hook = Box<dyn Fn(&str) + Send + Sync>;

/// Everything the fake operations were asked, in order.
#[derive(Default)]
struct Calls {
    order: Vec<String>,
    db: Vec<VanillaDbCacheEnsureArgs>,
    /// `(game, pack paths, data folder)`.
    loc: Vec<(String, Vec<String>, String)>,
    ensure: Vec<VanillaPackIndexEnsureArgs>,
    select: Vec<(String, Vec<String>, Vec<String>)>,
}

pub(super) struct FakeOps {
    calls: Mutex<Calls>,
    /// Called as an operation starts, with its name: where a test changes the world.
    hook: Mutex<Option<Hook>>,
    user_data: PathBuf,
    /// `None`: the index file is not confirmed.
    pub(super) confirmation: Mutex<Option<u64>>,
    index_error: Mutex<bool>,
    /// `true`: the vanilla DB cache cannot be made (a full prepare fails).
    pub(super) db_error: Mutex<bool>,
    open_ready: Mutex<bool>,
    ensures: AtomicUsize,
    /// `false`: the loc cache cannot be built (`Failed`, no path).
    pub(super) loc_path: Mutex<bool>,
}

impl FakeOps {
    pub(super) fn new(user_data: &Path) -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::default(),
            hook: Mutex::default(),
            user_data: user_data.to_path_buf(),
            confirmation: Mutex::new(Some(1)),
            index_error: Mutex::new(false),
            db_error: Mutex::new(false),
            open_ready: Mutex::new(true),
            ensures: AtomicUsize::new(0),
            loc_path: Mutex::new(true),
        })
    }

    fn enter(&self, name: &str) {
        self.calls.lock().unwrap().order.push(name.to_owned());
        if let Some(hook) = self.hook.lock().unwrap().as_ref() {
            hook(name);
        }
    }

    pub(super) fn on(&self, hook: impl Fn(&str) + Send + Sync + 'static) {
        *self.hook.lock().unwrap() = Some(Box::new(hook));
    }

    pub(super) fn order(&self) -> Vec<String> {
        self.calls.lock().unwrap().order.clone()
    }

    pub(super) fn index_path(&self, game: &str) -> String {
        self.user_data.join(format!("vanilla-pack-index-{game}.bin")).to_string_lossy().into_owned()
    }
}

/// Newtype so `Ops` can be implemented for a shared fake.
pub(super) struct Shared(pub(super) Arc<FakeOps>);

impl Ops for Shared {
    fn db_cache(&self, args: VanillaDbCacheEnsureArgs) -> Fut<'_, Result<VanillaDbCacheEnsureResult, CommandError>> {
        Box::pin(async move {
            self.0.enter("db");
            if *self.0.db_error.lock().unwrap() {
                return Err(CommandError::internal("db cache failed"));
            }
            let path = self.0.user_data.join(format!("vanilla-db-cache-{}.bin", args.game)).to_string_lossy().into_owned();
            self.0.calls.lock().unwrap().db.push(args);
            Ok(VanillaDbCacheEnsureResult { status: VanillaDbCacheEnsureStatus::Opened, path: Some(path), identity: None, detail: None })
        })
    }

    fn loc_cache(&self, args: VanillaLocCacheEnsureArgs) -> Fut<'_, Result<VanillaLocCacheEnsureResult, CommandError>> {
        Box::pin(async move {
            self.0.enter("loc");
            let path = self.0.user_data.join(format!("vanilla-loc-cache-{}.bin", args.game)).to_string_lossy().into_owned();
            self.0.calls.lock().unwrap().loc.push((args.game.clone(), args.pack_paths.clone().unwrap_or_default(), args.data_folder.clone()));
            assert_eq!(args.order, LocFileOrder::Gui);
            if !*self.0.loc_path.lock().unwrap() {
                return Ok(VanillaLocCacheEnsureResult { status: VanillaLocCacheEnsureStatus::Failed, path: None, identity: None, order_fingerprint: None, detail: None });
            }
            Ok(VanillaLocCacheEnsureResult {
                status: VanillaLocCacheEnsureStatus::Opened,
                path: Some(path),
                identity: Some("mock".into()),
                order_fingerprint: Some("mock".into()),
                detail: None,
            })
        })
    }

    fn index_ensure(&self, args: VanillaPackIndexEnsureArgs) -> Fut<'_, Result<VanillaPackIndexEnsureResult, CommandError>> {
        Box::pin(async move {
            self.0.enter("index");
            self.0.ensures.fetch_add(1, Ordering::SeqCst);
            self.0.calls.lock().unwrap().ensure.push(args.clone());
            if *self.0.index_error.lock().unwrap() {
                return Err(CommandError::internal("ensure failed"));
            }
            let existing = compute_vanilla_pack_paths(&args.data_folder, &args.pack_names);
            let manifest = stamp_of(&Path::new(&args.data_folder).join("manifest.txt").to_string_lossy()).expect("a manifest");
            let identity = PackIndexIdentityArgs {
                game: args.game.clone(),
                data_folder: args.data_folder.clone(),
                manifest_size: manifest.size as f64,
                manifest_mtime_ms: manifest.mtime_ms,
                pack_count: existing.len() as f64,
            };
            let confirmation = *self.0.confirmation.lock().unwrap();
            let path = self.0.index_path(&args.game);
            if confirmation.is_some() && !Path::new(&path).exists() {
                std::fs::write(&path, b"mock WVPI").unwrap();
            }
            Ok(VanillaPackIndexEnsureResult { identity: Some(identity), path: confirmation.map(|_| path), confirmation })
        })
    }

    fn index_open(&self, _path: &str, _identity: &PackIndexIdentityArgs) -> Fut<'_, Result<bool, CommandError>> {
        Box::pin(async move {
            self.0.enter("open");
            Ok(*self.0.open_ready.lock().unwrap())
        })
    }

    fn select_tables(&self, path: &str, prefixes: Vec<String>, pack_paths: Vec<String>) -> Fut<'_, Result<Vec<String>, CommandError>> {
        let path = path.to_owned();
        Box::pin(async move {
            self.0.enter("select");
            self.0.calls.lock().unwrap().select.push((path, prefixes, pack_paths.clone()));
            // The index "knows" only the first pack holds the tables.
            Ok(pack_paths.into_iter().take(1).collect())
        })
    }

    fn table_prefixes(&self, capture: &FeatureCapture) -> Fut<'_, Vec<String>> {
        let feature = capture.feature;
        Box::pin(async move {
            self.0.enter("prefixes");
            super::tables::path_prefixes(&feature.tables()[..2], None)
        })
    }
}

pub(super) struct World {
    pub(super) state: Arc<AppState>,
    pub(super) dir: PathBuf,
    pub(super) ops: Arc<FakeOps>,
    pub(super) recorder: Arc<Recorder>,
}

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

pub(super) fn set_game(state: &AppState, game: &str, data_folder: &str, names: &[&str], language: Option<&str>, english: bool) {
    state.txn(|tx| {
        let mut all = tx.get("gamesToGameFolderPaths").and_then(Json::as_obj).cloned().unwrap();
        let mut paths = all.get(game).and_then(Json::as_obj).cloned().unwrap();
        paths.insert("dataFolder", data_folder.into());
        all.insert(game, Json::Obj(paths));
        tx.set("gamesToGameFolderPaths", Json::Obj(all));
        tx.set("currentGame", game.into());
        tx.set("currentLanguage", language.map_or(Json::Null, Json::from));
        tx.set_bool("isUsingEnglishLocalizations", english);
        tx.inner.all_vanilla_pack_names = names.iter().map(|name| (*name).to_owned()).collect();
    });
}

/// Game A (`wh3`, a data folder with a manifest and two packs, English) is current.
pub(super) fn world(tag: &str) -> World {
    let dir = temp_dir(tag);
    let recorder = Arc::new(Recorder::default());
    let state = Arc::new(AppState::new(recorder.clone()));
    state.init_with(facts(&dir), true, true).unwrap();
    let data = dir.join("data-a");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("manifest.txt"), "db.pack\nlocal_en.pack\n").unwrap();
    for pack in ["db.pack", "local_en.pack"] {
        std::fs::write(data.join(pack), b"").unwrap();
    }
    let other = dir.join("other-data");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join("manifest.txt"), "other.pack\n").unwrap();
    std::fs::write(other.join("other.pack"), b"").unwrap();
    std::fs::write(other.join("local_fr.pack"), b"").unwrap();
    set_game(&state, "wh3", &data.to_string_lossy(), &["db.pack", "local_en.pack"], Some("en"), false);
    let ops = FakeOps::new(&dir);
    World { state, dir, ops, recorder }
}

impl World {
    pub(super) fn ops_shared(&self) -> Shared {
        Shared(self.ops.clone())
    }

    pub(super) fn data(&self) -> String {
        self.dir.join("data-a").to_string_lossy().into_owned()
    }

    pub(super) fn capture(&self, feature: Feature) -> FeatureCapture {
        self.state.capture_feature(&FeatureCaptureArgs { feature, mods: vec![] }).unwrap().expect("a capture")
    }

    /// Switches the app to game B in the middle of a build: another game, folder, language, English option and packs.
    pub(super) fn switch_to_b(&self) {
        switch_to_b(&self.state, &self.dir);
    }

    async fn prepare(&self, capture: &FeatureCapture, cache_only: bool) -> super::PreparedFeature {
        self.state.prepare_feature(&Shared(self.ops.clone()), capture, cache_only).await.unwrap()
    }
}

fn switch_to_b(state: &AppState, dir: &Path) {
    set_game(state, "rome2", &dir.join("other-data").to_string_lossy(), &["other.pack", "local_fr.pack"], Some("fr"), true);
}

// ---- capture ---------------------------------------------------------------------------------------------------------

#[test]
fn a_capture_holds_one_games_state_whatever_happens_next() {
    let w = world("capture");
    let mods = vec![ModArg { path: "a.pack".into(), name: Some("a.pack".into()), human_name: None, load_order: Some(1.0), last_changed_local: Some(5.0) }];
    let capture = w.state.capture_feature(&FeatureCaptureArgs { feature: Feature::UnitViewer, mods: mods.clone() }).unwrap().unwrap();
    assert_eq!(capture.game, "wh3");
    assert_eq!(capture.data_folder, w.data());
    assert_eq!(capture.language, "en");
    assert_eq!(capture.current_language.as_deref(), Some("en"));
    assert_eq!(capture.sorted_mods, mods);
    assert_eq!(capture.request.pack_names, strings(&["db.pack", "local_en.pack"]));
    assert!(capture.schema_path.ends_with(&native("schema\\schema_wh3.json.zst")), "{}", capture.schema_path);
    assert!(capture.core_cache_path.ends_with(&native("unit-viewer\\core-cache-wh3.bin")), "{}", capture.core_cache_path);
    assert_eq!(capture.app_version, "9.9.9");
    // The world changes afterwards: the capture does not.
    w.switch_to_b();
    assert_eq!((capture.game.as_str(), capture.request.game.as_str()), ("wh3", "wh3"));
    let now = w.capture(Feature::UnitViewer);
    assert_eq!((now.game.as_str(), now.language.as_str(), now.is_using_english_localizations), ("rome2", "fr", true));
}

#[test]
fn a_missing_language_means_english_and_no_data_folder_means_no_capture() {
    let w = world("language");
    set_game(&w.state, "wh3", &w.data(), &["db.pack"], None, false);
    let capture = w.capture(Feature::Skills);
    assert_eq!((capture.language.as_str(), capture.current_language), ("en", None));
    let before = w.state.capture_index_request().unwrap().generation;
    set_game(&w.state, "wh2", "", &["x.pack"], Some("en"), false);
    assert!(w.state.capture_feature(&FeatureCaptureArgs { feature: Feature::Skills, mods: vec![] }).unwrap().is_none());
    // A capture that gave up before taking the index request leaves its counter alone: back at the earlier state, the key is
    // the last one seen and the generation is the same as before (it moved on only if the empty capture had registered).
    set_game(&w.state, "wh3", &w.data(), &["db.pack"], None, false);
    assert_eq!(w.state.capture_index_request().unwrap().generation, before);
}

#[test]
fn the_request_generation_moves_only_when_the_game_folder_or_pack_names_change() {
    let w = world("generation");
    let first = w.state.capture_index_request().unwrap();
    assert_eq!(w.state.capture_index_request().unwrap(), first);
    assert_eq!(w.capture(Feature::Buildings).request.generation, first.generation, "a feature capture shares the counter");
    w.switch_to_b();
    let other = w.state.capture_index_request().unwrap();
    assert_eq!(other.generation, first.generation + 1);
    assert_eq!(other.game, "rome2");
    // Going back is a new key again (only the last key is compared).
    set_game(&w.state, "wh3", &w.data(), &["db.pack", "local_en.pack"], Some("en"), false);
    assert_eq!(w.state.capture_index_request().unwrap().generation, first.generation + 2);
    // Same game and folder, other pack names: moves.
    set_game(&w.state, "wh3", &w.data(), &["db.pack"], Some("en"), false);
    assert_eq!(w.state.capture_index_request().unwrap().generation, first.generation + 3);
}

#[test]
fn a_capture_without_the_schema_folder_says_so() {
    let dir = temp_dir("noschema");
    let (state, _) = state();
    let mut no_schema = facts(&dir);
    no_schema.schema_dir = String::new();
    state.init_with(no_schema, true, true).unwrap();
    set_game(&state, "wh3", &dir.to_string_lossy(), &[], None, false);
    let error = state.capture_feature(&FeatureCaptureArgs { feature: Feature::Skills, mods: vec![] }).unwrap_err();
    assert!(error.contains("schema folder"), "{error}");
}

// ---- prepare ---------------------------------------------------------------------------------------------------------

#[tokio::test]
async fn prepare_asks_for_the_caches_then_resolves_the_index_once_and_selects_from_it() {
    let w = world("order");
    let capture = w.capture(Feature::Buildings);
    let prepared = w.prepare(&capture, false).await;
    assert_eq!(w.ops.order(), ["db", "loc", "index", "open", "prefixes", "select"]);
    assert_eq!(w.ops.ensures.load(Ordering::SeqCst), 1, "ONE index resolve");
    let calls = w.ops.calls.lock().unwrap();
    // The caches are asked for with the captured game's inputs.
    assert_eq!((calls.db[0].game.as_str(), calls.db[0].db_pack_name.as_str(), calls.db[0].data_folder.as_str()), ("wh3", "db.pack", w.data().as_str()));
    assert_eq!(calls.db[0].schema_path, capture.schema_path);
    assert_eq!(calls.loc[0].1, vec![native(&format!("{}\\local_en.pack", w.data()))]);
    assert_eq!(calls.loc[0].2, w.data(), "the loc cache's data folder is the folder of its first pack");
    assert_eq!(calls.ensure[0].pack_names, strings(&["db.pack", "local_en.pack"]));
    assert_eq!(calls.ensure[0].generation, capture.request.generation);
    assert!(calls.ensure[0].retry_failed_save);
    // The table packs come from the same resolve: the index path it confirmed, the existing vanilla packs.
    let packs = vec![native(&format!("{}\\db.pack", w.data())), native(&format!("{}\\local_en.pack", w.data()))];
    assert_eq!(calls.select[0].0, w.ops.index_path("wh3"));
    assert_eq!(calls.select[0].2, packs);
    drop(calls);
    let inputs = prepared.inputs;
    assert_eq!(inputs.vanilla_pack_paths, packs);
    assert_eq!(inputs.vanilla_table_pack_paths, vec![packs[0].clone()]);
    assert_eq!(inputs.db_pack_path, native(&format!("{}\\db.pack", w.data())));
    assert_eq!(inputs.vanilla_pack_index.as_ref().and_then(|arg| arg.path.clone()), Some(w.ops.index_path("wh3")));
    assert_eq!(inputs.vanilla_pack_index.as_ref().unwrap().identity.pack_count, 2.0);
    assert_eq!(prepared.confirmation, Some(1));
    assert_eq!((inputs.game.as_str(), inputs.language.as_str(), inputs.app_version.as_str()), ("wh3", "en", "9.9.9"));
    assert_eq!(inputs.cache_path, capture.core_cache_path);
    assert!(inputs.vanilla_db_cache_path.unwrap().ends_with("vanilla-db-cache-wh3.bin"));
    assert!(inputs.vanilla_loc_cache_path.unwrap().ends_with("vanilla-loc-cache-wh3.bin"));
}

#[tokio::test]
async fn cache_only_does_no_index_work_and_no_db_cache() {
    let w = world("cacheonly");
    let capture = w.capture(Feature::UnitViewer);
    // Not even the file system is looked at: the data folder is gone.
    std::fs::remove_dir_all(w.dir.join("data-a")).unwrap();
    let prepared = w.prepare(&capture, true).await;
    assert_eq!(w.ops.order(), ["loc"], "only the loc cache is asked for");
    assert_eq!(w.ops.ensures.load(Ordering::SeqCst), 0);
    let inputs = prepared.inputs;
    assert!(inputs.vanilla_pack_index.is_none());
    assert!(inputs.vanilla_pack_paths.is_empty() && inputs.vanilla_table_pack_paths.is_empty());
    assert!(inputs.vanilla_db_cache_path.is_none());
    assert!(inputs.vanilla_loc_cache_path.is_some());
    assert_eq!(prepared.confirmation, None);
    assert!(w.state.feature.confirmed_of("wh3").is_none(), "nothing was recorded");
}

#[tokio::test]
async fn an_unconfirmed_index_selects_nothing_and_reads_all_vanilla_packs() {
    let w = world("unconfirmed");
    *w.ops.confirmation.lock().unwrap() = None;
    let capture = w.capture(Feature::Ancillaries);
    let prepared = w.prepare(&capture, false).await;
    assert_eq!(w.ops.order(), ["db", "loc", "index"], "no open, no selection without a confirmed path");
    let inputs = prepared.inputs;
    let arg = inputs.vanilla_pack_index.clone().expect("the identity is still passed");
    assert!(arg.path.is_none());
    assert_eq!(inputs.vanilla_table_pack_paths, inputs.vanilla_pack_paths, "all vanilla packs are read");
    assert_eq!(prepared.confirmation, None);
}

#[test]
fn skills_picks_packs_by_the_bare_table_list() {
    assert!(!Feature::Skills.resolves_references());
    for feature in [Feature::Tech, Feature::UnitViewer, Feature::Buildings, Feature::Ancillaries] {
        assert!(feature.resolves_references());
    }
    assert_eq!(super::tables::path_prefixes(&["a_tables", "b_tables", "a_tables"], None), ["db\\a_tables\\", "db\\b_tables\\"]);
}

#[derive(Debug, PartialEq)]
struct Seen {
    db: Vec<String>,
    loc: Vec<String>,
    ensure: Vec<String>,
    select: Vec<String>,
    order: Vec<String>,
}

/// One prepare of game A, with the game switched to B when the operation `hook_at` starts (never, for the control run).
async fn switched_run(hook_at: Option<&'static str>) -> (Seen, super::PreparedFeature, String) {
    let w = world(&format!("switch-{}", hook_at.unwrap_or("none")));
    let capture = w.capture(Feature::Skills);
    if let Some(at) = hook_at {
        let switched = Arc::new(AtomicUsize::new(0));
        let state = w.state.clone();
        let dir = w.dir.clone();
        w.ops.on(move |name| {
            if name == at && switched.fetch_add(1, Ordering::SeqCst) == 0 {
                switch_to_b(&state, &dir);
            }
        });
    }
    let prepared = w.prepare(&capture, false).await;
    let dir = w.dir.to_string_lossy().into_owned();
    let calls = w.ops.calls.lock().unwrap();
    let plain = |text: String| text.replace(&dir, "<DIR>");
    let seen = Seen {
        db: calls.db.iter().map(|args| plain(format!("{}|{}|{}|{}", args.game, args.data_folder, args.db_pack_name, args.schema_path))).collect(),
        loc: calls.loc.iter().map(|(game, packs, folder)| plain(format!("{game}|{}|{folder}", packs.join(";")))).collect(),
        ensure: calls.ensure.iter().map(|args| plain(format!("{}|{}|{}|{}", args.game, args.data_folder, args.pack_names.join(";"), args.generation))).collect(),
        select: calls.select.iter().map(|(path, prefixes, packs)| plain(format!("{path}|{}|{}", prefixes.join(";"), packs.join(";")))).collect(),
        order: calls.order.clone(),
    };
    drop(calls);
    (seen, prepared, dir)
}

#[tokio::test]
async fn switching_the_game_at_any_await_changes_none_of_the_arguments() {
    let (control, control_prepared, _) = switched_run(None).await;
    assert!(control_prepared.inputs.vanilla_db_cache_path.is_some());
    assert_eq!(control.order, ["db", "loc", "index", "open", "prefixes", "select"]);
    // What of game B must never reach a build of game A.
    let markers = ["rome2", "other-data", "other.pack", "local_fr"];
    // (the await, whether the DB cache path is still passed): a switch while the DB cache was awaited drops it (the reader
    // belongs to the current game); at every later await game A's path stays.
    for (at, keeps_db_path) in [("db", false), ("loc", true), ("index", true), ("open", true), ("select", true)] {
        let (seen, prepared, _) = switched_run(Some(at)).await;
        let text = format!("{seen:?} {:?}", prepared.inputs);
        for marker in markers {
            assert!(!text.contains(marker), "{at}: {marker} reached an argument: {text}");
        }
        assert_eq!(seen, control, "{at}: the operations and their arguments");
        assert_eq!(prepared.inputs.vanilla_db_cache_path.is_some(), keeps_db_path, "{at}: the DB cache path rule");
        assert_eq!((prepared.inputs.game.as_str(), prepared.inputs.language.as_str()), ("wh3", "en"));
        assert_eq!(prepared.confirmation, Some(1), "{at}");
        assert_eq!(prepared.inputs.vanilla_pack_paths.len(), 2, "{at}: game A's packs");
        assert_eq!(prepared.inputs.vanilla_table_pack_paths.len(), 1, "{at}");
    }
}

#[tokio::test]
async fn a_game_that_already_changed_gets_no_db_cache_at_all() {
    let w = world("switched-before");
    let capture = w.capture(Feature::Tech);
    w.switch_to_b();
    let prepared = w.prepare(&capture, false).await;
    assert!(!w.ops.order().contains(&"db".to_owned()), "the DB cache of another game's reader is never ensured: {:?}", w.ops.order());
    assert!(prepared.inputs.vanilla_db_cache_path.is_none());
    // Everything else still belongs to game A.
    assert_eq!(prepared.inputs.game, "wh3");
    assert!(prepared.inputs.vanilla_loc_cache_path.is_some());
    assert_eq!(w.ops.calls.lock().unwrap().ensure[0].game, "wh3");
}

#[tokio::test]
async fn a_cache_generation_that_moved_while_a_cache_ran_discards_its_path() {
    for at in ["db", "loc"] {
        let w = world(&format!("generation-{at}"));
        let capture = w.capture(Feature::Skills);
        let state = w.state.clone();
        w.ops.on(move |name| {
            if name == at {
                state.feature.close_handles();
            }
        });
        let inputs = w.prepare(&capture, false).await.inputs;
        match at {
            "db" => assert!(inputs.vanilla_db_cache_path.is_none() && inputs.vanilla_loc_cache_path.is_some()),
            _ => assert!(inputs.vanilla_loc_cache_path.is_none() && inputs.vanilla_db_cache_path.is_some()),
        }
    }
}

#[tokio::test]
async fn a_failing_loc_cache_is_not_a_failing_build_but_a_failing_db_cache_is() {
    struct Failing {
        inner: Shared,
        db_fails: bool,
    }
    impl Ops for Failing {
        fn db_cache(&self, args: VanillaDbCacheEnsureArgs) -> Fut<'_, Result<VanillaDbCacheEnsureResult, CommandError>> {
            if self.db_fails {
                return Box::pin(async { Err(CommandError::internal("db cache failed")) });
            }
            self.inner.db_cache(args)
        }
        fn loc_cache(&self, _args: VanillaLocCacheEnsureArgs) -> Fut<'_, Result<VanillaLocCacheEnsureResult, CommandError>> {
            Box::pin(async { Err(CommandError::new("LOC_SOURCE_INVALID", "bad loc")) })
        }
        fn index_ensure(&self, args: VanillaPackIndexEnsureArgs) -> Fut<'_, Result<VanillaPackIndexEnsureResult, CommandError>> {
            self.inner.index_ensure(args)
        }
        fn index_open(&self, path: &str, identity: &PackIndexIdentityArgs) -> Fut<'_, Result<bool, CommandError>> {
            self.inner.index_open(path, identity)
        }
        fn select_tables(&self, path: &str, prefixes: Vec<String>, packs: Vec<String>) -> Fut<'_, Result<Vec<String>, CommandError>> {
            self.inner.select_tables(path, prefixes, packs)
        }
        fn table_prefixes(&self, capture: &FeatureCapture) -> Fut<'_, Vec<String>> {
            self.inner.table_prefixes(capture)
        }
    }
    let w = world("loc-fails");
    let capture = w.capture(Feature::Skills);
    let prepared = w.state.prepare_feature(&Failing { inner: Shared(w.ops.clone()), db_fails: false }, &capture, false).await.unwrap();
    assert!(prepared.inputs.vanilla_loc_cache_path.is_none(), "the caller uses the live loc path");
    assert!(prepared.inputs.vanilla_db_cache_path.is_some());
    let failed = w.state.prepare_feature(&Failing { inner: Shared(w.ops.clone()), db_fails: true }, &capture, false).await;
    assert_eq!(failed.unwrap_err().message, "db cache failed");
}

// ---- index confirmation ----------------------------------------------------------------------------------------------

async fn resolved(w: &World) -> IndexRequest {
    let request = w.state.capture_index_request().unwrap();
    let resolution = w.state.resolve_index(&Shared(w.ops.clone()), &request, true).await;
    assert_eq!(resolution.confirmation, Some(1), "the fixture resolves to a confirmed file");
    request
}

#[tokio::test]
async fn a_confirmed_file_is_trusted_only_while_everything_confirmed_is_unchanged() {
    let w = world("confirm");
    let request = resolved(&w).await;
    assert_eq!(w.state.confirmed_index_number(&request), Some(1));
    assert_eq!(w.state.confirmed_index_number(&request), Some(1), "checking does not consume it");
    assert_eq!(w.ops.ensures.load(Ordering::SeqCst), 1, "a check never ensures");

    // Another request generation (the game, folder or pack names moved since).
    let mut moved = request.clone();
    moved.generation += 1;
    assert_eq!(w.state.confirmed_index_number(&moved), None);
    // Another user data folder: not the file the record was made for.
    let mut elsewhere = request.clone();
    elsewhere.user_data_path = w.dir.join("elsewhere").to_string_lossy().into_owned();
    assert_eq!(w.state.confirmed_index_number(&elsewhere), None);
    // A pack count that differs from the identity's.
    let mut fewer = request.clone();
    fewer.pack_names = strings(&["db.pack"]);
    assert_eq!(w.state.confirmed_index_number(&fewer), None);
    // Another folder.
    let mut other_folder = request.clone();
    other_folder.data_folder = Some(w.dir.join("other-data").to_string_lossy().into_owned());
    assert_eq!(w.state.confirmed_index_number(&other_folder), None);
    // Another game.
    let mut other_game = request.clone();
    other_game.game = "wh2".into();
    assert_eq!(w.state.confirmed_index_number(&other_game), None);
    assert_eq!(w.state.confirmed_index_number(&request), Some(1), "none of those lost the record");

    // The manifest changed (a game update): the identity no longer matches.
    let manifest = Path::new(&w.data()).join("manifest.txt");
    bump_mtime(&manifest);
    assert_eq!(w.state.confirmed_index_number(&request), None);
}

#[tokio::test]
async fn a_replaced_index_file_is_not_trusted_and_the_record_goes() {
    let w = world("replaced");
    let request = resolved(&w).await;
    let index = w.ops.index_path("wh3");
    let before = stamp_of(&index).unwrap();
    // Replaced by another file with the same name (a rebuild by someone else): another stamp.
    std::fs::write(&index, b"a different WVPI, longer").unwrap();
    assert_ne!(stamp_of(&index).unwrap(), before);
    assert_eq!(w.state.confirmed_index_number(&request), None);
    assert!(w.state.feature.confirmed_of("wh3").is_none(), "the record was dropped");
    // The record is gone for good: a file that looks like the old one again is not trusted either.
    std::fs::write(&index, b"mock WVPI").unwrap();
    assert_eq!(w.state.confirmed_index_number(&request), None);
}

#[tokio::test]
async fn a_file_replaced_while_it_was_opened_is_not_confirmed() {
    let w = world("replaced-during-open");
    let index = w.ops.index_path("wh3");
    w.ops.on(move |name| {
        if name == "open" {
            std::fs::write(&index, b"swapped while opening: another stamp").unwrap();
        }
    });
    let request = w.state.capture_index_request().unwrap();
    let resolution = w.state.resolve_index(&Shared(w.ops.clone()), &request, true).await;
    assert_eq!(resolution.confirmation, None);
    let arg = resolution.arg.expect("the identity stays");
    assert!(arg.path.is_none(), "unconfirmed: identity without a path");
    assert!(w.state.feature.confirmed_of("wh3").is_none());
    assert_eq!(w.state.confirmed_index_number(&request), None);
}

#[tokio::test]
async fn resolving_never_fails_and_says_what_it_could_not_confirm() {
    let w = world("resolve-outcomes");
    let request = w.state.capture_index_request().unwrap();
    // The ensure fails: the identity comes from the request (one manifest stat), without a path.
    *w.ops.index_error.lock().unwrap() = true;
    let failed = w.state.resolve_index(&Shared(w.ops.clone()), &request, true).await;
    let arg = failed.arg.unwrap();
    assert_eq!((arg.path, failed.confirmation, arg.identity.pack_count, arg.identity.game.as_str()), (None, None, 2.0, "wh3"));
    *w.ops.index_error.lock().unwrap() = false;
    // The index does not open as ready.
    *w.ops.open_ready.lock().unwrap() = false;
    let unopened = w.state.resolve_index(&Shared(w.ops.clone()), &request, true).await;
    assert!(unopened.arg.unwrap().path.is_none() && unopened.confirmation.is_none());
    *w.ops.open_ready.lock().unwrap() = true;
    // No data folder: nothing at all, and the ensure is not asked.
    let asked = w.ops.ensures.load(Ordering::SeqCst);
    let mut none = request.clone();
    none.data_folder = None;
    assert_eq!(w.state.resolve_index(&Shared(w.ops.clone()), &none, true).await, super::IndexResolution { arg: None, confirmation: None });
    assert_eq!(w.ops.ensures.load(Ordering::SeqCst), asked);
}

#[tokio::test]
async fn confirmations_are_kept_per_game() {
    let w = world("per-game");
    let a = resolved(&w).await;
    set_game(&w.state, "wh2", &w.dir.join("other-data").to_string_lossy(), &["other.pack"], Some("en"), false);
    let b = w.state.capture_index_request().unwrap();
    let resolution = w.state.resolve_index(&Shared(w.ops.clone()), &b, true).await;
    assert_eq!(resolution.confirmation, Some(1));
    assert_eq!(w.state.confirmed_index_number(&b), Some(1));
    assert!(w.state.feature.confirmed_of("wh3").is_some(), "game B's resolve left game A's record alone");
    assert_eq!(w.state.confirmed_index_number(&a), Some(1));
}

// ---- cache generation ------------------------------------------------------------------------------------------------

#[test]
fn closing_the_handles_moves_the_generation_and_cancels_what_runs() {
    let (state, _recorder) = state();
    let token = CancelToken::new();
    let other = CancelToken::new();
    let guard = state.feature.register_inflight(token.clone());
    let finished = state.feature.register_inflight(other.clone());
    drop(finished);
    assert_eq!(state.feature.cache_generation(), 0);
    state.feature.close_handles();
    assert_eq!(state.feature.cache_generation(), 1);
    assert!(token.is_cancelled(), "an ensure in flight is cancelled");
    assert!(!other.is_cancelled(), "one that already ended is not touched");
    drop(guard);
    state.feature.invalidate_cache_generation();
    assert_eq!(state.feature.cache_generation(), 2);
}

// ---- lists and names -------------------------------------------------------------------------------------------------

#[test]
fn pack_paths_keep_the_given_order_and_only_those_that_exist() {
    let w = world("paths");
    let paths = compute_vanilla_pack_paths(&w.data(), &strings(&["local_en.pack", "missing.pack", "db.pack"]));
    assert_eq!(paths, [native(&format!("{}\\local_en.pack", w.data())), native(&format!("{}\\db.pack", w.data()))]);
}

#[test]
fn each_feature_has_its_core_cache_folder_and_table_list() {
    let expected = [
        (Feature::Skills, "skills", 31),
        (Feature::Tech, "technology", 10),
        (Feature::UnitViewer, "unit-viewer", 45),
        (Feature::Buildings, "buildings", 50),
        (Feature::Ancillaries, "ancillaries", 8),
    ];
    for (feature, folder, tables) in expected {
        assert_eq!((feature.cache_folder(), feature.tables().len()), (folder, tables));
    }
}

#[test]
fn game_tables_name_the_db_pack_and_the_schema_file() {
    use crate::app::games::{db_pack_name, schema_file_name};
    let expected = [
        ("wh2", "data.pack", "schema_wh2.json.zst"),
        ("wh3", "db.pack", "schema_wh3.json.zst"),
        ("threeKingdoms", "database.pack", "schema_3k.json.zst"),
        ("attila", "data.pack", "schema_att.json.zst"),
        ("troy", "data.pack", "schema_troy.json.zst"),
        ("pharaoh", "data.pack", "schema_ph.json.zst"),
        ("dynasties", "data_db.pack", "schema_ph_dyn.json.zst"),
        ("rome2", "data_rome2.pack", "schema_rom2.json.zst"),
        ("shogun2", "data.exe", "schema_sho2.json.zst"),
        ("thrones", "data.pack", "schema_tob.json.zst"),
    ];
    for (game, pack, schema) in expected {
        assert_eq!((db_pack_name(game), schema_file_name(game)), (Some(pack), Some(schema)), "{game}");
    }
    assert_eq!((db_pack_name("nope"), schema_file_name("nope")), (None, None));
}

/// `test/fixtures/featureInputs/table_prefixes.json` was written by the TypeScript (`*TablePathPrefixes` over
/// `resolveTable`, wh3 schema with its references loaded) before it was deleted.
#[test]
fn table_prefixes_equal_what_the_typescript_computed() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let golden: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(repo.join("test/fixtures/featureInputs/table_prefixes.json")).unwrap()).unwrap();
    let schema = crate::packs::view_schema(&repo.join("schema/schema_wh3.json.zst").to_string_lossy()).unwrap();
    for (key, feature) in [
        ("skills", Feature::Skills),
        ("tech", Feature::Tech),
        ("unitViewer", Feature::UnitViewer),
        ("buildings", Feature::Buildings),
        ("ancillaries", Feature::Ancillaries),
    ] {
        let that_reference = feature.resolves_references().then(|| schema.refs().that_reference());
        let got = super::tables::path_prefixes(feature.tables(), that_reference);
        let want: Vec<String> = golden[key].as_array().unwrap().iter().map(|prefix| prefix.as_str().unwrap().to_owned()).collect();
        assert_eq!(got.len(), want.len(), "{key}: {} prefixes, TypeScript had {}", got.len(), want.len());
        assert_eq!(got, want, "{key}: same prefixes in the same first-seen order");
    }
}

// ---- progress events -------------------------------------------------------------------------------------------------

#[test]
fn cache_progress_reaches_every_window_as_the_card_expects_it() {
    use crate::events::{VanillaDbCacheBuildProgress, VanillaPackIndexBuildProgress};
    let recorder = Arc::new(Recorder::default());
    let ctx = crate::backend::CommandContext::for_test_with_sink(recorder.clone());
    ctx.emit(&VanillaDbCacheBuildProgress {
        request_id: None,
        build_id: "wh3-1".into(),
        game: "wh3".into(),
        phase: "parsing".into(),
        percent: 140.0,
        status: "running".into(),
        detail: None,
    });
    ctx.emit(&VanillaPackIndexBuildProgress {
        request_id: Some("r".into()),
        build_id: "wh3-packIndex-2".into(),
        game: "wh3".into(),
        phase: "reading-packs".into(),
        percent: -3.0,
        status: "running".into(),
        detail: Some("data.pack".into()),
    });
    // A phase of the other cache, and a status the card does not know: not shown.
    ctx.emit(&VanillaDbCacheBuildProgress {
        request_id: None,
        build_id: "x".into(),
        game: "wh3".into(),
        phase: "reading-packs".into(),
        percent: 1.0,
        status: "running".into(),
        detail: None,
    });
    ctx.emit(&VanillaPackIndexBuildProgress {
        request_id: None,
        build_id: "y".into(),
        game: "wh3".into(),
        phase: "writing".into(),
        percent: 1.0,
        status: "paused".into(),
        detail: None,
    });
    let events = recorder.0.lock().unwrap().clone();
    let windows: Vec<_> = events.iter().filter(|event| event.0 == "window:all").collect();
    assert_eq!(windows.len(), 2, "{events:?}");
    assert!(windows.iter().all(|event| event.1 == "vanillaDbCacheBuildProgress"));
    assert_eq!(windows[0].2, r#"{"buildId":"wh3-1","game":"wh3","phase":"parsing","percent":100,"status":"running"}"#);
    assert_eq!(
        windows[1].2,
        r#"{"buildId":"wh3-packIndex-2","game":"wh3","kind":"packIndex","phase":"reading-packs","percent":0,"status":"running","detail":"data.pack"}"#
    );
    // The backend events stay too.
    assert_eq!(events.iter().filter(|event| event.0 == "event").count(), 4);
}

/// The joined part of an expected path with this system's separator (the parts before it are given as they are).
pub(super) fn native(path: &str) -> String {
    path.replace('\\', std::path::MAIN_SEPARATOR_STR)
}
