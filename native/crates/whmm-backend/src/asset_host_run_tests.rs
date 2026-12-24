use super::*;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::{Backend, EventSink};

#[derive(Default)]
struct Recorder(Mutex<Vec<(String, String)>>);
impl EventSink for Recorder {
    fn emit(&self, name: &str, payload_json: String) {
        self.0.lock().unwrap().push((name.to_string(), payload_json));
    }
}

/// A shell child that runs `script` (cmd syntax on Windows, sh elsewhere), built like the host's command.
fn shell(windows: &str, unix: &str, low_priority: bool) -> (ProcessCommand, PathBuf) {
    if cfg!(windows) {
        let exe = PathBuf::from(std::env::var_os("ComSpec").unwrap_or_else(|| "cmd.exe".into()));
        #[allow(unused_mut)]
        let mut command = host_command(&exe, &[], low_priority);
        #[cfg(windows)]
        command.raw_arg("/D /C").raw_arg(windows);
        let _ = windows;
        (command, exe)
    } else {
        let exe = PathBuf::from("/bin/sh");
        (
            host_command(&exe, &["-c".to_string(), unix.to_string()], low_priority),
            exe,
        )
    }
}

async fn run_collect(
    command: ProcessCommand,
    exe: &Path,
) -> (Result<AssetHostExit, CommandError>, Vec<HostEvent>) {
    let mut events = Vec::new();
    let result = run_host(
        command,
        exe,
        false,
        |event| events.push(event),
        std::future::pending::<()>(),
    )
    .await;
    (result, events)
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

#[tokio::test]
async fn streams_json_lines_in_order_and_keeps_the_version_text() {
    let (command, exe) = shell(
        r#"echo host 1.2.3&echo {"type":"progress","stage":"a"}&echo.&echo {"type":"result"}&echo not json&<nul set /p ={"type":"check"}&exit 0"#,
        r#"printf 'host 1.2.3\r\n{"type":"progress","stage":"a"}\r\n\n{"type":"result"}\nnot json  \n{"type":"check"}'"#,
        false,
    );
    let (result, events) = run_collect(command, &exe).await;
    let exit = result.unwrap();
    assert_eq!(exit.code, Some(0));
    assert_eq!(exit.signal, None);
    assert_eq!(exit.version_text, "not json");
    assert_eq!(exit.stderr_tail, "");
    assert!(matches!(events[0], HostEvent::Started(Some(_))), "{events:?}");
    let lines: Vec<&str> = events
        .iter()
        .filter_map(|event| match event {
            HostEvent::Line(line) => Some(line.as_str()),
            HostEvent::Started(_) => None,
        })
        .collect();
    // `\r` is stripped, and the last line has no newline.
    assert_eq!(
        lines,
        [
            r#"{"type":"progress","stage":"a"}"#,
            r#"{"type":"result"}"#,
            r#"{"type":"check"}"#,
        ]
    );
}

#[tokio::test]
async fn a_partial_last_line_that_is_not_json_is_the_version_text() {
    let (command, exe) = shell(
        r#"echo {"type":"progress"}&<nul set /p =1.9.0"#,
        r#"printf '{"type":"progress"}\n1.9.0'"#,
        false,
    );
    let (result, events) = run_collect(command, &exe).await;
    assert_eq!(result.unwrap().version_text, "1.9.0");
    assert_eq!(events.len(), 2);
}

#[tokio::test]
async fn reports_the_exit_code_and_the_stderr_tail() {
    let (command, exe) = shell(
        r#"echo {"type":"error","message":"boom"}&echo oops 1>&2&exit 1"#,
        r#"echo '{"type":"error","message":"boom"}'; echo oops >&2; exit 1"#,
        false,
    );
    let (result, events) = run_collect(command, &exe).await;
    let exit = result.unwrap();
    assert_eq!(exit.code, Some(1));
    assert_eq!(exit.stderr_tail.trim(), "oops");
    assert_eq!(events.len(), 2);
    let (command, exe) = shell("exit 3", "exit 3", false);
    assert_eq!(run_collect(command, &exe).await.0.unwrap().code, Some(3));
}

#[tokio::test]
async fn the_stderr_tail_keeps_the_last_16k_characters() {
    let filler = "x".repeat(70);
    let (command, exe) = shell(
        &format!("for /L %i in (1,1,400) do @echo {filler} 1>&2&echo END 1>&2"),
        &format!("i=0; while [ $i -lt 400 ]; do echo {filler} >&2; i=$((i+1)); done; echo END >&2"),
        false,
    );
    let (result, _) = run_collect(command, &exe).await;
    let tail = result.unwrap().stderr_tail;
    assert_eq!(tail.chars().count(), MAX_STDERR_CHARS);
    assert!(tail.trim_end().ends_with("END"), "{:?}", &tail[tail.len() - 20..]);
}

#[tokio::test]
async fn stderr_is_lossy_utf8_and_cut_on_character_boundaries() {
    let text = drain_stderr(&b"\xff\xfeabc"[..], MAX_STDERR_CHARS).await;
    assert_eq!(text, "\u{fffd}\u{fffd}abc");
    let long = "é".repeat(MAX_STDERR_CHARS * 2);
    let tail = drain_stderr(long.as_bytes(), MAX_STDERR_CHARS).await;
    assert_eq!(tail.chars().count(), MAX_STDERR_CHARS);
    assert!(tail.chars().all(|c| c == 'é'));
}

#[tokio::test]
async fn a_missing_executable_is_spawn_failed() {
    let exe = std::env::temp_dir().join("whmm-no-such-dir").join(HOST_FILE_NAME);
    let command = host_command(&exe, &["--version".to_string()], false);
    let error = run_host(command, &exe, false, |_| {}, std::future::pending::<()>())
        .await
        .unwrap_err();
    assert_eq!(error.code, "SPAWN_FAILED");
    assert_eq!(error.message, format!("spawn {} ENOENT", exe.display()));
}

#[tokio::test]
async fn cancel_kills_the_child() {
    // The killed process must be the sleeper itself: a grandchild would outlive the kill.
    let (exe, args) = if cfg!(windows) {
        (
            PathBuf::from("C:\\Windows\\System32\\PING.EXE"),
            vec!["-n".to_string(), "30".into(), "127.0.0.1".into()],
        )
    } else {
        (PathBuf::from("/bin/sleep"), vec!["30".to_string()])
    };
    let command = host_command(&exe, &args, false);
    let started = std::time::Instant::now();
    let result = run_host(
        command,
        &exe,
        false,
        |_| {},
        tokio::time::sleep(Duration::from_millis(200)),
    )
    .await;
    assert_eq!(result.unwrap_err().code, "CANCELLED");
    assert!(started.elapsed() < Duration::from_secs(10), "the child was not killed");
}

#[test]
fn the_path_guard_accepts_only_an_absolute_host() {
    let base = std::env::temp_dir();
    assert!(host_path(&units(&base.join(HOST_FILE_NAME).to_string_lossy())).is_ok());
    assert_eq!(host_path(&units(HOST_FILE_NAME)).unwrap_err().code, "INVALID_ARGS");
    for other in ["cmd.exe", "sh", "WH3AssetHost.exe.bat", "WH3AssetHost", "whmm-steam.exe"] {
        assert_eq!(
            host_path(&units(&base.join(other).to_string_lossy())).unwrap_err().code,
            "INVALID_ARGS",
            "{other}"
        );
    }
    let lower = host_path(&units(&base.join("wh3assethost.exe").to_string_lossy()));
    assert_eq!(lower.is_ok(), cfg!(windows));
}

#[test]
fn the_verb_guard_accepts_only_one_shot_verbs() {
    let args = |items: &[&str]| items.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    for ok in ["optimize", "check", "--version"] {
        assert!(check_verb(&args(&[ok, "--request", "x"])).is_ok(), "{ok}");
    }
    for bad in [&[][..], &["serve"], &["--request", "optimize"], &["Optimize"], &[""]] {
        assert_eq!(check_verb(&args(bad)).unwrap_err().code, "INVALID_ARGS", "{bad:?}");
    }
}

#[tokio::test]
async fn the_command_needs_a_request_id_and_guards_its_arguments() {
    let sink = Arc::new(Recorder::default());
    let backend = Backend::new("t", sink.clone());
    let exe = std::env::temp_dir().join(HOST_FILE_NAME);
    let call = |units: Vec<u16>, args: Vec<&str>, request: Option<&'static str>| {
        let backend = backend.clone();
        let json = serde_json::json!({ "executableUnits": units, "args": args, "lowPriority": false });
        async move { backend.call("asset_host_run", &json.to_string(), request).await }
    };
    let good = units(&exe.to_string_lossy());
    let error = call(good.clone(), vec!["--version"], None).await.unwrap_err();
    assert_eq!(error.code, "INVALID_ARGS");
    assert!(error.message.contains("request id"), "{}", error.message);
    let error = call(units("cmd.exe"), vec!["--version"], Some("r1")).await.unwrap_err();
    assert_eq!(error.code, "INVALID_ARGS");
    let error = call(good.clone(), vec!["serve"], Some("r1")).await.unwrap_err();
    assert_eq!(error.code, "INVALID_ARGS");
    assert!(error.message.contains("verb"), "{}", error.message);
    // Past the guards the missing file is a spawn failure, and no event was sent.
    assert!(!exe.exists());
    let error = call(good, vec!["--version"], Some("r1")).await.unwrap_err();
    assert_eq!(error.code, "SPAWN_FAILED", "{}", error.message);
    assert!(sink.0.lock().unwrap().is_empty());
}

