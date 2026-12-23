//! S19-1 tests for `shell_open`: validation, URI encoding, argv building, the Unix fallback order and the Windows
//! decision logic. Nothing is opened: platform calls go to recording fakes.
use std::cell::RefCell;
use std::io;
use std::time::Duration;

use super::*;

fn args(kind: ShellOpenKind, target: &str) -> ShellOpenArgs {
    ShellOpenArgs { kind, target: target.to_owned() }
}

// ---- URL validation --------------------------------------------------------------------------------------------

#[test]
fn allowed_urls() {
    for url in [
        "http://example.com",
        "https://example.com/a?b=c#d",
        "HTTPS://X",
        "Http://user:pw@host:8080/p",
        "http://[::1]:80/",
        "steam://openurl/https://steamcommunity.com/sharedfiles/filedetails/?id=1",
        "STEAM://OPENURL/http://a.b",
    ] {
        assert!(validate_url(url).is_ok(), "{url} should be allowed");
    }
}

#[test]
fn refused_urls() {
    for url in [
        "file:///c:/x",
        "javascript:alert(1)",
        "steam://run/1142710",
        "steam://openurl/file:///x",
        "steam://openurl/",
        "steam://openurl/javascript:alert(1)",
        "mailto:a@b",
        "",
        "http://",
        "https:///path",
        "http://:80/",
        "http:example.com",
        "example.com",
        "ftp://example.com",
        "http://exa\nmple.com",
        "ｈttps://example.com",
    ] {
        let error = validate_url(url).expect_err(url);
        assert!(error.starts_with("Refused to open URL"), "{error}");
    }
}

#[test]
fn relative_and_empty_paths_are_refused() {
    for path in ["", "relative/file.pack", "file.pack", "./x", "..\\x", "a\0b"] {
        assert!(validate_path(path).is_err(), "{path:?} should be refused");
    }
}

#[cfg(windows)]
#[test]
fn absolute_windows_paths_are_accepted() {
    assert!(validate_path("C:\\mods\\a.pack").is_ok());
    assert!(validate_path("\\\\server\\share\\a.pack").is_ok());
    assert!(validate_path("\\rooted").is_err(), "no drive: not absolute on Windows");
}

#[cfg(unix)]
#[test]
fn absolute_unix_paths_are_accepted() {
    assert!(validate_path("/home/a/b.pack").is_ok());
}

// ---- the platform never sees a refused request -----------------------------------------------------------------

#[derive(Default)]
struct Recorder {
    calls: RefCell<Vec<String>>,
    fail: bool,
}

impl Platform for Recorder {
    fn open_path(&self, target: &str) -> Result<(), String> {
        self.calls.borrow_mut().push(format!("path {target}"));
        if self.fail { Err("Failed to open path".into()) } else { Ok(()) }
    }
    fn open_url(&self, target: &str) -> Result<(), String> {
        self.calls.borrow_mut().push(format!("url {target}"));
        if self.fail { Err(format!("Failed to open: {target}")) } else { Ok(()) }
    }
    fn reveal(&self, target: &str) -> Result<(), String> {
        self.calls.borrow_mut().push(format!("reveal {target}"));
        Ok(())
    }
}

#[cfg(windows)]
const ABS: &str = "C:\\mods\\a.pack";
#[cfg(not(windows))]
const ABS: &str = "/mods/a.pack";

#[test]
fn refused_requests_never_reach_the_platform() {
    let platform = Recorder::default();
    for request in [
        args(ShellOpenKind::Url, "file:///c:/x"),
        args(ShellOpenKind::Url, "javascript:alert(1)"),
        args(ShellOpenKind::Url, "steam://run/1142710"),
        args(ShellOpenKind::Url, "steam://openurl/file:///x"),
        args(ShellOpenKind::Url, ""),
        args(ShellOpenKind::Path, "rel/x.pack"),
        args(ShellOpenKind::Reveal, "rel/x.pack"),
        args(ShellOpenKind::Path, ""),
    ] {
        let result = dispatch(&platform, &request);
        assert!(!result.ok, "{request:?}");
        assert!(result.error.is_some_and(|e| e.starts_with("Refused to open")));
    }
    assert!(platform.calls.borrow().is_empty());
}

#[test]
fn accepted_requests_reach_the_platform_by_kind() {
    let platform = Recorder::default();
    assert_eq!(dispatch(&platform, &args(ShellOpenKind::Url, "https://a.b")), ShellOpenResult { ok: true, error: None });
    assert!(dispatch(&platform, &args(ShellOpenKind::Path, ABS)).ok);
    assert!(dispatch(&platform, &args(ShellOpenKind::Reveal, ABS)).ok);
    assert_eq!(*platform.calls.borrow(), vec!["url https://a.b".to_owned(), format!("path {ABS}"), format!("reveal {ABS}")]);
}

