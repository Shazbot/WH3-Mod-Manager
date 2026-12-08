use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

use tokio::io::{duplex, AsyncReadExt, AsyncWriteExt, DuplexStream, ReadHalf, WriteHalf};
use tokio::sync::Notify;

use crate::asset_host_frame::{encode_frame, FrameDecoder};
use crate::{Backend, EventSink};

const LONG: u32 = 30_000;

#[derive(Default)]
struct Recorder(Mutex<Vec<(String, String)>>);
impl EventSink for Recorder {
    fn emit(&self, name: &str, payload_json: String) {
        self.0.lock().unwrap().push((name.to_string(), payload_json));
    }
}

/// A `serve` child stand-in that sleeps `seconds`.
fn sleeper(seconds: u32) -> (ProcessCommand, PathBuf) {
    let (exe, args) = if cfg!(windows) {
        (
            PathBuf::from("C:\\Windows\\System32\\PING.EXE"),
            vec!["-n".to_string(), (seconds + 1).to_string(), "127.0.0.1".to_string()],
        )
    } else {
        (PathBuf::from("/bin/sleep"), vec![seconds.to_string()])
    };
    let mut command = host_command(&exe, &args, false);
    command.stdout(Stdio::null());
    (command, exe)
}

/// A shell child running `windows` (cmd syntax) or `unix` (sh syntax), built like the serve child.
fn shell(windows: &str, unix: &str) -> (ProcessCommand, PathBuf) {
    let (exe, mut command) = if cfg!(windows) {
        let exe = PathBuf::from(std::env::var_os("ComSpec").unwrap_or_else(|| "cmd.exe".into()));
        let command = host_command(&exe, &[], false);
        (exe, command)
    } else {
        let exe = PathBuf::from("/bin/sh");
        let command = host_command(&exe, &["-c".to_string(), unix.to_string()], false);
        (exe, command)
    };
    #[cfg(windows)]
    command.raw_arg("/D /C").raw_arg(windows);
    let _ = windows;
    command.stdout(Stdio::null());
    (command, exe)
}

fn kill_pid(pid: u32) {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("taskkill").args(["/F", "/PID", &pid.to_string()]).output();
    }
    #[cfg(unix)]
    unsafe {
        libc::kill(pid as libc::pid_t, libc::SIGKILL);
    }
}

/// The fake host's end of the pipe.
struct Host {
    reader: ReadHalf<DuplexStream>,
    writer: WriteHalf<DuplexStream>,
    decoder: FrameDecoder,
    queued: std::collections::VecDeque<String>,
}

impl Host {
    async fn next(&mut self) -> serde_json::Value {
        loop {
            if let Some(frame) = self.queued.pop_front() {
                return serde_json::from_str(&frame).unwrap();
            }
            let mut buf = [0u8; 4096];
            let n = tokio::time::timeout(Duration::from_secs(10), self.reader.read(&mut buf)).await.expect("host read").unwrap();
            assert!(n > 0, "client closed the pipe");
            self.queued.extend(self.decoder.push(&buf[..n]).unwrap());
        }
    }
    async fn send_raw(&mut self, json: &str) {
        self.writer.write_all(&encode_frame(json).unwrap()).await.unwrap();
        self.writer.flush().await.unwrap();
    }
    async fn reply(&mut self, request: &serde_json::Value, result: serde_json::Value) {
        let json = serde_json::json!({"protocolVersion":1,"requestId":request["requestId"],"success":true,"command":request["command"],"result":result});
        self.send_raw(&json.to_string()).await;
    }
}

type Pipe = (ReadHalf<DuplexStream>, WriteHalf<DuplexStream>);

struct Serve {
    registry: Arc<AssetHostSessions>,
    cancel: Arc<Notify>,
    events: Arc<Mutex<Vec<String>>>,
    task: tokio::task::JoinHandle<Result<AssetHostServeExit, CommandError>>,
    attempts: Arc<AtomicUsize>,
}

