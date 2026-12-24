//! `whmm-cli mcp` over its pipes, without the app. Ports `test/mcp/server.node.test.ts` and adds hostile input.
//!
//! On Windows the control pipe of the app is named after the user, so no test there calls an app tool.
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use whmm_core::json::Json;
use whmm_core::pack::PackGame;
use whmm_core::pack_write::{write_raw_pack, PackWriteEntry, PackWriteMetadata};

const WAIT: Duration = Duration::from_secs(30);

/// A folder with `allowed` (the root of most sessions) and `outside`.
struct Workspace(PathBuf);

impl Workspace {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("whmm-mcp-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for folder in ["allowed", "outside", "home", "run"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        Self(root.canonicalize().unwrap())
    }
    fn path(&self, relative: &str) -> String {
        let mut path = self.0.clone();
        path.extend(relative.split('/'));
        let path = path.to_string_lossy().into_owned();
        path.strip_prefix(r"\\?\")
            .map(str::to_string)
            .unwrap_or(path)
    }
    fn pack(&self, relative: &str, files: &[(&str, &[u8])]) -> String {
        let path = self.path(relative);
        let entries: Vec<PackWriteEntry> = files
            .iter()
            .map(|(name, bytes)| PackWriteEntry::buffer(*name, bytes.to_vec(), false))
            .collect();
        let metadata = PackWriteMetadata {
            game: PackGame::Wh3,
            byte_mask: 3,
            ref_file_count: 0,
            header_buffer: [0xff, 0xff, 0xff, 0x7f],
            dependencies: Vec::new(),
            dependency_bytes: None,
            trailing_bytes: None,
            pack_type: None,
        };
        write_raw_pack(&path, &entries, &metadata).unwrap();
        path
    }
    /// A program with an environment that reaches nothing of the user's.
    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_whmm-cli"));
        for name in [
            "HOME",
            "APPDATA",
            "LOCALAPPDATA",
            "USERPROFILE",
            "XDG_CONFIG_HOME",
            "XDG_CACHE_HOME",
        ] {
            command.env(name, self.0.join("home"));
        }
        command.env("XDG_RUNTIME_DIR", self.0.join("run"));
        for name in ["WSL_DISTRO_NAME", "WSL_INTEROP", "WHMM_APP_PATH"] {
            command.env_remove(name);
        }
        command.current_dir(&self.0);
        command
    }
    fn server(&self, extra: &[&str]) -> Server {
        let allowed = self.path("allowed");
        let mut args = vec!["--read-root", &allowed, "--write-root", &allowed];
        args.extend(extra);
        Server::start(self.command().arg("mcp").args(args))
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Server {
    child: Child,
    input: Option<ChildStdin>,
    output: mpsc::Receiver<String>,
    errors: std::thread::JoinHandle<String>,
    /// Messages read while another was waited for.
    kept: VecDeque<Json>,
    next: u32,
}

impl Server {
    fn start(command: &mut Command) -> Self {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        let (lines, output) = mpsc::channel();
        std::thread::spawn(move || {
            for line in stdout.lines() {
                let Ok(line) = line else { break };
                if lines.send(line).is_err() {
                    break;
                }
            }
        });
        let mut stderr = child.stderr.take().unwrap();
        let errors = std::thread::spawn(move || {
            let mut text = String::new();
            let _ = stderr.read_to_string(&mut text);
            text
        });
        Self {
            input: child.stdin.take(),
            child,
            output,
            errors,
            kept: VecDeque::new(),
            next: 100,
        }
    }

    fn send(&mut self, line: &str) {
        let input = self.input.as_mut().unwrap();
        input.write_all(line.as_bytes()).unwrap();
        input.write_all(b"\n").unwrap();
        input.flush().unwrap();
    }

    /// The next message; every line of stdout has to be one.
    fn read(&mut self, wait: Duration) -> Option<Json> {
        let line = self.output.recv_timeout(wait).ok()?;
        let message = Json::parse(&line).unwrap_or_else(|_| panic!("not JSON: {line}"));
        assert_eq!(text(&message, "jsonrpc"), "2.0", "{line}");
        Some(message)
    }

    /// The answer to a request.
    fn answer(&mut self, id: u32) -> Json {
        let wanted = |message: &Json| message.get("id") == Some(&Json::Num(id.into()));
        if let Some(at) = self.kept.iter().position(wanted) {
            return self.kept.remove(at).unwrap();
        }
        let end = Instant::now() + WAIT;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            let message = self
                .read(left)
                .unwrap_or_else(|| panic!("no answer to {id}"));
            if wanted(&message) {
                return message;
            }
            self.kept.push_back(message);
        }
    }

    fn start_request(&mut self, method: &str, params: &str) -> u32 {
        self.next += 1;
        let id = self.next;
        self.send(&format!(
            r#"{{"jsonrpc":"2.0","id":{id},"method":"{method}","params":{params}}}"#
        ));
        id
    }

    fn request(&mut self, method: &str, params: &str) -> Json {
        let id = self.start_request(method, params);
        self.answer(id)
    }

    /// The result of a tool call.
    fn call(&mut self, name: &str, arguments: &str) -> Json {
        let params = format!(r#"{{"name":"{name}","arguments":{arguments}}}"#);
        let answer = self.request("tools/call", &params);
        answer
            .get("result")
            .unwrap_or_else(|| panic!("{answer:?}"))
            .clone()
    }

    /// Closes the input: the server has to end by itself. Its standard error.
    fn close(mut self) -> String {
        drop(self.input.take());
        self.wait()
    }

    fn wait(mut self) -> String {
        let end = Instant::now() + Duration::from_secs(15);
        while self.child.try_wait().unwrap().is_none() {
            if Instant::now() > end {
                let _ = self.child.kill();
                panic!("the server did not end");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let status = self.child.wait().unwrap();
        let errors = self.errors.join().unwrap();
        assert_eq!(status.code(), Some(0), "{errors}");
        errors
    }
}

fn at<'a>(value: &'a Json, path: &str) -> &'a Json {
    path.split('.').fold(value, |value, key| {
        let found = match (value, key.parse::<usize>()) {
            (Json::Arr(items), Ok(index)) => items.get(index),
            _ => value.get(key),
        };
        found.unwrap_or(&Json::Null)
    })
}

fn text<'a>(value: &'a Json, path: &str) -> &'a str {
    at(value, path).as_str().unwrap_or("")
}

