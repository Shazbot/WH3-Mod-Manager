//! S18-1 tests of the Unit Viewer asset reads: the seven cases of `test/unitViewerAssets.node.test.ts` (candidates and
//! the folded lookup), MIME, priority and damaged packs, the cache (eviction, oversized entries, misses), the shared
//! in-flight map, the commands and reset. Packs are small files in a temp folder, as in the helper tests.
use std::sync::atomic::Ordering;
use std::sync::Arc;

use serde_json::{json, Value};

use super::tests::{dxt1_dds, Dir};
use super::uv_assets::{mime_type, CACHE_MAX_BYTES};
use super::uv_helpers::asset_candidates;
use crate::{Backend, NullSink};

fn backend() -> Backend {
    Backend::new("t", Arc::new(NullSink))
}

async fn call(b: &Backend, name: &str, args: Value) -> Value {
    serde_json::from_str(&b.call(name, &args.to_string(), None).await.unwrap()).unwrap()
}

/// Opens session `uv` over `packs` in today's order (vanilla first, mods reversed: the last pack wins nothing, the
/// walk is reversed, so the *last* path here is read first).
async fn open(b: &Backend, id: &str, packs: &[String]) {
    let args = json!({
        "sessionId": id, "game": "wh3", "assetPackPaths": packs, "vanillaPackNames": [], "dataFolder": "d",
    });
    assert_eq!(call(b, "unit_viewer_helper_session_open", args).await["success"], true);
}

async fn asset(b: &Backend, id: &str, path: &str) -> (Value, Vec<Vec<u8>>) {
    let args = json!({"sessionId": id, "path": path}).to_string();
    let (json, buffers) = b.call_with_buffers("unit_viewer_asset", &args, Vec::new(), None).await.unwrap();
    (serde_json::from_str(&json).unwrap(), buffers)
}

async fn resolve(b: &Backend, id: &str, paths: &[&str], warm: bool) -> Value {
    call(b, "unit_viewer_assets_resolve", json!({"sessionId": id, "paths": paths, "warm": warm})).await
}

fn session(b: &Backend, id: &str) -> Arc<super::uv_helpers::UvHelperSession> {
    b.shared.uv_helper_sessions.get(id).unwrap()
}

fn fetch(b: &Backend, id: &str, paths: &[&str]) -> Vec<Option<(String, Vec<u8>)>> {
    let paths: Vec<String> = paths.iter().map(|p| p.to_string()).collect();
    session(b, id)
        .fetch(&b.shared.caches, &paths)
        .into_iter()
        .map(|found| found.map(|asset| (asset.resolved_path.clone(), asset.bytes.to_vec())))
        .collect()
}

