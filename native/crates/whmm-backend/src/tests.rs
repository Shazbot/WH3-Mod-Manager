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