fn number(value: &Json, path: &str) -> f64 {
    match at(value, path) {
        Json::Num(number) => *number,
        _ => f64::NAN,
    }
}

fn flag(value: &Json, path: &str) -> bool {
    at(value, path) == &Json::Bool(true)
}

/// A path as a JSON string.
fn quoted(path: &str) -> String {
    Json::Str(path.to_string()).to_json_string()
}

fn tool_names(server: &mut Server) -> Vec<String> {
    let listed = server.request("tools/list", "{}");
    let Json::Arr(tools) = at(&listed, "result.tools") else {
        panic!("{listed:?}")
    };
    tools
        .iter()
        .map(|tool| text(tool, "name").to_string())
        .collect()
}

#[test]
fn the_game_tools_are_there_only_when_allowed() {
    let workspace = Workspace::new("tools");
    let mut server = workspace.server(&[]);
    let names = tool_names(&mut server);
    assert_eq!(names.len(), 28);
    assert!(!names
        .iter()
        .any(|name| name == "game_stop" || name == "mods_set"));
    let answer = server.request("tools/call", r#"{"name":"game_stop","arguments":{}}"#);
    assert_eq!(number(&answer, "error.code"), -32602.0);
    assert_eq!(text(&answer, "error.message"), "Tool game_stop not found");
    server.close();

    let mut server = workspace.server(&["--allow-game-control"]);
    let names = tool_names(&mut server);
    assert_eq!(names.len(), 31);
    assert!(names.iter().any(|name| name == "game_launch"));
    server.close();
}

#[test]
fn requests_need_no_initialize_and_refused_messages_leave_the_server_running() {
    let workspace = Workspace::new("hostile");
    let mut server = workspace.server(&[]);
    // Before initialize, as the Node server does.
    assert_eq!(tool_names(&mut server).len(), 28);
    for line in [
        "this is not json",
        "[]",
        "5",
        r#"{"id":1,"method":"ping"}"#,
        &"[".repeat(100_000),
    ] {
        server.send(line);
    }
    let answer = server.request("no/such", "{}");
    assert_eq!(number(&answer, "error.code"), -32601.0);
    let answer = server.request("tools/call", r#"{"name":5}"#);
    assert_eq!(number(&answer, "error.code"), -32602.0);
    assert!(text(&answer, "error.message").starts_with("Invalid tools/call request: ["));
    let answer = server.request("initialize", "{}");
    assert_eq!(number(&answer, "error.code"), -32603.0);
    // A line over the limit is refused and skipped.
    server.send(&"x".repeat(11 * 1024 * 1024));
    let refused = server.read(WAIT).unwrap();
    assert_eq!(number(&refused, "error.code"), -32600.0);
    assert!(text(&refused, "error.message").contains("longer than 10485760 bytes"));
    server.request("ping", "{}");
    let errors = server.close();
    assert!(errors.contains("MCP transport: "), "{errors}");
}

#[test]
fn many_calls_at_once_are_all_answered() {
    let workspace = Workspace::new("burst");
    let pack = workspace.pack("allowed/a.pack", &[("one.txt", b"one")]);
    let mut server = workspace.server(&[]);
    // More than may wait at once.
    let params = format!(
        r#"{{"name":"pack_info","arguments":{{"packPath":{}}}}}"#,
        quoted(&pack)
    );
    let ids: Vec<u32> = (0..600)
        .map(|_| server.start_request("tools/call", &params))
        .collect();
    for id in ids {
        let answer = server.answer(id);
        assert_eq!(
            number(&answer, "result.structuredContent.data.fileCount"),
            1.0
        );
    }
    server.close();
}

#[test]
fn pack_indexes_are_reused_and_no_cache_keeps_nothing() {
    let workspace = Workspace::new("cache");
    let pack = workspace.pack("allowed/index.pack", &[("one.txt", b"one")]);
    let arguments = format!(r#"{{"packPath":{}}}"#, quoted(&pack));
    let stats = |errors: &str| -> Vec<Json> {
        errors
            .lines()
            .filter_map(|line| line.strip_prefix("[cache-stats] "))
            .map(|line| Json::parse(line).unwrap())
            .collect()
    };

    let mut server = workspace.server(&["--cache-stats"]);
    for _ in 0..2 {
        assert!(!flag(&server.call("pack_info", &arguments), "isError"));
    }
    let seen = stats(&server.close());
    assert_eq!(seen.len(), 2);
    assert_eq!(number(&seen[0], "hits.packIndexes"), 0.0);
    assert_eq!(number(&seen[1], "hits.packIndexes"), 1.0);

    let mut server = workspace.server(&["--cache-stats", "--no-cache"]);
    assert!(!flag(&server.call("pack_info", &arguments), "isError"));
    let seen = stats(&server.close());
    assert_eq!(at(&seen[0], "enabled"), &Json::Bool(false));
}

#[test]
fn progress_is_sent_for_a_token_and_never_goes_back() {
    let workspace = Workspace::new("progress");
    let before = workspace.pack("allowed/before.pack", &[("one.txt", b"before")]);
    let after = workspace.pack("allowed/after.pack", &[("one.txt", b"after")]);
    let mut server = workspace.server(&[]);
    let id = server.start_request(
        "tools/call",
        &format!(
            r#"{{"name":"pack_diff","arguments":{{"beforePath":{},"afterPath":{}}},"_meta":{{"progressToken":"p"}}}}"#,
            quoted(&before),
            quoted(&after)
        ),
    );
    let mut seen = Vec::new();
    loop {
        let message = server.read(WAIT).unwrap();
        if message.get("id") == Some(&Json::Num(id.into())) {
            break;
        }
        assert_eq!(text(&message, "method"), "notifications/progress");
        assert_eq!(text(&message, "params.progressToken"), "p");
        assert!(number(&message, "params.progress") <= number(&message, "params.total"));
        seen.push(number(&message, "params.progress") as u64);
    }
    assert!(!seen.is_empty());
    assert!(seen.is_sorted(), "{seen:?}");
    // None after the answer.
    server.request("ping", "{}");
    assert!(server.kept.is_empty());
    server.close();
}

#[test]
fn packs_are_extracted_written_and_compared_like_the_command_line_does() {
    let workspace = Workspace::new("write");
    let source = workspace.pack(
        "allowed/source.pack",
        &[
            ("script\\example.lua", b"return 1"),
            ("ui\\icon.dds", &[0, 255]),
        ],
    );
    let extracted = workspace.path("allowed/extracted");
    let mut server = workspace.server(&[]);
    let result = server.call(
        "pack_extract",
        &format!(
            r#"{{"packPaths":[{}],"folders":["script"],"outputPath":{}}}"#,
            quoted(&source),
            quoted(&extracted)
        ),
    );
    assert_eq!(
        number(&result, "structuredContent.data.extractedFiles"),
        1.0,
        "{result:?}"
    );
    assert_eq!(
        std::fs::read(Path::new(&extracted).join("script").join("example.lua")).unwrap(),
        b"return 1"
    );
    assert!(!Path::new(&extracted).join("ui").exists());
    let denied = server.call(
        "pack_extract",
        &format!(
            r#"{{"packPaths":[{}],"outputPath":{}}}"#,
            quoted(&source),
            quoted(&workspace.path("outside/denied"))
        ),
    );
    assert_eq!(text(&denied, "structuredContent.error.code"), "IO_ACCESS");

    let created = workspace.path("allowed/created.pack");
    let result = server.call(
        "pack_create",
        &format!(
            r#"{{"outputPath":{},"files":[{{"path":"texts\\seed.txt","text":"seed"}}]}}"#,
            quoted(&created)
        ),
    );
    assert_eq!(
        number(&result, "structuredContent.data.fileCount"),
        1.0,
        "{result:?}"
    );
    let written = workspace.path("allowed/written.pack");
    let result = server.call(
        "pack_write_files",
        &format!(
            r#"{{"packPath":{},"outputPath":{},"files":[{{"op":"add","path":"texts\\added.txt","text":"added"}}]}}"#,
            quoted(&created),
            quoted(&written)
        ),
    );
    assert_eq!(
        number(&result, "structuredContent.data.added"),
        1.0,
        "{result:?}"
    );
    let info = server.call(
        "pack_info",
        &format!(r#"{{"packPath":{}}}"#, quoted(&written)),
    );
    assert_eq!(number(&info, "structuredContent.data.fileCount"), 2.0);
    server.close();

    let cli = workspace
        .command()
        .args(["pack", "info", &written, "--format", "json"])
        .output()
        .unwrap();
    let stdout = String::from_utf8(cli.stdout).unwrap();
    assert_eq!(stdout.trim_end(), text(&info, "content.0.text"));
}

#[test]
fn roots_hold_writes_need_a_write_root_and_arguments_are_checked() {
    let workspace = Workspace::new("roots");
    let outside = workspace.pack("outside/outside.pack", &[("x.txt", b"x")]);
    let allowed = workspace.path("allowed");
    let mut server = Server::start(workspace.command().args(["mcp", "--read-root", &allowed]));
    for path in [
        outside.clone(),
        format!("{allowed}/../outside/outside.pack"),
    ] {
        let result = server.call("pack_info", &format!(r#"{{"packPath":{}}}"#, quoted(&path)));
        assert_eq!(
            text(&result, "structuredContent.error.code"),
            "IO_ACCESS",
            "{result:?}"
        );
    }
    let output = workspace.path("allowed/denied.pack");
    let result = server.call(
        "pack_create",
        &format!(r#"{{"outputPath":{}}}"#, quoted(&output)),
    );
    assert_eq!(text(&result, "structuredContent.error.code"), "IO_ACCESS");
    assert!(!Path::new(&output).exists());
    let result = server.call(
        "pack_info",
        &format!(r#"{{"packPath":{},"extra":true}}"#, quoted(&outside)),
    );
    assert!(flag(&result, "isError"));
    assert_eq!(
        text(&result, "content.0.text"),
        "Input validation error: Invalid arguments for tool pack_info: Unrecognized key: \"extra\""
    );
    server.close();
}

#[test]
fn a_report_in_a_write_root_outside_the_read_roots_is_written() {
    let workspace = Workspace::new("report");
    let source = workspace.pack("allowed/a.pack", &[("one.txt", b"one")]);
    let (allowed, outside) = (workspace.path("allowed"), workspace.path("outside"));
    let mut server = Server::start(workspace.command().args([
        "mcp",
        "--read-root",
        &allowed,
        "--write-root",
        &outside,
    ]));
    let report = workspace.path("outside/clone.json");
    let result = server.call(
        "pack_clone",
        &format!(
            r#"{{"packPath":{},"outputPath":{},"reportPath":{}}}"#,
            quoted(&source),
            quoted(&workspace.path("outside/clone.pack")),
            quoted(&report)
        ),
    );
    assert!(!flag(&result, "isError"), "{result:?}");
    assert!(Path::new(&report).exists());
    server.close();
}

#[test]
fn results_stay_within_the_limit() {
    let workspace = Workspace::new("limit");
    let names: Vec<String> = (0..30)
        .map(|i| {
            format!(
                "quoted\\file\"{i}\\emoji\u{1f600}\\{}.txt",
                "back\\slash".repeat(4)
            )
        })
        .collect();
    let files: Vec<(&str, &[u8])> = names
        .iter()
        .map(|name| (name.as_str(), &b"value"[..]))
        .collect();
    let pack = workspace.pack("allowed/large.pack", &files);
    let mut server = workspace.server(&["--max-response-bytes", "1024"]);
    // The size of the result as it went out.
    let size = |result: &Json| result.to_json_string().len();
    let report = workspace.path("allowed/list.json");
    let summary = server.call(
        "pack_list_files",
        &format!(
            r#"{{"packPath":{},"reportPath":{}}}"#,
            quoted(&pack),
            quoted(&report)
        ),
    );
    assert!(!flag(&summary, "isError"), "{summary:?}");
    assert!(size(&summary) <= 1024);
    assert!(flag(&summary, "structuredContent.data.resultOmitted"));
    assert_eq!(text(&summary, "structuredContent.data.reportPath"), report);
    let full = Json::parse(&std::fs::read_to_string(&report).unwrap()).unwrap();
    assert!(matches!(at(&full, "items"), Json::Arr(items) if items.len() == 30));

    let error = server.call(
        "pack_list_files",
        &format!(r#"{{"packPath":{}}}"#, quoted(&pack)),
    );
    assert!(flag(&error, "isError") && size(&error) <= 1024);
    assert_eq!(text(&error, "structuredContent.error.code"), "VALIDATION");

    let mut deep = workspace.path("allowed");
    for i in 0..12 {
        deep = format!(
            "{deep}{}segment-{i}-{}",
            std::path::MAIN_SEPARATOR,
            "x".repeat(88)
        );
    }
    // Long paths need the verbatim form on Windows.
    let verbatim = if cfg!(windows) {
        format!(r"\\?\{deep}")
    } else {
        deep.clone()
    };
    std::fs::create_dir_all(&verbatim).unwrap();
    let output = format!("{deep}{}completed.pack", std::path::MAIN_SEPARATOR);
    let result = server.call(
        "pack_create",
        &format!(r#"{{"outputPath":{}}}"#, quoted(&output)),
    );
    assert!(
        flag(&result, "isError") && size(&result) <= 1024,
        "{result:?}"
    );
    assert!(
        flag(&result, "structuredContent.error.details.completed"),
        "{result:?}"
    );
    assert!(flag(&result, "structuredContent.error.details.pathOmitted"));
    server.close();
}

#[test]
fn a_cancelled_queued_call_writes_nothing_and_gets_no_answer() {
    let workspace = Workspace::new("cancel");
    let names: Vec<String> = (0..2500).map(|i| format!("texts\\entry-{i}.txt")).collect();
    let files: Vec<(&str, &[u8])> = names
        .iter()
        .map(|name| (name.as_str(), &b"payload"[..]))
        .collect();
    let pack = workspace.pack("allowed/scan.pack", &files);
    let (output, report) = (
        workspace.path("allowed/out.pack"),
        workspace.path("allowed/out.json"),
    );
    let mut server = workspace.server(&[]);
    let scan = server.start_request(
        "tools/call",
        &format!(
            r#"{{"name":"pack_search","arguments":{{"packPath":{},"query":"not-present"}}}}"#,
            quoted(&pack)
        ),
    );
    let queued = server.start_request(
        "tools/call",
        &format!(
            r#"{{"name":"pack_create","arguments":{{"outputPath":{},"reportPath":{}}}}}"#,
            quoted(&output),
            quoted(&report)
        ),
    );
    server.send(&format!(
        r#"{{"jsonrpc":"2.0","method":"notifications/cancelled","params":{{"requestId":{queued}}}}}"#
    ));
    server.answer(scan);
    // The queue is in order: once a later call is answered, the cancelled one is over.
    server.call("pack_info", &format!(r#"{{"packPath":{}}}"#, quoted(&pack)));
    assert!(server
        .kept
        .iter()
        .all(|m| m.get("id") != Some(&Json::Num(queued.into()))));
    assert!(!Path::new(&output).exists() && !Path::new(&report).exists());
    server.close();
}

#[test]
fn start_errors_go_to_standard_error_with_their_exit_codes() {
    let workspace = Workspace::new("start");
    let run = |args: &[&str]| {
        let output = workspace
            .command()
            .arg("mcp")
            .args(args)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        (
            output.status.code().unwrap(),
            String::from_utf8(output.stdout).unwrap(),
            String::from_utf8(output.stderr).unwrap(),
        )
    };
    let (code, stdout, stderr) = run(&["--help"]);
    assert!(code == 0 && stdout.contains("whmm-cli mcp --read-root") && stderr.is_empty());
    let (code, stdout, stderr) = run(&[]);
    assert_eq!((code, stdout.as_str()), (2, ""));
    assert_eq!(
        stderr,
        "INVALID_ARGUMENT: At least one --read-root is required\n"
    );
    let (code, stdout, _) = run(&["--read-root", &workspace.path("nowhere")]);
    assert_eq!((code, stdout.as_str()), (3, ""));
    let (code, _, _) = run(&[
        "--read-root",
        &workspace.path("allowed"),
        "--max-response-bytes",
        "1023",
    ]);
    assert_eq!(code, 2);
}

/// The app tools run here only on Linux, where the environment of the test keeps the app's socket away.
#[cfg(unix)]
mod app {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;

    /// A program that does nothing and leaves a mark.
    fn fake_app(path: &str, mark: &str) {
        std::fs::write(path, format!("#!/bin/sh\n: > '{mark}'\n")).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn the_app_path_of_a_request_must_be_under_a_read_root() {
        let workspace = Workspace::new("app-path");
        let (program, mark) = (
            workspace.path("outside/app.sh"),
            workspace.path("outside/ran"),
        );
        fake_app(&program, &mark);
        let link = workspace.path("allowed/link.sh");
        std::os::unix::fs::symlink(&program, &link).unwrap();
        let mut server = workspace.server(&[]);
        for path in [&program, &link] {
            let result = server.call(
                "mods_list",
                &format!(r#"{{"appPath":{},"startTimeoutSeconds":1}}"#, quoted(path)),
            );
            assert_eq!(
                text(&result, "structuredContent.error.code"),
                "IO_ACCESS",
                "{result:?}"
            );
            assert_eq!(
                text(&result, "structuredContent.error.message"),
                "Read path is outside the allowed filesystem roots"
            );
        }
        server.close();
        assert!(!Path::new(&mark).exists());
    }

    #[test]
    fn the_end_of_the_input_and_signals_end_a_waiting_launch() {
        for signal in [None, Some("TERM"), Some("INT")] {
            let workspace = Workspace::new(&format!("launch-{}", signal.unwrap_or("eof")));
            let (program, mark) = (
                workspace.path("allowed/app.sh"),
                workspace.path("allowed/ran"),
            );
            fake_app(&program, &mark);
            let mut server = workspace.server(&["--allow-game-control"]);
            server.start_request(
                "tools/call",
                &format!(
                    r#"{{"name":"game_launch","arguments":{{"appPath":{},"startTimeoutSeconds":600}}}}"#,
                    quoted(&program)
                ),
            );
            let end = Instant::now() + WAIT;
            while !Path::new(&mark).exists() {
                assert!(Instant::now() < end, "the app was not started");
                std::thread::sleep(Duration::from_millis(20));
            }
            let started = Instant::now();
            match signal {
                None => {
                    server.close();
                }
                Some(signal) => {
                    let status = Command::new("kill")
                        .args([format!("-{signal}"), server.child.id().to_string()])
                        .status()
                        .unwrap();
                    assert!(status.success());
                    server.wait();
                }
            }
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "{:?}",
                started.elapsed()
            );
        }
    }
}
