//! The vanilla pack index as the features and DB Clone take it: the resolve step, the registry slots and their
//! separation from the viewer's, the search. (The models, the map and DB Clone have their tests beside their code.)
use std::sync::Arc;

use serde_json::{json, Value};

use crate::index_test_support::{bump_mtime, identity_arg, index_arg, temp_dir, typed_arg, write_index};
use crate::vanilla_cache::registry_key;
use crate::vanilla_pack_cache::{resolve_index, IndexUse};
use crate::{Backend, CommandError, NullSink};

const FILE: &str = "script\\a.xml";

fn backend() -> Backend {
    Backend::new("1.0.0", Arc::new(NullSink))
}

async fn call(b: &Backend, name: &str, args: Value) -> Result<Value, CommandError> {
    b.call(name, &args.to_string(), None).await.map(|s| serde_json::from_str(&s).unwrap())
}

fn resolve(b: &Backend, path: Option<&str>, identity: u32) -> IndexUse {
    resolve_index(&b.shared.caches, Some(&typed_arg(path, identity)))
}

fn kind(used: &IndexUse) -> &'static str {
    match used {
        IndexUse::NotPossible => "not possible",
        IndexUse::Confirmed { .. } => "confirmed",
        IndexUse::Unconfirmed => "unconfirmed",
    }
}

fn file_in(dir: &std::path::Path, identity: u32) -> String {
    write_index(dir, "index.bin", &[(FILE, 0)], &["a.pack", "b.pack"], identity)
}

#[test]
fn resolve_gives_one_of_three_outcomes_and_never_fails() {
    let (b, dir) = (backend(), temp_dir("resolve"));
    let path = file_in(&dir, 1);
    assert_eq!(kind(&resolve_index(&b.shared.caches, None)), "not possible");
    assert_eq!(kind(&resolve(&b, Some(&path), 1)), "confirmed");
    assert_eq!(kind(&resolve(&b, None, 1)), "unconfirmed", "no path");
    assert_eq!(kind(&resolve(&b, Some(&dir.join("missing.bin").to_string_lossy()), 1)), "unconfirmed", "missing file");
    let garbage = dir.join("garbage.bin");
    std::fs::write(&garbage, b"not zstd").unwrap();
    assert_eq!(kind(&resolve(&b, Some(&garbage.to_string_lossy()), 1)), "unconfirmed", "garbage file");
    // a directory cannot be read as a file: an IO failure is unconfirmed too
    assert_eq!(kind(&resolve(&b, Some(&dir.to_string_lossy()), 1)), "unconfirmed", "unreadable");
}

#[test]
fn resolve_checks_the_identity_it_was_given_on_every_lookup() {
    let (b, dir) = (backend(), temp_dir("identity"));
    let path = file_in(&dir, 1);
    // another identity on a first open
    assert_eq!(kind(&resolve(&b, Some(&path), 2)), "unconfirmed");
    // the first lookup after that is already right
    assert_eq!(kind(&resolve(&b, Some(&path), 1)), "confirmed");
    // the reader is open and the file unchanged: another identity is still not that file
    assert_eq!(kind(&resolve(&b, Some(&path), 2)), "unconfirmed");
    assert_eq!(kind(&resolve(&b, Some(&path), 1)), "confirmed");
    // the index it hands out is the one of the file
    let used = resolve(&b, Some(&path), 1);
    assert_eq!(used.index().unwrap().file_count(), 1);
}

#[test]
fn resolve_notices_a_file_replaced_while_the_reader_is_open_and_before_it_is_opened() {
    let (b, dir) = (backend(), temp_dir("replaced"));
    let path = file_in(&dir, 1);
    assert_eq!(kind(&resolve(&b, Some(&path), 1)), "confirmed");
    // (a) replaced while a reader is open: the first lookup already knows
    write_index(&dir, "index.bin", &[(FILE, 0), ("script\\b.xml", 1)], &["a.pack", "b.pack"], 2);
    assert_eq!(kind(&resolve(&b, Some(&path), 1)), "unconfirmed");
    let used = resolve(&b, Some(&path), 2);
    assert_eq!(kind(&used), "confirmed");
    assert_eq!(used.index().unwrap().file_count(), 2, "the new file's contents");
    // (b) replaced after main returned its path, before Rust opens it (no reader of the path is open)
    let (b, dir) = (backend(), temp_dir("replaced-before"));
    let path = file_in(&dir, 1);
    write_index(&dir, "index.bin", &[(FILE, 0)], &["a.pack", "b.pack"], 2);
    assert_eq!(kind(&resolve(&b, Some(&path), 1)), "unconfirmed");
    assert_eq!(kind(&resolve(&b, Some(&path), 2)), "confirmed");
}

