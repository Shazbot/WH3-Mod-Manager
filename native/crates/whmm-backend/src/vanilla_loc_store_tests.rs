// Frozen fixtures: the Vitest writers of the recorded TypeScript answers under `test/` were removed with Electron
// (tag `last-electron`). Do not edit a golden to make a test pass.
//! WLCC store (S9-4 step 2): pack set, identity, file name, `.id` text, exact source validation and order, ensure
//! (build, reopen, tamper, change, failure, cancel, single flight, publish over an open handle) and the wire shape.
//! Every test builds its own temp world, because the store state is process-wide.
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use serde_json::{json, Value};
use whmm_core::pack::PackGame;
use whmm_core::sha256::sha256_hex;
use whmm_core::vanilla_loc_cache::reader::VanillaLocCache;

use crate::vanilla_cache::{registry_key, CacheRegistry, COLLATION_UNSUPPORTED};
use crate::vanilla_db_store_tests::pack_bytes;
use crate::vanilla_loc_store::*;
use crate::{Backend, CommandError};

const GOLDEN: &str = include_str!("../../../../test/fixtures/vanillaLocCacheStoreGolden.json");

fn strings(value: &Value) -> Vec<String> {
    value.as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect()
}

fn loc_table(rows: &[(&str, &str)]) -> Vec<u8> {
    let mut out = vec![0xff, 0xfe, b'L', b'O', b'C', 0, 1, 0, 0, 0];
    out.extend_from_slice(&(rows.len() as i32).to_le_bytes());
    for (key, value) in rows {
        for text in [key, value] {
            out.extend_from_slice(&(text.encode_utf16().count() as u16).to_le_bytes());
            out.extend(text.encode_utf16().flat_map(|unit| unit.to_le_bytes()));
        }
        out.push(0);
    }
    out
}

struct World {
    dir: PathBuf,
    data: String,
    user: String,
    registry: CacheRegistry,
}