fn params(command: ProcessCommand, exe: PathBuf, connect_timeout_ms: u64) -> ServeParams {
    ServeParams {
        command,
        executable: exe,
        session_id: "s1".to_string(),
        pipe_path: pipe_path("whmm-s15-test"),
        connect_timeout: Duration::from_millis(connect_timeout_ms),
        retry_delay: Duration::from_millis(10),
    }
}

/// Starts `serve_core`; the connector fails `failures` times with NotFound, then hands out the duplex pipe (or fails forever
/// when `pipe` is `None`).
fn serve(params: ServeParams, pipe: Option<Pipe>, failures: usize) -> Serve {
    let registry = Arc::new(AssetHostSessions::default());
    let cancel = Arc::new(Notify::new());
    let events = Arc::new(Mutex::new(Vec::<String>::new()));
    let attempts = Arc::new(AtomicUsize::new(0));
    let slot = Arc::new(Mutex::new(pipe));
    let (registry2, cancel2, events2, attempts2) = (registry.clone(), cancel.clone(), events.clone(), attempts.clone());
    let task = tokio::spawn(async move {
        let emit: Arc<dyn Fn(ServeEvent) + Send + Sync> = Arc::new(move |event| {
            events2.lock().unwrap().push(match event {
                ServeEvent::Connected { pid } => format!("connected {pid}"),
                ServeEvent::Decision(json) => format!("decision {json}"),
            })
        });
        let connect = move || {
            let attempt = attempts2.fetch_add(1, Ordering::SeqCst);
            let slot = slot.clone();
            async move {
                if attempt < failures {
                    return Err(io::Error::new(io::ErrorKind::NotFound, "pipe not there yet"));
                }
                slot.lock().unwrap().take().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no pipe"))
            }
        };
        serve_core(params, &registry2, emit, connect, async move { cancel2.notified().await }).await
    });
    Serve { registry, cancel, events, task, attempts }
}

fn pipe_pair() -> (Pipe, Host) {
    let (client, host) = duplex(1 << 20);
    let (host_reader, host_writer) = tokio::io::split(host);
    (
        tokio::io::split(client),
        Host { reader: host_reader, writer: host_writer, decoder: FrameDecoder::new(), queued: Default::default() },
    )
}

