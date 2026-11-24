use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::commands::panic_for_test;
use crate::{collect_commands, Backend, CommandError, EventSink};

#[derive(Default)]
struct Recorder(Mutex<Vec<(String, String)>>);

impl EventSink for Recorder {
    fn emit(&self, name: &str, payload_json: String) {
        self.0.lock().unwrap().push((name.to_string(), payload_json));
    }
}

fn backend() -> (Backend, Arc<Recorder>) {
    let rec = Arc::new(Recorder::default());
    let mut commands = crate::commands::all_commands();
    commands.extend(collect_commands![panic_for_test]);
    (Backend::with_commands("1.2.3", rec.clone(), commands), rec)
}

fn err(r: Result<String, CommandError>) -> CommandError {
    r.expect_err("expected an error")
}

#[tokio::test]
async fn native_status_round_trip() {
    let (b, _) = backend();
    let json = b.call("native_status", "{}", None).await.unwrap();
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(v["version"], "1.2.3");
    assert_eq!(v["platform"], std::env::consts::OS);
    assert!(v["rayonThreads"].as_u64().unwrap() >= 1);
    let names: Vec<&str> = v["commands"].as_array().unwrap().iter().map(|n| n.as_str().unwrap()).collect();
    assert!(names.contains(&"dev_ticker") && names.contains(&"native_status") && names.contains(&"panic_for_test"));
    assert!(names.contains(&"vanilla_db_cache_open") && names.contains(&"vanilla_loc_cache_entries"));
}

#[tokio::test]
async fn unknown_command() {
    let (b, _) = backend();
    let e = err(b.call("nope", "{}", None).await);
    assert_eq!(e.code, "UNKNOWN_COMMAND");
}

#[tokio::test]
async fn invalid_args() {
    let (b, _) = backend();
    for bad in ["not json", "{\"count\":\"x\",\"intervalMs\":1}", "{}"] {
        let e = err(b.call("dev_ticker", bad, None).await);
        assert_eq!(e.code, "INVALID_ARGS", "{bad}");
        assert!(!e.message.is_empty());
    }
}

#[tokio::test]
async fn ticker_emits_in_order() {
    let (b, rec) = backend();
    let out = b.call("dev_ticker", "{\"count\":3,\"intervalMs\":1}", Some("r1")).await.unwrap();
    assert_eq!(out, "{\"ticks\":3}");
    let events = rec.0.lock().unwrap().clone();
    let expected: Vec<(String, String)> = (1..=3)
        .map(|n| ("dev_tick".to_string(), format!("{{\"requestId\":\"r1\",\"n\":{n}}}")))
        .collect();
    assert_eq!(events, expected);
}

#[tokio::test]
async fn cancel_stops_ticker() {
    let (b, rec) = backend();
    let b2 = b.clone();
    let task = tokio::spawn(async move { b2.call("dev_ticker", "{\"count\":1000,\"intervalMs\":5}", Some("c1")).await });
    tokio::time::sleep(Duration::from_millis(40)).await;
    b.cancel("c1");
    let e = err(task.await.unwrap());
    assert_eq!(e.code, "CANCELLED");
    let seen = rec.0.lock().unwrap().len();
    assert!(seen > 0 && seen < 1000);
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(rec.0.lock().unwrap().len(), seen, "ticks must stop after cancel");
    // The id is free again and cancelling an unknown id is a no-op.
    b.cancel("c1");
    assert!(b.call("dev_ticker", "{\"count\":1,\"intervalMs\":1}", Some("c1")).await.is_ok());
}

#[tokio::test]
async fn duplicate_request_id_rejected() {
    let (b, _) = backend();
    let b2 = b.clone();
    let task = tokio::spawn(async move { b2.call("dev_ticker", "{\"count\":1000,\"intervalMs\":5}", Some("d")).await });
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(err(b.call("native_status", "{}", Some("d")).await).code, "INVALID_ARGS");
    b.cancel("d");
    let _ = task.await;
}

#[tokio::test]
async fn panic_becomes_internal_and_backend_survives() {
    let (b, _) = backend();
    let e = err(b.call("panic_for_test", "{}", Some("p")).await);
    assert_eq!(e.code, "INTERNAL");
    assert!(e.message.contains("intentional command panic"), "{}", e.message);
    assert!(b.call("native_status", "{}", Some("p")).await.is_ok(), "request id released after a panic");
}

