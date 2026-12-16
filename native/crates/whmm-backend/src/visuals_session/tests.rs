//! Unit tests of the Visuals session over small packs written to a temp folder: priority, spelling, search paging,
//! the file-list cache (warm = cold, stale size and mtime), the session cap and reset, unreadable packs, the catalog
//! memo and the pack index identity. The synthetic-world golden is `tests/visuals_session_golden.rs`.
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};

use crate::{Backend, NullSink};

pub(super) fn pack_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut index = Vec::new();
    for (name, payload) in entries {
        index.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        index.push(0);
        index.extend_from_slice(name.as_bytes());
        index.push(0);
    }
    let mut out = Vec::new();
    out.extend_from_slice(b"PFH5");
    for n in [3u32, 0, 0, entries.len() as u32, index.len() as u32] {
        out.extend_from_slice(&n.to_le_bytes());
    }
    out.extend_from_slice(&[0xff, 0xff, 0xff, 0x7f]);
    out.extend_from_slice(&index);
    for (_, payload) in entries {
        out.extend_from_slice(payload);
    }
    out
}

pub(super) struct Dir(std::path::PathBuf);

impl Dir {
    pub(super) fn new(name: &str) -> Dir {
        let dir = std::env::temp_dir().join(format!("whmm-vsession-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Dir(dir)
    }

    pub(super) fn pack(&self, name: &str, entries: &[(&str, &[u8])]) -> String {
        let path = self.0.join(name);
        std::fs::write(&path, pack_bytes(entries)).unwrap();
        path.to_string_lossy().into_owned()
    }

    pub(super) fn path(&self, name: &str) -> String {
        self.0.join(name).to_string_lossy().into_owned()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn set_mtime(path: &str, seconds_after_epoch: u64) {
    let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
    file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds_after_epoch)).unwrap();
}

async fn call(b: &Backend, name: &str, args: Value) -> Value {
    serde_json::from_str(&b.call(name, &args.to_string(), None).await.unwrap()).unwrap()
}

fn backend() -> Backend {
    Backend::new("t", Arc::new(NullSink))
}

struct World {
    dir: Dir,
    vanilla: Vec<String>,
    mods: Vec<String>,
}

const VMD: &str = "variantmeshes\\variantmeshdefinitions\\x.variantmeshdefinition";

/// `variants.pack` (low), `data.pack`; mods `!!a`, `b` (the first sorted wins).
fn world(name: &str) -> World {
    let dir = Dir::new(name);
    let variants =
        dir.pack("variants.pack", &[(VMD, b"<VARIANT_MESH/>"), ("a\\v.dds", b"v"), ("a\\only_variants.dds", b"v")]);
    let data = dir.pack("data.pack", &[(VMD, b"data"), ("a\\only_data.wsmodel", b"d")]);
    let first = dir.pack("!!a.pack", &[(VMD, b"first mod"), ("a\\SPELL.dds", b"1"), ("a\\v.dds", b"1")]);
    let last = dir.pack("b.pack", &[(VMD, b"last mod"), ("a\\spell.dds", b"2"), ("b\\x.rigid_model_v2", b"2")]);
    World { dir, vanilla: vec![variants, data], mods: vec![first, last] }
}

fn open_args(world: &World, id: &str, prefill: bool) -> Value {
    json!({
        "sessionId": id, "game": "wh3",
        "vanillaPackPaths": world.vanilla, "modPackPaths": world.mods,
        "cachePath": world.dir.path("cache/files-cache-wh3.bin"), "appVersion": "1.0", "prefill": prefill,
    })
}

async fn open(b: &Backend, world: &World, id: &str) {
    assert_eq!(call(b, "visuals_session_open", open_args(world, id, false)).await["success"], true);
}

fn paths(result: &Value) -> Vec<String> {
    result["results"].as_array().unwrap().iter().map(|f| f["path"].as_str().unwrap().to_string()).collect()
}

#[tokio::test]
async fn resolve_priority_without_and_with_a_preferred_pack() {
    let w = world("priority");
    let b = backend();
    open(&b, &w, "s").await;
    let resolve = |preferred: Option<&str>| {
        let mut args = json!({"sessionId": "s", "fileName": VMD});
        if let Some(p) = preferred {
            args["preferredPackPath"] = json!(p);
        }
        call(&b, "visuals_resolve", args)
    };
    // the first sorted mod, then data.pack over variants.pack
    assert_eq!(resolve(None).await["packPath"], json!(w.mods[0]));
    // a preferred pack goes first, whichever it is
    for pack in w.mods.iter().chain(&w.vanilla) {
        assert_eq!(resolve(Some(pack)).await["packPath"], json!(pack));
    }
    // another spelling or an unknown pack is ignored
    assert_eq!(resolve(Some(&w.mods[1].to_uppercase())).await["packPath"], json!(w.mods[0]));
    assert_eq!(resolve(Some("C:\\no\\such.pack")).await["packPath"], json!(w.mods[0]));
    // without mods: data.pack beats variants.pack
    let vanilla_only = World { dir: Dir::new("priority-vanilla"), vanilla: w.vanilla.clone(), mods: Vec::new() };
    open(&b, &vanilla_only, "v").await;
    let r = call(&b, "visuals_resolve", json!({"sessionId": "v", "fileName": VMD})).await;
    assert_eq!(r["packPath"], json!(w.vanilla[1]));
    // the file a pack alone holds is found there
    let r = call(&b, "visuals_resolve", json!({"sessionId": "s", "fileName": "a\\only_variants.dds"})).await;
    assert_eq!(r["packPath"], json!(w.vanilla[0]));
}

#[tokio::test]
async fn resolve_names_and_the_extension_rule() {
    let w = world("names");
    let b = backend();
    open(&b, &w, "s").await;
    let resolve = |name: &str, fallback: bool| {
        call(
            &b,
            "visuals_resolve",
            json!({"sessionId": "s", "fileName": name, "variantMeshDefinitionFallback": fallback}),
        )
    };
    let r = resolve("X", true).await;
    assert_eq!(r["requestedPath"], "variantmeshes\\variantmeshdefinitions\\X.variantmeshdefinition");
    assert_eq!(r["fileName"], VMD);
    // without the fallback the name stays as given and is not found
    let r = resolve("X", false).await;
    assert_eq!((r["requestedPath"].as_str(), r["packPath"].is_null()), (Some("X"), true));
    // another case and slash style find the same pack spelling
    let r = resolve("A/V.DDS", false).await;
    assert_eq!((r["fileName"].as_str(), r["packPath"].as_str()), (Some("a\\v.dds"), Some(w.mods[0].as_str())));
    // an empty name resolves to nothing
    let r = resolve("  \\ ", true).await;
    assert_eq!(
        (r["success"].clone(), r["requestedPath"].clone(), r["packPath"].clone()),
        (json!(true), json!(""), Value::Null)
    );
}

#[tokio::test]
async fn exact_spelling_wins_before_the_folded_key() {
    let dir = Dir::new("exact");
    let both = dir.pack("m.pack", &[("a\\Same.dds", b"upper"), ("a\\same.dds", b"lower")]);
    let b = backend();
    let args = json!({"sessionId": "s", "game": "wh3", "vanillaPackPaths": [], "modPackPaths": [both],
        "cachePath": dir.path("c.bin"), "appVersion": "1"});
    call(&b, "visuals_session_open", args).await;
    for (asked, found) in
        [("a\\same.dds", "a\\same.dds"), ("a\\Same.dds", "a\\Same.dds"), ("A\\SAME.DDS", "a\\Same.dds")]
    {
        // an exact spelling is taken as is; a folded one takes the first name in UTF-16 order ("Same" < "same")
        let r = call(&b, "visuals_resolve", json!({"sessionId": "s", "fileName": asked})).await;
        assert_eq!(r["fileName"], found, "{asked}");
    }
}

#[tokio::test]
async fn file_list_merge_priority_spelling_and_extensions() {
    let w = world("merge");
    let b = backend();
    open(&b, &w, "s").await;
    let all = call(&b, "visuals_search", json!({"sessionId": "s"})).await;
    assert_eq!(all["success"], true);
    // only the searchable extensions; the first sorted mod's spelling wins ("SPELL" in !!a over "spell" in b)
    assert_eq!(
        paths(&all),
        ["a\\only_data.wsmodel", "a\\only_variants.dds", "a\\SPELL.dds", "a\\v.dds", "b\\x.rigid_model_v2", VMD]
    );
    assert_eq!(all["total"], 6);
    assert_eq!(all["results"][0]["ext"], "wsmodel");
    assert_eq!(all["results"][5]["ext"], "variantmeshdefinition");
}

#[tokio::test]
async fn search_matching_and_paging_edges() {
    let dir = Dir::new("paging");
    let names: Vec<String> = (0..1200).map(|i| format!("p\\f{i:04}.dds")).collect();
    let entries: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), b"x".as_slice())).collect();
    let pack = dir.pack("m.pack", &entries);
    let b = backend();
    let args = json!({"sessionId": "s", "game": "wh3", "vanillaPackPaths": [pack], "modPackPaths": [],
        "cachePath": dir.path("c.bin"), "appVersion": "1"});
    call(&b, "visuals_session_open", args).await;
    let search = |query: Value, offset: Value, limit: Value| {
        let mut args = json!({"sessionId": "s"});
        for (key, value) in [("query", query), ("offset", offset), ("limit", limit)] {
            if value != json!("__absent__") {
                args[key] = value;
            }
        }
        call(&b, "visuals_search", args)
    };
    let absent = || json!("__absent__");
    let r = search(json!(""), absent(), absent()).await;
    assert_eq!((r["total"].clone(), r["results"].as_array().unwrap().len()), (json!(1200), 1000));
    for (offset, limit, count) in [
        (json!(0), json!(0), 1000),
        (json!(0), json!(null), 1000),
        (json!(0), json!(-3), 1),
        (json!(0), json!(5000), 1000),
        (json!(0), json!(2.7), 2),
        (json!(0), json!(1), 1),
        (json!(2.7), json!(5), 5),
        (json!(0.9), json!(3), 3),
        (json!(-4), json!(3), 3),
        (json!(null), json!(3), 3),
        (json!(999), json!(10), 10),
        (json!(1195), json!(10), 5),
        (json!(5000), json!(10), 0),
        (json!("3"), json!("2"), 2),
    ] {
        let r = search(json!(""), offset.clone(), limit.clone()).await;
        assert_eq!(r["results"].as_array().unwrap().len(), count, "{offset} {limit}");
        assert_eq!(r["total"], 1200);
    }
    let r = search(json!(""), json!("3"), json!("2")).await;
    assert_eq!(paths(&r), ["p\\f0003.dds", "p\\f0004.dds"]);
    let r = search(json!(""), json!(10), json!(10)).await;
    assert_eq!(paths(&r)[0], "p\\f0010.dds");
    // matching: a case-insensitive substring of the normalized path
    for query in ["F0007", "  f0007 ", "P/f0007", "\\f0007.DDS"] {
        let r = search(json!(query), absent(), absent()).await;
        assert_eq!((r["total"].clone(), paths(&r)), (json!(1), vec!["p\\f0007.dds".to_string()]), "{query}");
    }
    assert_eq!(search(json!("zzz"), absent(), absent()).await["total"], 0);
    // a missing or null query searches everything
    let r = call(&b, "visuals_search", json!({"sessionId": "s", "query": null, "limit": 3})).await;
    assert_eq!((r["total"].clone(), r["results"].as_array().unwrap().len()), (json!(1200), 3));
    // an argument of the wrong type is a backend error, not a result
    let wrong = b.call("visuals_search", &json!({"sessionId": "s", "query": 5}).to_string(), None).await;
    assert_eq!(wrong.unwrap_err().code, "INVALID_ARGS");
    let wrong = b.call("visuals_search", &json!({"query": "x"}).to_string(), None).await;
    assert_eq!(wrong.unwrap_err().code, "INVALID_ARGS");
}