fn resolved_of(answer: &Value) -> Vec<String> {
    answer["resolved"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect()
}

// ---------------------------------------------------------------------------------------------------------------
// The seven cases of test/unitViewerAssets.node.test.ts

#[tokio::test]
async fn case_1_extension_preference() {
    assert_eq!(asset_candidates("ui\\icon.webp"), ["ui\\icon.webp", "ui\\icon.png", "ui\\icon.jpg"]);
    let dir = Dir::new("uva-c1");
    let pack = dir.pack(
        "a.pack",
        &[("ui\\icon.png", b"png"), ("ui\\icon.webp", b"webp"), ("ui\\fallback.jpg", b"jpg"), ("ui\\fallback.webp", b"fw")],
    );
    let b = backend();
    open(&b, "uv", &[pack]).await;
    let found = fetch(&b, "uv", &["ui\\icon.webp", "ui\\fallback.png", "ui\\missing.png"]);
    assert_eq!(found[0].as_ref().unwrap().0, "ui\\icon.webp");
    assert_eq!(found[1].as_ref().unwrap().0, "ui\\fallback.webp");
    assert!(found[2].is_none());
    let dir = Dir::new("uva-c1b");
    let only_jpg = dir.pack("b.pack", &[("ui\\icon.jpg", b"jpg")]);
    open(&b, "uv2", &[only_jpg]).await;
    assert_eq!(fetch(&b, "uv2", &["ui\\icon.png"])[0].as_ref().unwrap().0, "ui\\icon.jpg");
}

#[tokio::test]
async fn case_2_mixed_case_and_separators_keep_the_first_normalised_name() {
    let dir = Dir::new("uva-c2");
    let pack = dir.pack("a.pack", &[("Ui\\Icon.PnG", b"second"), ("UI/Icon.PNG", b"first")]);
    let b = backend();
    open(&b, "uv", &[pack]).await;
    let found = fetch(&b, "uv", &["ui\\icon.png"]);
    assert_eq!(found[0].as_ref().unwrap(), &("UI/Icon.PNG".to_string(), b"first".to_vec()));
}

#[tokio::test]
async fn case_3_the_exact_spelling_beats_the_folded_fallback() {
    let dir = Dir::new("uva-c3");
    let pack = dir.pack("a.pack", &[("UI/Icon.PNG", b"folded"), ("ui\\icon.png", b"exact")]);
    let b = backend();
    open(&b, "uv", &[pack]).await;
    assert_eq!(fetch(&b, "uv", &["ui\\icon.png"])[0].as_ref().unwrap().0, "ui\\icon.png");
}

#[tokio::test]
async fn case_4_a_mods_fallback_extension_beats_a_vanilla_png() {
    let dir = Dir::new("uva-c4");
    let vanilla = dir.pack("vanilla.pack", &[("ui\\icon.png", b"v icon"), ("ui\\vanilla.png", b"v only")]);
    let mod_pack = dir.pack("mod.pack", &[("UI/Icon.WebP", b"m webp")]);
    let b = backend();
    open(&b, "uv", &[vanilla, mod_pack]).await;
    let found = fetch(&b, "uv", &["ui\\icon.png", "ui\\vanilla.png", "ui\\missing.png"]);
    assert_eq!(found[0].as_ref().unwrap(), &("UI/Icon.WebP".to_string(), b"m webp".to_vec()));
    assert_eq!(found[1].as_ref().unwrap(), &("ui\\vanilla.png".to_string(), b"v only".to_vec()));
    assert!(found[2].is_none());
}

#[tokio::test]
async fn case_5_no_stale_misses_across_batches() {
    let dir = Dir::new("uva-c5");
    let pack = dir.pack("a.pack", &[("UI/Old.PNG", b"old")]);
    let b = backend();
    open(&b, "uv", std::slice::from_ref(&pack)).await;
    assert!(fetch(&b, "uv", &["ui\\new.png"])[0].is_none());
    // the pack changes (another size): the index is read again, and the earlier miss was not kept
    std::fs::write(&pack, super::tests::pack_bytes(&[("UI/New.PNG", b"a longer payload")])).unwrap();
    let found = fetch(&b, "uv", &["ui\\new.png", "ui\\old.png"]);
    assert_eq!(found[0].as_ref().unwrap().0, "UI/New.PNG");
    assert!(found[1].is_none());
}

#[tokio::test]
async fn case_6_a_one_file_index_matches_its_first_candidate() {
    let dir = Dir::new("uva-c6");
    let pack = dir.pack("a.pack", &[("ui\\icon.png", b"x")]);
    let b = backend();
    open(&b, "uv", &[pack]).await;
    assert!(fetch(&b, "uv", &[]).is_empty());
    assert_eq!(fetch(&b, "uv", &["ui\\icon.png"])[0].as_ref().unwrap().0, "ui\\icon.png");
}

#[tokio::test]
async fn case_7_many_misses_over_a_big_index_read_nothing_and_build_the_fold_once() {
    let dir = Dir::new("uva-c7");
    let names: Vec<String> = (0..2000).map(|i| format!("ui\\file_{i}.png")).collect();
    let entries: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), &b"x"[..])).collect();
    let pack = dir.pack("a.pack", &entries);
    let b = backend();
    open(&b, "uv", &[pack]).await;
    let missing: Vec<String> = (0..20).map(|i| format!("ui\\missing_{i}.png")).collect();
    let refs: Vec<&str> = missing.iter().map(String::as_str).collect();
    let started = std::time::Instant::now();
    assert!(fetch(&b, "uv", &refs).iter().all(Option::is_none));
    assert!(started.elapsed() < std::time::Duration::from_secs(2));
    assert_eq!(session(&b, "uv").assets.read_count(), 0);
}

