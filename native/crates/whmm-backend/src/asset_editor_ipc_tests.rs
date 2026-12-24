// Frozen fixtures: the Vitest writers of the recorded TypeScript answers under `test/` were removed with Electron
// (tag `last-electron`). Do not edit a golden to make a test pass.
//! S19-1 tests for `asset_editor_open`. The contract table `test/fixtures/assetEditorOpenCases.json` (the oracle of the
//! TypeScript S19-0 tests) is run through [`run`] against a fake tokio `NamedPipeServer` on Windows, with a unique
//! `whmm-s19-` pipe name (never the real `TheAssetEditor.Ipc`) and short timeouts. The resolve step is a closure that
//! returns the fixture's resolve result (a seam over `visuals_resolve`, whose own behaviour is covered by its tests);
//! the process check is a closure counting its calls. Off Windows only the cases that never reach the pipe run.
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use serde_json::{json, Value};

use super::*;

const FIXTURE: &str = include_str!("../../../../test/fixtures/assetEditorOpenCases.json");

fn fixture() -> Vec<Value> {
    let table: Value = serde_json::from_str(FIXTURE).unwrap();
    table["cases"].as_array().unwrap().clone()
}

fn session_args(case: &Value) -> AssetEditorOpenArgs {
    AssetEditorOpenArgs {
        session_id: "s1".into(),
        pack_internal_path: "wm_all".into(),
        mode: case["mode"].as_str().unwrap().into(),
        preferred_pack_path: Some("pp".into()),
    }
}

fn resolve_of(case: &Value) -> Result<VisualsResolveResult, CommandError> {
    let resolve = &case["resolve"];
    if resolve == "throw" {
        return Err(CommandError::internal("resolve boom"));
    }
    let text = |name: &str| resolve.get(name).and_then(Value::as_str).map(str::to_owned);
    Ok(VisualsResolveResult {
        success: resolve["success"].as_bool().unwrap(),
        error: text("error"),
        requested_path: text("requestedPath").unwrap_or_default(),
        pack_path: text("packPath"),
        file_name: text("fileName"),
    })
}

fn timeouts_of(case: &Value) -> Timeouts {
    let t = &case["timeouts"];
    Timeouts {
        connect: Duration::from_millis(t["connectMs"].as_u64().unwrap_or(2000)),
        response: Duration::from_millis(t["responseMs"].as_u64().unwrap_or(1500)),
    }
}

/// Cases that stop before the pipe (mode, platform, every resolve failure) run on every OS.
fn needs_pipe(case: &Value) -> bool {
    !(case["everywhere"].as_bool() == Some(true) || case["id"].as_str().unwrap().starts_with("resolve_"))
}

fn assert_result(case: &Value, actual: &AssetEditorOpenResult, pipe: &str) {
    let id = case["id"].as_str().unwrap();
    let actual_json = serde_json::to_value(actual).unwrap();
    if id == "reply_null" {
        // D-NULL-REPLY: TypeScript's TypeError text is not reproduced
        assert_eq!(actual_json, json!({"success": false, "error": NULL_REPLY}), "{id}");
        return;
    }
    let mut expected = case["expected"].clone();
    if let Some(Value::String(text)) = expected.get_mut("error") {
        *text = text.replace("{pipe}", pipe);
    }
    if case["expectedMatch"] == "prefix" {
        let prefix = expected["error"].as_str().unwrap().to_owned();
        let error = actual_json["error"].as_str().unwrap_or_else(|| panic!("{id}: no error in {actual_json}"));
        assert!(error.starts_with(&prefix), "{id}: {error}");
        assert_eq!(actual_json["success"], expected["success"], "{id}");
        return;
    }
    assert_eq!(actual_json, expected, "{id}");
}

