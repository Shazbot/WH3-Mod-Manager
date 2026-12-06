//! WDBC store (S9-4 step 1): ensure, policy, single flight, cancel, publish with an open handle, corrupt discard.
//! Every test builds its own temp world (data folder, userData, schema), because the store state is process-wide.
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use whmm_core::vanilla_db_cache::frame;
use whmm_core::vanilla_db_cache::reader::{DbCacheIdentity, VanillaDbCache, DEFAULT_DECODED_CACHE_BYTES};

use crate::vanilla_cache::*;
use crate::{Backend, CommandError};

type Progress = (String, f64, String, Option<String>);

struct World {
    dir: PathBuf,
    data: String,
    user: String,
    schema: String,
    registry: CacheRegistry,
}

fn units(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(|unit| unit.to_le_bytes()).collect()
}

fn db_table(rows: &[(&str, i32)]) -> Vec<u8> {
    let mut out = vec![0u8];
    out.extend_from_slice(&(rows.len() as i32).to_le_bytes());
    for (text, number) in rows {
        out.extend_from_slice(&(text.encode_utf16().count() as u16).to_le_bytes());
        out.extend_from_slice(&units(text));
        out.extend_from_slice(&number.to_le_bytes());
    }
    out
}

pub(crate) fn pack_bytes(entries: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut index = Vec::new();
    for (name, payload) in entries {
        index.extend_from_slice(&(payload.len() as i32).to_le_bytes());
        index.push(0);
        index.extend_from_slice(name.as_bytes());
        index.push(0);
    }
    let mut out = b"PFH5".to_vec();
    for number in [3i32, 0, 0, entries.len() as i32, index.len() as i32] {
        out.extend_from_slice(&number.to_le_bytes());
    }
    out.extend_from_slice(&[0xff, 0xff, 0xff, 0x7f]);
    out.extend_from_slice(&index);
    for (_, payload) in entries {
        out.extend_from_slice(payload);
    }
    out
}

const TABLES: [&str; 4] = ["a_tables", "B_tables", "c_tables", "t_tables"];

fn schema_zst() -> Vec<u8> {
    let definitions: serde_json::Map<String, Value> = TABLES
        .iter()
        .map(|name| {
            (
                name.to_string(),
                json!([{ "version": 0, "fields": [
                    { "name": "k", "field_type": "StringU16", "is_key": true },
                    { "name": "n", "field_type": "I32", "is_key": false }
                ] }]),
            )
        })
        .collect();
    whmm_core::zstd_codec::compress(json!({ "definitions": definitions }).to_string().as_bytes(), 3).unwrap()
}

fn default_pack() -> Vec<u8> {
    pack_bytes(&[
        ("db\\t_tables\\data__", db_table(&[("x", 1), ("y", 2)])),
        ("db\\a_tables\\data__", db_table(&[("z", 3)])),
        ("text\\readme.txt", b"hello".to_vec()),
    ])
}

/// Sets a file's modification time to `seconds` ago (this also moves its change time, like a real touch).
fn set_age(path: &std::path::Path, seconds: u64) {
    let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
    file.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(seconds)).unwrap();
}