#[test]
fn the_stamp_is_the_one_the_campaign_map_key_writes() {
    let (b, dir) = (backend(), temp_dir("stamp"));
    let path = file_in(&dir, 1);
    let used = resolve(&b, Some(&path), 1);
    assert_eq!(used.stamp_text(), Some(whmm_features::esf_map::cache::identity_text(&path).as_str()));
    // a reader that is already open hands out the stamp it was opened with, which is the current one
    assert_eq!(resolve(&b, Some(&path), 1).stamp_text(), used.stamp_text());
    // the stamp changes with the file
    bump_mtime(std::path::Path::new(&path));
    assert_ne!(resolve(&b, Some(&path), 1).stamp_text(), used.stamp_text());
}

// ---------------------------------------------------------------------------------------------------------------
// the viewer's slot and the features'

async fn viewer_open(b: &Backend, path: &str, identity: Option<u32>) -> Value {
    let mut args = json!({ "path": path });
    if let Some(identity) = identity {
        args["identity"] = identity_arg(identity);
    }
    call(b, "vanilla_pack_index_open", args).await.unwrap()
}

async fn viewer_find(b: &Backend, path: &str) -> Result<Value, CommandError> {
    call(b, "vanilla_pack_index_find", json!({ "path": path, "files": [FILE] })).await
}

#[tokio::test]
async fn a_failed_feature_lookup_leaves_the_viewers_reads_working() {
    let (b, dir) = (backend(), temp_dir("viewer-ok"));
    let path = file_in(&dir, 1);
    assert_eq!(viewer_open(&b, &path, Some(1)).await["status"], "ready");
    let key = registry_key(&path);
    let viewer_reader = || match b.shared.caches.get(&key).map(|entry| entry.reader) {
        Some(crate::vanilla_cache::Reader::PackIndex(reader)) => reader,
        _ => panic!("the viewer's reader is gone"),
    };
    let opened = viewer_reader();
    assert_eq!(kind(&resolve(&b, Some(&path), 2)), "unconfirmed");
    assert!(Arc::ptr_eq(&opened, &viewer_reader()), "the viewer's slot was not touched");
    assert_eq!(viewer_find(&b, &path).await.unwrap(), json!({ "packs": ["a.pack"] }));
    // the same file under the same identity and stamp is shared between the slots, not read twice
    let used = resolve(&b, Some(&path), 1);
    assert!(Arc::ptr_eq(used.index().unwrap(), &opened));
    // and the other way round: the viewer's open does not make the features' check weaker
    assert_eq!(kind(&resolve(&b, Some(&path), 2)), "unconfirmed");
    assert!(Arc::ptr_eq(&opened, &viewer_reader()));
}

#[tokio::test]
async fn a_viewer_whose_file_changed_gets_an_error_every_time_until_it_opens_again() {
    let (b, dir) = (backend(), temp_dir("viewer-changed"));
    let path = file_in(&dir, 1);
    assert_eq!(viewer_open(&b, &path, Some(1)).await["status"], "ready");
    write_index(&dir, "index.bin", &[(FILE, 1)], &["a.pack", "b.pack"], 2);
    // a feature takes the new file under its identity; the viewer's slot does not change
    assert_eq!(kind(&resolve(&b, Some(&path), 2)), "confirmed");
    for _ in 0..3 {
        let error = viewer_find(&b, &path).await.unwrap_err();
        assert_eq!(error.code, "CACHE_MISS", "{error:?}");
    }
    // the viewer opens it again with the new identity: it reads the new file
    assert_eq!(viewer_open(&b, &path, Some(2)).await["status"], "ready");
    assert_eq!(viewer_find(&b, &path).await.unwrap(), json!({ "packs": ["b.pack"] }));
}

