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
    assert_eq!(names, ["dev_ticker", "native_status", "panic_for_test"]);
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