#[tokio::test]
async fn warm_equals_cold_and_stale_packs_are_rescanned() {
    let w = world("warm");
    let b = backend();
    let cold = {
        open(&b, &w, "s").await;
        call(&b, "visuals_search", json!({"sessionId": "s"})).await
    };
    let cache = w.dir.path("cache/files-cache-wh3.bin");
    let written = std::fs::read(&cache).unwrap();
    // a second session over the same cache: prefill finds every entry current, and the list is equal
    let warm_backend = backend();
    let opened = call(&warm_backend, "visuals_session_open", open_args(&w, "s", true)).await;
    assert_eq!(opened["prefilled"], true);
    let warm = call(&warm_backend, "visuals_search", json!({"sessionId": "s"})).await;
    assert_eq!(cold, warm);
    assert_eq!(std::fs::read(&cache).unwrap(), written, "a warm run does not rewrite the file");
    // the prefilled session built nothing (no pack index was opened)
    assert!(
        warm_backend.shared.visuals_sessions.get("s").unwrap().builds.load(std::sync::atomic::Ordering::SeqCst) == 0
    );

    // a changed mod: a different size and mtime are stale, the prefill answers false, the list sees the new file
    w.dir.pack("b.pack", &[(VMD, b"last mod"), ("b\\new_file.dds", b"2")]);
    let stale = backend();
    let opened = call(&stale, "visuals_session_open", open_args(&w, "s", true)).await;
    assert_eq!(opened["prefilled"], false);
    let list = call(&stale, "visuals_search", json!({"sessionId": "s", "query": "new_file"})).await;
    assert_eq!(list["total"], 1);
    assert_eq!(call(&stale, "visuals_search", json!({"sessionId": "s", "query": "x.rigid"})).await["total"], 0);
    assert_ne!(std::fs::read(&cache).unwrap(), written, "the changed mod was written back");
    let after = backend();
    assert_eq!(call(&after, "visuals_session_open", open_args(&w, "s", true)).await["prefilled"], true);

    // the same size with a new mtime is stale too
    set_mtime(&w.mods[1], 1_000_000_000);
    let touched = backend();
    assert_eq!(call(&touched, "visuals_session_open", open_args(&w, "s", true)).await["prefilled"], false);
}