#[tokio::test]
async fn spawn_cpu_runs_and_catches_panics() {
    let (b, _) = backend();
    assert_eq!(b.spawn_cpu(|| 40 + 2).await.unwrap(), 42);
    let e = b.spawn_cpu(|| -> u32 { panic!("boom") }).await.unwrap_err();
    assert_eq!(e.code, "INTERNAL");
}

#[test]
fn specta_signature_hides_context() {
    let f = specta::function::fn_datatype!(crate::commands::native_status)(&mut specta::Types::default());
    assert_eq!(f.name(), "native_status");
    assert_eq!(f.args().len(), 1);
}

#[test]
fn log_bridge_forwards_records() {
    struct Sink(Mutex<Vec<(String, String, String)>>);
    impl crate::LogSink for Sink {
        fn log(&self, level: &str, target: &str, message: &str) {
            self.0.lock().unwrap().push((level.into(), target.into(), message.into()));
        }
    }
    let sink = Arc::new(Sink(Mutex::new(Vec::new())));
    assert!(crate::log_bridge::install(sink.clone(), log::LevelFilter::Info));
    // A second install only swaps the sink.
    assert!(crate::log_bridge::install(sink.clone(), log::LevelFilter::Info));
    log::warn!(target: "whmm_test", "hello {}", 1);
    log::debug!(target: "whmm_test", "filtered");
    let got = sink.0.lock().unwrap().clone();
    assert_eq!(got, vec![("warn".to_string(), "whmm_test".to_string(), "hello 1".to_string())]);
}

mod vanilla_cache_tests {
    use std::path::PathBuf;

    use serde_json::{json, Value};
    use whmm_core::vanilla_db_cache::reader::{TypedColumn, TypedTable};

    use crate::vanilla_cache::{TypedRowsData, VanillaDbCacheTypedRows};
    use crate::{Backend, CommandError, NullSink};