fn world(tag: &str) -> World {
    let dir = std::env::temp_dir().join(format!("whmm-wdbc-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for sub in ["data", "user"] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
    }
    std::fs::write(dir.join("data").join("db.pack"), default_pack()).unwrap();
    std::fs::write(dir.join("schema_wh3.json.zst"), schema_zst()).unwrap();
    // A db.pack modified within the last 2 s counts as being written (step 4), so a world's pack starts an hour old.
    set_age(&dir.join("data").join("db.pack"), 3600);
    let text = |name: &str| dir.join(name).to_string_lossy().into_owned();
    World {
        data: text("data"),
        user: text("user"),
        schema: text("schema_wh3.json.zst"),
        registry: CacheRegistry::default(),
        dir,
    }
}

impl World {
    fn pack_path(&self) -> PathBuf {
        self.dir.join("data").join("db.pack")
    }
    fn args(&self, generation: u64) -> VanillaDbCacheEnsureArgs {
        VanillaDbCacheEnsureArgs {
            game: "wh3".into(),
            data_folder: self.data.clone(),
            db_pack_name: "db.pack".into(),
            schema_path: self.schema.clone(),
            user_data_path: self.user.clone(),
            generation,
        }
    }
    fn cache_path(&self) -> String {
        wdbc_cache_path(&self.user, "wh3")
    }
    fn run(&self, generation: u64) -> (Result<VanillaDbCacheEnsureResult, CommandError>, Vec<Progress>) {
        self.run_with(generation, |_| {}, &|| false)
    }
    fn run_with(
        &self,
        generation: u64,
        mut on_progress: impl FnMut(&str),
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> (Result<VanillaDbCacheEnsureResult, CommandError>, Vec<Progress>) {
        let mut progress: Vec<Progress> = Vec::new();
        let result = ensure_db_cache(
            &self.args(generation),
            &self.registry,
            &mut |phase, percent, status, detail| {
                progress.push((phase.into(), percent, status.into(), detail));
                on_progress(phase);
            },
            cancelled,
        );
        (result, progress)
    }
    fn identity_key(&self) -> String {
        frame::identity_key(&self.core_identity())
    }
    fn core_identity(&self) -> DbCacheIdentity {
        let source = crate::file_identity::canonical_file_identity(&self.pack_path().to_string_lossy()).unwrap();
        DbCacheIdentity {
            game: "wh3".into(),
            db_pack_path: source.path.clone(),
            db_pack_size: source.stat.size as f64,
            db_pack_mtime_ms: source.mtime_ms(),
            db_pack_mtime_ns: Some(source.stat.mtime_ns.to_string()),
            db_pack_ctime_ns: Some(source.stat.ctime_ns.to_string()),
            db_pack_dev: Some(source.stat.dev.to_string()),
            db_pack_ino: Some(source.stat.ino.to_string()),
            schema_hash: whmm_core::sha1::sha1_hex(&std::fs::read(&self.schema).unwrap()),
            source_format: Some("packCore-exact".into()),
            decoder_revision: Some("packCore-db-v2".into()),
        }
    }
    fn rewrite_pack(&self, entries: &[(&str, Vec<u8>)]) {
        std::fs::write(self.pack_path(), pack_bytes(entries)).unwrap();
        set_age(&self.pack_path(), 3600);
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn status(result: &Result<VanillaDbCacheEnsureResult, CommandError>) -> VanillaDbCacheEnsureStatus {
    result.as_ref().unwrap_or_else(|error| panic!("{error:?}")).status
}

fn phases(progress: &[Progress]) -> Vec<(&str, f64, &str)> {
    progress.iter().map(|(phase, percent, state, _)| (phase.as_str(), *percent, state.as_str())).collect()
}

fn leftovers(world: &World) -> Vec<String> {
    std::fs::read_dir(&world.user)
        .unwrap()
        .filter_map(|entry| entry.ok().map(|entry| entry.file_name().to_string_lossy().into_owned()))
        .filter(|name| name.contains("whmm-tmp"))
        .collect()
}

use VanillaDbCacheEnsureStatus as S;

#[test]
fn builds_publishes_confirms_and_reopens() {
    let w = world("build");
    let (result, progress) = w.run(1);
    assert_eq!(status(&result), S::Built, "{result:?}");
    assert_eq!(
        phases(&progress),
        [
            ("indexing", 5.0, "running"),
            ("parsing", 20.0, "running"),
            ("encoding", 65.0, "running"),
            ("validating", 85.0, "running"),
            ("writing", 92.0, "running"),
            ("complete", 100.0, "complete"),
        ]
    );
    let result = result.unwrap();
    let result_for_dump = VanillaDbCacheEnsureResult { identity: None, ..result.clone() };
    let path = result.path.clone().unwrap();
    assert_eq!(path, w.cache_path());
    assert!(path.ends_with("vanilla-db-cache-wh3.bin"));
    assert!(leftovers(&w).is_empty(), "{:?}", leftovers(&w));

    // The identity is what the TypeScript store derives: canonical path, stats as strings, sha1 of the schema file.
    let expected = w.core_identity();
    let identity = result.identity.unwrap();
    assert_eq!(identity, VanillaDbCacheIdentityInfo::from(&expected));
    assert_eq!(identity.schema_hash.len(), 40);
    assert_eq!(identity.source_format.as_deref(), Some("packCore-exact"));
    assert_eq!(identity.decoder_revision.as_deref(), Some("packCore-db-v2"));

    // Opens as current, tables in collator order (`a_tables` < `t_tables`), non-table files skipped.
    let reader = VanillaDbCache::open_path(std::path::Path::new(&path), Some(&expected), DEFAULT_DECODED_CACHE_BYTES).unwrap();
    assert_eq!(reader.table_paths(), ["db\\a_tables\\data__", "db\\t_tables\\data__"]);
    // `WHMM_S9_4_DUMP_DIR` keeps the file and the result for a read by the TypeScript reader (Step 3 cross-read).
    if let Ok(dump) = std::env::var("WHMM_S9_4_DUMP_DIR") {
        std::fs::create_dir_all(&dump).unwrap();
        std::fs::copy(&path, std::path::Path::new(&dump).join("wdbc.bin")).unwrap();
        std::fs::write(
            std::path::Path::new(&dump).join("result.json"),
            serde_json::to_string(&VanillaDbCacheEnsureResult { path: None, identity: Some(identity.clone()), ..result_for_dump }).unwrap(),
        )
        .unwrap();
    }
    // The confirmed reader is held in the registry under the cache path.
    assert!(w.registry.get(&registry_key(&path)).is_some());

    // A later generation finds the file current: opened, no progress, nothing rewritten.
    let before = std::fs::metadata(&path).unwrap().modified().unwrap();
    let (again, progress) = w.run(2);
    assert_eq!(status(&again), S::Opened);
    assert!(progress.is_empty());
    assert_eq!(again.unwrap().path.as_deref(), Some(path.as_str()));
    assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), before);
}

#[test]
fn entries_follow_the_collator_not_byte_order() {
    let w = world("collator");
    w.rewrite_pack(&[
        ("db\\c_tables\\data__", db_table(&[("x", 1)])),
        ("db\\B_tables\\data__", db_table(&[("x", 1)])),
        ("db\\a_tables\\data__", db_table(&[("x", 1)])),
        ("unusedtables\\t_tables\\data__", db_table(&[("x", 1)])),
    ]);
    let (result, _) = w.run(1);
    assert_eq!(status(&result), S::Built, "{result:?}");
    let reader = VanillaDbCache::open_path(std::path::Path::new(&w.cache_path()), None, DEFAULT_DECODED_CACHE_BYTES).unwrap();
    assert_eq!(
        reader.table_paths(),
        ["db\\a_tables\\data__", "db\\B_tables\\data__", "db\\c_tables\\data__", "unusedtables\\t_tables\\data__"]
    );
}

#[test]
fn an_unchanged_confirmed_cache_is_opened_silently() {
    let w = world("confirmed");
    let (first, _) = w.run(10);
    assert_eq!(status(&first), S::Built);
    let first_identity = first.unwrap().identity.unwrap();
    let (same, progress) = w.run(10);
    assert_eq!(status(&same), S::Opened);
    assert_eq!(same.unwrap().identity.unwrap(), first_identity);
    assert!(progress.is_empty());
}

#[test]
fn a_changed_db_pack_is_noticed_without_a_new_generation() {
    let w = world("repack");
    let (first, _) = w.run(10);
    assert_eq!(status(&first), S::Built);
    let first_identity = first.unwrap().identity.unwrap();

    // A rewrite (the size changes) is stale at once, in the same generation.
    w.rewrite_pack(&[("db\\t_tables\\data__", db_table(&[("x", 1), ("y", 2), ("z", 3)]))]);
    let (second, progress) = w.run(10);
    assert_eq!(status(&second), S::Built, "{second:?}");
    assert!(!progress.is_empty());
    let second_identity = second.unwrap().identity.unwrap();
    assert_ne!(second_identity.db_pack_size, first_identity.db_pack_size);

    // A touch alone (same bytes, other mtime) is a change too, with a new identity.
    set_age(&w.pack_path(), 7200);
    let (third, progress) = w.run(10);
    assert_eq!(status(&third), S::Built, "{third:?}");
    assert_eq!(phases(&progress).first(), Some(&("indexing", 5.0, "running")));
    let third_identity = third.unwrap().identity.unwrap();
    assert_eq!(third_identity.db_pack_size, second_identity.db_pack_size);
    assert_ne!(third_identity.db_pack_mtime_ns, second_identity.db_pack_mtime_ns);
    assert_ne!(third_identity.db_pack_mtime_ms, second_identity.db_pack_mtime_ms);
    // The new file is current for the touched pack, and the next call is silent again.
    VanillaDbCache::open_path(std::path::Path::new(&w.cache_path()), Some(&w.core_identity()), DEFAULT_DECODED_CACHE_BYTES).unwrap();
    let (fourth, progress) = w.run(10);
    assert_eq!(status(&fourth), S::Opened);
    assert!(progress.is_empty());
}

#[test]
fn a_deleted_db_pack_is_unavailable_in_the_same_generation() {
    let w = world("vanished");
    assert_eq!(status(&w.run(10).0), S::Built);
    std::fs::remove_file(w.pack_path()).unwrap();
    assert_eq!(status(&w.run(10).0), S::Unavailable);
}

#[test]
fn a_changed_schema_rebuilds_and_a_touched_one_does_not() {
    let w = world("schema");
    let (first, _) = w.run(10);
    assert_eq!(status(&first), S::Built);
    let first_identity = first.unwrap().identity.unwrap();

    // Same bytes, new mtime: re-hashed, the hash is unchanged, so the cache is still current and nothing is built.
    let bytes = std::fs::read(&w.schema).unwrap();
    std::fs::write(&w.schema, &bytes).unwrap();
    set_age(std::path::Path::new(&w.schema), 600);
    let (touched, progress) = w.run(10);
    assert_eq!(status(&touched), S::Opened, "{touched:?}");
    assert!(progress.is_empty());
    assert_eq!(touched.unwrap().identity.unwrap().schema_hash, first_identity.schema_hash);

    // Other bytes: a new schema hash, so a rebuild.
    std::fs::write(&w.schema, whmm_core::zstd_codec::compress(&whmm_core::zstd_codec::decompress(&bytes).unwrap(), 5).unwrap()).unwrap();
    let (changed, progress) = w.run(10);
    assert_eq!(status(&changed), S::Built, "{changed:?}");
    assert!(!progress.is_empty());
    assert_ne!(changed.unwrap().identity.unwrap().schema_hash, first_identity.schema_hash);
}

#[test]
fn a_db_pack_modified_a_moment_ago_is_unavailable_until_it_settles() {
    let w = world("fresh");
    set_age(&w.pack_path(), 0);
    let (result, progress) = w.run(1);
    assert_eq!(status(&result), S::Unavailable, "{result:?}");
    assert!(progress.is_empty());
    assert!(!std::path::Path::new(&w.cache_path()).exists());
    assert!(wdbc_may_build(&w.identity_key()), "not a failure");
    // Once it is older than the guard, the same generation builds.
    set_age(&w.pack_path(), 5);
    assert_eq!(status(&w.run(1).0), S::Built);
}

#[test]
fn the_hit_path_costs_under_a_millisecond() {
    let w = world("bench");
    assert_eq!(status(&w.run(1).0), S::Built);
    let calls = 200;
    let started = std::time::Instant::now();
    for _ in 0..calls {
        assert_eq!(status(&w.run(1).0), S::Opened);
    }
    let per_call = started.elapsed().as_secs_f64() * 1000.0 / calls as f64;
    println!("wdbc hit path: {per_call:.4} ms per call");
    assert!(per_call < 1.0, "{per_call} ms per call");
}

#[test]
fn an_older_generation_is_superseded() {
    let w = world("superseded");
    wdbc_register_generation(&w.user, 7);
    let (result, progress) = w.run(6);
    assert_eq!(status(&result), S::Cancelled);
    assert!(progress.is_empty());
    assert!(!std::path::Path::new(&w.cache_path()).exists());
}

#[test]
fn unavailable_without_a_folder_schema_or_pack() {
    let w = world("unavailable");
    let mut args = w.args(1);
    args.data_folder = String::new();
    let mut none = |_: &str, _: f64, _: &str, _: Option<String>| {};
    assert_eq!(ensure_db_cache(&args, &w.registry, &mut none, &|| false).unwrap().status, S::Unavailable);
    let mut args = w.args(2);
    args.schema_path = w.dir.join("missing.zst").to_string_lossy().into_owned();
    assert_eq!(ensure_db_cache(&args, &w.registry, &mut none, &|| false).unwrap().status, S::Unavailable);
    std::fs::remove_file(w.pack_path()).unwrap();
    assert_eq!(status(&w.run(3).0), S::Unavailable);
}

#[test]
fn an_unreadable_existing_cache_is_retried_once_then_abandoned() {
    let w = world("policy");
    std::fs::write(w.cache_path(), b"not a cache").unwrap();
    // Failure 1: the invalid file is counted, then rebuilt.
    let (first, _) = w.run(1);
    assert_eq!(status(&first), S::Built, "{first:?}");
    // Failure 2 on the same identity: given up, the bad file is left, nothing is built.
    std::fs::write(w.cache_path(), b"damaged again").unwrap();
    let (second, progress) = w.run(2);
    assert_eq!(status(&second), S::Abandoned);
    assert!(progress.is_empty());
    assert_eq!(std::fs::read(w.cache_path()).unwrap(), b"damaged again");
    // Abandonment lasts the session.
    assert_eq!(status(&w.run(3).0), S::Abandoned);
    assert!(!wdbc_may_build(&w.identity_key()));
}

#[test]
fn unopenable_output_abandons_at_once() {
    let w = world("unopenable");
    wdbc_record_unopenable(&w.identity_key());
    let (result, progress) = w.run(1);
    assert_eq!(status(&result), S::Abandoned);
    assert!(progress.is_empty());
    assert!(!std::path::Path::new(&w.cache_path()).exists());
}

#[test]
fn a_pack_without_tables_is_empty_and_not_recorded() {
    let w = world("empty");
    w.rewrite_pack(&[("text\\readme.txt", b"hello".to_vec())]);
    for generation in 1..=3 {
        let (result, progress) = w.run(generation);
        assert_eq!(status(&result), S::Empty);
        assert_eq!(progress.last().unwrap(), &("complete".into(), 0.0, "failed".into(), Some("No DB tables found".into())));
    }
    assert!(wdbc_may_build(&w.identity_key()));
    assert!(!std::path::Path::new(&w.cache_path()).exists());
}

#[test]
fn a_non_ascii_table_name_is_a_typed_refusal() {
    let w = world("nonascii");
    w.rewrite_pack(&[("db\\\u{e4}_tables\\data__", db_table(&[("x", 1)])), ("db\\a_tables\\data__", db_table(&[("x", 1)]))]);
    let (result, progress) = w.run(1);
    let error = result.unwrap_err();
    assert_eq!(error.code, COLLATION_UNSUPPORTED);
    assert_eq!(progress.last().unwrap().2, "failed");
    assert!(!std::path::Path::new(&w.cache_path()).exists());
    // A refusal is not a cache failure.
    assert!(wdbc_may_build(&w.identity_key()));
    assert_eq!(wdbc_record_failure(&w.identity_key()), (false, 1));
}

#[test]
fn a_second_caller_shares_the_build_in_flight() {
    let w = world("flight");
    let leader_parsing = AtomicBool::new(false);
    let (leader, follower) = std::thread::scope(|scope| {
        let leader = scope.spawn(|| {
            w.run_with(
                1,
                |phase| {
                    if phase == "parsing" {
                        leader_parsing.store(true, Ordering::SeqCst);
                        // Hold the build open so the follower arrives while it is in flight.
                        std::thread::sleep(std::time::Duration::from_millis(400));
                    }
                },
                &|| false,
            )
        });
        while !leader_parsing.load(Ordering::SeqCst) {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let follower = scope.spawn(|| w.run(1));
        (leader.join().unwrap(), follower.join().unwrap())
    });
    assert_eq!(status(&leader.0), S::Built, "{:?}", leader.0);
    assert_eq!(status(&follower.0), S::Built, "{:?}", follower.0);
    assert_eq!(leader.0.unwrap(), follower.0.unwrap());
    assert_eq!(phases(&leader.1).len(), 6);
    assert!(follower.1.is_empty(), "the follower reports nothing: {:?}", follower.1);
}

#[test]
fn cancel_stops_before_publish_and_is_not_a_failure() {
    let w = world("cancel");
    let cancel = AtomicBool::new(false);
    let (result, progress) = w.run_with(
        1,
        |phase| {
            if phase == "encoding" {
                cancel.store(true, Ordering::SeqCst);
            }
        },
        &|| cancel.load(Ordering::SeqCst),
    );
    assert_eq!(status(&result), S::Cancelled);
    assert_eq!(progress.last().unwrap(), &("complete".into(), 0.0, "cancelled".into(), None));
    assert!(!std::path::Path::new(&w.cache_path()).exists());
    assert!(leftovers(&w).is_empty());
    // Nothing was recorded: the next request builds.
    let (next, _) = w.run(2);
    assert_eq!(status(&next), S::Built);
}

#[test]
fn a_newer_generation_cancels_a_running_build() {
    let w = world("generation");
    let (result, progress) = w.run_with(
        1,
        |phase| {
            if phase == "validating" {
                wdbc_register_generation(&w.user, 5);
            }
        },
        &|| false,
    );
    assert_eq!(status(&result), S::Cancelled);
    assert_eq!(progress.last().unwrap().2, "cancelled");
    assert!(!std::path::Path::new(&w.cache_path()).exists());
    assert_eq!(status(&w.run(5).0), S::Built);
}

#[test]
fn a_changed_db_pack_cancels_before_publish() {
    let w = world("source");
    let mut changed = false;
    let (result, progress) = w.run_with(
        1,
        |phase| {
            if phase == "validating" && !changed {
                changed = true;
                w.rewrite_pack(&[("db\\t_tables\\data__", db_table(&[("q", 9)]))]);
            }
        },
        &|| false,
    );
    assert_eq!(status(&result), S::Cancelled, "{result:?}");
    assert_eq!(progress.last().unwrap().2, "cancelled");
    assert!(!std::path::Path::new(&w.cache_path()).exists());
    let (next, _) = w.run(2);
    assert_eq!(status(&next), S::Built);
}

#[test]
fn publish_replaces_a_file_that_is_open() {
    let w = world("publish");
    let (first, _) = w.run(1);
    let first = first.unwrap();
    let path = first.path.clone().unwrap();
    // The registry reader and one more plain handle hold the old file.
    let held = std::fs::File::open(&path).unwrap();
    assert!(w.registry.get(&registry_key(&path)).is_some());

    w.rewrite_pack(&[("db\\t_tables\\data__", db_table(&[("x", 1), ("y", 2), ("z", 3), ("w", 4)]))]);
    let (second, _) = w.run(2);
    let second = second.unwrap();
    assert_eq!(second.status, S::Built, "{second:?}");
    assert_ne!(second.identity.as_ref().unwrap().db_pack_size, first.identity.as_ref().unwrap().db_pack_size);
    drop(held);

    // The new file is current for the new db.pack and the registry holds the new reader.
    let expected = w.core_identity();
    VanillaDbCache::open_path(std::path::Path::new(&path), Some(&expected), DEFAULT_DECODED_CACHE_BYTES).unwrap();
    let entry = w.registry.get(&registry_key(&path)).expect("confirmed reader");
    assert_eq!(entry.identity.as_ref(), Some(&expected));
    assert!(leftovers(&w).is_empty());
}

#[test]
fn discard_records_closes_unlinks_and_abandons_on_the_second() {
    let w = world("discard");
    let (built, _) = w.run(1);
    let path = built.unwrap().path.unwrap();
    let discard = |kind| {
        discard_corrupt_cache(
            &w.registry,
            &VanillaCachesDiscardCorruptArgs { kind, game: "wh3".into(), path: path.clone(), reason: "test".into() },
        )
    };

    assert_eq!(discard(VanillaCacheKind::Db), VanillaCachesDiscardCorruptResult { removed: true, abandoned: false });
    assert!(!std::path::Path::new(&path).exists());
    assert!(w.registry.get(&registry_key(&path)).is_none(), "the registry handle was closed");
    // The confirmed pair is gone too, so the same generation rebuilds instead of returning the old pair.
    let (rebuilt, _) = w.run(1);
    assert_eq!(status(&rebuilt), S::Built);

    // A second corrupt file for the same identity gives up; a missing file is not an error.
    assert_eq!(discard(VanillaCacheKind::Db), VanillaCachesDiscardCorruptResult { removed: true, abandoned: true });
    // (With no reader or confirmed pair left there is nothing to record against, as TypeScript's no-reader case.)
    assert_eq!(discard(VanillaCacheKind::Db), VanillaCachesDiscardCorruptResult { removed: false, abandoned: false });
    assert_eq!(status(&w.run(2).0), S::Abandoned);

    // The loc kind only closes and unlinks.
    std::fs::write(&path, b"x").unwrap();
    assert_eq!(discard(VanillaCacheKind::Loc), VanillaCachesDiscardCorruptResult { removed: true, abandoned: false });
}

#[derive(Default)]
struct Collect(Mutex<Vec<(String, String)>>);
impl crate::EventSink for Collect {
    fn emit(&self, name: &str, payload_json: String) {
        self.0.lock().unwrap().push((name.to_string(), payload_json));
    }
}

#[tokio::test]
async fn the_commands_emit_progress_and_return_the_wire_shape() {
    let w = world("command");
    let sink = Arc::new(Collect::default());
    let backend = Backend::new("1.0.0", sink.clone());
    let args = json!({
        "game": "wh3", "dataFolder": w.data, "dbPackName": "db.pack", "schemaPath": w.schema,
        "userDataPath": w.user, "generation": 1
    });
    let answer: Value =
        serde_json::from_str(&backend.call("vanilla_db_cache_ensure", &args.to_string(), Some("req-1")).await.unwrap()).unwrap();
    assert_eq!(answer["status"], "built");
    assert_eq!(answer["path"], w.cache_path());
    assert_eq!(answer["identity"]["game"], "wh3");
    assert!(answer["identity"]["dbPackMtimeNs"].is_string());
    assert!(answer.get("detail").is_none());

    let events = sink.0.lock().unwrap().clone();
    let progress: Vec<Value> = events
        .iter()
        .filter(|(name, _)| name == "vanilla_db_cache_build_progress")
        .map(|(_, payload)| serde_json::from_str(payload).unwrap())
        .collect();
    assert_eq!(progress.len(), 6);
    assert!(progress.iter().all(|event| event["requestId"] == "req-1" && event["game"] == "wh3" && event.get("kind").is_none()));
    let build_id = progress[0]["buildId"].as_str().unwrap();
    assert!(build_id.starts_with("wh3-"), "{build_id}");
    assert!(progress.iter().all(|event| event["buildId"] == build_id));
    assert_eq!(progress.last().unwrap()["phase"], "complete");

    // The same call again is a confirmed hit and silent.
    let again: Value =
        serde_json::from_str(&backend.call("vanilla_db_cache_ensure", &args.to_string(), None).await.unwrap()).unwrap();
    assert_eq!(again["status"], "opened");

    let discarded: Value = serde_json::from_str(
        &backend
            .call(
                "vanilla_caches_discard_corrupt",
                &json!({ "kind": "db", "game": "wh3", "path": w.cache_path(), "reason": "test" }).to_string(),
                None,
            )
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(discarded, json!({ "removed": true, "abandoned": false }));
}