#[tokio::test]
async fn a_cache_of_another_game_or_app_version_is_not_used() {
    let w = world("header");
    let b = backend();
    open(&b, &w, "s").await;
    call(&b, "visuals_search", json!({"sessionId": "s"})).await;
    let mut other_version = open_args(&w, "s", true);
    other_version["appVersion"] = json!("2.0");
    assert_eq!(call(&backend(), "visuals_session_open", other_version).await["prefilled"], false);
    let mut other_game = open_args(&w, "s", true);
    other_game["game"] = json!("wh2");
    assert_eq!(call(&backend(), "visuals_session_open", other_game).await["prefilled"], false);
    assert_eq!(call(&backend(), "visuals_session_open", open_args(&w, "s", true)).await["prefilled"], true);
    // a corrupt cache file reads as empty and the list still builds
    std::fs::write(w.dir.path("cache/files-cache-wh3.bin"), b"garbage").unwrap();
    let b = backend();
    assert_eq!(call(&b, "visuals_session_open", open_args(&w, "s", true)).await["prefilled"], false);
    assert_eq!(call(&b, "visuals_search", json!({"sessionId": "s"})).await["total"], 6);
}

#[tokio::test]
async fn at_most_two_sessions_and_a_reset_drops_them() {
    let w = world("cap");
    let b = backend();
    for id in ["s1", "s2"] {
        open(&b, &w, id).await;
    }
    // s1 becomes the most recent, so opening s3 evicts s2
    assert_eq!(call(&b, "visuals_search", json!({"sessionId": "s1", "limit": 1})).await["success"], true);
    open(&b, &w, "s3").await;
    let expired = json!({"success": false, "error": "Visuals session expired or missing"});
    let answer = call(&b, "visuals_search", json!({"sessionId": "s2"})).await;
    assert_eq!(
        (answer["success"].clone(), answer["error"].clone()),
        (expired["success"].clone(), expired["error"].clone())
    );
    for id in ["s1", "s3"] {
        assert_eq!(call(&b, "visuals_search", json!({"sessionId": id, "limit": 1})).await["success"], true, "{id}");
    }
    // opening an id again replaces the session (the count stays 2)
    open(&b, &w, "s3").await;
    assert_eq!(b.shared.visuals_sessions.ids(), ["s3", "s1"]);
    // every command reports an expired session by the same text
    for (command, args) in [
        ("visuals_resolve", json!({"sessionId": "s2", "fileName": "x"})),
        ("visuals_read_vmd", json!({"sessionId": "s2", "fileName": "x"})),
        ("visuals_vmd_catalog", json!({"sessionId": "s2", "assetPath": "x"})),
        ("visuals_session_diagnostics", json!({"sessionId": "s2"})),
    ] {
        let answer = call(&b, command, args).await;
        assert_eq!(
            (answer["success"].clone(), answer["error"].clone()),
            (json!(false), expired["error"].clone()),
            "{command}"
        );
    }
    let reset = call(&b, "visuals_reset", json!({})).await;
    assert_eq!(reset["success"], true);
    for id in ["s1", "s3"] {
        assert_eq!(call(&b, "visuals_search", json!({"sessionId": id})).await["error"], expired["error"], "{id}");
    }
    assert!(b.shared.visuals_sessions.ids().is_empty());
    // a session can be opened again after a reset
    open(&b, &w, "s1").await;
    assert_eq!(call(&b, "visuals_search", json!({"sessionId": "s1", "limit": 1})).await["success"], true);
    b.release_memory();
    assert!(b.shared.visuals_sessions.ids().is_empty());
}

