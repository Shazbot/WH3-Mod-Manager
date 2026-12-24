// Frozen fixtures: the Vitest writers of the recorded TypeScript answers under `test/` were removed with Electron
// (tag `last-electron`). Do not edit a golden to make a test pass.
//! `mixer_startpos_trim` (S22-1): the cache key bytes against the S22-0 goldens, the removal set, the override check,
//! the cache hit and the shared build, prune order, stale temps and cancellation at every checkpoint of a build.
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use whmm_core::sha256::sha256_hex;
use whmm_esf::cancel::CancelCheck;

use crate::backend::CommandContext;
use crate::events::EventSink;
use crate::mixer_startpos::{
    build_for_test, cache_key_json, plan_for_test, MixerModArg, MixerStartposTrimArgs,
};
use crate::packs::tests::{build_pack, temp_dir, Entry};
use crate::Backend;

const MINI_STARTPOS: &[u8] =
    include_bytes!("../../whmm-esf/tests/fixtures/mini_startpos.compressed.esf");
const MINI_REMOVED: &[u8] =
    include_bytes!("../../whmm-esf/tests/fixtures/mini_removed.compressed.esf");
const KEY_GOLDEN: &str = include_str!("../../../../test/fixtures/s22MixerStartposGolden.json");
const STARTPOS: &str = "campaigns\\wh3_main_combi\\startpos.esf";

#[derive(Default)]
struct Recorder(Mutex<Vec<(String, Value)>>);

impl EventSink for Recorder {
    fn emit(&self, name: &str, payload_json: String) {
        self.0.lock().unwrap().push((
            name.to_string(),
            serde_json::from_str(&payload_json).unwrap(),
        ));
    }
}

fn header(rows: u32) -> Vec<u8> {
    let mut out = vec![0xfc, 0xfd, 0xfe, 0xff];
    out.extend_from_slice(&0i32.to_le_bytes());
    out.push(1);
    out.extend_from_slice(&rows.to_le_bytes());
    out
}

/// A `factions_tables` file: `key` (StringU8) and `is_rebel` (Boolean).
fn factions_table(keys: &[&str]) -> Vec<u8> {
    let mut out = header(keys.len() as u32);
    for key in keys {
        out.extend_from_slice(&(key.len() as u16).to_le_bytes());
        out.extend_from_slice(key.as_bytes());
        out.push(0);
    }
    out
}

fn schema(dir: &Path) -> String {
    let field = |name: &str, kind: &str, key: bool| {
        json!({"name": name, "field_type": kind, "is_key": key, "default_value": "", "is_filename": false,
               "is_reference": [], "description": "", "ca_order": 0, "is_bitwise": 0, "enum_values": {}})
    };
    let definitions = json!({"factions_tables": [{"version": 0, "fields": [field("key", "StringU8", true), field("is_rebel", "Boolean", false)]}]});
    let path = dir.join("schema_wh3.json.zst");
    std::fs::write(
        &path,
        whmm_core::zstd_codec::compress(
            json!({ "definitions": definitions }).to_string().as_bytes(),
            3,
        )
        .unwrap(),
    )
    .unwrap();
    path.to_string_lossy().into_owned()
}