#[tokio::test]
async fn event_and_result_payloads_are_camel_case() {
    // The guard needs a file named WH3AssetHost.exe, so a shell cannot be driven through the command itself; this
    // covers the event payloads the command builds.
    let started = serde_json::to_value(AssetHostStarted {
        request_id: "r".into(),
        pid: Some(7),
    })
    .unwrap();
    assert_eq!(started, serde_json::json!({ "requestId": "r", "pid": 7 }));
    let line = serde_json::to_value(AssetHostLine {
        request_id: "r".into(),
        line_json: "{}".into(),
    })
    .unwrap();
    assert_eq!(line, serde_json::json!({ "requestId": "r", "lineJson": "{}" }));
    let exit = serde_json::to_value(AssetHostExit {
        code: Some(0),
        signal: None,
        version_text: "v".into(),
        stderr_tail: "".into(),
    })
    .unwrap();
    assert_eq!(
        exit,
        serde_json::json!({ "code": 0, "signal": null, "versionText": "v", "stderrTail": "" })
    );
}

#[cfg(unix)]
fn priority_of(pid: u32) -> i32 {
    unsafe { libc::getpriority(libc::PRIO_PROCESS, pid as libc::id_t) }
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
        fn GetPriorityClass(handle: *mut c_void) -> u32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }
    pub fn priority_class(pid: u32) -> u32 {
        const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            assert!(!handle.is_null(), "OpenProcess failed");
            let class = GetPriorityClass(handle);
            CloseHandle(handle);
            class
        }
    }
}