#[tokio::test]
async fn an_unknown_game_is_a_backend_error() {
    let w = world("game");
    let mut args = open_args(&w, "s", false);
    args["game"] = json!("nope");
    let e = backend().call("visuals_session_open", &args.to_string(), None).await.unwrap_err();
    assert_eq!(e.code, "INVALID_ARGS");
}

#[tokio::test]
async fn unreadable_packs_are_skipped_everywhere_and_recorded() {
    let w = world("unreadable");
    // a truncated pack (its index claims more bytes than the file has), a missing file and a directory
    let mut damaged = pack_bytes(&[(VMD, b"damaged"), ("a\\damaged.dds", b"x"), ("a\\more.dds", b"y")]);
    damaged.truncate(40);
    let truncated = w.dir.path("!!!truncated.pack");
    std::fs::write(&truncated, damaged).unwrap();
    let missing = w.dir.path("missing.pack");
    let directory = w.dir.path("dir.pack");
    std::fs::create_dir_all(&directory).unwrap();
    let mut mods = vec![truncated.clone(), missing.clone(), directory.clone()];
    mods.extend(w.mods.clone());
    let mut args = open_args(&w, "s", false);
    args["modPackPaths"] = json!(mods);
    args["vanillaPackPaths"] = json!([w.dir.path("variants_missing.pack"), w.vanilla[0], w.vanilla[1]]);
    let b = backend();
    call(&b, "visuals_session_open", args).await;

    // the list is the readable packs' list; nothing turns into an error
    let all = call(&b, "visuals_search", json!({"sessionId": "s"})).await;
    assert_eq!((all["success"].clone(), all["total"].clone()), (json!(true), json!(6)));
    // resolve skips them and finds the first readable mod
    let r = call(&b, "visuals_resolve", json!({"sessionId": "s", "fileName": VMD})).await;
    assert_eq!(r["packPath"], json!(w.mods[0]));
    let r = call(&b, "visuals_read_vmd", json!({"sessionId": "s", "fileName": VMD})).await;
    assert_eq!((r["success"].clone(), r["text"].clone()), (json!(true), json!("first mod")));
    // a name only the damaged pack lists is simply not found
    let r = call(&b, "visuals_read_vmd", json!({"sessionId": "s", "fileName": "damaged"})).await;
    assert_eq!(r["success"], false);
    assert!(r["error"].as_str().unwrap().starts_with("File not found in enabled mods"));
    let r = call(&b, "visuals_vmd_catalog", json!({"sessionId": "s", "assetPath": VMD})).await;
    assert_eq!(r["success"], true);
    // each skipped pack is on the diagnostics list, once
    let diagnostics = call(&b, "visuals_session_diagnostics", json!({"sessionId": "s"})).await;
    let lines: Vec<String> =
        diagnostics["diagnostics"].as_array().unwrap().iter().map(|l| l.as_str().unwrap().to_string()).collect();
    for skipped in [&truncated, &missing, &directory, &w.dir.path("variants_missing.pack")] {
        assert_eq!(lines.iter().filter(|line| line.contains(skipped.as_str())).count(), 1, "{skipped}: {lines:?}");
    }
    assert_eq!(lines.len(), 4, "{lines:?}");
    // a pack that stops being readable while the session is open is skipped from then on
    std::fs::remove_file(&w.mods[0]).unwrap();
    let r = call(&b, "visuals_resolve", json!({"sessionId": "s", "fileName": VMD})).await;
    assert_eq!(r["packPath"], json!(w.mods[1]));
}