#[tokio::test]
async fn cases_that_never_reach_the_pipe_match_the_fixture_on_every_os() {
    let mut ran = 0;
    for case in fixture().iter().filter(|c| !needs_pipe(c)) {
        let calls = Arc::new(AtomicUsize::new(0));
        let counted = calls.clone();
        let result = run(
            session_args(case),
            case["platform"] == "win32",
            |_| {
                let resolved = resolve_of(case);
                async move { resolved }
            },
            "unused",
            timeouts_of(case),
            move || {
                counted.fetch_add(1, Ordering::SeqCst);
                None
            },
        )
        .await;
        assert_result(case, &result, "unused");
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        ran += 1;
    }
    assert_eq!(ran, 7, "mode, platform and the five resolve cases");
}

#[tokio::test]
async fn the_resolve_step_gets_the_handlers_arguments() {
    let seen = Arc::new(std::sync::Mutex::new(None));
    let sink = seen.clone();
    let case = &fixture()[2];
    let _ = run(
        session_args(case),
        true,
        move |resolve_args| {
            *sink.lock().unwrap() = Some(resolve_args);
            async { resolve_of(case) }
        },
        "unused",
        timeouts_of(case),
        || None,
    )
    .await;
    let args = seen.lock().unwrap().take().unwrap();
    assert_eq!((args.session_id.as_str(), args.file_name.as_str()), ("s1", "wm_all"));
    assert_eq!(args.variant_mesh_definition_fallback, Some(true));
    assert_eq!(args.preferred_pack_path.as_deref(), Some("pp"));
}

// ---- pure helpers ----------------------------------------------------------------------------------------------

#[test]
fn the_request_line_has_the_node_key_order_and_escapes() {
    assert_eq!(
        request_line("variantmeshes\\x.rigid_model_v2", false, "C:\\mods\\a.pack"),
        "{\"action\":\"open\",\"path\":\"variantmeshes\\\\x.rigid_model_v2\",\"bringToFront\":true,\"openInExistingKitbashTab\":false,\"packPathOnDisk\":\"C:\\\\mods\\\\a.pack\"}\n"
    );
    assert_eq!(
        request_line("a\"b\u{1}ü", true, "p"),
        "{\"action\":\"open\",\"path\":\"a\\\"b\\u0001ü\",\"bringToFront\":true,\"openInExistingKitbashTab\":true,\"packPathOnDisk\":\"p\"}\n"
    );
    // the same line the fixture pins for the success cases
    for case in fixture().iter().filter(|c| c["requestLine"].is_string() && c["id"] == "success_new") {
        assert_eq!(request_line("variantmeshes\\x.rigid_model_v2", false, "C:\\mods\\a.pack"), case["requestLine"].as_str().unwrap());
    }
}

#[test]
fn js_truthiness_of_ok() {
    let ok = |text: &str| truthy(serde_json::from_str::<Value>(text).ok().as_ref());
    for falsy in ["false", "0", "0.0", "-0.0", "\"\"", "null"] {
        assert!(!ok(falsy), "{falsy}");
    }
    for truthy_text in ["true", "1", "-1", "\"no\"", "{}", "[]", "\"0\"", "\"false\""] {
        assert!(ok(truthy_text), "{truthy_text}");
    }
    assert!(!truthy(None));
}

#[test]
fn js_trim_differs_from_rust_trim() {
    assert_eq!(js_trim("\u{FEFF} {\"ok\":true}\r"), "{\"ok\":true}");
    assert_eq!(js_trim("\u{85}x"), "\u{85}x");
    assert_eq!(js_trim("  \r"), "");
}

#[test]
fn reply_lines_parse_like_the_node_client() {
    assert_eq!(parse_line(" {\"ok\":true}\r").unwrap(), json!({"ok": true}));
    assert_eq!(parse_line("123").unwrap(), json!(123));
    assert_eq!(parse_line("null").unwrap(), Value::Null);
    assert_eq!(parse_line("  \r").unwrap_err().message, "AssetEditor IPC returned an empty response");
    let error = parse_line("not json").unwrap_err();
    assert!(error.message.starts_with("Failed to parse AssetEditor IPC response: "), "{}", error.message);
    assert!(!error.enoent);
}