/// Runs a long-lived child with `low_priority` and reads its priority when `Started` arrives.
async fn priority_while_running(low_priority: bool) -> (u32, u32) {
    let (exe, args) = if cfg!(windows) {
        (
            PathBuf::from("C:\\Windows\\System32\\PING.EXE"),
            vec!["-n".to_string(), "30".into(), "127.0.0.1".into()],
        )
    } else {
        (PathBuf::from("/bin/sleep"), vec!["30".to_string()])
    };
    let command = host_command(&exe, &args, low_priority);
    let mut seen = None;
    let _ = run_host(
        command,
        &exe,
        low_priority,
        |event| {
            if let HostEvent::Started(Some(pid)) = event {
                #[cfg(windows)]
                {
                    seen = Some(win::priority_class(pid));
                }
                #[cfg(unix)]
                {
                    seen = Some(priority_of(pid) as u32);
                }
                let _ = pid;
            }
        },
        tokio::time::sleep(Duration::from_millis(300)),
    )
    .await;
    let own = if cfg!(windows) {
        0
    } else {
        #[cfg(unix)]
        {
            priority_of(std::process::id()) as u32
        }
        #[cfg(not(unix))]
        {
            0
        }
    };
    (seen.expect("no Started event"), own)
}

#[tokio::test]
async fn low_priority_lowers_the_host() {
    let (seen, own) = priority_while_running(true).await;
    if cfg!(windows) {
        assert_eq!(seen, 0x4000, "BELOW_NORMAL_PRIORITY_CLASS");
    } else {
        // A test run started above nice 10 cannot raise its child back without privileges; the child then keeps its own.
        let own = own as i32;
        let seen = seen as i32;
        assert!(seen == 10 || (own > 10 && seen == own), "nice value {seen} (own {own})");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn normal_priority_is_left_alone() {
    let (seen, own) = priority_while_running(false).await;
    assert_eq!(seen, own);
}