fn world(tag: &str) -> World {
    let dir = std::env::temp_dir().join(format!("whmm-wlcc-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for sub in ["data", "user"] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
    }
    let text = |name: &str| dir.join(name).to_string_lossy().into_owned();
    let w = World { data: text("data"), user: text("user"), registry: CacheRegistry::default(), dir };
    w.write_pack("local_en.pack", &[("text\\z.loc", loc_table(&[("shared", "en z"), ("only_en", "english")]))]);
    w.write_pack(
        "local_ge.pack",
        &[("text\\ge.loc", loc_table(&[("shared", "ge value"), ("only_ge", "german")])), ("db\\x\\data__", vec![1])],
    );
    w
}

impl World {
    fn write_pack(&self, name: &str, entries: &[(&str, Vec<u8>)]) {
        std::fs::write(self.dir.join("data").join(name), pack_bytes(entries)).unwrap();
    }
    fn pack_path(&self, name: &str) -> String {
        self.dir.join("data").join(name).to_string_lossy().into_owned()
    }
    fn args(&self, generation: u64) -> VanillaLocCacheEnsureArgs {
        VanillaLocCacheEnsureArgs {
            game: "wh3".into(),
            data_folder: self.data.clone(),
            pack_names: ["data.pack", "local_ge.pack", "local_en.pack", "local_fr.pack"].map(String::from).to_vec(),
            language: Some("de".into()),
            use_english_localizations: None,
            pack_paths: None,
            order: LocFileOrder::Gui,
            user_data_path: self.user.clone(),
            generation,
        }
    }
    fn run(&self, generation: u64) -> Result<VanillaLocCacheEnsureResult, CommandError> {
        ensure_loc_cache(&self.args(generation), &self.registry, &|| false)
    }
    fn packs(&self) -> Vec<String> {
        vec![self.pack_path("local_en.pack"), self.pack_path("local_ge.pack")]
    }
    fn bin(&self) -> String {
        let key = pack_set_key("wh3", &self.packs());
        self.dir.join("user").join(cache_file_name("wh3", &key)).to_string_lossy().into_owned()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn status(result: &Result<VanillaLocCacheEnsureResult, CommandError>) -> VanillaLocCacheEnsureStatus {
    result.as_ref().unwrap_or_else(|error| panic!("{error:?}")).status
}

use VanillaLocCacheEnsureStatus as S;

fn read_value(path: &str, key: &str) -> Option<String> {
    VanillaLocCache::open_path(std::path::Path::new(path)).unwrap().get(key).unwrap()
}

// ---------------------------------------------------------------------------------------------------------------
// Strings equal to TypeScript's

#[test]
fn localisation_pack_names_match_typescript() {
    let golden: Value = serde_json::from_str(GOLDEN).unwrap();
    let all: Vec<String> = [
        "data.pack", "local_ge.pack", "local_en_b.pack", "local_en.pack", "local_sp.pack", "local_kr.pack",
        "local_br.pack", "local_ja.pack", "local_jp.pack", "local_fr.pack", "local_ru2.pack", "local_ru.pack",
        "Local_pl.pack",
    ]
    .map(String::from)
    .to_vec();
    let cases = golden["packNames"].as_array().unwrap();
    assert!(cases.len() >= 13);
    for case in cases {
        let language = case["language"].as_str();
        let english = case["useEnglish"].as_bool().unwrap();
        assert_eq!(localisation_pack_names(&all, language, english), strings(&case["names"]), "{case}");
    }
}

#[test]
fn pack_set_keys_file_names_identity_and_stamp_match_typescript() {
    let golden: Value = serde_json::from_str(GOLDEN).unwrap();
    // The TypeScript strings were made on Windows: `path.resolve` there.
    if !cfg!(windows) {
        eprintln!("skipped: the golden holds Windows paths");
        return;
    }
    for case in golden["keys"].as_array().unwrap() {
        let paths = strings(&case["packPaths"]);
        let key = pack_set_key("wh3", &paths);
        assert_eq!(key, case["key"].as_str().unwrap(), "{paths:?}");
        assert_eq!(cache_file_name("wh3", &key), case["fileName"].as_str().unwrap());
    }
    // Missing packs: `<resolved>:missing`, resolved through `..`.
    let missing = ["C:\\whmm-s9-4-does-not-exist\\local_en.pack", "C:\\whmm-s9-4-does-not-exist\\..\\other\\local_ge.pack"]
        .map(String::from);
    assert_eq!(loc_cache_identity("wh3", &missing), golden["missingIdentity"].as_str().unwrap());
    assert_eq!(
        stamp_text(
            "0123456789abcdef0123456789abcdef01234567",
            &"ab".repeat(32),
            LOC_SOURCE_FORMAT,
            LOC_DECODER_REVISION,
            &"cd".repeat(32)
        ),
        golden["stamp"].as_str().unwrap()
    );
}

/// With `WHMM_S9_4_WLCC_WORLD` (made by `test/vanillaLocCache/storeGolden.node.test.ts`): Rust computes the same
/// identity, file name and fingerprints for the TS world and opens the TS-written `.bin` + `.id` as current.
#[test]
fn ts_written_files_open_as_current() {
    let Ok(root) = std::env::var("WHMM_S9_4_WLCC_WORLD") else {
        eprintln!("skipped: WHMM_S9_4_WLCC_WORLD is not set");
        return;
    };
    let ts: Value = serde_json::from_str(&std::fs::read_to_string(PathBuf::from(&root).join("ts.json")).unwrap()).unwrap();
    let names = strings(&ts["packNames"]);
    let data = ts["dataFolder"].as_str().unwrap();
    let paths: Vec<String> = names.iter().map(|n| format!("{data}\\{n}")).collect();

    assert_eq!(pack_set_key("wh3", &paths), ts["key"].as_str().unwrap());
    assert_eq!(loc_cache_identity("wh3", &paths), ts["identity"].as_str().unwrap());
    for (order, fingerprint, entries) in [
        (LocFileOrder::Gui, "guiFingerprint", "guiOrder"),
        (LocFileOrder::PackIndex, "packIndexFingerprint", "packIndexOrder"),
    ] {
        let set = index_exact_loc_pack_set(&paths, PackGame::Wh3, order).unwrap();
        assert_eq!(set.order_fingerprint, ts[fingerprint].as_str().unwrap(), "{fingerprint}");
        let got: Vec<Vec<String>> = set.packs.iter().map(|p| p.entries.clone()).collect();
        let want: Vec<Vec<String>> = ts[entries].as_array().unwrap().iter().map(strings).collect();
        assert_eq!(got, want, "{entries}");
    }

    let bin = ts["binPath"].as_str().unwrap();
    let stamp = format!("{bin}.id");
    assert!(bin.ends_with(ts["fileName"].as_str().unwrap()));
    let (bin_before, stamp_before) = (std::fs::read(bin).unwrap(), std::fs::read(&stamp).unwrap());
    let before = std::fs::metadata(bin).unwrap().modified().unwrap();
    assert_eq!(String::from_utf8(stamp_before.clone()).unwrap(), ts["stamp"].as_str().unwrap());

    let registry = CacheRegistry::default();
    let args = VanillaLocCacheEnsureArgs {
        game: "wh3".into(),
        data_folder: data.into(),
        pack_names: names.iter().cloned().chain(["db.pack".to_string()]).collect(),
        language: Some("de".into()),
        use_english_localizations: None,
        pack_paths: None,
        order: LocFileOrder::Gui,
        user_data_path: ts["userDataPath"].as_str().unwrap().into(),
        generation: 1,
    };
    let result = ensure_loc_cache(&args, &registry, &|| false).unwrap();
    assert_eq!(result.status, S::Opened, "{result:?}");
    assert_eq!(result.path.as_deref(), Some(bin));
    assert_eq!(result.identity.as_deref(), ts["identity"].as_str());
    assert_eq!(result.order_fingerprint.as_deref(), ts["guiFingerprint"].as_str());
    assert_eq!(std::fs::read(bin).unwrap(), bin_before, "a TS-written file is not rewritten");
    assert_eq!(std::fs::read(&stamp).unwrap(), stamp_before);
    assert_eq!(std::fs::metadata(bin).unwrap().modified().unwrap(), before);
    assert_eq!(read_value(bin, "b_key").as_deref(), Some("b value"));
}

// ---------------------------------------------------------------------------------------------------------------
// Exact source

#[test]
fn gui_order_uses_the_collator_and_pack_index_order_keeps_the_file_order() {
    let w = world("orders");
    let empty = loc_table(&[]);
    w.write_pack(
        "local_en.pack",
        &[
            ("text\\z.loc", empty.clone()),
            ("text\\a.loc", empty.clone()),
            ("text\\B.loc", empty.clone()),
            ("text\\_x.loc", empty.clone()),
            ("text\\Upper.LOC", empty.clone()),
            ("db\\t\\data__", vec![1]),
        ],
    );
    let paths = vec![w.pack_path("local_en.pack")];
    let gui = index_exact_loc_pack_set(&paths, PackGame::Wh3, LocFileOrder::Gui).unwrap();
    // `.LOC` is not a loc file under `gui` (case-sensitive); ICU puts punctuation first and ignores case at the top level.
    assert_eq!(gui.packs[0].entries, ["text\\_x.loc", "text\\a.loc", "text\\B.loc", "text\\z.loc"]);
    let indexed = index_exact_loc_pack_set(&paths, PackGame::Wh3, LocFileOrder::PackIndex).unwrap();
    assert_eq!(
        indexed.packs[0].entries,
        ["text\\z.loc", "text\\a.loc", "text\\B.loc", "text\\_x.loc", "text\\Upper.LOC"]
    );
    assert_ne!(gui.order_fingerprint, indexed.order_fingerprint);
    assert_eq!(gui.order_fingerprint.len(), 64);
    // The pack path in the spec is the resolved pack path.
    assert_eq!(gui.packs[0].path, crate::file_identity::canonical_path(&paths[0]));
}

fn source_error(w: &World, entries: &[(&str, Vec<u8>)], order: LocFileOrder) -> CommandError {
    w.write_pack("local_en.pack", entries);
    index_exact_loc_pack_set(&[w.pack_path("local_en.pack")], PackGame::Wh3, order).unwrap_err()
}

#[test]
fn invalid_and_duplicate_loc_paths_are_errors() {
    let w = world("validation");
    let p = w.pack_path("local_en.pack");
    let table = loc_table(&[]);
    for (name, code_message) in [
        ("..\\x.loc", format!("Invalid LOC path \"..\\\\x.loc\" in {p}")),
        ("a\\..\\x.loc", format!("Invalid LOC path \"a\\\\..\\\\x.loc\" in {p}")),
        ("c:\\x.loc", format!("Invalid LOC path \"c:\\\\x.loc\" in {p}")),
        ("\\lead.loc", format!("Invalid LOC path \"\\\\lead.loc\" in {p}")),
        ("/lead.loc", format!("Invalid LOC path \"/lead.loc\" in {p}")),
    ] {
        let error = source_error(&w, &[(name, table.clone())], LocFileOrder::Gui);
        assert_eq!(error.code, LOC_SOURCE_INVALID, "{name}");
        assert_eq!(error.message, code_message, "{name}");
    }
    // Duplicates compare the normalised, lower-cased path: `/` equals `\`, and case is ignored.
    let error = source_error(&w, &[("text\\a.loc", table.clone()), ("text//A.loc", table.clone())], LocFileOrder::PackIndex);
    assert_eq!(error.code, LOC_SOURCE_INVALID);
    assert_eq!(error.message, format!("Duplicate LOC path \"text//A.loc\" in {p}"));
    // Under `gui` order `A.loc` is not a loc name at all, so only the exact duplicate counts.
    w.write_pack("local_en.pack", &[("text\\a.loc", table.clone()), ("text//a.loc", table)]);
    let error = index_exact_loc_pack_set(std::slice::from_ref(&p), PackGame::Wh3, LocFileOrder::Gui).unwrap_err();
    assert_eq!(error.message, format!("Duplicate LOC path \"text//a.loc\" in {p}"));
    // A pack that is not a pack, or is missing, is an error too (TypeScript throws before the store runs).
    let error = index_exact_loc_pack_set(&[w.pack_path("missing.pack")], PackGame::Wh3, LocFileOrder::Gui).unwrap_err();
    assert_eq!(error.code, LOC_SOURCE_INVALID);
}

#[test]
fn a_non_ascii_loc_name_is_a_typed_refusal_under_gui_order_only() {
    let w = world("collation");
    let error = source_error(&w, &[("text\\\u{e9}.loc", loc_table(&[]))], LocFileOrder::Gui);
    assert_eq!(error.code, COLLATION_UNSUPPORTED);
    let set = index_exact_loc_pack_set(&[w.pack_path("local_en.pack")], PackGame::Wh3, LocFileOrder::PackIndex).unwrap();
    assert_eq!(set.packs[0].entries, ["text\\\u{e9}.loc"]);
}

// ---------------------------------------------------------------------------------------------------------------
// Ensure

#[test]
fn builds_publishes_the_bin_and_id_and_reopens() {
    let w = world("build");
    let result = w.run(1).unwrap();
    assert_eq!(result.status, S::Built, "{result:?}");
    let bin = w.bin();
    assert_eq!(result.path.as_deref(), Some(bin.as_str()));
    assert_eq!(result.identity.as_deref(), Some(loc_cache_identity("wh3", &w.packs()).as_str()));
    // English first, then German: German wins the shared key.
    assert_eq!(read_value(&bin, "shared").as_deref(), Some("ge value"));
    assert_eq!(read_value(&bin, "only_en").as_deref(), Some("english"));
    assert_eq!(read_value(&bin, "only_ge").as_deref(), Some("german"));

    // The `.id` text is the TypeScript `JSON.stringify` of the five fields, in order.
    let set = index_exact_loc_pack_set(&w.packs(), PackGame::Wh3, LocFileOrder::Gui).unwrap();
    let expected = stamp_text(
        &loc_cache_identity("wh3", &w.packs()),
        &sha256_hex(&std::fs::read(&bin).unwrap()),
        "packCore-exact-loc",
        "packCore-loc-v2",
        &set.order_fingerprint,
    );
    assert_eq!(std::fs::read_to_string(format!("{bin}.id")).unwrap(), expected);
    let positions: Vec<usize> = ["identity", "contentSha256", "sourceFormat", "decoderRevision", "orderFingerprint"]
        .map(|name| expected.find(&format!("\"{name}\":")).unwrap())
        .to_vec();
    assert!(positions.windows(2).all(|pair| pair[0] < pair[1]), "key order: {expected}");
    assert!(std::fs::read_dir(&w.user).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().contains("whmm-tmp")));
    assert!(w.registry.get(&registry_key(&bin)).is_some(), "the confirmed reader is held in the registry");

    // Confirmed: opened again without touching the file.
    let before = std::fs::metadata(&bin).unwrap().modified().unwrap();
    assert_eq!(status(&w.run(2)), S::Opened);
    // After the registry lets go, the stamp and the whole-file hash confirm it: still no rebuild.
    w.registry.clear();
    let again = w.run(3).unwrap();
    assert_eq!(again.status, S::Opened);
    assert_eq!(again.path.as_deref(), Some(bin.as_str()));
    assert_eq!(std::fs::metadata(&bin).unwrap().modified().unwrap(), before);
}

#[test]
fn a_tampered_bin_or_stamp_is_a_miss_and_is_rebuilt() {
    let w = world("tamper");
    assert_eq!(status(&w.run(1)), S::Built);
    let bin = w.bin();
    let good = std::fs::read(&bin).unwrap();

    // A second userData copy: the identity does not depend on userData, so the stamp still matches.
    let copy = w.dir.join("user2");
    std::fs::create_dir_all(&copy).unwrap();
    let copy_bin = copy.join(std::path::Path::new(&bin).file_name().unwrap());
    let copy_stamp = format!("{}.id", copy_bin.display());
    let mut args = w.args(4);
    args.user_data_path = copy.to_string_lossy().into_owned();
    let seed = |bytes: &[u8], stamp: &str| {
        std::fs::write(&copy_bin, bytes).unwrap();
        std::fs::write(&copy_stamp, stamp).unwrap();
    };
    let good_stamp = std::fs::read_to_string(format!("{bin}.id")).unwrap();

    // Untouched copy: current.
    seed(&good, &good_stamp);
    let registry = CacheRegistry::default();
    assert_eq!(ensure_loc_cache(&args, &registry, &|| false).unwrap().status, S::Opened);

    for (what, bytes, stamp) in [
        ("tampered bin", { let mut b = good.clone(); let last = b.len() - 1; b[last] ^= 1; b }, good_stamp.clone()),
        ("other fingerprint", good.clone(), good_stamp.replace("\"orderFingerprint\":\"", "\"orderFingerprint\":\"0")),
        ("other revision", good.clone(), good_stamp.replace("packCore-loc-v2", "packCore-loc-v1")),
        ("short hash", good.clone(), good_stamp.replace("\"contentSha256\":\"", "\"contentSha256\":\"A")),
        ("no stamp json", good.clone(), "not json".to_string()),
    ] {
        // A fresh state per case: a different generation root, and the registry is empty.
        let case_user = w.dir.join(format!("user-{}", what.replace(' ', "-")));
        std::fs::create_dir_all(&case_user).unwrap();
        let case_bin = case_user.join(std::path::Path::new(&bin).file_name().unwrap());
        std::fs::write(&case_bin, &bytes).unwrap();
        std::fs::write(format!("{}.id", case_bin.display()), &stamp).unwrap();
        let mut case_args = w.args(1);
        case_args.user_data_path = case_user.to_string_lossy().into_owned();
        let result = ensure_loc_cache(&case_args, &CacheRegistry::default(), &|| false).unwrap();
        assert_eq!(result.status, S::Built, "{what}: {result:?}");
        assert_eq!(std::fs::read(&case_bin).unwrap(), good, "{what}: rebuilt to the same bytes");
        assert_eq!(std::fs::read_to_string(format!("{}.id", case_bin.display())).unwrap(), good_stamp, "{what}");
    }
}

#[test]
fn a_changed_pack_rebuilds_over_the_open_reader() {
    let w = world("changed");
    assert_eq!(status(&w.run(1)), S::Built);
    let bin = w.bin();
    assert_eq!(read_value(&bin, "shared").as_deref(), Some("ge value"));
    // The registry still holds `bin` open; the identity changes, so the next ensure publishes over it.
    assert!(w.registry.get(&registry_key(&bin)).is_some());
    w.write_pack("local_ge.pack", &[("text\\ge.loc", loc_table(&[("shared", "ge changed value")]))]);
    let result = w.run(2).unwrap();
    assert_eq!(result.status, S::Built, "{result:?}");
    assert_eq!(read_value(&bin, "shared").as_deref(), Some("ge changed value"));
    assert_eq!(read_value(&bin, "only_ge"), None);
    // The name is keyed on the pack paths, so the same file was rewritten; the stamp follows.
    let stamp: Value = serde_json::from_str(&std::fs::read_to_string(format!("{bin}.id")).unwrap()).unwrap();
    assert_eq!(stamp["identity"], loc_cache_identity("wh3", &w.packs()));
}

#[test]
fn explicit_pack_paths_and_the_english_switch_pick_the_same_files() {
    let w = world("paths");
    let mut args = w.args(1);
    args.use_english_localizations = Some(true);
    // English only: the file name is that of the single English pack.
    let english = ensure_loc_cache(&args, &w.registry, &|| false).unwrap();
    assert_eq!(english.status, S::Built, "{english:?}");
    let path = english.path.unwrap();
    assert!(path.ends_with(&cache_file_name("wh3", &pack_set_key("wh3", &[w.pack_path("local_en.pack")]))));
    assert_eq!(read_value(&path, "shared").as_deref(), Some("en z"));

    let mut explicit = w.args(2);
    explicit.pack_paths = Some(w.packs());
    explicit.data_folder = String::new();
    let result = ensure_loc_cache(&explicit, &w.registry, &|| false).unwrap();
    assert_eq!(result.status, S::Built, "{result:?}");
    assert_eq!(result.path.as_deref(), Some(w.bin().as_str()));
    // No data folder and no explicit paths: nothing to take the packs from.
    let mut none = w.args(3);
    none.data_folder = String::new();
    assert_eq!(status(&ensure_loc_cache(&none, &w.registry, &|| false)), S::Unavailable);
}

#[test]
fn a_failed_build_is_abandoned_for_the_session_without_a_counter() {
    let w = world("failed");
    w.write_pack("local_en.pack", &[("text\\z.loc", vec![1, 2, 3])]);
    let first = w.run(1).unwrap();
    assert_eq!(first.status, S::Failed, "{first:?}");
    assert!(first.detail.is_some());
    assert!(!std::path::Path::new(&w.bin()).exists());
    // No retry: one failure blocks the identity.
    assert_eq!(status(&w.run(2)), S::Abandoned);
    // A changed pack is another identity.
    w.write_pack("local_en.pack", &[("text\\z.loc", loc_table(&[("k", "v")]))]);
    assert_eq!(status(&w.run(3)), S::Built);
}

#[test]
fn a_cancelled_or_superseded_request_builds_and_publishes_nothing() {
    let w = world("cancel");
    assert_eq!(status(&ensure_loc_cache(&w.args(5), &w.registry, &|| true)), S::Cancelled);
    assert!(!std::path::Path::new(&w.bin()).exists());
    // Generation 5 is now the latest for this userData root: an older request is superseded.
    assert_eq!(status(&w.run(4)), S::Cancelled);
    assert!(!std::path::Path::new(&w.bin()).exists());
    // Cancelled while the build runs: the closure flips on its third call (after the start checks).
    let calls = AtomicUsize::new(0);
    let result = ensure_loc_cache(&w.args(6), &w.registry, &|| calls.fetch_add(1, Ordering::SeqCst) >= 3).unwrap();
    assert_eq!(result.status, S::Cancelled, "{result:?}");
    assert!(!std::path::Path::new(&w.bin()).exists(), "no file is published after a cancel");
    // A cancel is not a failure: the next request builds.
    assert_eq!(status(&w.run(7)), S::Built);
}

#[test]
fn a_second_caller_shares_the_build_in_flight() {
    let w = world("flight");
    let calls = AtomicUsize::new(0);
    let leader_building = AtomicBool::new(false);
    let (leader, follower) = std::thread::scope(|scope| {
        let leader = scope.spawn(|| {
            ensure_loc_cache(&w.args(1), &w.registry, &|| {
                // The first calls are the start checks; the next one is inside the build, with the flight registered.
                if calls.fetch_add(1, Ordering::SeqCst) == 1 {
                    leader_building.store(true, Ordering::SeqCst);
                    std::thread::sleep(std::time::Duration::from_millis(400));
                }
                false
            })
        });
        while !leader_building.load(Ordering::SeqCst) {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let follower = scope.spawn(|| w.run(1));
        (leader.join().unwrap(), follower.join().unwrap())
    });
    assert_eq!(status(&leader), S::Built, "{leader:?}");
    assert_eq!(status(&follower), S::Built, "{follower:?}");
    assert_eq!(leader.unwrap(), follower.unwrap());
}

#[tokio::test]
async fn the_command_returns_the_wire_shape_and_emits_no_progress() {
    #[derive(Default)]
    struct Collect(std::sync::Mutex<Vec<String>>);
    impl crate::EventSink for Collect {
        fn emit(&self, name: &str, _payload_json: String) {
            self.0.lock().unwrap().push(name.to_string());
        }
    }
    let w = world("command");
    let sink = Arc::new(Collect::default());
    let backend = Backend::new("1.0.0", sink.clone());
    let args = json!({
        "game": "wh3", "dataFolder": w.data, "packNames": ["local_en.pack", "local_ge.pack", "db.pack"],
        "language": "de", "order": "gui", "userDataPath": w.user, "generation": 1
    });
    let answer: Value =
        serde_json::from_str(&backend.call("vanilla_loc_cache_ensure", &args.to_string(), Some("req-1")).await.unwrap())
            .unwrap();
    assert_eq!(answer["status"], "built");
    assert_eq!(answer["path"], w.bin());
    assert_eq!(answer["identity"], loc_cache_identity("wh3", &w.packs()));
    assert_eq!(answer["orderFingerprint"].as_str().unwrap().len(), 64);
    assert!(answer.get("detail").is_none());
    assert!(sink.0.lock().unwrap().is_empty(), "the loc store reports no progress");
    let again: Value =
        serde_json::from_str(&backend.call("vanilla_loc_cache_ensure", &args.to_string(), None).await.unwrap()).unwrap();
    assert_eq!(again["status"], "opened");
    let bad = json!({ "game": "wh3", "dataFolder": w.data, "packNames": [], "order": "sideways", "userDataPath": w.user, "generation": 1 });
    assert!(backend.call("vanilla_loc_cache_ensure", &bad.to_string(), None).await.is_err());
}