#[tokio::test]
async fn pack_indexes_follow_the_file_identity() {
    let w = world("identity");
    let b = backend();
    open(&b, &w, "s").await;
    let read = || call(&b, "visuals_read_vmd", json!({"sessionId": "s", "fileName": VMD}));
    assert_eq!(read().await["text"], "first mod");
    // a rewritten pack (other size) is reopened, not served from the old index
    w.dir.pack("!!a.pack", &[(VMD, b"first mod, edited")]);
    assert_eq!(read().await["text"], "first mod, edited");
    // the same size with another mtime is reopened too
    w.dir.pack("!!a.pack", &[(VMD, b"first mod, EDITED")]);
    set_mtime(&w.mods[0], 1_500_000_000);
    assert_eq!(read().await["text"], "first mod, EDITED");
}

#[tokio::test]
async fn read_decodes_text_and_reports_the_handler_errors() {
    let dir = Dir::new("read");
    let mut utf16 = vec![0xFF, 0xFE];
    utf16.extend("<A>é</A>".encode_utf16().flat_map(u16::to_le_bytes));
    utf16.push(0x7F); // an odd trailing byte is dropped
    let mut bom = vec![0xEF, 0xBB, 0xBF];
    bom.extend_from_slice("<B/>".as_bytes());
    let pack = dir.pack(
        "m.pack",
        &[
            ("variantmeshes\\variantmeshdefinitions\\utf16.variantmeshdefinition", &utf16),
            ("variantmeshes\\variantmeshdefinitions\\bom.variantmeshdefinition", &bom),
            ("variantmeshes\\variantmeshdefinitions\\zero.variantmeshdefinition", b""),
            ("variantmeshes\\t.dds", b"DDS \xff"),
        ],
    );
    let b = backend();
    let args = json!({"sessionId": "s", "game": "wh3", "vanillaPackPaths": [], "modPackPaths": [pack],
        "cachePath": dir.path("c.bin"), "appVersion": "1"});
    call(&b, "visuals_session_open", args).await;
    let text = |name: &'static str| {
        let b = &b;
        async move { call(b, "visuals_read_vmd", json!({"sessionId": "s", "fileName": name})).await }
    };
    assert_eq!(text("utf16").await["text"], "<A>é</A>");
    assert_eq!(text("bom").await["text"], "<B/>");
    let zero = text("zero").await;
    assert_eq!((zero["success"].clone(), zero["text"].clone()), (json!(true), json!("")));
    // any file reads as text, extension kept; invalid UTF-8 is replaced
    assert_eq!(text("variantmeshes\\t.dds").await["text"], "DDS \u{fffd}");
    let found = text("UTF16").await;
    assert_eq!(found["resolved"]["fileName"], "variantmeshes\\variantmeshdefinitions\\utf16.variantmeshdefinition");
    assert_eq!(found["resolved"]["packPath"], json!(dir.path("m.pack")));
    let missing = text("nope").await;
    assert_eq!(
        missing["error"],
        "File not found in enabled mods or vanilla visuals packs (variants*.pack/data.pack): variantmeshes\\variantmeshdefinitions\\nope.variantmeshdefinition"
    );
    for blank in ["", "   ", "\\"] {
        assert_eq!(text(blank).await["error"], "Missing variantmeshdefinition path", "{blank:?}");
    }
}