// ---------------------------------------------------------------------------------------------------------------
// MIME, priority, damaged packs, empty files

#[test]
fn mime_follows_the_resolved_extension() {
    for (name, mime) in [
        ("a\\b.png", "image/png"),
        ("a\\b.PNG", "image/png"),
        ("a\\b.jpg", "image/jpeg"),
        ("a\\b.jpeg", "image/jpeg"),
        ("a\\b.webp", "image/webp"),
        ("a\\b.gif", "image/gif"),
        ("a\\b.bmp", "image/bmp"),
        ("a\\b.svg", "image/svg+xml"),
        ("a\\b.tga", "image/png"),
        ("a\\b.xyz", "image/png"),
        ("a\\b", "image/png"),
        ("a.jpg\\b", "image/png"),
        ("a.jpg\\b.bin", "image/png"),
    ] {
        assert_eq!(mime_type(name), mime, "{name}");
    }
}

#[tokio::test]
async fn the_first_sorted_mod_wins_and_a_damaged_pack_is_skipped() {
    let dir = Dir::new("uva-prio");
    let vanilla = dir.pack("data.pack", &[("ui\\i.png", b"vanilla")]);
    let mod_b = dir.pack("b.pack", &[("ui\\i.png", b"mod b")]);
    let mod_a = dir.pack("a.pack", &[("ui\\i.png", b"mod a")]);
    let damaged = dir.path("damaged.pack");
    std::fs::write(&damaged, b"PFH5 not a pack").unwrap();
    let missing = dir.path("missing.pack");
    let b = backend();
    // today's order: vanilla, then the mods reversed (the first sorted mod last)
    open(&b, "uv", &[vanilla, mod_b, mod_a, damaged, missing]).await;
    assert_eq!(fetch(&b, "uv", &["ui\\i.png"])[0].as_ref().unwrap().1, b"mod a");
    // without mod a the damaged pack does not stop the walk
    let dir2 = Dir::new("uva-prio2");
    let low = dir2.pack("low.pack", &[("ui\\j.png", b"low")]);
    let bad = dir2.path("bad.pack");
    std::fs::write(&bad, b"PFH5 not a pack").unwrap();
    open(&b, "uv2", &[low, bad]).await;
    assert_eq!(fetch(&b, "uv2", &["ui\\j.png"])[0].as_ref().unwrap().1, b"low");
}

#[tokio::test]
async fn an_empty_png_is_found_and_an_empty_dds_is_a_command_error() {
    let dir = Dir::new("uva-empty");
    let pack = dir.pack("a.pack", &[("ui\\zero.png", b""), ("ui\\zero.dds", b"")]);
    let b = backend();
    open(&b, "uv", &[pack]).await;
    let (answer, buffers) = asset(&b, "uv", "ui\\zero.png").await;
    assert_eq!(answer, json!({"found": true, "mimeType": "image/png"}));
    assert_eq!(buffers, vec![Vec::<u8>::new()]);
    let args = json!({"sessionId": "uv", "path": "ui\\zero.dds"}).to_string();
    let error = b.call_with_buffers("unit_viewer_asset", &args, Vec::new(), None).await.unwrap_err();
    assert!(error.message.contains("truncated"), "{}", error.message);
    // prewarm and resolve only read bytes, so an empty dds still resolves
    assert_eq!(resolved_of(&resolve(&b, "uv", &["ui\\zero.dds"], true).await), ["ui\\zero.dds"]);
}