#[tokio::test]
async fn a_failed_viewer_open_is_never_followed_by_an_unchecked_read() {
    let (b, dir) = (backend(), temp_dir("viewer-miss"));
    let path = file_in(&dir, 1);
    assert_eq!(viewer_open(&b, &path, Some(2)).await["status"], "miss");
    for _ in 0..2 {
        assert_eq!(viewer_find(&b, &path).await.unwrap_err().code, "CACHE_MISS");
    }
    // a path that was never opened is opened without an identity, as before
    let other = dir.join("other.bin");
    std::fs::copy(&path, &other).unwrap();
    assert_eq!(viewer_find(&b, &other.to_string_lossy()).await.unwrap(), json!({ "packs": ["a.pack"] }));
    // an open without an identity is unchecked
    assert_eq!(viewer_open(&b, &path, None).await["status"], "ready");
    assert_eq!(viewer_find(&b, &path).await.unwrap(), json!({ "packs": ["a.pack"] }));
}

#[tokio::test]
async fn close_and_clear_release_both_slots() {
    let (b, dir) = (backend(), temp_dir("close"));
    let path = file_in(&dir, 1);
    let key = registry_key(&path);
    let caches = &b.shared.caches;
    let held = || (caches.get(&key).is_some(), caches.feature_index(&key).is_some());
    viewer_open(&b, &path, Some(1)).await;
    assert_eq!(kind(&resolve(&b, Some(&path), 1)), "confirmed");
    assert_eq!(held(), (true, true));
    assert_eq!(call(&b, "vanilla_cache_close", json!({ "path": path })).await.unwrap(), json!({ "closed": true }));
    assert_eq!(held(), (false, false));
    viewer_open(&b, &path, Some(1)).await;
    resolve(&b, Some(&path), 1);
    assert_eq!(held(), (true, true));
    b.release_memory();
    assert_eq!(held(), (false, false));
}

// ---------------------------------------------------------------------------------------------------------------
// global search

fn search_args(vanilla_index: Value, pack: &str) -> Value {
    json!({
        "searchId": "s1", "query": "needle", "game": "wh3",
        "targets": [{ "kind": "vanilla", "label": "Vanilla", "kinds": ["text"] }],
        "vanillaPackIndex": vanilla_index,
        "vanillaPackPathsInLoadOrder": [pack],
    })
}

#[tokio::test]
async fn search_finds_vanilla_files_through_a_confirmed_index_only() {
    let (b, dir) = (backend(), temp_dir("search"));
    let pack = dir.join("a.pack");
    std::fs::write(&pack, whmm_features::esf_map::test_world::pack(&[(FILE, b"a needle here".to_vec())])).unwrap();
    let pack = pack.to_string_lossy().into_owned();
    let path = file_in(&dir, 1);
    let run = |arg: Value| call(&b, "global_search", search_args(arg, &pack));

    let found = run(index_arg(Some(&path), 1)).await.unwrap();
    assert_eq!(found["results"].as_array().unwrap().len(), 1, "{found}");
    assert!(found["warnings"].as_array().unwrap().is_empty(), "{found}");
    // the file holds another identity than the one main expects: the missing-index warning and no hits from the file
    for arg in [index_arg(Some(&path), 2), index_arg(None, 1), index_arg(Some(&dir.join("missing.bin").to_string_lossy()), 1), Value::Null] {
        let none = run(arg.clone()).await.unwrap();
        assert!(none["results"].as_array().unwrap().is_empty(), "{arg}: {none}");
        let warnings: Vec<&str> = none["warnings"].as_array().unwrap().iter().map(|w| w.as_str().unwrap()).collect();
        assert_eq!(warnings, ["Base game pack file index unavailable."], "{arg}");
    }
}

/// Two commands at once can leave a reader that was opened unchecked while the wanted identity is another one (a viewer
/// open that failed in between): a read must not take that reader.
#[tokio::test]
async fn a_reader_opened_unchecked_is_not_used_once_another_identity_is_wanted() {
    let (b, dir) = (backend(), temp_dir("viewer-race"));
    let path = file_in(&dir, 1);
    assert_eq!(viewer_find(&b, &path).await.unwrap(), json!({ "packs": ["a.pack"] }), "never opened: unchecked, and kept");
    // what a failed viewer open for another identity leaves behind, straight in the registry
    b.shared.caches.set_viewer_wanted(&registry_key(&path), Some(typed_arg(None, 2).identity.to_identity()));
    for _ in 0..2 {
        assert_eq!(viewer_find(&b, &path).await.unwrap_err().code, "CACHE_MISS");
    }
}