#[tokio::test]
async fn catalog_is_memoised_per_session_by_the_lower_cased_path() {
    let dir = Dir::new("catalog");
    let vmd = |model: &str| {
        format!("<VARIANT_MESH><SLOT name=\"body\"><VARIANT_MESH model=\"{model}\"/></SLOT></VARIANT_MESH>")
    };
    let first = vmd("a.rigid_model_v2");
    let pack = dir.pack("m.pack", &[(VMD, first.as_bytes())]);
    let b = backend();
    let args = json!({"sessionId": "s", "game": "wh3", "vanillaPackPaths": [], "modPackPaths": [pack],
        "cachePath": dir.path("c.bin"), "appVersion": "1"});
    call(&b, "visuals_session_open", args.clone()).await;
    let catalog = |path: &str| call(&b, "visuals_vmd_catalog", json!({"sessionId": "s", "assetPath": path}));
    let one = catalog(VMD).await;
    assert_eq!(one["success"], true);
    assert_eq!(one["catalog"]["slots"][0]["choices"][0]["targetPath"], "a.rigid_model_v2");
    // the pack changes: the same session keeps its memo (keyed by the lower-cased normalized path) ...
    let second = vmd("b.rigid_model_v2");
    dir.pack("m.pack", &[(VMD, second.as_bytes())]);
    assert_eq!(
        catalog(&VMD.to_uppercase()).await["catalog"]["slots"][0]["choices"][0]["targetPath"],
        "a.rigid_model_v2"
    );
    assert_eq!(catalog(&format!("/{VMD}")).await, one.clone());
    // ... and a re-opened session starts empty
    call(&b, "visuals_session_open", args).await;
    assert_eq!(catalog(VMD).await["catalog"]["slots"][0]["choices"][0]["targetPath"], "b.rigid_model_v2");
    // a missing root is still a success with the "was not found" diagnostic
    let missing = catalog("nothing_here").await;
    assert_eq!(missing["success"], true);
    assert_eq!(missing["catalog"]["slots"], json!([]));
    assert_eq!(catalog("").await["error"], "Missing variantmeshdefinition path");
}

#[tokio::test]
async fn concurrent_first_searches_share_one_file_list_build() {
    let w = world("concurrent");
    let b = backend();
    open(&b, &w, "s").await;
    let calls: Vec<_> = (0..8)
        .map(|_| {
            let b = b.clone();
            tokio::spawn(async move { call(&b, "visuals_search", json!({"sessionId": "s"})).await })
        })
        .collect();
    let mut answers = Vec::new();
    for call in calls {
        answers.push(call.await.unwrap());
    }
    assert!(answers.windows(2).all(|pair| pair[0] == pair[1]));
    assert_eq!(answers[0]["total"], 6);
    let builds = b.shared.visuals_sessions.get("s").unwrap().builds.load(std::sync::atomic::Ordering::SeqCst);
    assert_eq!(builds, 1);
}

// ---------------------------------------------------------------------------------------------------------------
// S17-1c: the DDS hover LRU, extract rules

/// A 4x4 DXT1 file whose colour block is `fill`.
pub(super) fn dxt1_dds(fill: u8) -> Vec<u8> {
    let mut dds = vec![0u8; 128];
    dds[0..4].copy_from_slice(b"DDS ");
    dds[4..8].copy_from_slice(&124u32.to_le_bytes());
    dds[12..16].copy_from_slice(&4u32.to_le_bytes());
    dds[16..20].copy_from_slice(&4u32.to_le_bytes());
    dds[28..32].copy_from_slice(&1u32.to_le_bytes());
    dds[76..80].copy_from_slice(&32u32.to_le_bytes());
    dds[80..84].copy_from_slice(&4u32.to_le_bytes());
    dds[84..88].copy_from_slice(b"DXT1");
    dds.extend_from_slice(&[fill; 8]);
    dds
}

async fn hover(b: &Backend, id: &str, path: &str) -> (bool, Vec<Vec<u8>>) {
    let args = json!({"sessionId": id, "path": path}).to_string();
    let (json, buffers) = b.call_with_buffers("visuals_dds_preview", &args, Vec::new(), None).await.unwrap();
    (serde_json::from_str::<Value>(&json).unwrap()["found"] == true, buffers)
}

fn dds_builds(b: &Backend) -> usize {
    b.shared.visuals_dds.builds.load(std::sync::atomic::Ordering::SeqCst)
}

/// One mod pack with `count` small DDS files `t\d<i>.dds`, a text file and a file that is not a DDS.
fn dds_session(name: &str, count: usize) -> (World, Backend) {
    let dir = Dir::new(name);
    let payloads: Vec<(String, Vec<u8>)> =
        (0..count).map(|i| (format!("t\\d{i:03}.dds"), dxt1_dds(i as u8))).collect();
    let mut entries: Vec<(&str, &[u8])> = payloads.iter().map(|(n, p)| (n.as_str(), p.as_slice())).collect();
    entries.push(("t\\garbage.dds", b"not a dds file at all"));
    let pack = dir.pack("m.pack", &entries);
    (World { dir, vanilla: Vec::new(), mods: vec![pack] }, backend())
}

