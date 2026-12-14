//! A real round trip through the commands and the OS transport: a named pipe on Windows, a Unix socket elsewhere.
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::backend::Backend;
use crate::events::EventSink;
use crate::s24_test_support::TempRoot;

#[derive(Default, Clone)]
struct Capture(Arc<Mutex<Vec<(String, Value)>>>);

impl EventSink for Capture {
    fn emit(&self, name: &str, payload_json: String) {
        self.0.lock().unwrap().push((name.to_owned(), serde_json::from_str(&payload_json).unwrap()));
    }
}

impl Capture {
    async fn wait_for(&self, name: &str, matching: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some((_, payload)) = self.0.lock().unwrap().iter().find(|(n, p)| n == name && matching(p)) {
                return payload.clone();
            }
            assert!(Instant::now() < deadline, "no {name} event; got {:?}", self.0.lock().unwrap());
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    fn logs(&self) -> Vec<(String, Option<String>)> {
        self.0
            .lock()
            .unwrap()
            .iter()
            .filter(|(name, _)| name == "app_control_log")
            .map(|(_, p)| (p["text"].as_str().unwrap().to_owned(), p["detail"].as_str().map(str::to_owned)))
            .collect()
    }
}

#[cfg(windows)]
fn endpoint_for(_root: &TempRoot, tag: &str) -> String {
    format!(r"\\.\pipe\whmm-s24-transport-{tag}-{}", std::process::id())
}

#[cfg(unix)]
fn endpoint_for(root: &TempRoot, tag: &str) -> String {
    root.join(&format!("{tag}.sock")).to_string_lossy().into_owned()
}

#[cfg(windows)]
async fn connect(endpoint: &str) -> impl AsyncRead + AsyncWrite + Unpin {
    use tokio::net::windows::named_pipe::ClientOptions;
    for _ in 0..200 {
        match ClientOptions::new().open(endpoint) {
            Ok(client) => return client,
            Err(error) if error.raw_os_error() == Some(231) => tokio::time::sleep(Duration::from_millis(5)).await,
            Err(error) => panic!("connect failed: {error}"),
        }
    }
    panic!("pipe stayed busy");
}

#[cfg(unix)]
async fn connect(endpoint: &str) -> impl AsyncRead + AsyncWrite + Unpin {
    tokio::net::UnixStream::connect(endpoint).await.unwrap()
}

async fn read_line<S: AsyncRead + Unpin>(stream: &mut S) -> String {
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        let read = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut byte)).await.expect("response in time").unwrap();
        assert!(read == 1, "connection closed after {:?}", String::from_utf8_lossy(&line));
        if byte[0] == b'\n' {
            return String::from_utf8(line).unwrap();
        }
        line.push(byte[0]);
    }
}

async fn ask<S: AsyncRead + AsyncWrite + Unpin>(stream: &mut S, line: &str) -> String {
    stream.write_all(format!("{line}\n").as_bytes()).await.unwrap();
    read_line(stream).await
}