#[cfg(not(windows))]
#[tokio::test]
async fn off_windows_the_pipe_is_never_tried() {
    let case = &fixture()[2];
    let result = run(session_args(case), false, |_| async { resolve_of(case) }, "unused", timeouts_of(case), || None).await;
    assert_eq!(result.error.as_deref(), Some("AssetEditor IPC is supported only on Windows."));
}

// ---- the fake pipe server (Windows) ----------------------------------------------------------------------------

#[cfg(windows)]
mod pipe {
    use super::*;
    use std::sync::Mutex;
    use std::time::Instant;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeServer, ServerOptions};

    static NEXT: AtomicUsize = AtomicUsize::new(0);

    fn unique_path(suffix: &str) -> String {
        format!(r"\\.\pipe\whmm-s19-{}-{}{}", std::process::id(), NEXT.fetch_add(1, Ordering::SeqCst), suffix)
    }

    /// What the fake server captured and did.
    struct Fake {
        request: Arc<Mutex<Vec<u8>>>,
        task: Option<tokio::task::JoinHandle<()>>,
    }

    async fn read_request(server: &mut NamedPipeServer) -> Vec<u8> {
        let mut request = Vec::new();
        let mut chunk = [0u8; 1024];
        while !request.contains(&b'\n') {
            let n = server.read(&mut chunk).await.unwrap_or(0);
            if n == 0 {
                break;
            }
            request.extend_from_slice(&chunk[..n]);
        }
        request
    }

    /// Creates the server end per the case's `server` object; the script runs on a task until it is aborted.
    fn start(path: &str, spec: &Value) -> Option<Fake> {
        let request = Arc::new(Mutex::new(Vec::new()));
        let captured = request.clone();
        match spec["kind"].as_str().unwrap() {
            "none" => None,
            "busy" => {
                let server = ServerOptions::new().first_pipe_instance(true).max_instances(1).create(path).unwrap();
                let holder = ClientOptions::new().open(path).unwrap();
                let task = tokio::spawn(async move {
                    server.connect().await.unwrap();
                    let _keep = (holder, server);
                    std::future::pending::<()>().await;
                });
                Some(Fake { request, task: Some(task) })
            }
            "silent" => {
                let mut server = ServerOptions::new().first_pipe_instance(true).create(path).unwrap();
                let task = tokio::spawn(async move {
                    server.connect().await.unwrap();
                    *captured.lock().unwrap() = read_request(&mut server).await;
                    std::future::pending::<()>().await;
                });
                Some(Fake { request, task: Some(task) })
            }
            "reply" => {
                let mut server = ServerOptions::new().first_pipe_instance(true).create(path).unwrap();
                let writes: Vec<(String, u64)> = spec["writes"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|w| (w["data"].as_str().unwrap().to_owned(), w["delayMs"].as_u64().unwrap()))
                    .collect();
                let close = spec["close"].as_bool().unwrap();
                let task = tokio::spawn(async move {
                    server.connect().await.unwrap();
                    *captured.lock().unwrap() = read_request(&mut server).await;
                    for (data, delay) in writes {
                        tokio::time::sleep(Duration::from_millis(delay)).await;
                        let _ = server.write_all(data.as_bytes()).await;
                    }
                    if close {
                        // flush returns once the client has read everything, then dropping closes the instance
                        let _ = tokio::time::timeout(Duration::from_secs(2), server.flush()).await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                });
                Some(Fake { request, task: Some(task) })
            }
            other => panic!("unknown server kind {other}"),
        }
    }

    #[tokio::test]
    async fn every_fixture_case_matches_through_a_fake_pipe_server() {
        let mut covered = Vec::new();
        for case in fixture() {
            let id = case["id"].as_str().unwrap().to_owned();
            if !needs_pipe(&case) {
                covered.push(id);
                continue;
            }
            let path = unique_path(case["pipeSuffix"].as_str().unwrap_or(""));
            // the server is created on the parent path; a pipeSuffix case points the client at a missing directory
            let server_path = unique_path("");
            let fake = start(if case["pipeSuffix"].is_null() { &path } else { &server_path }, &case["server"]);
            let calls = Arc::new(AtomicUsize::new(0));
            let counted = calls.clone();
            let running = case["processRunning"].as_bool();
            let started = Instant::now();
            let result = run(
                session_args(&case),
                case["platform"] == "win32",
                |_| {
                    let resolved = resolve_of(&case);
                    async move { resolved }
                },
                &path,
                timeouts_of(&case),
                move || {
                    counted.fetch_add(1, Ordering::SeqCst);
                    running
                },
            )
            .await;
            let elapsed = started.elapsed();
            assert_result(&case, &result, &path);
            let is_enoent = id.starts_with("no_server_");
            assert_eq!(calls.load(Ordering::SeqCst), usize::from(is_enoent), "{id}: process check calls");
            if let Some(mut fake) = fake {
                if let Some(expected) = case["requestLine"].as_str() {
                    // the server task has the request by the time the client has a result (it answered or timed out)
                    let captured = String::from_utf8(fake.request.lock().unwrap().clone()).unwrap();
                    assert_eq!(captured, expected, "{id}: request bytes");
                }
                fake.task.take().unwrap().abort();
            }
            if id == "pipe_busy" {
                let connect = timeouts_of(&case).connect;
                assert!(elapsed >= connect, "{id}: gave up after {elapsed:?}, before the {connect:?} deadline");
                assert!(elapsed < connect + Duration::from_millis(1500), "{id}: took {elapsed:?}");
            }
            if id == "server_silent" || id == "reply_no_newline_open" {
                assert!(elapsed >= timeouts_of(&case).response, "{id}: {elapsed:?}");
            }
            covered.push(id);
        }
        assert_eq!(covered.len(), fixture().len());
    }

    #[tokio::test]
    async fn a_busy_pipe_is_retried_until_an_instance_frees_within_the_deadline() {
        let path = unique_path("");
        let mut server = ServerOptions::new().first_pipe_instance(true).max_instances(1).create(&path).unwrap();
        let holder = ClientOptions::new().open(&path).unwrap();
        server.connect().await.unwrap();
        let case = fixture().into_iter().find(|c| c["id"] == "success_new").unwrap();
        let release = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            drop(holder);
            let _ = server.disconnect();
            server.connect().await.unwrap();
            let request = read_request(&mut server).await;
            server.write_all(b"{\"ok\":true}\n").await.unwrap();
            let _ = tokio::time::timeout(Duration::from_secs(2), server.flush()).await;
            request
        });
        let started = Instant::now();
        let result = run(
            session_args(&case),
            true,
            |_| {
                let resolved = resolve_of(&case);
                async move { resolved }
            },
            &path,
            Timeouts { connect: Duration::from_secs(3), response: Duration::from_secs(3) },
            || None,
        )
        .await;
        assert!(result.success, "{result:?}");
        assert!(started.elapsed() >= Duration::from_millis(250), "connected before the instance freed");
        assert!(String::from_utf8(release.await.unwrap()).unwrap().starts_with("{\"action\":\"open\""));
        eprintln!("asset_editor_open busy-then-success in {:?}", started.elapsed());
    }

    #[tokio::test]
    async fn one_in_process_success_timing() {
        let path = unique_path("");
        let mut server = ServerOptions::new().first_pipe_instance(true).create(&path).unwrap();
        let case = fixture().into_iter().find(|c| c["id"] == "success_existing").unwrap();
        let task = tokio::spawn(async move {
            server.connect().await.unwrap();
            let _ = read_request(&mut server).await;
            server.write_all(b"{\"ok\":true}\n").await.unwrap();
            let _ = tokio::time::timeout(Duration::from_secs(2), server.flush()).await;
        });
        let started = Instant::now();
        let result = run(
            session_args(&case),
            true,
            |_| {
                let resolved = resolve_of(&case);
                async move { resolved }
            },
            &path,
            timeouts_of(&case),
            || None,
        )
        .await;
        let elapsed = started.elapsed();
        assert!(result.success);
        task.await.unwrap();
        eprintln!("asset_editor_open success against the fake pipe: {elapsed:?}");
    }
}