#[tokio::test]
async fn hover_lru_keeps_48_hits_do_not_build_and_misses_are_not_kept() {
    let (w, b) = dds_session("hover-lru", 50);
    open(&b, &w, "s").await;
    for i in 0..48 {
        let (found, buffers) = hover(&b, "s", &format!("t\\d{i:03}.dds")).await;
        assert!(found && buffers.len() == 1 && buffers[0].starts_with(&[137, 80, 78, 71]), "{i}");
    }
    assert_eq!((b.shared.visuals_dds.keys().len(), dds_builds(&b)), (48, 48));
    // a hit builds nothing and moves to the most recent end; the key is `<id>|<preferred>|<lower-cased path>`
    assert!(hover(&b, "s", "T\\D000.DDS").await.0);
    assert_eq!(dds_builds(&b), 48);
    assert_eq!(b.shared.visuals_dds.keys().last().unwrap(), "s||t\\d000.dds");
    // a 49th file evicts the least recently used one: d001 (d000 was just used)
    assert!(hover(&b, "s", "t\\d048.dds").await.0);
    assert_eq!((b.shared.visuals_dds.keys().len(), dds_builds(&b)), (48, 49));
    assert!(!b.shared.visuals_dds.keys().contains(&"s||t\\d001.dds".to_string()));
    assert!(hover(&b, "s", "t\\d001.dds").await.0);
    assert_eq!(dds_builds(&b), 50, "the evicted preview is built again");
    // misses are not kept: not found, not a DDS (decode error) and an unknown session
    let keys = b.shared.visuals_dds.keys();
    for (id, path) in [("s", "t\\nope.dds"), ("s", "t\\garbage.dds"), ("zz", "t\\d002.dds")] {
        let before = dds_builds(&b);
        for _ in 0..2 {
            let (found, buffers) = hover(&b, id, path).await;
            assert!(!found && buffers.is_empty(), "{id} {path}");
        }
        assert_eq!(dds_builds(&b), before + 2, "{path}: a miss must be built again");
    }
    assert_eq!(b.shared.visuals_dds.keys(), keys);
}

#[tokio::test]
async fn concurrent_hovers_of_one_key_share_one_build() {
    let (w, b) = dds_session("hover-shared", 3);
    open(&b, &w, "s").await;
    let results = tokio::join!(
        hover(&b, "s", "t\\d000.dds"),
        hover(&b, "s", "t\\d000.dds"),
        hover(&b, "s", "T\\d000.dds"),
        hover(&b, "s", "t\\d000.dds"),
    );
    for (found, buffers) in [&results.0, &results.1, &results.2, &results.3] {
        assert!(*found && buffers.len() == 1);
    }
    assert_eq!(dds_builds(&b), 1);
    // the same for a miss: one build answers every waiter, and none is kept
    let misses = tokio::join!(hover(&b, "s", "t\\nope.dds"), hover(&b, "s", "t\\nope.dds"), hover(&b, "s", "t\\nope.dds"));
    assert!(!misses.0 .0 && !misses.1 .0 && !misses.2 .0);
    assert_eq!(dds_builds(&b), 2);
    assert_eq!(b.shared.visuals_dds.keys().len(), 1);
}

#[tokio::test]
async fn replacing_a_session_drops_its_previews_and_a_reset_drops_all() {
    let (w, b) = dds_session("hover-replace", 2);
    open(&b, &w, "s").await;
    open(&b, &w, "other").await;
    assert!(hover(&b, "s", "t\\d000.dds").await.0);
    assert!(hover(&b, "other", "t\\d000.dds").await.0);
    assert!(hover(&b, "s", "t\\d001.dds").await.0);
    assert_eq!(b.shared.visuals_dds.keys().len(), 3);
    open(&b, &w, "s").await;
    assert_eq!(b.shared.visuals_dds.keys(), ["other||t\\d000.dds"]);
    // the preferred pack is part of the key
    let args = json!({"sessionId": "other", "path": "t\\d000.dds", "preferredPackPath": w.mods[0]}).to_string();
    assert!(b.call_with_buffers("visuals_dds_preview", &args, Vec::new(), None).await.is_ok());
    assert_eq!(b.shared.visuals_dds.keys().len(), 2);
    assert_eq!(call(&b, "visuals_reset", json!({})).await["success"], true);
    assert!(b.shared.visuals_dds.keys().is_empty());
}

#[tokio::test]
async fn a_plain_call_of_the_hover_command_is_refused() {
    let b = backend();
    let error = b.call("visuals_dds_preview", &json!({"sessionId": "s", "path": "x"}).to_string(), None).await.unwrap_err();
    assert!(error.message.contains("takes buffers"), "{}", error.message);
}

