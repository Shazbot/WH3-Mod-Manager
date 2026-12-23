use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("whmm-steam-worker-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A shell child that runs `script` (cmd syntax on Windows, sh elsewhere).
fn shell(windows: &str, unix: &str) -> (ProcessCommand, PathBuf) {
    if cfg!(windows) {
        let exe = PathBuf::from(std::env::var_os("ComSpec").unwrap_or_else(|| "cmd.exe".into()));
        #[allow(unused_mut)]
        let mut command = sidecar_command(&exe, &[]);
        // `raw_arg` keeps cmd's own quoting intact.
        #[cfg(windows)]
        command.raw_arg("/D /C").raw_arg(windows);
        let _ = windows;
        (command, exe)
    } else {
        let exe = PathBuf::from("/bin/sh");
        (
            sidecar_command(&exe, &["-c".to_string(), unix.to_string()]),
            exe,
        )
    }
}

async fn run_collect(
    command: ProcessCommand,
    exe: &Path,
) -> (Result<SteamWorkerExit, CommandError>, Vec<SidecarLine>) {
    let mut lines = Vec::new();
    let result = run_process(
        command,
        exe,
        |line| lines.push(line),
        std::future::pending::<()>(),
    )
    .await;
    (result, lines)
}

#[test]
fn parse_line_keeps_the_msg_bytes_and_reports_bad_envelopes() {
    assert_eq!(parse_line(b""), None);
    assert_eq!(parse_line(b"\r"), None);
    assert_eq!(
        parse_line(br#"{"msg":{"b":1,"a":[2, 3]}}"#),
        Some(SidecarLine::Message(r#"{"b":1,"a":[2, 3]}"#.into()))
    );
    assert_eq!(
        parse_line(b"{\"msg\":null}\r"),
        Some(SidecarLine::Message("null".into()))
    );
    // The last duplicate wins, as with JSON.parse.
    assert_eq!(
        parse_line(br#"{"msg":1,"msg":2}"#),
        Some(SidecarLine::Message("2".into()))
    );
    assert_eq!(
        parse_line(br#"{"msg":12345678901234567890}"#),
        Some(SidecarLine::Message("12345678901234567890".into()))
    );
    for bad in [&br#"{"other":1}"#[..], b"[1]", b"7", b"\"msg\""] {
        let Some(SidecarLine::Invalid { error, .. }) = parse_line(bad) else {
            panic!("{bad:?} accepted")
        };
        assert_eq!(error, INVALID_ENVELOPE);
    }
    let Some(SidecarLine::Invalid { line, error }) = parse_line(b"not json") else {
        panic!()
    };
    assert_eq!(line, "not json");
    assert_ne!(error, INVALID_ENVELOPE);
    let long = "é".repeat(600);
    let Some(SidecarLine::Invalid { line, .. }) = parse_line(long.as_bytes()) else {
        panic!()
    };
    assert_eq!(line.encode_utf16().count(), 512);
    let emoji = format!("{}😀", "x".repeat(511));
    let Some(SidecarLine::Invalid { line, .. }) = parse_line(emoji.as_bytes()) else {
        panic!()
    };
    assert_eq!(line, "x".repeat(511), "a surrogate pair is not split");
    let Some(SidecarLine::Invalid { line, .. }) = parse_line(b"\xff{") else {
        panic!()
    };
    assert_eq!(line, "\u{fffd}{");
}

#[test]
fn sidecar_path_accepts_only_an_absolute_sidecar() {
    let units = |text: &str| text.encode_utf16().collect::<Vec<u16>>();
    let base = std::env::temp_dir();
    assert!(sidecar_path(&units(&base.join(SIDECAR_FILE_NAME).to_string_lossy())).is_ok());
    assert_eq!(
        sidecar_path(&units(SIDECAR_FILE_NAME)).unwrap_err().code,
        "INVALID_ARGS"
    );
    for other in ["cmd.exe", "sh", "whmm-steam.exe.bat", "node"] {
        assert_eq!(
            sidecar_path(&units(&base.join(other).to_string_lossy()))
                .unwrap_err()
                .code,
            "INVALID_ARGS",
            "{other}"
        );
    }
    if cfg!(windows) {
        assert!(sidecar_path(&units(&base.join("WHMM-STEAM.EXE").to_string_lossy())).is_ok());
    } else {
        assert!(sidecar_path(&units(&base.join("whmm-steam.exe").to_string_lossy())).is_err());
    }
}

#[tokio::test]
async fn run_process_streams_lines_in_order_then_exits() {
    let (command, exe) = shell(
        r#"echo {"msg":"one"}&echo {"msg":2}&echo bad&<nul set /p ={"msg":"last"}&exit 3"#,
        r#"printf '{"msg":"one"}\r\n{"msg":2}\n\nbad\n{"msg":"last"}'; exit 3"#,
    );
    let (result, lines) = run_collect(command, &exe).await;
    assert_eq!(
        result.unwrap(),
        SteamWorkerExit {
            code: Some(3),
            signal: None
        }
    );
    assert_eq!(lines.len(), 4, "{lines:?}");
    assert_eq!(lines[0], SidecarLine::Message("\"one\"".into()));
    assert_eq!(lines[1], SidecarLine::Message("2".into()));
    assert!(matches!(&lines[2], SidecarLine::Invalid { line, .. } if line.trim_end() == "bad"));
    // The last line has no newline and is still drained before the exit.
    assert!(
        matches!(&lines[3], SidecarLine::Message(msg) if msg.contains("last")),
        "{:?}",
        lines[3]
    );
}

#[tokio::test]
async fn run_process_reports_success_with_no_output() {
    let (command, exe) = shell("exit 0", "exit 0");
    let (result, lines) = run_collect(command, &exe).await;
    assert_eq!(
        result.unwrap(),
        SteamWorkerExit {
            code: Some(0),
            signal: None
        }
    );
    assert!(lines.is_empty());
}

#[tokio::test]
async fn run_process_cancel_kills_the_child() {
    // The killed process must be the sleeper itself: a grandchild would outlive the kill.
    let (exe, args) = if cfg!(windows) {
        (
            PathBuf::from("C:\\Windows\\System32\\PING.EXE"),
            vec!["-n".to_string(), "30".into(), "127.0.0.1".into()],
        )
    } else {
        (PathBuf::from("/bin/sleep"), vec!["30".to_string()])
    };
    let command = sidecar_command(&exe, &args);
    let started = std::time::Instant::now();
    let result = run_process(
        command,
        &exe,
        |_| {},
        tokio::time::sleep(Duration::from_millis(200)),
    )
    .await;
    assert_eq!(result.unwrap_err().code, "CANCELLED");
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "the child was not killed"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn run_process_reports_a_signal() {
    let (command, exe) = shell("", "kill -TERM $$");
    let (result, _) = run_collect(command, &exe).await;
    assert_eq!(
        result.unwrap(),
        SteamWorkerExit {
            code: None,
            signal: Some("SIGTERM".into())
        }
    );
}

#[tokio::test]
async fn run_process_spawn_failure_reads_like_node() {
    let exe = std::env::temp_dir()
        .join("whmm-missing-dir")
        .join(SIDECAR_FILE_NAME);
    let result = run_process(
        sidecar_command(&exe, &[]),
        &exe,
        |_| {},
        std::future::pending::<()>(),
    )
    .await;
    let error = result.unwrap_err();
    assert_eq!(error.code, "SPAWN_FAILED");
    assert_eq!(error.message, format!("spawn {} ENOENT", exe.display()));
}

#[derive(Default)]
struct Recorder(Mutex<Vec<(String, serde_json::Value)>>);
impl crate::EventSink for Recorder {
    fn emit(&self, name: &str, payload_json: String) {
        self.0.lock().unwrap().push((
            name.to_string(),
            serde_json::from_str(&payload_json).unwrap(),
        ));
    }
}

#[cfg(unix)]
#[tokio::test]
async fn steam_worker_run_emits_messages_for_its_request() {
    use std::os::unix::fs::PermissionsExt;
    let dir = temp_dir("run-command");
    let exe = dir.join(SIDECAR_FILE_NAME);
    std::fs::write(
        &exe,
        "#!/bin/sh\nprintf '{\"msg\":[\"%s\",\"%s\"]}\\nnope\\n' \"$1\" \"$2\"\nexit 0\n",
    )
    .unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    let recorder = Arc::new(Recorder::default());
    let backend = crate::Backend::with_commands("t", recorder.clone(), commands());
    let args = serde_json::json!({
        "executableUnits": exe.to_string_lossy().encode_utf16().collect::<Vec<u16>>(),
        "args": ["1142710", "getSubscribedIds"],
    })
    .to_string();
    let result = backend
        .call("steam_worker_run", &args, Some("sw-1"))
        .await
        .unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&result).unwrap(),
        serde_json::json!({"code": 0, "signal": null})
    );
    let events = recorder.0.lock().unwrap().clone();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].0, "steam_worker_message");
    assert_eq!(events[0].1["requestId"], "sw-1");
    assert_eq!(events[0].1["msgJson"], r#"["1142710","getSubscribedIds"]"#);
    assert_eq!(events[1].0, "steam_worker_protocol_error");
    assert_eq!(events[1].1["line"], "nope");
    assert_eq!(
        backend
            .call("steam_worker_run", &args, None)
            .await
            .unwrap_err()
            .code,
        "INVALID_ARGS"
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn has_pack_matches_glob_star_pack() {
    let dir = temp_dir("has-pack");
    let folder = |name: &str| {
        let path = dir.join(name);
        std::fs::create_dir_all(&path).unwrap();
        path
    };
    assert!(!has_pack(&dir.join("missing")));
    let empty = folder("1");
    assert!(!has_pack(&empty));
    let other = folder("2");
    std::fs::write(other.join("a.bin"), b"").unwrap();
    std::fs::write(other.join(".hidden.pack"), b"").unwrap();
    std::fs::create_dir_all(other.join("nested")).unwrap();
    std::fs::write(other.join("nested").join("deep.pack"), b"").unwrap();
    assert!(
        !has_pack(&other),
        "dot entries and nested packs do not count"
    );
    let ready = folder("3");
    std::fs::write(ready.join("mod.pack"), b"").unwrap();
    assert!(has_pack(&ready));
    let upper = folder("4");
    std::fs::write(upper.join("MOD.PACK"), b"").unwrap();
    assert_eq!(has_pack(&upper), cfg!(windows));
    let ids: Vec<String> = ["1", "3", "9"].iter().map(|s| s.to_string()).collect();
    assert_eq!(
        partition_ready(&dir, &ids),
        (
            vec!["3".to_string()],
            vec!["1".to_string(), "9".to_string()]
        )
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn add_ids_dedupes_in_order() {
    let mut set = vec!["2".to_string()];
    add_ids(&mut set, &["1".into(), "2".into(), "1".into(), "3".into()]);
    assert_eq!(set, ["2", "1", "3"]);
}

type Calls = Arc<Mutex<Vec<Vec<String>>>>;

/// A runner that records its arguments and stays "running" until `release` is bumped.
fn recording_runner(
    calls: Calls,
    hold: Arc<AtomicUsize>,
    dropped: Arc<AtomicUsize>,
) -> DownloadRunner {
    struct OnDrop(Arc<AtomicUsize>);
    impl Drop for OnDrop {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    Arc::new(move |args| {
        calls.lock().unwrap().push(args);
        let (hold, guard) = (hold.clone(), OnDrop(dropped.clone()));
        Box::pin(async move {
            let _guard = guard;
            while hold.load(Ordering::SeqCst) > 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
    })
}

#[tokio::test]
async fn download_wait_drops_ready_ids_and_never_spawns_empty_or_overlapping() {
    let dir = temp_dir("wait-loop");
    let set = Arc::new(Mutex::new(vec!["10".to_string(), "20".to_string()]));
    let calls: Calls = Default::default();
    let hold = Arc::new(AtomicUsize::new(1));
    let dropped = Arc::new(AtomicUsize::new(0));
    let updates: Arc<Mutex<Vec<(Vec<String>, Vec<String>)>>> = Default::default();
    let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel::<()>();
    let backend = crate::Backend::with_commands("t", Arc::new(crate::NullSink), Vec::new());
    let task = {
        let (set, updates) = (set.clone(), updates.clone());
        let runner = recording_runner(calls.clone(), hold.clone(), dropped.clone());
        let dir = dir.clone();
        tokio::spawn(async move {
            download_wait_loop(
                set,
                dir,
                "1142710".into(),
                Duration::from_millis(20),
                backend,
                runner,
                move |ready, pending| updates.lock().unwrap().push((ready, pending)),
                async {
                    let _ = cancel_rx.await;
                },
            )
            .await
        })
    };
    tokio::time::sleep(Duration::from_millis(150)).await;
    // One child for both IDs; while it runs no second one starts.
    assert_eq!(
        *calls.lock().unwrap(),
        vec![vec![
            "1142710".to_string(),
            "download".into(),
            "10;20".into()
        ]]
    );
    std::fs::create_dir_all(dir.join("10")).unwrap();
    std::fs::write(dir.join("10").join("x.pack"), b"").unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        updates.lock().unwrap().clone(),
        vec![(vec!["10".to_string()], vec!["20".to_string()])]
    );
    assert_eq!(*set.lock().unwrap(), ["20"]);
    // The first child ends; the next tick downloads only what is still missing.
    hold.store(0, Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(100)).await;
    let count = calls.lock().unwrap().len();
    assert!(count >= 2);
    assert_eq!(calls.lock().unwrap()[1][2], "20");
    // Everything ready: no more spawns, even with an empty set.
    std::fs::create_dir_all(dir.join("20")).unwrap();
    std::fs::write(dir.join("20").join("y.pack"), b"").unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(set.lock().unwrap().is_empty());
    let settled = calls.lock().unwrap().len();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(calls.lock().unwrap().len(), settled);
    cancel_tx.send(()).unwrap();
    task.await.unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn download_wait_cancel_drops_the_running_child() {
    let dir = temp_dir("wait-cancel");
    let set = Arc::new(Mutex::new(vec!["10".to_string()]));
    let calls: Calls = Default::default();
    let hold = Arc::new(AtomicUsize::new(1));
    let dropped = Arc::new(AtomicUsize::new(0));
    let backend = crate::Backend::with_commands("t", Arc::new(crate::NullSink), Vec::new());
    let runner = recording_runner(calls.clone(), hold, dropped.clone());
    download_wait_loop(
        set,
        dir.clone(),
        "1".into(),
        Duration::from_millis(10),
        backend,
        runner,
        |_, _| {},
        tokio::time::sleep(Duration::from_millis(120)),
    )
    .await;
    assert_eq!(calls.lock().unwrap().len(), 1);
    assert_eq!(
        dropped.load(Ordering::SeqCst),
        1,
        "the in-flight download future was dropped"
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn download_wait_commands_share_the_set_and_validate() {
    let recorder = Arc::new(Recorder::default());
    let backend = crate::Backend::with_commands("t", recorder, commands());
    let add = |ids: serde_json::Value| {
        serde_json::json!({"waitRequestId": "w-1", "ids": ids}).to_string()
    };
    let result = backend
        .call(
            "steam_download_wait_add",
            &add(serde_json::json!(["5", "6", "5"])),
            None,
        )
        .await
        .unwrap();
    assert_eq!(result, r#"{"pendingIds":["5","6"]}"#);
    let result = backend
        .call(
            "steam_download_wait_add",
            &add(serde_json::json!(["7"])),
            None,
        )
        .await
        .unwrap();
    assert_eq!(result, r#"{"pendingIds":["5","6","7"]}"#);
    let bad = backend
        .call(
            "steam_download_wait_add",
            &add(serde_json::json!(["../x"])),
            None,
        )
        .await;
    assert_eq!(bad.unwrap_err().code, "INVALID_ARGS");

    let dir = temp_dir("wait-command");
    let units = |p: &Path| p.to_string_lossy().encode_utf16().collect::<Vec<u16>>();
    let start = serde_json::json!({
        "executableUnits": units(&dir.join(SIDECAR_FILE_NAME)),
        "appId": "1142710",
        "contentFolderUnits": units(&dir),
        "intervalMs": 100000,
    })
    .to_string();
    assert_eq!(
        backend
            .call("steam_download_wait_start", &start, None)
            .await
            .unwrap_err()
            .code,
        "INVALID_ARGS"
    );
    let (b, s) = (backend.clone(), start.clone());
    let task =
        tokio::spawn(async move { b.call("steam_download_wait_start", &s, Some("w-1")).await });
    tokio::time::sleep(Duration::from_millis(50)).await;
    backend.cancel("w-1");
    assert_eq!(task.await.unwrap().unwrap_err().code, "CANCELLED");
    // The set went with its command: a new add starts from empty.
    let result = backend
        .call(
            "steam_download_wait_add",
            &add(serde_json::json!(["8"])),
            None,
        )
        .await
        .unwrap();
    assert_eq!(result, r#"{"pendingIds":["8"]}"#);
    let bad_app = start.replace("1142710", "x");
    assert_eq!(
        backend
            .call("steam_download_wait_start", &bad_app, Some("w-2"))
            .await
            .unwrap_err()
            .code,
        "INVALID_ARGS"
    );
    std::fs::remove_dir_all(dir).unwrap();
}

/// Node marks fd 2 close-on-exec; the sidecar must still get the app's stderr.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn sidecar_keeps_stderr_when_the_parent_marks_it_close_on_exec() {
    let flags = unsafe { libc::fcntl(2, libc::F_GETFD) };
    assert!(flags >= 0);
    unsafe { libc::fcntl(2, libc::F_SETFD, flags | libc::FD_CLOEXEC) };
    let (command, exe) = shell(
        "",
        r#"printf '{"msg":"%s"}\n' "$(readlink /proc/self/fd/2 || echo closed)""#,
    );
    let (result, lines) = run_collect(command, &exe).await;
    unsafe { libc::fcntl(2, libc::F_SETFD, flags) };
    assert_eq!(result.unwrap().code, Some(0));
    assert!(
        matches!(&lines[..], [SidecarLine::Message(msg)] if msg != "\"closed\""),
        "{lines:?}"
    );
}

/// Quitting: a sidecar that hangs is ended after the grace period, and the wait returns once it is gone.
#[cfg(unix)]
#[tokio::test]
async fn quitting_ends_a_hung_sidecar_after_the_grace_period() {
    let sidecars = Sidecars::default();
    let exe = PathBuf::from("/bin/sleep");
    let command = sidecar_command(&exe, &["30".to_string()]);
    let started = std::time::Instant::now();
    let run = sidecars.run(command, &exe, |_| {}, std::future::pending::<()>());
    let quit = async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        sidecars.end(Duration::from_millis(300)).await;
        started.elapsed()
    };
    let (result, quit_after) = tokio::join!(run, quit);
    assert_eq!(result.unwrap_err().code, "CANCELLED");
    assert!(quit_after >= Duration::from_millis(400), "{quit_after:?}");
    assert!(quit_after < Duration::from_secs(10), "{quit_after:?}");
    // With nothing running there is nothing to wait for.
    let idle = std::time::Instant::now();
    sidecars.end(Duration::from_secs(5)).await;
    assert!(idle.elapsed() < Duration::from_secs(1));
}