fn write_pack(
    path: &Path,
    keys: Option<&[&str]>,
    startpos: Option<(&'static str, &[u8])>,
) -> String {
    let mut entries = Vec::new();
    if let Some(keys) = keys {
        entries.push(Entry {
            name: "db\\factions_tables\\data__",
            payload: factions_table(keys),
        });
    }
    if let Some((name, bytes)) = startpos {
        entries.push(Entry {
            name,
            payload: bytes.to_vec(),
        });
    }
    if entries.is_empty() {
        entries.push(Entry {
            name: "text\\placeholder.txt",
            payload: b"x".to_vec(),
        });
    }
    std::fs::write(path, build_pack(&entries)).unwrap();
    path.to_string_lossy().into_owned()
}

struct World {
    dir: PathBuf,
    args: MixerStartposTrimArgs,
}

impl World {
    /// Mixer (keys `mixer`, the mini startpos) plus `others` (name, keys, startpos entry), and an empty `db.pack`.
    fn new(
        tag: &str,
        mixer: &[&str],
        others: &[(&str, &[&str], Option<&'static str>, bool)],
        before_mixer: usize,
    ) -> World {
        let dir = temp_dir(tag);
        let mods_dir = dir.join("mods");
        std::fs::create_dir_all(&mods_dir).unwrap();
        let mut mods: Vec<MixerModArg> = Vec::new();
        let mixer_path = write_pack(
            &mods_dir.join("!b_mixer.pack"),
            Some(mixer),
            Some((STARTPOS, MINI_STARTPOS)),
        );
        let mixer_mod = MixerModArg {
            name: "!b_mixer.pack".into(),
            path: mixer_path,
            has_startpos: None,
            last_changed_local: Some(1_700_000_000_123.5),
        };
        for (name, keys, startpos, flag) in others {
            let path = write_pack(
                &mods_dir.join(name),
                Some(keys),
                startpos.map(|entry| (entry, MINI_STARTPOS)),
            );
            mods.push(MixerModArg {
                name: name.to_string(),
                path,
                has_startpos: Some(*flag),
                last_changed_local: None,
            });
        }
        mods.insert(before_mixer.min(mods.len()), mixer_mod);
        let vanilla = write_pack(&mods_dir.join("db.pack"), Some(&[]), None);
        let args = MixerStartposTrimArgs {
            game: "wh3".into(),
            schema_path: schema(&dir),
            mixer_path: None,
            sorted_mods: mods,
            vanilla_pack_paths: vec![vanilla],
            cache_dir: dir
                .join("userData")
                .join("mixer-startpos")
                .to_string_lossy()
                .into_owned(),
            campaign: "wh3_main_combi".into(),
        };
        World { dir, args }
    }

    fn cache_files(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&self.args.cache_dir)
            .map(|rd| {
                rd.flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }
}

async fn trim(
    backend: &Backend,
    args: &MixerStartposTrimArgs,
    id: &str,
) -> Result<Value, crate::CommandError> {
    backend
        .call(
            "mixer_startpos_trim",
            &args_json(args).to_string(),
            Some(id),
        )
        .await
        .map(|t| serde_json::from_str(&t).unwrap())
}

fn args_json(args: &MixerStartposTrimArgs) -> Value {
    json!({
        "game": args.game, "schemaPath": args.schema_path, "mixerPath": args.mixer_path,
        "sortedMods": args.sorted_mods.iter().map(|m| json!({
            "name": m.name, "path": m.path, "hasStartpos": m.has_startpos, "lastChangedLocal": m.last_changed_local})).collect::<Vec<_>>(),
        "vanillaPackPaths": args.vanilla_pack_paths, "cacheDir": args.cache_dir, "campaign": args.campaign,
    })
}

fn recorder_backend() -> (Backend, Arc<Recorder>) {
    let recorder = Arc::new(Recorder::default());
    (Backend::new("t", recorder.clone()), recorder)
}

fn events_named(recorder: &Recorder, name: &str) -> Vec<Value> {
    recorder
        .0
        .lock()
        .unwrap()
        .iter()
        .filter(|(n, _)| n == name)
        .map(|(_, v)| v.clone())
        .collect()
}

#[test]
fn cache_key_text_and_hash_match_the_typescript_goldens() {
    let golden: Value = serde_json::from_str(KEY_GOLDEN).unwrap();
    let cases = golden["keyCases"].as_array().unwrap();
    assert!(cases.len() >= 14);
    for case in cases {
        let input = &case["input"];
        let keys: Vec<String> = input["keys"]
            .as_array()
            .unwrap()
            .iter()
            .map(|k| k.as_str().unwrap().to_string())
            .collect();
        // `lastChangedLocal ?? mtimeMs`: null or absent falls to the mtime
        let time = input
            .get("lastChangedLocal")
            .and_then(Value::as_f64)
            .unwrap_or_else(|| input["mtimeMs"].as_f64().unwrap());
        let json = cache_key_json(
            input["path"].as_str().unwrap(),
            input["size"].as_u64().unwrap(),
            time,
            "wh3_main_combi",
            &keys,
        );
        assert_eq!(json, case["json"].as_str().unwrap(), "{}", case["id"]);
        assert_eq!(
            sha256_hex(json.as_bytes()),
            case["sha256"].as_str().unwrap(),
            "{}",
            case["id"]
        );
    }
    // the real Mixer: the file the TypeScript wrote is named by this hash
    assert!(cache_key_json("a", 1, -0.0, "c", &[]).contains(",1,0,"));
}

#[tokio::test]
async fn builds_then_hits_and_matches_the_fixture_bytes() {
    let w = World::new(
        "builds",
        &["faction_00", "faction_06", "faction_07", "faction_09"],
        &[("other.pack", &["faction_11"], None, false)],
        1,
    );
    let (backend, recorder) = recorder_backend();
    let first = trim(&backend, &w.args, "r1").await.unwrap();
    assert_eq!(first["status"], "built");
    assert_eq!(first["keyCount"], 4);
    assert_eq!(first["mixerKeyCount"], 4);
    assert_eq!(first["removedCount"], 3);
    assert_eq!(first["keptRegionOwners"], json!(["faction_00"]));
    assert_eq!(
        first["logs"],
        json!(["Mixer startpos: removed 3 factions, kept 1 region owners"])
    );
    let path = PathBuf::from(first["path"].as_str().unwrap());
    assert_eq!(std::fs::read(&path).unwrap(), MINI_REMOVED);
    assert_eq!(
        w.cache_files(),
        vec![path.file_name().unwrap().to_string_lossy().into_owned()]
    );
    let progress = events_named(&recorder, "mixer_startpos_progress");
    assert_eq!(progress.len(), 1);
    assert_eq!(progress[0]["requestId"], "r1");
    assert_eq!(
        progress[0]["message"],
        "Removing 4 unused Mixer factions (first time takes ~15 s)"
    );
    assert_eq!(
        progress[0]["log"],
        "Mixer startpos: 4 Mixer factions, 4 unused"
    );

    let second = trim(&backend, &w.args, "r2").await.unwrap();
    assert_eq!(second["status"], "cached");
    assert_eq!(second["path"], first["path"]);
    assert_eq!(
        second["logs"],
        json!(["Mixer startpos: 4 Mixer factions, 4 unused"])
    );
    assert_eq!(
        events_named(&recorder, "mixer_startpos_progress").len(),
        1,
        "a hit sends no progress"
    );
    std::fs::remove_dir_all(&w.dir).unwrap();
}

#[tokio::test]
async fn the_cache_file_name_is_the_hash_of_the_key_text() {
    let w = World::new(
        "keyname",
        &["faction_06", "faction_07", "faction_09"],
        &[],
        0,
    );
    let (backend, _) = recorder_backend();
    let result = trim(&backend, &w.args, "r").await.unwrap();
    let mixer = &w.args.sorted_mods[0];
    let size = std::fs::metadata(&mixer.path).unwrap().len();
    let keys: Vec<String> = ["faction_06", "faction_07", "faction_09"]
        .iter()
        .map(|k| k.to_string())
        .collect();
    let text = cache_key_json(
        &mixer.path,
        size,
        mixer.last_changed_local.unwrap(),
        "wh3_main_combi",
        &keys,
    );
    let expected =
        Path::new(&w.args.cache_dir).join(format!("{}.esf", sha256_hex(text.as_bytes())));
    assert_eq!(result["path"], expected.to_string_lossy().as_ref());
    // a key from the other side of the sort order: UTF-16 code units, not Unicode scalar order
    let mut sorted = vec![
        "\u{ff5e}z".to_string(),
        "\u{1d49c}x".to_string(),
        "Zed".to_string(),
        "\u{e9}".to_string(),
    ];
    sorted.sort_by(|a, b| whmm_core::js::cmp_utf16(a, b));
    assert_eq!(sorted, ["Zed", "\u{e9}", "\u{1d49c}x", "\u{ff5e}z"]);
    std::fs::remove_dir_all(&w.dir).unwrap();
}

#[tokio::test]
async fn nothing_to_do_cases() {
    let (backend, recorder) = recorder_backend();
    // no Mixer
    let mut w = World::new("none1", &["faction_06"], &[], 0);
    w.args.sorted_mods.remove(0);
    let result = trim(&backend, &w.args, "a").await.unwrap();
    assert_eq!(
        (result["status"].as_str(), result["reason"].as_str()),
        (Some("none"), Some("noMixer"))
    );
    std::fs::remove_dir_all(&w.dir).unwrap();
    // Mixer without factions_tables keys
    let w = World::new("none2", &[], &[], 0);
    let result = trim(&backend, &w.args, "b").await.unwrap();
    assert_eq!(result["reason"], "noKeys");
    assert_eq!(
        result["logs"],
        json!(["Mixer startpos: no factions_tables keys read from !b_mixer.pack; skipping"])
    );
    std::fs::remove_dir_all(&w.dir).unwrap();
    // every Mixer key is used by another mod (before and after Mixer count) or vanilla
    let w = World::new(
        "none3",
        &["faction_06", "faction_07"],
        &[
            ("a.pack", &["faction_06"], None, false),
            ("z.pack", &["faction_07"], None, false),
        ],
        1,
    );
    let result = trim(&backend, &w.args, "c").await.unwrap();
    assert_eq!(result["reason"], "nothingToRemove");
    assert_eq!(
        result["logs"],
        json!(["Mixer startpos: 2 Mixer factions, 0 unused"])
    );
    assert!(
        !Path::new(&w.args.cache_dir).exists(),
        "no cache dir is made before a build"
    );
    std::fs::remove_dir_all(&w.dir).unwrap();
    assert!(events_named(&recorder, "mixer_startpos_progress").is_empty());
}

#[tokio::test]
async fn only_a_flagged_mod_before_mixer_overrides_the_startpos() {
    let (backend, _) = recorder_backend();
    let keys: &[&str] = &["faction_00"];
    // flagged, with the file, sorted before: overridden (the first of two wins)
    let w = World::new(
        "ovr1",
        &["faction_06", "faction_07", "faction_09"],
        &[
            (
                "ovr1.pack",
                keys,
                Some("Campaigns/WH3_Main_Combi/StartPos.esf"),
                true,
            ),
            ("ovr2.pack", keys, Some(STARTPOS), true),
        ],
        2,
    );
    let result = trim(&backend, &w.args, "a").await.unwrap();
    assert_eq!(result["status"], "overridden");
    assert_eq!(result["modName"], "ovr1.pack");
    assert_eq!(
        result["toast"],
        "Not removing unused factions: ovr1.pack overrides Mixer's startpos"
    );
    std::fs::remove_dir_all(&w.dir).unwrap();
    // flag false (file present), flag true without the file, and a flagged mod after Mixer: no override
    for (tag, flag, entry, position) in [
        ("ovr2", false, Some(STARTPOS), 1),
        ("ovr3", true, None, 1),
        ("ovr4", true, Some(STARTPOS), 0),
    ] {
        let w = World::new(
            tag,
            &["faction_06", "faction_07", "faction_09"],
            &[("ovr.pack", keys, entry, flag)],
            position,
        );
        let result = trim(&backend, &w.args, tag).await.unwrap();
        assert_eq!(result["status"], "built", "{tag}");
        std::fs::remove_dir_all(&w.dir).unwrap();
    }
    // an unreadable flagged pack is an error (the adapter shows the warning toast), not "no override"
    let w = World::new(
        "ovr5",
        &["faction_06"],
        &[("bad.pack", keys, None, true)],
        1,
    );
    std::fs::write(&w.args.sorted_mods[0].path, b"not a pack at all").unwrap();
    let error = trim(&backend, &w.args, "e").await.unwrap_err();
    assert_eq!(error.code, "INTERNAL");
    std::fs::remove_dir_all(&w.dir).unwrap();
}

#[tokio::test]
async fn failures_keep_the_typescript_texts_and_leave_no_temp_or_output() {
    let (backend, recorder) = recorder_backend();
    // Mixer without its startpos entry: the progress event still precedes the error
    let w = World::new("fail1", &["faction_06"], &[], 0);
    write_pack(
        Path::new(&w.args.sorted_mods[0].path),
        Some(&["faction_06"]),
        None,
    );
    let error = trim(&backend, &w.args, "a").await.unwrap_err();
    assert_eq!(error.message, format!("!b_mixer.pack has no {STARTPOS}"));
    assert_eq!(events_named(&recorder, "mixer_startpos_progress").len(), 1);
    assert_eq!(w.cache_files(), Vec::<String>::new());
    std::fs::remove_dir_all(&w.dir).unwrap();
    // every Mixer key owns a region: the native message, no file, no temp, and the next call tries again
    let w = World::new("fail2", &["faction_00"], &[], 0);
    for round in 0..2 {
        let error = trim(&backend, &w.args, &format!("b{round}"))
            .await
            .unwrap_err();
        assert_eq!(
            error.message,
            "No removable factions remain after keeping region owners."
        );
        assert_eq!(w.cache_files(), Vec::<String>::new());
    }
    std::fs::remove_dir_all(&w.dir).unwrap();
}

#[tokio::test]
async fn concurrent_calls_share_one_build() {
    let w = World::new(
        "concurrent",
        &["faction_06", "faction_07", "faction_09"],
        &[],
        0,
    );
    let (backend, recorder) = recorder_backend();
    let (a, b) = tokio::join!(trim(&backend, &w.args, "a"), trim(&backend, &w.args, "b"));
    let (a, b) = (a.unwrap(), b.unwrap());
    assert_eq!(
        events_named(&recorder, "mixer_startpos_progress").len(),
        1,
        "one toast for both callers"
    );
    assert_eq!(a["status"], "built");
    assert_eq!(b["status"], "built");
    assert_eq!(a["path"], b["path"]);
    assert_eq!(w.cache_files().len(), 1);
    let owner_logs = |v: &Value| v["logs"][0].as_str().unwrap().to_string();
    let mut logs = [owner_logs(&a), owner_logs(&b)];
    logs.sort();
    assert_eq!(
        logs,
        [
            "Mixer startpos: 3 Mixer factions, 3 unused",
            "Mixer startpos: removed 3 factions, kept 0 region owners"
        ]
    );
    assert!(backend.shared.mixer_startpos_idle());
    std::fs::remove_dir_all(&w.dir).unwrap();
}

fn set_mtime(path: &Path, seconds: u64) {
    let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
    file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds))
        .unwrap();
}

#[tokio::test]
async fn prune_keeps_the_built_file_and_the_two_newest_others_with_name_order_ties_and_stale_temps_go(
) {
    let w = World::new("prune", &["faction_06", "faction_07", "faction_09"], &[], 0);
    let dir = PathBuf::from(&w.args.cache_dir);
    std::fs::create_dir_all(&dir).unwrap();
    let seed = [
        ("o.esf", 1),
        ("t3.esf", 5),
        ("t1.esf", 5),
        ("t2.esf", 5),
        ("n.esf", 6),
        ("x.tmp", 9),
        ("y.input", 9),
        ("note.txt", 9),
    ];
    for (name, offset) in seed {
        std::fs::write(dir.join(name), name).unwrap();
        set_mtime(&dir.join(name), 1_690_000_000 + offset);
    }
    for stale in ["dead.esf.tmp", "dead.esf.input"] {
        std::fs::write(dir.join(stale), stale).unwrap();
    }
    let (backend, _) = recorder_backend();
    let result = trim(&backend, &w.args, "p").await.unwrap();
    let built = Path::new(result["path"].as_str().unwrap())
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    // 3 files in all: the built one, then newest first (n), the tie at 5 broken by name (t1)
    let mut expected = vec![
        built,
        "n.esf".into(),
        "t1.esf".into(),
        "x.tmp".into(),
        "y.input".into(),
        "note.txt".into(),
    ];
    expected.sort();
    assert_eq!(w.cache_files(), expected);
    std::fs::remove_dir_all(&w.dir).unwrap();
}

/// A check that turns true from its `at`-th call on.
fn cancel_at(at: usize) -> (CancelCheck, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    (
        Arc::new(move || seen.fetch_add(1, Ordering::SeqCst) + 1 >= at),
        calls,
    )
}

#[test]
fn cancelling_a_build_at_any_checkpoint_leaves_no_output_and_no_temp() {
    let w = World::new(
        "cancel",
        &["faction_06", "faction_07", "faction_09"],
        &[],
        0,
    );
    let ctx = CommandContext::for_test();
    let plan = match plan_for_test(&ctx, &w.args).unwrap() {
        Some(plan) => plan,
        None => panic!("a build plan"),
    };
    // count the checks of an uncancelled run, on a copy of the world so the directory starts empty each time
    let (never, calls) = cancel_at(usize::MAX);
    build_for_test(&ctx, &w.args, &plan, never).unwrap();
    let total = calls.load(Ordering::SeqCst);
    assert!(total >= 25, "{total}");
    let built = std::fs::read(&plan.cache_file).unwrap();
    assert_eq!(built, MINI_REMOVED);
    for at in 1..=total {
        let _ = std::fs::remove_dir_all(&w.args.cache_dir);
        let (check, _) = cancel_at(at);
        let error = build_for_test(&ctx, &w.args, &plan, check).unwrap_err();
        assert_eq!(error.code, "CANCELLED", "checkpoint {at} of {total}");
        assert_eq!(
            w.cache_files(),
            Vec::<String>::new(),
            "checkpoint {at}: output or temp left behind"
        );
    }
    std::fs::remove_dir_all(&w.dir).unwrap();
}

#[tokio::test]
async fn a_cancelled_request_stops_with_cancelled_and_frees_the_cache_file() {
    let w = World::new(
        "cancel2",
        &["faction_06", "faction_07", "faction_09"],
        &[],
        0,
    );
    let (backend, _) = recorder_backend();
    let ctx = CommandContext::for_test_on_backend(backend.clone(), "x");
    ctx.cancel_for_test();
    let error = crate::mixer_startpos::mixer_startpos_trim(ctx, w.args.clone())
        .await
        .unwrap_err();
    assert_eq!(error.code, "CANCELLED");
    assert_eq!(w.cache_files(), Vec::<String>::new());
    // nothing stays "in flight": the next call builds
    assert!(backend.shared.mixer_startpos_idle());
    assert_eq!(
        trim(&backend, &w.args, "y").await.unwrap()["status"],
        "built"
    );
    std::fs::remove_dir_all(&w.dir).unwrap();
}

/// Opt-in (WHMM_S22_REAL=1): the recorded real-data oracle (`WHMM_S22_ORACLE`, outside the repo). The key text of the
/// installed Mixer (its path, size, mtime and the 254 removal keys) must hash to the name of the file the TypeScript wrote.
#[test]
fn real_oracle_cache_key() {
    if std::env::var("WHMM_S22_REAL").as_deref() != Ok("1") {
        return;
    }
    let path = std::env::var("WHMM_S22_ORACLE")
        .unwrap_or_else(|_| "K:\\wh3mods\\rust-port-handoff-4-files\\s22\\real-oracle.json".into());
    let oracle: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let keys: Vec<String> = oracle["removalKeys"]
        .as_array()
        .unwrap()
        .iter()
        .map(|k| k.as_str().unwrap().to_string())
        .collect();
    let mixer = &oracle["mixer"];
    let text = cache_key_json(
        mixer["path"].as_str().unwrap(),
        mixer["size"].as_u64().unwrap(),
        mixer["mtimeMs"].as_f64().unwrap(),
        "wh3_main_combi",
        &keys,
    );
    assert_eq!(
        text.len() as u64,
        oracle["cacheKeyJsonLength"].as_u64().unwrap()
    );
    assert_eq!(
        sha256_hex(text.as_bytes()),
        oracle["cacheKeyHash"].as_str().unwrap()
    );
    assert!(oracle["cacheFileName"]
        .as_str()
        .unwrap()
        .starts_with("b0fb9c00"));
    assert_eq!(
        format!("{}.esf", sha256_hex(text.as_bytes())),
        oracle["cacheFileName"].as_str().unwrap()
    );
}