async fn connected_pid(serve: &Serve) -> u32 {
    for _ in 0..400 {
        if let Some(pid) = serve.events.lock().unwrap().iter().find_map(|e| e.strip_prefix("connected ")) {
            return pid.parse().unwrap();
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("never connected");
}

fn request_args(command: &str, fields: &str) -> AssetHostServeRequestArgs {
    AssetHostServeRequestArgs { session_id: "s1".into(), command: command.into(), fields_json: fields.into(), timeout_ms: LONG }
}

fn spawn_request(serve: &Serve, command: &str, fields: &str) -> tokio::task::JoinHandle<Result<AssetHostServeRequestResult, CommandError>> {
    let registry = serve.registry.clone();
    let args = request_args(command, fields);
    tokio::spawn(async move { serve_request(&registry, args, std::future::pending::<()>()).await })
}

fn assert_err<T: std::fmt::Debug>(result: Result<T, CommandError>, code: &str, message: &str) {
    let error = result.unwrap_err();
    assert_eq!((error.code.as_str(), error.message.as_str()), (code, message));
}

async fn finish(serve: Serve) -> Result<AssetHostServeExit, CommandError> {
    let result = tokio::time::timeout(Duration::from_secs(20), serve.task).await.expect("serve_core hung").unwrap();
    assert_eq!(serve.registry.len(), 0, "registry entry left behind");
    assert_err(
        serve_request(&serve.registry, request_args("hello", "{}"), std::future::pending::<()>()).await,
        "NotConnected",
        "WH3AssetHost is not connected.",
    );
    assert_eq!(serve.registry.len(), 0, "a request created an entry");
    result
}

#[test]
fn the_process_exited_text_matches_typescript() {
    assert_eq!(
        process_exited(Some(3), None, "  fatal startup error \r\n").message,
        "WH3AssetHost exited unexpectedly (code 3, signal none).\nfatal startup error"
    );
    assert_eq!(process_exited(None, Some("SIGKILL"), "").message, "WH3AssetHost exited unexpectedly (code null, signal SIGKILL).");
    assert_eq!(process_exited(Some(0), None, " \n\u{feff}").message, "WH3AssetHost exited unexpectedly (code 0, signal none).");
}

#[test]
fn the_serve_command_line_is_fixed() {
    let command = serve_command(Path::new("C:\\x\\WH3AssetHost.exe"), "pipe-1", 42);
    let args: Vec<String> = command.as_std().get_args().map(|a| a.to_string_lossy().into_owned()).collect();
    assert_eq!(args, ["serve", "--pipe", "pipe-1", "--parent-pid", "42"]);
}

#[test]
fn pipe_names_are_restricted() {
    for good in ["a", "wh3mm-asset-host-1-abc.def_G"] {
        assert!(valid_pipe_name(good), "{good}");
    }
    for bad in ["", "a b", "a\\b", "a/b", "é", "a:b", "..\\x"] {
        assert!(!valid_pipe_name(bad), "{bad}");
    }
}

#[tokio::test]
async fn a_spawn_failure_is_process_error_not_spawn_failed() {
    let exe = std::env::temp_dir().join("whmm-no-such-dir").join("WH3AssetHost.exe");
    let serve = serve(params(serve_command(&exe, "p", 1), exe.clone(), 1000), None, 0);
    assert_err(finish(serve).await, "ProcessError", "WH3AssetHost failed to start or run.");
}

#[tokio::test]
async fn connect_retries_until_the_pipe_appears() {
    let (pipe, mut host) = pipe_pair();
    let (command, exe) = sleeper(30);
    let s = serve(params(command, exe, 5000), Some(pipe), 5);
    connected_pid(&s).await;
    assert!(s.attempts.load(Ordering::SeqCst) >= 6);
    let call = spawn_request(&s, "hello", "{}");
    let request = host.next().await;
    assert_eq!(request["command"], "hello");
    host.reply(&request, serde_json::json!({"protocolVersion":1,"capabilities":crate::asset_host_serve::REQUIRED_CAPABILITIES})).await;
    assert!(call.await.unwrap().is_ok());
    s.cancel.notify_one();
    assert_err(finish(s).await, "CANCELLED", "Cancelled");
}

#[tokio::test]
async fn connection_failed_at_the_deadline_kills_and_reaps_the_child() {
    let (command, exe) = sleeper(30);
    let started = Instant::now();
    let s = serve(params(command, exe, 250), None, 0);
    let error = finish(s).await.unwrap_err();
    assert_eq!(error.code, "ConnectionFailed");
    assert!(error.message.starts_with("Unable to connect to WH3AssetHost pipe '\\\\.\\pipe\\whmm-s15-test'. "), "{}", error.message);
    assert!(error.message.ends_with("no pipe"), "{}", error.message);
    // The 30 s sleeper was killed and reaped (the wait would otherwise block).
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[tokio::test]
async fn a_child_exit_during_connect_is_process_exited_with_stderr() {
    let (command, exe) = shell("echo fatal startup error 1>&2& exit 3", "echo fatal startup error >&2; exit 3");
    let s = serve(params(command, exe, 20_000), None, 0);
    assert_err(
        finish(s).await,
        "ProcessExited",
        "WH3AssetHost exited unexpectedly (code 3, signal none).\nfatal startup error",
    );
}

#[tokio::test]
async fn a_child_exit_while_connected_fails_pending_requests_with_the_stderr_tail() {
    let (pipe, mut host) = pipe_pair();
    let (command, exe) = shell(
        "echo crash dump 1>&2& ping -n 3 127.0.0.1 >nul& exit 7",
        "echo crash dump >&2; sleep 1; exit 7",
    );
    let s = serve(params(command, exe, 5000), Some(pipe), 0);
    connected_pid(&s).await;
    let first = spawn_request(&s, "hello", "{}");
    let second = spawn_request(&s, "getAnimationCatalog", r#"{"assetPath":"a"}"#);
    host.next().await;
    host.next().await;
    let message = "WH3AssetHost exited unexpectedly (code 7, signal none).\ncrash dump";
    assert_err(first.await.unwrap(), "ProcessExited", message);
    assert_err(second.await.unwrap(), "ProcessExited", message);
    assert_err(finish(s).await, "ProcessExited", message);
}

#[tokio::test]
async fn the_pipe_ending_while_the_host_lives_is_disconnected() {
    let (pipe, mut host) = pipe_pair();
    let (command, exe) = sleeper(30);
    let s = serve(params(command, exe, 5000), Some(pipe), 0);
    connected_pid(&s).await;
    let call = spawn_request(&s, "hello", "{}");
    host.next().await;
    drop(host);
    assert_err(call.await.unwrap(), "Disconnected", "WH3AssetHost pipe ended.");
    assert_err(finish(s).await, "Disconnected", "WH3AssetHost pipe ended.");
}

#[tokio::test]
async fn a_mid_frame_disconnect_is_a_truncated_frame() {
    let (pipe, mut host) = pipe_pair();
    let (command, exe) = sleeper(30);
    let s = serve(params(command, exe, 5000), Some(pipe), 0);
    connected_pid(&s).await;
    let call = spawn_request(&s, "hello", "{}");
    host.next().await;
    host.writer.write_all(&[9, 0, 0, 0, b'{']).await.unwrap();
    drop(host);
    assert_err(call.await.unwrap(), "TruncatedFrame", "The pipe ended before the current frame was complete.");
    assert_err(finish(s).await, "TruncatedFrame", "The pipe ended before the current frame was complete.");
}

#[tokio::test]
async fn cancel_disposes_the_session_and_reaps_the_child() {
    let (pipe, mut host) = pipe_pair();
    let (command, exe) = sleeper(30);
    let s = serve(params(command, exe, 5000), Some(pipe), 0);
    connected_pid(&s).await;
    let call = spawn_request(&s, "hello", "{}");
    host.next().await;
    s.cancel.notify_one();
    assert_err(call.await.unwrap(), "Disposed", "WH3AssetHost client was disposed.");
    let started = Instant::now();
    assert_err(finish(s).await, "CANCELLED", "Cancelled");
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[tokio::test]
async fn a_cancel_while_connecting_kills_the_child() {
    let (command, exe) = sleeper(30);
    let s = serve(params(command, exe, 20_000), None, 0);
    tokio::time::sleep(Duration::from_millis(100)).await;
    s.cancel.notify_one();
    assert_err(finish(s).await, "CANCELLED", "Cancelled");
}

/// TypeScript `dispose` kills the pid first and then cancels: the exit must not turn into `ProcessExited`.
#[tokio::test]
async fn an_already_dead_child_at_cancel_is_cancelled_not_process_exited() {
    let (pipe, mut host) = pipe_pair();
    let (command, exe) = sleeper(30);
    let s = serve(params(command, exe, 5000), Some(pipe), 0);
    let pid = connected_pid(&s).await;
    let call = spawn_request(&s, "hello", "{}");
    host.next().await;
    kill_pid(pid);
    s.cancel.notify_one();
    assert_err(call.await.unwrap(), "Disposed", "WH3AssetHost client was disposed.");
    assert_err(finish(s).await, "CANCELLED", "Cancelled");
}

/// A host that answers `shutdown` and exits must never become `ProcessExited`, even if the exit is seen first.
#[tokio::test]
async fn a_child_exit_racing_a_shutdown_reply_is_a_clean_shutdown() {
    let (pipe, mut host) = pipe_pair();
    let (command, exe) = sleeper(30);
    let s = serve(params(command, exe, 5000), Some(pipe), 0);
    let pid = connected_pid(&s).await;
    let other = spawn_request(&s, "getAnimationCatalog", r#"{"assetPath":"a"}"#);
    let call = spawn_request(&s, "shutdown", "{}");
    let first = host.next().await;
    let second = host.next().await;
    let shutdown = if first["command"] == "shutdown" { first } else { second };
    // The process dies before the reply reaches the reader.
    kill_pid(pid);
    tokio::time::sleep(Duration::from_millis(300)).await;
    host.reply(&shutdown, serde_json::json!({"shuttingDown": true})).await;
    let response = call.await.unwrap().unwrap().response_json;
    assert!(response.contains("shuttingDown"));
    assert_err(other.await.unwrap(), "Shutdown", "WH3AssetHost client shut down.");
    let exit = finish(s).await.unwrap();
    assert!(exit.exit_code.is_some() || exit.signal.is_some());
}

#[tokio::test]
async fn a_host_that_exits_after_the_shutdown_reply_returns_its_exit() {
    let (pipe, mut host) = pipe_pair();
    let (command, exe) = shell("ping -n 2 127.0.0.1 >nul& exit 0", "sleep 1; exit 0");
    let s = serve(params(command, exe, 5000), Some(pipe), 0);
    connected_pid(&s).await;
    let call = spawn_request(&s, "shutdown", "{}");
    let request = host.next().await;
    host.reply(&request, serde_json::json!({"shuttingDown": true})).await;
    call.await.unwrap().unwrap();
    assert_eq!(finish(s).await.unwrap(), AssetHostServeExit { exit_code: Some(0), signal: None });
}

#[tokio::test]
async fn a_decision_round_trip_goes_through_the_event_and_decide() {
    let (pipe, mut host) = pipe_pair();
    let (command, exe) = sleeper(30);
    let s = serve(params(command, exe, 5000), Some(pipe), 0);
    connected_pid(&s).await;
    let call = spawn_request(&s, "exportModel", r#"{"assetPath":"m"}"#);
    let export = host.next().await;
    let decision = r#"{"protocolVersion":1,"requestId":"decision-1","command":"decisionRequest","decisionType":"missingSkeleton","skeletonName":"sk"}"#;
    host.send_raw(decision).await;
    for _ in 0..200 {
        if s.events.lock().unwrap().iter().any(|e| e == &format!("decision {decision}")) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(s.events.lock().unwrap().iter().any(|e| e == &format!("decision {decision}")));
    serve_decide(
        &s.registry,
        &AssetHostServeDecideArgs { session_id: "s1".into(), decision_request_id: "decision-1".into(), action: "continueWithoutSkeleton".into() },
    )
    .unwrap();
    let response = host.next().await;
    assert_eq!((response["command"].as_str(), response["action"].as_str()), (Some("decisionResponse"), Some("continueWithoutSkeleton")));
    host.reply(&export, serde_json::json!({"success": true})).await;
    assert!(call.await.unwrap().is_ok());
    s.cancel.notify_one();
    assert_err(finish(s).await, "CANCELLED", "Cancelled");
}

#[tokio::test]
async fn the_session_is_registered_before_the_connected_event() {
    let (pipe, _host) = pipe_pair();
    let (command, exe) = sleeper(30);
    let registry_probe = Arc::new(Mutex::new(None::<bool>));
    let registry = Arc::new(AssetHostSessions::default());
    let probe = registry_probe.clone();
    let reg = registry.clone();
    let emit: Arc<dyn Fn(ServeEvent) + Send + Sync> = Arc::new(move |event| {
        if matches!(event, ServeEvent::Connected { .. }) {
            *probe.lock().unwrap() = Some(reg.get("s1").is_some());
        }
    });
    let cancel = Arc::new(Notify::new());
    let slot = Arc::new(Mutex::new(Some(pipe)));
    let (r2, c2) = (registry.clone(), cancel.clone());
    let task = tokio::spawn(async move {
        serve_core(params(command, exe, 5000), &r2, emit, move || {
            let slot = slot.clone();
            async move { slot.lock().unwrap().take().ok_or_else(|| io::Error::other("no pipe")) }
        }, async move { c2.notified().await })
        .await
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(*registry_probe.lock().unwrap(), Some(true));
    cancel.notify_one();
    assert_eq!(task.await.unwrap().unwrap_err().code, "CANCELLED");
    assert_eq!(registry.len(), 0);
}

#[tokio::test]
async fn requests_are_restricted_to_the_allowlist_and_the_reserved_keys() {
    let (pipe, mut host) = pipe_pair();
    let (command, exe) = sleeper(30);
    let s = serve(params(command, exe, 5000), Some(pipe), 0);
    connected_pid(&s).await;
    for command in ["decisionResponse", "serve", "", "Hello", "optimize"] {
        let error = serve_request(&s.registry, request_args(command, "{}"), std::future::pending::<()>()).await.unwrap_err();
        assert_eq!(error.code, "INVALID_ARGS", "{command}");
    }
    for fields in [r#"{"requestId":"x"}"#, r#"{"command":"x"}"#, r#"{"protocolVersion":1}"#, "[]"] {
        let error = serve_request(&s.registry, request_args("initialize", fields), std::future::pending::<()>()).await.unwrap_err();
        assert_eq!(error.code, "INVALID_ARGS", "{fields}");
    }
    for command in REQUEST_COMMANDS.iter().filter(|c| **c != "shutdown") {
        let call = spawn_request(&s, command, "{}");
        assert_eq!(host.next().await["command"], *command);
        call.abort();
    }
    s.cancel.notify_one();
    let _ = finish(s).await;
}

#[tokio::test]
async fn a_cancelled_request_command_stops_waiting_and_ignores_the_late_reply() {
    let (pipe, mut host) = pipe_pair();
    let (command, exe) = sleeper(30);
    let s = serve(params(command, exe, 5000), Some(pipe), 0);
    connected_pid(&s).await;
    let cancel = Arc::new(Notify::new());
    let (registry, c2) = (s.registry.clone(), cancel.clone());
    let call = tokio::spawn(async move { serve_request(&registry, request_args("hello", "{}"), async move { c2.notified().await }).await });
    let request = host.next().await;
    cancel.notify_one();
    assert_err(call.await.unwrap(), "CANCELLED", "Cancelled");
    host.reply(&request, serde_json::json!({})).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(s.registry.get("s1").unwrap().is_connected());
    s.cancel.notify_one();
    let _ = finish(s).await;
}

#[tokio::test]
async fn deciding_on_an_unknown_session_is_silent() {
    let registry = AssetHostSessions::default();
    let args = AssetHostServeDecideArgs { session_id: "nope".into(), decision_request_id: "d".into(), action: "x".into() };
    assert!(serve_decide(&registry, &args).is_ok());
    assert_eq!(registry.len(), 0);
}

// ---- command level (Backend::call) ----------------------------------------------------------------------------

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

#[tokio::test]
async fn the_start_command_guards_its_arguments() {
    let backend = Backend::new("t", Arc::new(Recorder::default()));
    let exe = std::env::temp_dir().join("WH3AssetHost.exe");
    let call = |units: Vec<u16>, pipe: &str, pid: u32, request: Option<&'static str>| {
        let backend = backend.clone();
        let json = serde_json::json!({"executableUnits":units,"pipeName":pipe,"parentPid":pid,"connectTimeoutMs":100,"connectRetryDelayMs":10});
        async move { backend.call("asset_host_serve_start", &json.to_string(), request).await }
    };
    let good = units(&exe.to_string_lossy());
    let error = call(good.clone(), "p1", 1, None).await.unwrap_err();
    assert_eq!(error.code, "INVALID_ARGS");
    assert!(error.message.contains("request id"), "{}", error.message);
    assert_eq!(call(units("cmd.exe"), "p1", 1, Some("s")).await.unwrap_err().code, "INVALID_ARGS");
    for bad in ["", "a b", "a\\b", "x/y"] {
        assert_eq!(call(good.clone(), bad, 1, Some("s")).await.unwrap_err().code, "INVALID_ARGS", "{bad:?}");
    }
    assert_eq!(call(good.clone(), "p1", 0, Some("s")).await.unwrap_err().code, "INVALID_ARGS");
    #[cfg(not(windows))]
    assert_err(
        call(good, "p1", 1, Some("s")).await,
        "UNSUPPORTED_PLATFORM",
        "WH3AssetHost serve mode requires Windows.",
    );
    #[cfg(windows)]
    assert_eq!(call(good, "p1", 1, Some("s")).await.unwrap_err().code, "ProcessError");
}

#[tokio::test]
async fn the_request_and_decide_commands_report_unknown_sessions() {
    let backend = Backend::new("t", Arc::new(Recorder::default()));
    let request = |command: &str, fields: &str| {
        let backend = backend.clone();
        let json = serde_json::json!({"sessionId":"nope","command":command,"fieldsJson":fields,"timeoutMs":1000});
        async move { backend.call("asset_host_serve_request", &json.to_string(), None).await }
    };
    assert_err(request("hello", "{}").await, "NotConnected", "WH3AssetHost is not connected.");
    assert_eq!(request("optimize", "{}").await.unwrap_err().code, "INVALID_ARGS");
    let decide = backend
        .call("asset_host_serve_decide", r#"{"sessionId":"nope","decisionRequestId":"d","action":"cancelExport"}"#, None)
        .await
        .unwrap();
    assert_eq!(decide, "{}");
    let names = backend.command_names();
    for name in ["asset_host_serve_start", "asset_host_serve_request", "asset_host_serve_decide"] {
        assert!(names.iter().any(|n| n == name), "{name}");
    }
}

#[test]
fn event_payloads_are_camel_case() {
    assert_eq!(
        serde_json::to_value(AssetHostServeConnected { request_id: "s".into(), pid: 7, pipe_name: "p".into() }).unwrap(),
        serde_json::json!({"requestId":"s","pid":7,"pipeName":"p"})
    );
    assert_eq!(
        serde_json::to_value(AssetHostServeDecision { request_id: "s".into(), decision_json: "{}".into() }).unwrap(),
        serde_json::json!({"requestId":"s","decisionJson":"{}"})
    );
    assert_eq!(
        serde_json::to_value(AssetHostServeExit { exit_code: Some(0), signal: None }).unwrap(),
        serde_json::json!({"exitCode":0,"signal":null})
    );
}

// ---- real named pipe (Windows) --------------------------------------------------------------------------------

#[cfg(windows)]
mod pipe {
    use super::*;
    use tokio::net::windows::named_pipe::ServerOptions;

    static NEXT: AtomicUsize = AtomicUsize::new(0);

    fn unique_name() -> String {
        format!("whmm-s15-test-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::SeqCst))
    }

    async fn run(name: &str, command: ProcessCommand, exe: PathBuf, timeout_ms: u64) -> (Serve2, Arc<AssetHostSessions>) {
        let registry = Arc::new(AssetHostSessions::default());
        let cancel = Arc::new(Notify::new());
        let events = Arc::new(Mutex::new(Vec::<String>::new()));
        let path = pipe_path(name);
        let mut p = params(command, exe, timeout_ms);
        p.pipe_path = path.clone();
        let (r2, c2, e2) = (registry.clone(), cancel.clone(), events.clone());
        let task = tokio::spawn(async move {
            let emit: Arc<dyn Fn(ServeEvent) + Send + Sync> = Arc::new(move |event| {
                if let ServeEvent::Connected { pid } = event {
                    e2.lock().unwrap().push(format!("connected {pid}"));
                }
            });
            serve_core(p, &r2, emit, || open_pipe(&path), async move { c2.notified().await }).await
        });
        (Serve2 { cancel, events, task }, registry)
    }

    struct Serve2 {
        cancel: Arc<Notify>,
        events: Arc<Mutex<Vec<String>>>,
        task: tokio::task::JoinHandle<Result<AssetHostServeExit, CommandError>>,
    }

    async fn read_frame(server: &mut tokio::net::windows::named_pipe::NamedPipeServer, decoder: &mut FrameDecoder) -> serde_json::Value {
        let mut buf = [0u8; 4096];
        loop {
            let n = server.read(&mut buf).await.unwrap();
            assert!(n > 0);
            if let Some(frame) = decoder.push(&buf[..n]).unwrap().into_iter().next() {
                return serde_json::from_str(&frame).unwrap();
            }
        }
    }

    #[tokio::test]
    async fn the_connect_loop_retries_while_the_real_pipe_server_appears_late() {
        let name = unique_name();
        let (command, exe) = sleeper(30);
        let (serve, registry) = run(&name, command, exe, 10_000).await;
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert!(serve.events.lock().unwrap().is_empty());
        let mut server = ServerOptions::new().first_pipe_instance(true).create(pipe_path(&name)).unwrap();
        server.connect().await.unwrap();
        for _ in 0..200 {
            if !serve.events.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(serve.events.lock().unwrap().len(), 1);
        let call = {
            let registry = registry.clone();
            tokio::spawn(async move { serve_request(&registry, request_args("hello", "{}"), std::future::pending::<()>()).await })
        };
        let mut decoder = FrameDecoder::new();
        let request = read_frame(&mut server, &mut decoder).await;
        assert_eq!(request["command"], "hello");
        let reply = serde_json::json!({"protocolVersion":1,"requestId":request["requestId"],"success":true,"result":{"protocolVersion":1,"capabilities":crate::asset_host_serve::REQUIRED_CAPABILITIES}});
        server.write_all(&encode_frame(&reply.to_string()).unwrap()).await.unwrap();
        assert!(call.await.unwrap().is_ok());
        serve.cancel.notify_one();
        assert_eq!(serve.task.await.unwrap().unwrap_err().code, "CANCELLED");
        assert_eq!(registry.len(), 0);
    }

    #[tokio::test]
    async fn a_real_pipe_closed_mid_frame_is_truncated_or_disconnected() {
        let name = unique_name();
        let (command, exe) = sleeper(30);
        let mut server = ServerOptions::new().first_pipe_instance(true).create(pipe_path(&name)).unwrap();
        let (serve, registry) = run(&name, command, exe, 10_000).await;
        server.connect().await.unwrap();
        for _ in 0..200 {
            if !serve.events.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let call = {
            let registry = registry.clone();
            tokio::spawn(async move { serve_request(&registry, request_args("hello", "{}"), std::future::pending::<()>()).await })
        };
        let mut decoder = FrameDecoder::new();
        read_frame(&mut server, &mut decoder).await;
        server.write_all(&[9, 0, 0, 0, b'{']).await.unwrap();
        server.flush().await.unwrap();
        drop(server);
        let error = call.await.unwrap().unwrap_err();
        assert!(matches!(error.code.as_str(), "TruncatedFrame" | "Disconnected" | "PipeError"), "{error:?}");
        let ended = serve.task.await.unwrap().unwrap_err();
        assert_eq!(ended.code, error.code);
        assert_eq!(registry.len(), 0);
    }

    /// The fake host answers `shutdown` and the sleeper dies at the same moment (the race of the start command).
    #[tokio::test]
    async fn a_real_pipe_shutdown_with_the_child_killed_at_the_same_moment_is_clean() {
        let name = unique_name();
        let (command, exe) = sleeper(30);
        let mut server = ServerOptions::new().first_pipe_instance(true).create(pipe_path(&name)).unwrap();
        let (serve, registry) = run(&name, command, exe, 10_000).await;
        server.connect().await.unwrap();
        for _ in 0..200 {
            if !serve.events.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let pid: u32 = serve.events.lock().unwrap()[0].strip_prefix("connected ").unwrap().parse().unwrap();
        let call = {
            let registry = registry.clone();
            tokio::spawn(async move { serve_request(&registry, request_args("shutdown", "{}"), std::future::pending::<()>()).await })
        };
        let mut decoder = FrameDecoder::new();
        let request = read_frame(&mut server, &mut decoder).await;
        assert_eq!(request["command"], "shutdown");
        kill_pid(pid);
        let reply = serde_json::json!({"protocolVersion":1,"requestId":request["requestId"],"success":true,"result":{"shuttingDown":true}});
        server.write_all(&encode_frame(&reply.to_string()).unwrap()).await.unwrap();
        server.flush().await.unwrap();
        assert!(call.await.unwrap().is_ok());
        let exit = serve.task.await.unwrap().unwrap();
        assert!(exit.exit_code.is_some());
        assert_eq!(registry.len(), 0);
    }
}