#[test]
fn a_platform_failure_is_a_result_with_its_text() {
    let platform = Recorder { fail: true, ..Default::default() };
    assert_eq!(dispatch(&platform, &args(ShellOpenKind::Path, ABS)).error.as_deref(), Some("Failed to open path"));
    assert_eq!(dispatch(&platform, &args(ShellOpenKind::Url, "http://a.b")).error.as_deref(), Some("Failed to open: http://a.b"));
}

#[test]
fn the_result_serialises_without_a_missing_error() {
    assert_eq!(serde_json::to_string(&ShellOpenResult::ok()).unwrap(), r#"{"ok":true}"#);
    assert_eq!(serde_json::to_string(&ShellOpenResult::fail("x")).unwrap(), r#"{"ok":false,"error":"x"}"#);
    let parsed: ShellOpenArgs = serde_json::from_str(r#"{"kind":"reveal","target":"/a"}"#).unwrap();
    assert_eq!(parsed.kind, ShellOpenKind::Reveal);
    assert!(serde_json::from_str::<ShellOpenArgs>(r#"{"kind":"run","target":"/a"}"#).is_err());
}

// ---- file URI and argv -----------------------------------------------------------------------------------------

#[test]
fn file_uris_are_percent_encoded() {
    assert_eq!(file_uri("/home/a/b c/d.pack"), "file:///home/a/b%20c/d.pack");
    assert_eq!(file_uri("/a/it's#1%.pack"), "file:///a/it%27s%231%25.pack");
    assert_eq!(file_uri("/a/ü.pack"), "file:///a/%C3%BC.pack");
    assert_eq!(file_uri("C:\\mods\\a b.pack"), "file:///C%3A/mods/a%20b.pack");
    assert_eq!(file_uri("/a-b_c.d~e"), "file:///a-b_c.d~e");
}

#[test]
fn xdg_open_argv_is_the_target() {
    assert_eq!(xdg_open_argv("https://a.b"), Argv { program: "xdg-open", args: vec!["https://a.b".to_owned()] });
}

#[test]
fn gdbus_argv_is_the_documented_call() {
    let argv = gdbus_show_items_argv("/home/a/my file.pack");
    assert_eq!(argv.program, "gdbus");
    assert_eq!(
        argv.args,
        [
            "call",
            "--session",
            "--dest",
            "org.freedesktop.FileManager1",
            "--object-path",
            "/org/freedesktop/FileManager1",
            "--method",
            "org.freedesktop.FileManager1.ShowItems",
            "['file:///home/a/my%20file.pack']",
            "",
        ]
    );
}

// ---- Unix fallback order (fake processes) ----------------------------------------------------------------------

struct FakeProc {
    log: RefCell<Vec<String>>,
    /// `Err` is a missing `gdbus` (spawn failure); `Ok(false)` a non-zero exit or timeout.
    gdbus: io::Result<bool>,
    xdg_spawn_fails: bool,
    waited: RefCell<Vec<Duration>>,
}

impl FakeProc {
    fn new(gdbus: io::Result<bool>) -> Self {
        Self { log: RefCell::new(Vec::new()), gdbus, xdg_spawn_fails: false, waited: RefCell::new(Vec::new()) }
    }
}

impl Proc for FakeProc {
    fn spawn_detached(&self, argv: &Argv) -> io::Result<()> {
        self.log.borrow_mut().push(format!("spawn {} {}", argv.program, argv.args.join(" ")));
        if self.xdg_spawn_fails { Err(io::ErrorKind::NotFound.into()) } else { Ok(()) }
    }
    fn run_waiting(&self, argv: &Argv, limit: Duration) -> io::Result<bool> {
        self.log.borrow_mut().push(format!("run {}", argv.program));
        self.waited.borrow_mut().push(limit);
        match &self.gdbus {
            Ok(value) => Ok(*value),
            Err(error) => Err(io::Error::from(error.kind())),
        }
    }
}

#[test]
fn reveal_uses_gdbus_first_and_stops_on_success() {
    let proc = FakeProc::new(Ok(true));
    assert!(reveal_unix(&proc, "/home/a/x.pack").is_ok());
    assert_eq!(*proc.log.borrow(), vec!["run gdbus".to_owned()]);
    assert_eq!(*proc.waited.borrow(), vec![Duration::from_secs(2)]);
}

#[test]
fn reveal_falls_back_to_xdg_open_of_the_parent_when_gdbus_fails_or_is_missing() {
    for gdbus in [Ok(false), Err(io::Error::from(io::ErrorKind::NotFound))] {
        let proc = FakeProc::new(gdbus);
        assert!(reveal_unix(&proc, "/home/a/x.pack").is_ok());
        assert_eq!(*proc.log.borrow(), vec!["run gdbus".to_owned(), "spawn xdg-open /home/a".to_owned()]);
    }
}

#[test]
fn reveal_fails_when_both_gdbus_and_xdg_open_fail() {
    let mut proc = FakeProc::new(Ok(false));
    proc.xdg_spawn_fails = true;
    assert_eq!(reveal_unix(&proc, "/home/a/x.pack").unwrap_err(), "Failed to reveal path");
}

#[test]
fn xdg_open_spawn_failure_is_reported_and_success_does_not_wait() {
    let mut proc = FakeProc::new(Ok(true));
    assert!(open_with_xdg(&proc, "/a/b.pack", "Failed to open path").is_ok());
    assert_eq!(*proc.log.borrow(), vec!["spawn xdg-open /a/b.pack".to_owned()]);
    assert!(proc.waited.borrow().is_empty());
    proc.xdg_spawn_fails = true;
    assert_eq!(open_with_xdg(&proc, "https://a.b", "Failed to open: https://a.b").unwrap_err(), "Failed to open: https://a.b");
}

// ---- Windows decision logic (fake API) -------------------------------------------------------------------------

struct FakeWin {
    log: RefCell<Vec<String>>,
    execute: RefCell<Vec<ExecuteOutcome>>,
    dialog: bool,
    select: bool,
}

impl FakeWin {
    fn new(execute: &[ExecuteOutcome], dialog: bool, select: bool) -> Self {
        Self { log: RefCell::new(Vec::new()), execute: RefCell::new(execute.iter().rev().copied().collect()), dialog, select }
    }
}

impl WinApi for FakeWin {
    fn execute_open(&self, target: &str) -> ExecuteOutcome {
        self.log.borrow_mut().push(format!("execute {target}"));
        self.execute.borrow_mut().pop().unwrap_or(ExecuteOutcome::Failed)
    }
    fn open_with_dialog(&self, path: &str) -> bool {
        self.log.borrow_mut().push(format!("dialog {path}"));
        self.dialog
    }
    fn select_in_folder(&self, path: &str) -> bool {
        self.log.borrow_mut().push(format!("select {path}"));
        self.select
    }
}

#[test]
fn windows_path_open_order() {
    let api = FakeWin::new(&[ExecuteOutcome::Opened], false, false);
    assert!(open_path_windows(&api, "C:\\a.pack").is_ok());
    assert_eq!(*api.log.borrow(), vec!["execute C:\\a.pack".to_owned()]);

    // no association: the Open with dialog
    let api = FakeWin::new(&[ExecuteOutcome::NoAssociation], true, false);
    assert!(open_path_windows(&api, "C:\\a.pack").is_ok());
    assert_eq!(*api.log.borrow(), vec!["execute C:\\a.pack".to_owned(), "dialog C:\\a.pack".to_owned()]);

    // the dialog failing, or any other failure, is `Failed to open path` (and a plain failure skips the dialog)
    let api = FakeWin::new(&[ExecuteOutcome::NoAssociation], false, false);
    assert_eq!(open_path_windows(&api, "C:\\a.pack").unwrap_err(), "Failed to open path");
    let api = FakeWin::new(&[ExecuteOutcome::Failed], true, false);
    assert_eq!(open_path_windows(&api, "C:\\a.pack").unwrap_err(), "Failed to open path");
    assert_eq!(api.log.borrow().len(), 1);
}

#[test]
fn windows_url_open_has_no_dialog_fallback() {
    let api = FakeWin::new(&[ExecuteOutcome::NoAssociation], true, false);
    assert_eq!(open_url_windows(&api, "https://a.b").unwrap_err(), "Failed to open: https://a.b");
    assert_eq!(*api.log.borrow(), vec!["execute https://a.b".to_owned()]);
    let api = FakeWin::new(&[ExecuteOutcome::Opened], false, false);
    assert!(open_url_windows(&api, "https://a.b").is_ok());
}

#[test]
fn windows_reveal_selects_then_opens_the_parent() {
    let api = FakeWin::new(&[], false, true);
    assert!(reveal_windows(&api, "C:\\mods\\a.pack").is_ok());
    assert_eq!(*api.log.borrow(), vec!["select C:\\mods\\a.pack".to_owned()]);

    let api = FakeWin::new(&[ExecuteOutcome::Opened], false, false);
    assert!(reveal_windows(&api, "C:\\mods\\a.pack").is_ok());
    assert_eq!(*api.log.borrow(), vec!["select C:\\mods\\a.pack".to_owned(), "execute C:\\mods".to_owned()]);

    let api = FakeWin::new(&[ExecuteOutcome::Failed], false, false);
    assert_eq!(reveal_windows(&api, "C:\\mods\\a.pack").unwrap_err(), "Failed to reveal path");
}

/// Real processes: `xdg-open` that fails at once or is missing is an error, one that keeps running is not waited for.
#[cfg(unix)]
#[test]
fn an_opener_that_fails_at_once_is_reported_and_a_running_one_is_not_waited_for() {
    let run = |program: &'static str, args: &[&str]| {
        let args = args.iter().map(|arg| (*arg).to_owned()).collect();
        super::unix_processes().spawn_detached(&Argv { program, args })
    };
    assert!(run("false", &[]).is_err());
    assert!(run("whmm-no-such-program", &[]).is_err());
    assert!(run("true", &[]).is_ok());
    let started = std::time::Instant::now();
    assert!(run("sleep", &["3"]).is_ok());
    assert!(started.elapsed() < std::time::Duration::from_secs(2), "{:?}", started.elapsed());
}