fn extract_args(w: &World, id: &str, out: &str, files: Value) -> Value {
    json!({"sessionId": id, "outputDirectory": w.dir.path(out), "filePaths": files, "preserveFolders": false})
}

#[tokio::test]
async fn flat_extraction_skips_a_name_that_collides_case_insensitively() {
    let dir = Dir::new("flat");
    let pack = dir.pack("m.pack", &[("a\\X.dds", b"first"), ("b\\x.dds", b"second"), ("c\\y.dds", b"third")]);
    let w = World { dir, vanilla: Vec::new(), mods: vec![pack] };
    let b = backend();
    open(&b, &w, "s").await;
    let answer = call(&b, "visuals_extract", extract_args(&w, "s", "flat", json!(["a\\X.dds", "b\\x.dds", "c\\y.dds"]))).await;
    assert_eq!(answer["success"], true);
    assert_eq!(answer["writtenCount"], 2);
    assert_eq!(answer["skipped"], json!([{"name": "b\\x.dds", "reason": "Flat extraction name collision: x.dds"}]));
    assert_eq!(std::fs::read(w.dir.path("flat/X.dds")).unwrap(), b"first");
    assert_eq!(std::fs::read(w.dir.path("flat/y.dds")).unwrap(), b"third");
    // the folder layout keeps both
    let mut args = extract_args(&w, "s", "folders", json!(["a\\X.dds", "b\\x.dds"]));
    args["preserveFolders"] = json!(true);
    let answer = call(&b, "visuals_extract", args).await;
    assert_eq!((answer["writtenCount"].clone(), answer["skipped"].clone()), (json!(2), json!([])));
}

#[tokio::test]
async fn paths_with_dot_dot_and_outside_the_folder_are_skipped_not_written() {
    let dir = Dir::new("escape");
    let pack = dir.pack("m.pack", &[("a\\..\\up.dds", b"x"), ("a\\a..b.dds", b"y"), ("ok\\fine.dds", b"w")]);
    let w = World { dir, vanilla: Vec::new(), mods: vec![pack] };
    let b = backend();
    open(&b, &w, "s").await;
    let mut args = extract_args(&w, "s", "escape/out", json!(["a\\..\\up.dds", "a\\a..b.dds", "ok\\fine.dds"]));
    args["preserveFolders"] = json!(true);
    let answer = call(&b, "visuals_extract", args).await;
    assert_eq!(answer["writtenCount"], 1);
    let names: Vec<&str> = answer["skipped"].as_array().unwrap().iter().map(|s| s["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["a\\..\\up.dds", "a\\a..b.dds"]);
    assert!(answer["skipped"].as_array().unwrap().iter().all(|s| s["reason"] == "Invalid output path"));
    assert!(!std::path::Path::new(&w.dir.path("escape/up.dds")).exists());
}

#[tokio::test]
async fn the_visuals_dds_host_answers_png_with_the_hover_headers_and_404_for_every_miss() {
    use crate::app::feature::assets::AssetReply;
    let (w, b) = dds_session("hover-host", 2);
    open(&b, &w, "s").await;
    let api = b.app();
    let segments = |session: &str, path: &str| vec![session.to_owned(), path.to_owned()];
    // a hit: PNG, not immutable (the session's packs can change under one URL), the same body the command returns
    match api.serve_asset("visuals-dds", &segments("s", "T\\D000.DDS"), None).await {
        AssetReply::Bytes { body, mime, cache_control } => {
            assert_eq!((mime.as_str(), cache_control), ("image/png", "public, max-age=31536000"));
            assert_eq!(body.as_slice(), hover(&b, "s", "t\\d000.dds").await.1[0].as_slice());
        }
        other => panic!("{other:?}"),
    }
    // `?pack=` is read like URLSearchParams (percent escapes, `+` as space) and is part of the hover key
    let query = format!("pack={}", w.mods[0].replace('\\', "%5C").replace(':', "%3A").replace(' ', "+"));
    assert!(matches!(api.serve_asset("visuals-dds", &segments("s", "t\\d001.dds"), Some(&query)).await, AssetReply::Bytes { .. }));
    assert!(b.shared.visuals_dds.keys().iter().any(|key| key == &format!("s|{}|t\\d001.dds", w.mods[0])), "{:?}", b.shared.visuals_dds.keys());
    // misses answer 404 (the failure is logged inside): not found, not a DDS, no session, a missing segment
    for (session, path) in [("s", "t\\nope.dds"), ("s", "t\\garbage.dds"), ("zz", "t\\d000.dds"), ("s", ""), ("", "t\\d000.dds")] {
        assert!(matches!(api.serve_asset("visuals-dds", &segments(session, path), None).await, AssetReply::NotFound), "{session} {path}");
    }
    assert!(matches!(api.serve_asset("visuals-dds", &["s".to_owned()], None).await, AssetReply::NotFound));
}