    fn temp_file(name: &str, bytes: &[u8]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("whmm-backend-vc-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("cache.bin");
        std::fs::write(&path, bytes).unwrap();
        path
    }

    /// Keys "a", "b"; values "x", "yz"; no provenance.
    fn tiny_loc(value_b: &[u8]) -> Vec<u8> {
        let mut bytes = b"WLCC".to_vec();
        for n in [4u32, 2, 6, 1, 1 + value_b.len() as u32, 0, 0, 0] {
            bytes.extend_from_slice(&n.to_le_bytes());
        }
        bytes.extend_from_slice(&[0, 1, b'a', 0, 1, b'b']);
        bytes.extend_from_slice(&0u32.to_le_bytes());
        for o in [0u32, 1, 1 + value_b.len() as u32] {
            bytes.extend_from_slice(&o.to_le_bytes());
        }
        bytes.push(b'x');
        bytes.extend_from_slice(value_b);
        bytes.extend_from_slice(&[0xff; 4]);
        bytes.extend_from_slice(&[0xff; 8]);
        bytes
    }

    async fn call(b: &Backend, name: &str, args: Value) -> Result<Value, CommandError> {
        b.call(name, &args.to_string(), None).await.map(|s| serde_json::from_str(&s).unwrap())
    }

    #[tokio::test]
    async fn loc_open_get_entries_reopen_and_close() {
        let b = Backend::new("t", std::sync::Arc::new(NullSink));
        let path = temp_file("loc", &tiny_loc(b"yz"));
        let p = path.to_str().unwrap();

        let open = call(&b, "vanilla_loc_cache_open", json!({ "path": p })).await.unwrap();
        assert_eq!(open, json!({ "status": "ready", "count": 2, "hasCompleteProvenance": false }));
        let got = call(&b, "vanilla_loc_cache_get", json!({ "path": p, "keys": ["b", "zz", "a"] })).await.unwrap();
        assert_eq!(got, json!({ "values": ["yz", null, "x"] }));
        let page = call(&b, "vanilla_loc_cache_entries", json!({ "path": p, "offset": 1, "limit": 5 })).await.unwrap();
        assert_eq!(
            page,
            json!({ "count": 2, "entries": [{ "key": "b", "value": "yz", "rank": 1, "sourceLabel": null, "rowIndex": 4294967295u32 }] })
        );

        // The file changes size: the next read reopens it and sees the new value.
        std::fs::write(&path, tiny_loc(b"yzw")).unwrap();
        let got = call(&b, "vanilla_loc_cache_get", json!({ "path": p, "keys": ["b"] })).await.unwrap();
        assert_eq!(got, json!({ "values": ["yzw"] }));

        // A foreign file: open reports a miss, reads fail with CACHE_MISS (and the reader is dropped).
        std::fs::write(&path, b"not a cache at all, not even close to one").unwrap();
        let open = call(&b, "vanilla_loc_cache_open", json!({ "path": p })).await.unwrap();
        assert_eq!(open["status"], "miss");
        let error = call(&b, "vanilla_loc_cache_get", json!({ "path": p, "keys": ["a"] })).await.unwrap_err();
        assert_eq!(error.code, "CACHE_MISS");

        std::fs::write(&path, tiny_loc(b"yz")).unwrap();
        call(&b, "vanilla_loc_cache_open", json!({ "path": p })).await.unwrap();
        assert_eq!(call(&b, "vanilla_cache_close", json!({ "path": p })).await.unwrap(), json!({ "closed": true }));
        assert_eq!(call(&b, "vanilla_cache_close", json!({ "path": p })).await.unwrap(), json!({ "closed": false }));
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[tokio::test]
    async fn missing_files_and_db_misses() {
        let b = Backend::new("t", std::sync::Arc::new(NullSink));
        let gone = std::env::temp_dir().join("whmm-backend-vc-definitely-missing.bin");
        let error = call(&b, "vanilla_db_cache_open", json!({ "path": gone.to_str().unwrap() })).await.unwrap_err();
        assert_eq!(error.code, "INTERNAL");
        let path = temp_file("db", b"WDBC\x04\0\0\0\0\0\0\0");
        let p = path.to_str().unwrap();
        let open = call(&b, "vanilla_db_cache_open", json!({ "path": p })).await.unwrap();
        assert_eq!(open["status"], "miss");
        let error = call(&b, "vanilla_db_cache_table_paths", json!({ "path": p })).await.unwrap_err();
        assert_eq!(error.code, "CACHE_MISS");
        let error = call(&b, "vanilla_db_cache_open", json!({ "path": p, "identity": { "game": 1 } })).await.unwrap_err();
        assert_eq!(error.code, "INVALID_ARGS");
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn typed_rows_serialise_like_typescript_objects() {
        let table = TypedTable {
            row_count: 2,
            columns: vec![
                ("key".into(), TypedColumn::Strings(vec!["a".into(), "b".into()])),
                ("opt".into(), TypedColumn::OptionalStrings(vec!["x".into(), String::new()], vec![true, false])),
                ("flag".into(), TypedColumn::Booleans(vec![true, false])),
                ("n".into(), TypedColumn::Numbers(vec![-0.0, 2.5])),
                ("big".into(), TypedColumn::I64(vec!["-9223372036854775808".into(), "7".into()])),
            ],
        };
        let json = serde_json::to_string(&VanillaDbCacheTypedRows { row_count: 2, rows: TypedRowsData(table) }).unwrap();
        let value: Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["rowCount"], 2);
        assert_eq!(value["rows"][0]["opt"], "x");
        assert_eq!(value["rows"][1]["opt"], Value::Null);
        assert_eq!(value["rows"][0]["flag"], true);
        assert_eq!(value["rows"][1]["n"], 2.5);
        assert_eq!(value["rows"][0]["big"], "-9223372036854775808");
        // -0 survives as -0 (JSON.parse("-0.0") is -0)
        assert!(json.contains("\"n\":-0.0"));
    }
}

mod vanilla_pack_cache_tests {
    use std::path::PathBuf;

    use serde_json::{json, Value};

    use crate::{Backend, CommandError, NullSink};

    fn temp_file(name: &str, bytes: &[u8]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("whmm-backend-vp-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("cache.bin");
        std::fs::write(&path, whmm_core::zstd_codec::compress(bytes, 1).unwrap()).unwrap();
        path
    }

    /// Paths "a", "ab", "b" (front coded by hand) held by packs p, q, p.
    fn tiny_index(pack_count: u32) -> Vec<u8> {
        let identity = format!(r#"{{"game":"wh3","dataFolder":"d","manifestSize":1,"manifestMtimeMs":2,"packCount":{pack_count}}}"#);
        let mut bytes = Vec::new();
        for word in [0x5756_5049u32, 2, identity.len() as u32, 3, 9, 4, 6, 13] {
            bytes.extend(word.to_le_bytes());
        }
        bytes.extend(identity.as_bytes());
        bytes.extend([0, 1, 0x61, 1, 1, 0x62, 0, 1, 0x62]);
        bytes.extend(0u32.to_le_bytes());
        bytes.extend([0, 0, 1, 0, 0, 0]);
        bytes.extend(b"p.pack\nq.pack");
        bytes
    }

    fn w32(out: &mut Vec<u8>, v: u32) {
        out.extend(v.to_le_bytes());
    }

    /// One names-only record ("x", "xy") for pack "n" and one empty expanded record for pack "e".
    fn tiny_files_cache() -> Vec<u8> {
        let mut names_only = Vec::new();
        w32(&mut names_only, 1);
        names_only.push(b'n');
        names_only.extend(7u64.to_le_bytes());
        names_only.extend(1.5f64.to_le_bytes());
        w32(&mut names_only, 2);
        for (shared, suffix) in [(0u32, "x"), (1, "y")] {
            w32(&mut names_only, shared);
            w32(&mut names_only, suffix.len() as u32);
            names_only.extend(suffix.as_bytes());
        }
        let mut expanded = Vec::new();
        w32(&mut expanded, 1);
        expanded.push(b'e');
        expanded.extend(0u64.to_le_bytes());
        expanded.extend(2.0f64.to_le_bytes());
        w32(&mut expanded, 2);
        expanded.extend([9, 8]);
        expanded.extend((-1i32).to_le_bytes());
        for n in [3u32, 4, 0, 0] {
            w32(&mut expanded, n);
        }
        // dependencyCount 0, fileCount 0, nonWem 0, firstStart 0
        for n in [0u32, 0, 0] {
            w32(&mut expanded, n);
        }
        expanded.extend(0u64.to_le_bytes());
        let mut bytes = b"WVFC".to_vec();
        w32(&mut bytes, 4);
        w32(&mut bytes, 2);
        for (kind, record) in [(2u8, &names_only), (1, &expanded)] {
            bytes.push(kind);
            w32(&mut bytes, record.len() as u32);
            bytes.extend(record.iter());
        }
        bytes
    }

    async fn call(b: &Backend, name: &str, args: Value) -> Result<Value, CommandError> {
        b.call(name, &args.to_string(), None).await.map(|s| serde_json::from_str(&s).unwrap())
    }

    #[tokio::test]
    async fn pack_index_commands() {
        let b = Backend::new("t", std::sync::Arc::new(NullSink));
        let path = temp_file("wvpi", &tiny_index(2));
        let p = path.to_str().unwrap();

        let open = call(&b, "vanilla_pack_index_open", json!({ "path": p })).await.unwrap();
        assert_eq!(open["status"], "ready");
        assert_eq!(open["fileCount"], 3);
        assert_eq!(open["packNames"], json!(["p.pack", "q.pack"]));
        assert_eq!(open["identity"], json!({ "game": "wh3", "dataFolder": "d", "manifestSize": 1.0, "manifestMtimeMs": 2.0, "packCount": 2.0 }));
        let found = call(&b, "vanilla_pack_index_find", json!({ "path": p, "files": ["AB", "b", "c"] })).await.unwrap();
        assert_eq!(found, json!({ "packs": ["q.pack", "p.pack", null] }));
        let under = call(&b, "vanilla_pack_index_files_under_prefix", json!({ "path": p, "prefix": "a" })).await.unwrap();
        assert_eq!(under, json!({ "files": [{ "path": "a", "packName": "p.pack" }, { "path": "ab", "packName": "q.pack" }] }));
        let page = call(&b, "vanilla_pack_index_tree_children", json!({ "path": p, "prefix": "", "limit": 2 })).await.unwrap();
        assert_eq!(page, json!({ "children": [{ "path": "a", "isBranch": false }, { "path": "ab", "isBranch": false }], "hasMore": true, "nextOffset": 2.0 }));
        let all = call(&b, "vanilla_pack_index_tree_children_all", json!({ "path": p, "prefix": "", "filter": { "excludeFilePrefixes": ["a"] } })).await.unwrap();
        assert_eq!(all, json!({ "children": [{ "path": "b", "isBranch": false }] }));
        let search = call(&b, "vanilla_pack_index_search", json!({ "path": p, "query": " B " })).await.unwrap();
        assert_eq!(search, json!({ "filePaths": ["ab", "b"], "folderPaths": [], "truncated": false }));
        let packs = call(&b, "vanilla_pack_index_packs_under_prefix", json!({ "path": p, "prefix": "" })).await.unwrap();
        assert_eq!(packs, json!({ "packs": ["p.pack", "q.pack"] }));
        let matching = call(&b, "vanilla_pack_index_files_matching", json!({ "path": p, "suffixes": ["B"] })).await.unwrap();
        assert_eq!(matching["files"].as_array().unwrap().len(), 2);
        let none = call(&b, "vanilla_pack_index_files_matching", json!({ "path": p })).await.unwrap();
        assert_eq!(none, json!({ "files": [] }));

        // An identity that is current keeps the reader, one that is not is a miss.
        let current = json!({ "game": "wh3", "dataFolder": "d", "manifestSize": 1, "manifestMtimeMs": 2, "packCount": 2 });
        let open = call(&b, "vanilla_pack_index_open", json!({ "path": p, "identity": current })).await.unwrap();
        assert_eq!(open["status"], "ready");
        let stale = json!({ "game": "wh3", "dataFolder": "d", "manifestSize": 1, "manifestMtimeMs": 3, "packCount": 2 });
        let open = call(&b, "vanilla_pack_index_open", json!({ "path": p, "identity": stale })).await.unwrap();
        assert_eq!(open["status"], "miss");

        // A rebuilt file is picked up by the next read; close releases the reader.
        std::fs::write(&path, whmm_core::zstd_codec::compress(&tiny_index(3), 1).unwrap()).unwrap();
        let open = call(&b, "vanilla_pack_index_open", json!({ "path": p })).await.unwrap();
        assert_eq!(open["identity"]["packCount"], 3.0);
        assert_eq!(call(&b, "vanilla_cache_close", json!({ "path": p })).await.unwrap(), json!({ "closed": true }));

        // Foreign bytes and a missing file are misses, not errors.
        std::fs::write(&path, b"not zstd").unwrap();
        assert_eq!(call(&b, "vanilla_pack_index_open", json!({ "path": p })).await.unwrap()["status"], "miss");
        let error = call(&b, "vanilla_pack_index_find", json!({ "path": p, "files": ["a"] })).await.unwrap_err();
        assert_eq!(error.code, "CACHE_MISS");
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
        assert_eq!(call(&b, "vanilla_pack_index_open", json!({ "path": p })).await.unwrap()["status"], "miss");
    }

    #[tokio::test]
    async fn pack_index_selection_commands() {
        let b = Backend::new("t", std::sync::Arc::new(NullSink));
        let path = temp_file("wvpi-select", &tiny_index(2));
        let p = path.to_str().unwrap();
        let loads = json!(["C:\\g\\p.pack", "C:\\g\\q.pack", "C:\\mods\\m.pack"]);
        let held = call(&b, "vanilla_pack_index_select_packs_holding_files", json!({ "path": p, "files": ["ab"], "packPaths": loads })).await.unwrap();
        assert_eq!(held, json!({ "packPaths": ["C:\\g\\q.pack"] }));
        let search = call(
            &b,
            "vanilla_pack_index_select_pack_paths_to_search",
            json!({ "path": p, "files": ["ab"], "packPathsByPriority": loads, "vanillaPackNames": ["p.pack", "q.pack"] }),
        )
        .await
        .unwrap();
        assert_eq!(search, json!({ "packPaths": ["C:\\g\\q.pack", "C:\\mods\\m.pack"] }));
        let tables = call(&b, "vanilla_pack_index_select_packs_holding_tables", json!({ "path": p, "prefixes": ["b"], "packPaths": loads })).await.unwrap();
        assert_eq!(tables, json!({ "packPaths": ["C:\\g\\p.pack"] }));
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[tokio::test]
    async fn pack_files_cache_commands() {
        let b = Backend::new("t", std::sync::Arc::new(NullSink));
        let path = temp_file("wvfc", &tiny_files_cache());
        let p = path.to_str().unwrap();

        let open = call(&b, "vanilla_pack_files_cache_open", json!({ "path": p })).await.unwrap();
        assert_eq!(open["status"], "ready");
        assert_eq!(open["packCount"], 2);
        assert_eq!(open["packs"][0], json!({ "packPath": "n", "size": 7.0, "lastChangedLocal": 1.5, "hasExpandedIndex": false }));
        let inspect = call(&b, "vanilla_pack_files_cache_inspect", json!({ "path": p })).await.unwrap();
        assert_eq!(inspect["packs"], open["packs"]);

        let names = call(&b, "vanilla_pack_files_cache_pack", json!({ "path": p, "packPath": "n" })).await.unwrap();
        assert_eq!(names, json!({ "kind": "namesOnly", "packPath": "n", "size": 7.0, "lastChangedLocal": 1.5, "packedFileNames": ["x", "xy"] }));
        let expanded = call(&b, "vanilla_pack_files_cache_pack", json!({ "path": p, "packPath": "E" })).await.unwrap();
        assert_eq!(expanded["kind"], "expanded");
        assert_eq!(expanded["header"], json!([9, 8]));
        assert_eq!(expanded["byteMask"], -1);
        assert_eq!(expanded["packedFiles"], json!([]));
        let error = call(&b, "vanilla_pack_files_cache_pack", json!({ "path": p, "packPath": "missing" })).await.unwrap_err();
        assert_eq!(error.code, "CACHE_MISS");
        let valid = call(&b, "vanilla_pack_files_cache_validate", json!({ "path": p })).await.unwrap();
        assert_eq!(valid, json!({ "valid": true, "entryCount": 2, "fileCount": 2.0 }));

        // A record that does not decode (the second name's prefix is longer than the first name) fails that pack
        // only: the directory never reads names.
        let mut bad = tiny_files_cache();
        let at = bad.iter().position(|&c| c == b'y').unwrap() - 8;
        bad[at..at + 4].copy_from_slice(&9u32.to_le_bytes());
        std::fs::write(&path, whmm_core::zstd_codec::compress(&bad, 1).unwrap()).unwrap();
        let error = call(&b, "vanilla_pack_files_cache_pack", json!({ "path": p, "packPath": "n" })).await.unwrap_err();
        assert_eq!(error.code, "CACHE_INVALID");
        assert!(call(&b, "vanilla_pack_files_cache_pack", json!({ "path": p, "packPath": "e" })).await.is_ok());
        let valid = call(&b, "vanilla_pack_files_cache_validate", json!({ "path": p })).await.unwrap();
        assert_eq!(valid["valid"], false);

        std::fs::write(&path, whmm_core::zstd_codec::compress(b"WVFC\x03\0\0\0", 1).unwrap()).unwrap();
        assert_eq!(call(&b, "vanilla_pack_files_cache_open", json!({ "path": p })).await.unwrap()["status"], "miss");
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}

mod compat_tests {
    use std::sync::{Arc, Mutex};

    use serde_json::{json, Value};

    use crate::{Backend, EventSink};

    #[derive(Default)]
    struct Recorder(Mutex<Vec<(String, String)>>);

    impl EventSink for Recorder {
        fn emit(&self, name: &str, payload_json: String) {
            self.0.lock().unwrap().push((name.to_string(), payload_json));
        }
    }

    fn pack_bytes(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
        let mut index = Vec::new();
        for (name, payload) in files {
            index.extend_from_slice(&(payload.len() as i32).to_le_bytes());
            index.push(0);
            index.extend_from_slice(name.as_bytes());
            index.push(0);
        }
        let mut out = b"PFH5".to_vec();
        for n in [3i32, 0, 0, files.len() as i32, index.len() as i32] {
            out.extend_from_slice(&n.to_le_bytes());
        }
        out.extend_from_slice(&[0xff, 0xff, 0xff, 0x7f]);
        out.extend_from_slice(&index);
        for (_, payload) in files {
            out.extend_from_slice(payload);
        }
        out
    }

    fn setup(tag: &str) -> (std::path::PathBuf, Vec<String>, String) {
        let dir = std::env::temp_dir().join(format!("whmm-backend-compat-{}-{tag}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut paths = Vec::new();
        for name in ["a.pack", "b.pack"] {
            let path = dir.join(name);
            std::fs::write(&path, pack_bytes(&[("shared.txt", vec![1, 2]), ("ui\\bad.xml", b"<a><b></a>".to_vec())])).unwrap();
            paths.push(path.to_string_lossy().into_owned());
        }
        let schema = dir.join("schema.json.zst");
        let json = br#"{"definitions":{}}"#;
        std::fs::write(&schema, whmm_core::zstd_codec::compress(json, 3).unwrap()).unwrap();
        (dir, paths, schema.to_string_lossy().into_owned())
    }

    #[tokio::test]
    async fn compat_check_round_trip_with_progress_events() {
        let rec = Arc::new(Recorder::default());
        let backend = Backend::new("t", rec.clone());
        let (dir, paths, schema) = setup("ok");
        let args = json!({ "modPackPaths": paths, "vanillaPackPaths": [], "game": "wh3", "schemaPath": schema });
        let out = backend.call("compat_check", &args.to_string(), Some("c1")).await.unwrap();
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["packFileCollisions"].as_array().unwrap().len(), 4); // shared.txt and bad.xml, both directions
        assert_eq!(v["packFileAnalysisErrors"]["a.pack"]["ui\\bad.xml"][0]["lineNum"], 1);
        assert_eq!(v["missingTableReferences"], json!({}));
        assert!(v.get("xmlFallbackFiles").is_none());
        let events = rec.0.lock().unwrap();
        assert!(events.iter().all(|(name, _)| name == "compat_progress"));
        let last: Value = serde_json::from_str(&events.last().unwrap().1).unwrap();
        assert_eq!(last["type"], "TableKeys");
        assert_eq!(last["requestId"], "c1");
        assert_eq!(last["maxIndex"], 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn compat_check_argument_errors_and_cancel() {
        let backend = Backend::new("t", Arc::new(Recorder::default()));
        let (dir, paths, schema) = setup("err");
        let call = |args: Value| {
            let backend = backend.clone();
            async move { backend.call("compat_check", &args.to_string(), None).await }
        };
        let e = call(json!({ "modPackPaths": [], "vanillaPackPaths": [], "game": "nope", "schemaPath": schema })).await.unwrap_err();
        assert_eq!(e.code, "INVALID_ARGS");
        let e = call(json!({ "modPackPaths": [], "vanillaPackPaths": [], "game": "wh3" })).await.unwrap_err();
        assert_eq!(e.code, "INVALID_ARGS");
        assert!(e.message.contains("schemaPath"));
        let e = call(json!({ "modPackPaths": ["Z:\\missing.pack"], "vanillaPackPaths": [], "game": "wh3", "schemaPath": schema })).await.unwrap_err();
        assert_eq!(e.code, "INTERNAL");
        assert!(e.message.contains("not found"));
        // Already cancelled by the time the engine starts checking.
        let args = json!({ "modPackPaths": paths, "vanillaPackPaths": [], "game": "wh3", "schemaPath": schema });
        let running = {
            let backend = backend.clone();
            let args = args.to_string();
            tokio::spawn(async move { backend.call("compat_check", &args, Some("cancel-me")).await })
        };
        backend.cancel("cancel-me");
        let result = running.await.unwrap();
        // The cancel may land before or after the (tiny) check finishes; either way no panic and a valid outcome.
        match result {
            Ok(_) => {}
            Err(e) => assert_eq!(e.code, "CANCELLED"),
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