#[tokio::test]
async fn the_asset_command_serves_raw_bytes_png_for_dds_and_misses() {
    let dir = Dir::new("uva-command");
    let dds = dxt1_dds(7);
    let pack = dir.pack("a.pack", &[("ui\\a.jpg", b"jpeg bytes"), ("ui\\t.dds", &dds), ("ui\\m.tga", b"tga")]);
    let b = backend();
    open(&b, "uv", &[pack]).await;
    let (answer, buffers) = asset(&b, "uv", "UI/A.PNG").await;
    assert_eq!(answer, json!({"found": true, "mimeType": "image/jpeg"}));
    assert_eq!(buffers, vec![b"jpeg bytes".to_vec()]);
    let (answer, buffers) = asset(&b, "uv", "ui\\t.dds").await;
    assert_eq!(answer, json!({"found": true, "mimeType": "image/png"}));
    assert_eq!(&buffers[0][..8], b"\x89PNG\r\n\x1a\n");
    assert_eq!(asset(&b, "uv", "ui\\m.tga").await.0["mimeType"], "image/png");
    for miss in [("uv", "ui\\none.png"), ("uv", "  "), ("uv", ""), ("nope", "ui\\a.jpg")] {
        let (answer, buffers) = asset(&b, miss.0, miss.1).await;
        assert_eq!(answer, json!({"found": false}), "{miss:?}");
        assert!(buffers.is_empty());
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The cache

fn sized(n: usize) -> Vec<u8> {
    vec![7u8; n]
}

#[tokio::test]
async fn the_cache_is_an_insertion_order_lru_with_the_typescript_eviction_loop() {
    let dir = Dir::new("uva-lru");
    let (a, b2, c) = (sized(40), sized(40), sized(40));
    let pack = dir.pack("a.pack", &[("i\\a.png", &a), ("i\\b.png", &b2), ("i\\c.png", &c)]);
    let b = backend();
    open(&b, "uv", &[pack]).await;
    let s = session(&b, "uv");
    s.assets.set_cap(100);
    fetch(&b, "uv", &["i\\a.png"]);
    fetch(&b, "uv", &["i\\b.png"]);
    assert_eq!((s.assets.keys(), s.assets.cached_bytes(), s.assets.read_count()), (vec!["i\\a.png".into(), "i\\b.png".into()], 80, 2));
    // a hit moves a to the newest end and reads nothing
    fetch(&b, "uv", &["i\\a.png"]);
    assert_eq!((s.assets.keys(), s.assets.read_count()), (vec!["i\\b.png".into(), "i\\a.png".into()], 2));
    // c does not fit: the oldest (b) goes
    fetch(&b, "uv", &["i\\c.png"]);
    assert_eq!((s.assets.keys(), s.assets.cached_bytes()), (vec!["i\\a.png".into(), "i\\c.png".into()], 80));
    // b was evicted: read again; the request is the key (x.jpg and x.png are separate entries)
    fetch(&b, "uv", &["i\\b.png"]);
    assert_eq!(s.assets.read_count(), 4);
    assert_eq!(s.assets.keys(), ["i\\c.png", "i\\b.png"]);
    fetch(&b, "uv", &["i\\b.jpg"]);
    assert_eq!(s.assets.keys().len(), 2);
    assert_eq!(s.assets.keys().last().unwrap(), "i\\b.jpg");
    assert_eq!(CACHE_MAX_BYTES, 67_108_864);
}

#[tokio::test]
async fn an_oversized_entry_is_kept_until_the_next_insert_evicts_it() {
    let dir = Dir::new("uva-big");
    let (big, small) = (sized(80), sized(10));
    let pack = dir.pack("a.pack", &[("i\\big.png", &big), ("i\\small.png", &small), ("i\\other.png", &small)]);
    let b = backend();
    open(&b, "uv", &[pack]).await;
    let s = session(&b, "uv");
    s.assets.set_cap(50);
    fetch(&b, "uv", &["i\\small.png"]);
    fetch(&b, "uv", &["i\\big.png"]);
    assert_eq!((s.assets.keys(), s.assets.cached_bytes()), (vec!["i\\big.png".into()], 80));
    let reads = s.assets.read_count();
    fetch(&b, "uv", &["i\\big.png"]);
    assert_eq!(s.assets.read_count(), reads);
    fetch(&b, "uv", &["i\\other.png"]);
    assert_eq!((s.assets.keys(), s.assets.cached_bytes()), (vec!["i\\other.png".into()], 10));
}

#[tokio::test]
async fn misses_are_not_cached() {
    let dir = Dir::new("uva-miss");
    let pack = dir.pack("a.pack", &[("i\\x.png", b"x")]);
    let b = backend();
    open(&b, "uv", std::slice::from_ref(&pack)).await;
    assert!(fetch(&b, "uv", &["i\\later.png"])[0].is_none());
    assert!(session(&b, "uv").assets.keys().is_empty());
    std::fs::write(&pack, super::tests::pack_bytes(&[("i\\x.png", b"x"), ("i\\later.png", b"now here")])).unwrap();
    assert_eq!(fetch(&b, "uv", &["i\\later.png"])[0].as_ref().unwrap().1, b"now here");
}

// ---------------------------------------------------------------------------------------------------------------
// In flight, prewarm, resolve

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_requests_and_a_prewarm_of_one_key_read_it_once() {
    let dir = Dir::new("uva-flight");
    let pack = dir.pack("a.pack", &[("i\\x.png", b"payload"), ("i\\y.png", b"other")]);
    let b = backend();
    open(&b, "uv", &[pack]).await;
    let s = session(&b, "uv");
    s.assets.delay_ms.store(150, Ordering::SeqCst);
    let mut tasks = Vec::new();
    for i in 0..8 {
        let b = b.clone();
        tasks.push(tokio::spawn(async move {
            if i == 3 {
                let r = resolve(&b, "uv", &["i\\x.png", "I/X.PNG"], true).await;
                assert_eq!(resolved_of(&r), ["i\\x.png", "I/X.PNG"]);
            } else {
                let (answer, buffers) = asset(&b, "uv", "i\\x.png").await;
                assert_eq!(answer["found"], true);
                assert_eq!(buffers[0], b"payload");
            }
        }));
    }
    for task in tasks {
        task.await.unwrap();
    }
    assert_eq!(s.assets.read_count(), 1);
    assert_eq!(*s.assets.read_log.lock().unwrap(), ["a.pack|i\\x.png"]);
    assert_eq!(s.assets.cached_bytes(), 7);
    // a prewarm, then a request: no new read
    s.assets.delay_ms.store(0, Ordering::SeqCst);
    resolve(&b, "uv", &["i\\y.png"], true).await;
    assert_eq!(s.assets.read_count(), 2);
    asset(&b, "uv", "i\\y.png").await;
    assert_eq!(s.assets.read_count(), 2);
}

#[tokio::test]
async fn resolve_keeps_input_order_drops_duplicates_and_reads_nothing_unless_warm() {
    let dir = Dir::new("uva-resolve");
    let pack = dir.pack("a.pack", &[("i\\a.png", b"a"), ("i\\b.webp", b"b")]);
    let b = backend();
    open(&b, "uv", &[pack]).await;
    let paths = ["i\\b.png", "i\\none.png", "i\\a.png", "i\\b.png", "I\\A.PNG", ""];
    let answer = resolve(&b, "uv", &paths, false).await;
    assert_eq!(answer, json!({"resolved": ["i\\b.png", "i\\a.png", "I\\A.PNG"], "expired": false}));
    let s = session(&b, "uv");
    assert_eq!((s.assets.read_count(), s.assets.keys().len()), (0, 0));
    let warmed = resolve(&b, "uv", &paths, true).await;
    assert_eq!(warmed, answer);
    assert_eq!((s.assets.read_count(), s.assets.keys().len()), (2, 2));
    let expired = resolve(&b, "ghost", &["i\\a.png"], true).await;
    assert_eq!(expired, json!({"resolved": [], "expired": true}));
}

// ---------------------------------------------------------------------------------------------------------------
// Sessions

#[tokio::test]
async fn the_session_cap_evicts_the_oldest_created_even_after_a_touch() {
    let dir = Dir::new("uva-cap");
    let pack = dir.pack("a.pack", &[("i\\a.png", b"a")]);
    let b = backend();
    for id in ["s1", "s2"] {
        open(&b, id, std::slice::from_ref(&pack)).await;
    }
    assert!(asset(&b, "s1", "i\\a.png").await.0["found"] == true);
    open(&b, "s3", std::slice::from_ref(&pack)).await;
    assert_eq!(asset(&b, "s1", "i\\a.png").await.0, json!({"found": false}));
    assert_eq!(resolve(&b, "s1", &["i\\a.png"], false).await["expired"], true);
    assert_eq!(asset(&b, "s2", "i\\a.png").await.0["found"], true);
    assert_eq!(asset(&b, "s3", "i\\a.png").await.0["found"], true);
}

#[tokio::test]
async fn reset_clears_the_asset_caches() {
    let dir = Dir::new("uva-reset");
    let pack = dir.pack("a.pack", &[("i\\a.png", b"a")]);
    let b = backend();
    open(&b, "uv", std::slice::from_ref(&pack)).await;
    asset(&b, "uv", "i\\a.png").await;
    assert_eq!(session(&b, "uv").assets.keys().len(), 1);
    assert_eq!(call(&b, "visuals_reset", json!({})).await["success"], true);
    assert_eq!(asset(&b, "uv", "i\\a.png").await.0, json!({"found": false}));
    open(&b, "uv", &[pack]).await;
    assert!(session(&b, "uv").assets.keys().is_empty());
}

#[tokio::test]
async fn the_unit_asset_host_answers_like_the_command_and_500_for_an_undecodable_dds() {
    use crate::app::feature::assets::AssetReply;
    let dir = Dir::new("uva-host");
    let dds = dxt1_dds(7);
    let pack = dir.pack("a.pack", &[("ui\\a.jpg", b"jpeg bytes"), ("ui\\t.dds", &dds), ("ui\\zero.dds", b""), ("ui\\zero.png", b"")]);
    let b = backend();
    open(&b, "uv", &[pack]).await;
    let serve = |session: &str, path: &str| {
        let segments = [session.to_owned(), path.to_owned()];
        let api = b.app();
        async move { api.serve_asset("unit-asset", &segments, None).await }
    };
    // raw bytes keep their mime type; every unit asset is immutable
    match serve("uv", "UI/A.PNG").await {
        AssetReply::Bytes { body, mime, cache_control } => {
            assert_eq!((body.as_slice(), mime.as_str(), cache_control), (&b"jpeg bytes"[..], "image/jpeg", "public, max-age=31536000, immutable"));
        }
        other => panic!("{other:?}"),
    }
    // a DDS is served as a PNG
    match serve("uv", "ui\\t.dds").await {
        AssetReply::Bytes { body, mime, .. } => assert_eq!((&body.as_slice()[..4], mime.as_str()), (&[137, 80, 78, 71][..], "image/png")),
        other => panic!("{other:?}"),
    }
    // an empty PNG is found (an empty body), an empty DDS cannot be encoded: 500, with the message for the log
    assert!(matches!(serve("uv", "ui\\zero.png").await, AssetReply::Bytes { ref body, .. } if body.as_slice().is_empty()));
    match serve("uv", "ui\\zero.dds").await {
        AssetReply::Failed(message) => assert!(message.contains("truncated"), "{message}"),
        other => panic!("{other:?}"),
    }
    // unknown session, blank pieces and a path nothing holds are 404
    for (session, path) in [("gone", "ui\\a.jpg"), ("uv", "ui\\none.png"), ("uv", ""), ("", "ui\\a.jpg"), ("uv", "  ")] {
        let reply = serve(session, path).await;
        assert!(matches!(reply, AssetReply::NotFound), "{session:?} {path:?}: {reply:?}");
    }
}
