//! Test helpers shared by the tests of the vanilla pack index arguments: WVPI files with a chosen identity, the
//! `vanillaPackIndex` argument for them, and the scenario every model feature has to pass (degraded models).
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::Backend;

/// A WVPI file (zstd) whose identity is `{wh3, "d", manifestSize, 2, 2}`: `entries` are (normalised path, pack id).
pub(crate) fn index_bytes(entries: &[(&str, u16)], names: &[&str], manifest_size: u32) -> Vec<u8> {
    let identity = format!(r#"{{"game":"wh3","dataFolder":"d","manifestSize":{manifest_size},"manifestMtimeMs":2,"packCount":2}}"#);
    let mut sorted: Vec<(&str, u16)> = entries.to_vec();
    sorted.sort();
    let mut block = Vec::new();
    let mut previous = "";
    for (path, _) in &sorted {
        let shared = previous.bytes().zip(path.bytes()).take_while(|(a, b)| a == b).count();
        block.push(shared as u8);
        block.push((path.len() - shared) as u8);
        block.extend(&path.as_bytes()[shared..]);
        previous = path;
    }
    let names = names.join("\n");
    let mut bytes = Vec::new();
    for word in [0x5756_5049u32, 2, identity.len() as u32, sorted.len() as u32, block.len() as u32, 4, sorted.len() as u32 * 2, names.len() as u32] {
        bytes.extend(word.to_le_bytes());
    }
    bytes.extend(identity.as_bytes());
    bytes.extend(&block);
    bytes.extend(0u32.to_le_bytes());
    for (_, id) in &sorted {
        bytes.extend(id.to_le_bytes());
    }
    bytes.extend(names.as_bytes());
    whmm_core::zstd_codec::compress(&bytes, 1).unwrap()
}

/// Writes an index file (see [`index_bytes`]) and returns its path. A different mtime per call so a replaced file
/// never has the stamp of the one it replaces.
pub(crate) fn write_index(dir: &Path, name: &str, entries: &[(&str, u16)], names: &[&str], manifest_size: u32) -> String {
    std::fs::create_dir_all(dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, index_bytes(entries, names, manifest_size)).unwrap();
    bump_mtime(&path);
    path.to_string_lossy().into_owned()
}

/// Moves the file's mtime on by a second more than any earlier call did, whatever the file system's resolution.
pub(crate) fn bump_mtime(path: &Path) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let at = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000 + NEXT.fetch_add(1, Ordering::SeqCst));
    std::fs::OpenOptions::new().write(true).open(path).unwrap().set_modified(at).unwrap();
}

pub(crate) fn identity_arg(manifest_size: u32) -> Value {
    json!({ "game": "wh3", "dataFolder": "d", "manifestSize": manifest_size, "manifestMtimeMs": 2, "packCount": 2 })
}

/// The `vanillaPackIndex` argument: the identity main expects and the confirmed path (or none).
pub(crate) fn index_arg(path: Option<&str>, manifest_size: u32) -> Value {
    json!({ "identity": identity_arg(manifest_size), "path": path })
}

pub(crate) fn typed_arg(path: Option<&str>, manifest_size: u32) -> crate::vanilla_pack_cache::VanillaPackIndexArg {
    serde_json::from_value(index_arg(path, manifest_size)).unwrap()
}