async fn serve(backend: &Backend, endpoint: &str, request_id: &'static str) -> tokio::task::JoinHandle<Value> {
    let (backend, args) = (backend.clone(), json!({ "endpoint": endpoint }).to_string());
    tokio::spawn(async move {
        serde_json::from_str(&backend.call("app_control_serve", &args, Some(request_id)).await.unwrap()).unwrap()
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn requests_round_trip_over_the_real_endpoint() {
    let root = TempRoot::new("transport");
    let endpoint = endpoint_for(&root, "a");
    let events = Capture::default();
    let backend = Backend::new("test", Arc::new(events.clone()));
    let state = json!({
        "appVersion": "1.2.3", "ready": true, "controlEnabled": true, "game": "wh3", "processName": "Warhammer3.exe",
        "gamePathUnits": null, "isGameRunning": false, "enabledModCount": 2
    });
    backend.call("app_control_set_state", &state.to_string(), None).await.unwrap();

    let server = serve(&backend, &endpoint, "serve-1").await;
    events.wait_for("app_control_log", |p| p["text"].as_str().unwrap().contains("Listening on")).await;

    let mut client = connect(&endpoint).await;
    assert_eq!(
        ask(&mut client, r#"{"v":1,"id":"1","method":"status"}"#).await,
        r#"{"v":1,"id":"1","ok":true,"result":{"appVersion":"1.2.3","ready":true,"controlEnabled":true,"game":"wh3","isGameRunning":false,"launchInProgress":false,"enabledModCount":2}}"#
    );
    assert_eq!(
        ask(&mut client, "not json").await,
        r#"{"v":1,"id":"","ok":false,"error":{"code":"INVALID_ARGUMENT","message":"Request is not valid JSON."}}"#
    );

    // A second client is served while the first stays open.
    let mut other = connect(&endpoint).await;
    assert!(ask(&mut other, r#"{"v":1,"id":"o","method":"nope"}"#).await.contains("Unknown method: nope"));

    // A mod request goes out as an event, the renderer's reply comes back through the reply command.
    client.write_all(b"{\"v\":1,\"id\":\"lm\",\"method\":\"listMods\"}\n").await.unwrap();
    let forwarded = events.wait_for("app_control_forward", |_| true).await;
    assert_eq!(forwarded["requestId"], "serve-1");
    assert_eq!(forwarded["request"]["method"], "listMods");
    let renderer_id = forwarded["request"]["id"].as_str().unwrap().to_owned();
    assert_ne!(renderer_id, "lm");
    // Written by hand: a `json!` value would sort the members, and the reply keeps the renderer's order.
    let reply = format!(r#"{{"response":{{"v":1,"id":"{renderer_id}","ok":true,"result":{{"mods":[]}}}}}}"#);
    let matched = backend.call("app_control_forward_reply", &reply, None).await.unwrap();
    assert_eq!(matched, r#"{"matched":true}"#);
    assert_eq!(read_line(&mut client).await, r#"{"v":1,"id":"lm","ok":true,"result":{"mods":[]}}"#);
    // A second reply for the same id matches nothing.
    assert_eq!(backend.call("app_control_forward_reply", &reply, None).await.unwrap(), r#"{"matched":false}"#);

    // A second server on the same endpoint is refused (D-PIPE-FIRST-INSTANCE / the stale-socket probe).
    let rival_events = Capture::default();
    let rival = Backend::new("test", Arc::new(rival_events.clone()));
    let rival_result = serve(&rival, &endpoint, "serve-2").await.await.unwrap();
    assert_eq!(rival_result, json!({ "listening": false }));
    let rival_logs = rival_events.logs();
    assert_eq!(rival_logs.len(), 1, "{rival_logs:?}");
    if cfg!(windows) {
        assert_eq!(rival_logs[0].0, "[appControl] Control pipe unavailable:");
        assert_eq!(rival_logs[0].1.as_deref(), Some(format!("listen EADDRINUSE: address already in use {endpoint}").as_str()));
    } else {
        assert_eq!(rival_logs[0].0, "[appControl] Another WHMM instance owns the control socket; control is unavailable.");
    }
    // The first server still answers, and its socket was not touched.
    assert!(ask(&mut client, r#"{"v":1,"id":"again","method":"status"}"#).await.contains(r#""id":"again""#));
    // One server per backend.
    let again = backend.call("app_control_serve", &json!({ "endpoint": endpoint }).to_string(), Some("serve-3")).await;
    assert!(again.unwrap_err().message.contains("already running"));

    // Cancelling the serve command shuts the server down and removes the socket this run created.
    backend.cancel("serve-1");
    assert_eq!(tokio::time::timeout(Duration::from_secs(5), server).await.unwrap().unwrap(), json!({ "listening": true }));
    #[cfg(unix)]
    assert!(!std::path::Path::new(&endpoint).exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_line_over_the_limit_closes_the_connection_but_not_the_server() {
    let root = TempRoot::new("transport-limit");
    let endpoint = endpoint_for(&root, "b");
    let events = Capture::default();
    let backend = Backend::new("test", Arc::new(events.clone()));
    let server = serve(&backend, &endpoint, "serve-limit").await;
    events.wait_for("app_control_log", |p| p["text"].as_str().unwrap().contains("Listening on")).await;

    let mut client = connect(&endpoint).await;
    let _ = client.write_all(&vec![b'a'; 1024 * 1024 + 1]).await;
    let mut rest = Vec::new();
    let closed = tokio::time::timeout(Duration::from_secs(5), client.read_to_end(&mut rest)).await;
    assert!(matches!(closed, Ok(Ok(0)) | Ok(Err(_))), "{closed:?}");
    assert!(rest.is_empty(), "no reply to an oversize line");

    let mut fresh = connect(&endpoint).await;
    assert!(ask(&mut fresh, r#"{"v":1,"id":"1","method":"status"}"#).await.contains(r#""ok":true"#));
    backend.cancel("serve-limit");
    server.await.unwrap();
}