pub(crate) fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("whmm-index-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// What one model feature tells the shared degraded-model scenario.
pub(crate) struct Case {
    pub command: &'static str,
    /// The world's arguments for the command, without `vanillaPackIndex`.
    pub base: Value,
    pub dir: PathBuf,
    /// An icon (normalised path) the index claims to find in `db.pack` although another pack holds it.
    pub claim_path: &'static str,
    /// The model cache file of the feature (None for the features that keep no model on disk).
    pub model_cache: Option<String>,
    /// How many model cache writes are in flight.
    pub pending_saves: fn() -> usize,
    /// Whether what the index claimed reached the result (a claimed pack in the plan, a claimed icon in a list).
    pub reached: Box<dyn Fn(&Value) -> bool>,
    /// Whether the result holds what scanning the packs gives (the real holder of the icon).
    pub scanned: Box<dyn Fn(&Value) -> bool>,
}

async fn build(b: &Backend, case: &Case, arg: Value, cache_only: bool) -> Value {
    let mut args = case.base.clone();
    args["vanillaPackIndex"] = arg;
    if cache_only {
        args["cacheOnly"] = json!(true);
    }
    let answer = b.call(case.command, &args.to_string(), None).await.map(|s| serde_json::from_str::<Value>(&s).unwrap()).unwrap();
    // A model cache is written after the answer on a thread of its own; wait for it so "no file" cannot be a race.
    while (case.pending_saves)() > 0 {
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    answer
}

fn saved(case: &Case) -> bool {
    case.model_cache.as_ref().is_some_and(|path| Path::new(path).exists())
}

/// A model built while the index is unconfirmed is degraded: not saved to the model cache, reused only by a call that
/// is unconfirmed for the same identity, never a hit for another identity, `cacheOnly`, a confirmed index or null;
/// the stale index's contents never reach it; a confirmed build is good, saved, and then reused by an unconfirmed
/// call; null is not degraded and is saved as before.
pub(crate) async fn degraded_scenario(case: Case) {
    let file = write_index(&case.dir, "scenario-index.bin", &[(case.claim_path, 0)], &["db.pack", "x.pack"], 1);
    let b = Backend::new("1.0.0", std::sync::Arc::new(crate::NullSink));
    let unconfirmed = || index_arg(None, 1); // the identity of the file, but main could not confirm it

    // 1. Unconfirmed: degraded, nothing on disk, what the packs hold and not what the index claimed.
    let first = build(&b, &case, unconfirmed(), false).await;
    assert_eq!(first["degraded"], true, "{first}");
    assert!(!saved(&case), "a degraded model must not be written");
    assert!((case.scanned)(&first), "the packs were scanned: {first}");
    assert!(!(case.reached)(&first), "no claim of an index that was not confirmed: {first}");

    // A build that fails DURING the build (a table pack that is not there; not part of any signature) does not remove
    // the model that is there. The error comes from the table read.
    let mut broken = case.base.clone();
    broken["vanillaTablePackPaths"] = json!([case.dir.join("no-such-table.pack").to_string_lossy()]);
    // (confirmed, for the identity of a second file, so the degraded model of identity 1 is no hit for it)
    let file2 = write_index(&case.dir, "scenario-index-2.bin", &[(case.claim_path, 0)], &["db.pack", "x.pack"], 2);
    broken["vanillaPackIndex"] = index_arg(Some(&file2), 2);
    let error = b.call(case.command, &broken.to_string(), None).await.unwrap_err();
    assert!(error.message.contains("Failed to read the vanilla"), "{error:?}");

    // 2. The same unconfirmed call is answered by the model, not rebuilt (a rebuild would read the core cache).
    assert_eq!(first["coreFromCache"], false);
    let second = build(&b, &case, unconfirmed(), false).await;
    // (every answered build registers its icons again, as `registerIconAssets` did per call: the generation moves)
    assert_eq!(without_generation(&second), without_generation(&first));
    if first.get("iconGeneration").is_some() {
        assert!(second["iconGeneration"].as_u64() > first["iconGeneration"].as_u64(), "{first} {second}");
    }

    // 3. Another identity is not a hit (a rebuild reads the core cache), also unconfirmed because the file holds another.
    let other = build(&b, &case, index_arg(Some(&file), 2), false).await;
    assert_eq!((other["degraded"].clone(), other["coreFromCache"].clone()), (true.into(), true.into()), "{other}");
    assert!(!(case.reached)(&other));
    assert!(!saved(&case));

    // 4. cacheOnly is not a hit either: not ready, and not degraded (nothing was built).
    if case.model_cache.is_some() {
        let only = build(&b, &case, index_arg(Some(&file), 2), true).await;
        assert_eq!((only["ready"].clone(), only["degraded"].clone()), (false.into(), false.into()), "{only}");
        let only = build(&b, &case, unconfirmed(), true).await;
        assert_eq!((only["ready"].clone(), only["degraded"].clone()), (false.into(), false.into()), "{only}");
    }

    // 5. The model in memory was built for identity 2: an unconfirmed call of identity 1 rebuilds.
    let again = build(&b, &case, unconfirmed(), false).await;
    assert_eq!((again["degraded"].clone(), again["coreFromCache"].clone()), (true.into(), true.into()), "{again}");

    // 6. A confirmed index does not take the degraded model, though it is the same identity: it builds a good one.
    let good = build(&b, &case, index_arg(Some(&file), 1), false).await;
    assert_eq!((good["degraded"].clone(), good["coreFromCache"].clone()), (false.into(), true.into()), "{good}");
    assert!((case.reached)(&good), "the confirmed index was used: {good}");
    if case.model_cache.is_some() {
        assert!(saved(&case), "a good model is written (and waited for)");
    }

    // 7. A good model answers an unconfirmed call too.
    let hit = build(&b, &case, unconfirmed(), false).await;
    assert_eq!(without_generation(&hit), without_generation(&good));

    // 7b. Disk models: a new backend answers an unconfirmed call from the model cache, as a good model.
    if let Some(path) = &case.model_cache {
        let fresh = Backend::new("1.0.0", std::sync::Arc::new(crate::NullSink));
        let from_disk = build(&fresh, &case, unconfirmed(), false).await;
        assert_eq!((from_disk["modelFromCache"].clone(), from_disk["degraded"].clone()), (true.into(), false.into()), "{from_disk}");

        // 7c. A degraded model in memory AND a good model of the same signature on disk: the disk model wins, for an
        // unconfirmed call and for cacheOnly (the disk is asked before the degraded model is looked at).
        let good_file = std::fs::read(path).unwrap();
        for cache_only in [false, true] {
            let _ = std::fs::remove_file(path);
            let b = Backend::new("1.0.0", std::sync::Arc::new(crate::NullSink));
            let degraded = build(&b, &case, unconfirmed(), false).await;
            assert_eq!(degraded["degraded"], true, "{degraded}");
            assert!(!saved(&case));
            std::fs::write(path, &good_file).unwrap();
            let won = build(&b, &case, unconfirmed(), cache_only).await;
            assert_eq!((won["modelFromCache"].clone(), won["degraded"].clone()), (true.into(), false.into()), "cacheOnly {cache_only}: {won}");
        }
    }

    // 8. Null: no index can exist; the model is not degraded and is saved as before.
    if let Some(path) = &case.model_cache {
        let _ = std::fs::remove_file(path);
    }
    let b = Backend::new("1.0.0", std::sync::Arc::new(crate::NullSink));
    let degraded = build(&b, &case, unconfirmed(), false).await;
    assert_eq!(degraded["degraded"], true, "{degraded}");
    assert!(!saved(&case));
    // null is not unconfirmed: it does not take the degraded model in memory, it builds a normal one
    let null = build(&b, &case, Value::Null, false).await;
    assert_eq!((null["degraded"].clone(), null["coreFromCache"].clone()), (false.into(), true.into()), "{null}");
    assert!(!(case.reached)(&null));
    if case.model_cache.is_some() {
        assert!(saved(&case), "null is saved as today");
    }
}

/// A check on `iconLoadPlan`: the plan names `pack` for the icon `claim` (compared lower cased).
pub(crate) fn plan_names_pack(claim: &'static str, pack: String) -> Box<dyn Fn(&Value) -> bool> {
    Box::new(move |result| {
        result["iconLoadPlan"]
            .as_array()
            .and_then(|plan| plan.iter().find(|load| load["path"].as_str().is_some_and(|path| path.to_lowercase() == claim)))
            .is_some_and(|load| load["packPath"].as_str() == Some(pack.as_str()))
    })
}

/// The bytes the build registered for the paths of its plan (`registerIconAssets` moved into the build), as base64,
/// in plan order; a path nothing was registered for is left out.
pub(crate) fn registered_icons(backend: &crate::Backend, built: &Value) -> Vec<(String, String)> {
    built["iconLoadPlan"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|load| {
            let path = load["path"].as_str().unwrap();
            backend.app().icon_asset(path).map(|(bytes, _)| (path.to_owned(), crate::packs::base64(&bytes)))
        })
        .collect()
}

/// A build answer without the icon registry generation (it moves with every answered build).
pub(crate) fn without_generation(built: &Value) -> Value {
    let mut built = built.clone();
    if let Some(object) = built.as_object_mut() {
        object.remove("iconGeneration");
    }
    built
}
