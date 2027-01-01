//! The helper protocol with a fake helper and a manual clock: no process is started and no real time passes.
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use whmm_core::json::Json;

use super::files::{to_wine_path, utf16_units};
use super::host::{HelperProcess, LaunchHost, SpawnRequest};
use super::invocation::{resolve_launch_invocation, InvocationInput};
use super::status::HelperStatus;
use super::launch::{launch_helper, launch_plan, HelperLaunch, LaunchOutcome, LaunchPlanInput, LaunchResult};
use super::{write_launch_files, Invocation, LaunchFiles, Launcher, Platform, Timings, WriteFilesInput};
use crate::jsonparse::parse_json_without_duplicate_keys;
use crate::payloads::{PreparedBlock, PreparedPackage};
use crate::plan::NativePatchLaunchPlan;

/// What the fake helper does: called after every clock advance with the run it plays and the time since its spawn.
type Behaviour = Box<dyn Fn(&Spawned, u64, usize)>;

#[derive(Clone)]
struct Spawned {
    files: LaunchFiles,
    run_id: String,
}

struct FakeProcess {
    now: Rc<Cell<u64>>,
    exit_at: Option<(u64, String)>,
}

impl HelperProcess for FakeProcess {
    fn exit_text(&mut self) -> Option<String> {
        self.exit_at.as_ref().filter(|(at, _)| self.now.get() >= *at).map(|(_, text)| text.clone())
    }
}

struct FakeHost {
    now: Rc<Cell<u64>>,
    spawned: RefCell<Vec<(Spawned, u64)>>,
    behaviour: Behaviour,
    exit_after: Option<(u64, String)>,
    finder: Vec<(&'static str, &'static str)>,
    probe: bool,
    run_ids: RefCell<VecDeque<String>>,
    commands: RefCell<Vec<(String, Vec<String>)>>,
}

impl FakeHost {
    fn new(behaviour: Behaviour) -> Self {
        Self {
            now: Rc::new(Cell::new(0)),
            spawned: RefCell::new(Vec::new()),
            behaviour,
            exit_after: None,
            finder: Vec::new(),
            probe: false,
            run_ids: RefCell::new(VecDeque::new()),
            commands: RefCell::new(Vec::new()),
        }
    }

    fn act(&self) {
        let spawned = self.spawned.borrow().last().cloned();
        if let Some((spawned, at)) = spawned {
            let attempt = self.spawned.borrow().len() - 1;
            (self.behaviour)(&spawned, self.now.get() - at, attempt);
        }
    }
}

impl LaunchHost for FakeHost {
    fn now_ms(&self) -> u64 {
        self.now.get()
    }
    fn sleep_ms(&self, ms: u64) {
        self.now.set(self.now.get() + ms);
        self.act();
    }
    fn find_executable(&self, command: &str) -> Option<String> {
        self.finder.iter().find(|(name, _)| *name == command).map(|(_, path)| path.to_string())
    }
    fn probe_flatpak(&self, _flatpak: &str) -> bool {
        self.probe
    }
    fn spawn(&self, request: &SpawnRequest) -> Result<Box<dyn HelperProcess>, String> {
        self.commands.borrow_mut().push((request.command.to_string(), request.args.to_vec()));
        self.spawned.borrow_mut().push((Spawned { files: request.files.clone(), run_id: request.run_id.to_string() }, self.now.get()));
        self.act();
        Ok(Box::new(FakeProcess { now: Rc::clone(&self.now), exit_at: self.exit_after.as_ref().map(|(after, text)| (self.now.get() + after, text.clone())) }))
    }
    fn new_run_id(&self) -> String {
        self.run_ids.borrow_mut().pop_front().unwrap_or_else(|| "run-fallback".into())
    }
}

fn temp_dir(name: &str) -> PathBuf {
    static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let path = std::env::temp_dir().join(format!("whmm-np-helper-{}-{}-{name}", std::process::id(), COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst)));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).unwrap();
    path
}

fn write_status(spawned: &Spawned, state: &str, extra: &str) {
    let body = format!("{{\"protocol\":1,\"runId\":\"{}\",\"state\":\"{state}\"{extra}}}", spawned.run_id);
    std::fs::write(&spawned.files.status_path, body).unwrap();
}

fn package(id: &str, policy: &str, block: &[u8]) -> Arc<PreparedPackage> {
    let manifest = parse_json_without_duplicate_keys(&format!(
        "{{\"package\":{{\"id\":\"{id}\",\"version\":\"1.0.0\",\"name\":\"Name {id}\"}},\"target\":{{\"sha256\":\"ab12\"}},\"on_failure\":\"{policy}\",\"allocation_policy\":{{\"type\":\"module_window\"}},\"symbols\":{{}},\"guards\":[],\"writes\":[],\"fixups\":[],\"runtime_functions\":[],\"signatures\":[]}}"
    ))
    .unwrap();
    Arc::new(PreparedPackage {
        manifest_path: format!("whmm_patches/{id}.json"),
        source_pack_path: "a.pack".into(),
        source_pack_paths: None,
        source_mod_name: Some("Mod".into()),
        content_hash: String::new(),
        manifest,
        blocks: vec![PreparedBlock { id: "state".into(), size: block.len() as f64, alignment: 16.0, protection: "rw".into(), bytes: block.to_vec() }],
    })
}

fn plan_of(run_id: &str, packages: Vec<Arc<PreparedPackage>>) -> NativePatchLaunchPlan {
    NativePatchLaunchPlan { protocol: 1, run_id: run_id.into(), target_path: "K:\\game\\Warhammer3.exe".into(), target_sha256: Some("ab12".into()), packages }
}

/// A run folder of a helper test (the protocol files are created by the helper, so only the folder exists).
fn run_files(root: &Path) -> LaunchFiles {
    let directory = root.join("run");
    std::fs::create_dir_all(&directory).unwrap();
    LaunchFiles::in_directory(&directory)
}

fn invocation(launcher: Launcher) -> Invocation {
    Invocation { command: "fake-helper".into(), args: vec!["--fake".into()], helper_path: "fake-helper".into(), launcher }
}

fn launch(host: &FakeHost, files: &LaunchFiles, launcher: Launcher, timings: &Timings) -> LaunchResult {
    launch_helper(host, &HelperLaunch { invocation: &invocation(launcher), files, run_id: "run-1", cwd: "." }, timings).unwrap()
}

fn spawned_status(state: &'static str) -> Behaviour {
    Box::new(move |spawned, _, _| write_status(spawned, state, ""))
}

#[test]
fn a_linux_launcher_that_exits_before_any_status_fails_after_the_grace_acknowledged() {
    let root = temp_dir("linux-exit");
    let files = run_files(&root);
    let mut host = FakeHost::new(Box::new(|_, _, _| {}));
    host.exit_after = Some((100, "helper exited with code 1".into()));
    let result = launch(&host, &files, Launcher::Protontricks, &Timings::default());
    let LaunchResult::Failed(failure) = result else { panic!("expected a failure, got {result:?}") };
    assert!(failure.cancellation_acknowledged);
    assert_eq!(failure.message, "Native patch helper exited before reporting any state (helper exited with code 1).");
    let elapsed = host.now.get();
    assert!((10_000..11_000).contains(&elapsed), "failed after {elapsed} ms, expected about the 10 s grace");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_grace_also_ends_the_wait_when_the_activation_timeout_is_shorter() {
    let root = temp_dir("short-timeout");
    let files = run_files(&root);
    let mut host = FakeHost::new(Box::new(|_, _, _| {}));
    host.exit_after = Some((100, "helper exited with code 3".into()));
    let timings = Timings { activation_timeout_ms: 3000, ..Timings::default() };
    let LaunchResult::Failed(failure) = launch(&host, &files, Launcher::Protontricks, &timings) else { panic!("expected a failure") };
    assert!(failure.cancellation_acknowledged);
    assert_eq!(failure.message, "Native patch helper exited before reporting any state (helper exited with code 3).");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_linux_exit_after_a_status_of_this_run_is_ignored() {
    let root = temp_dir("linux-exit-after-status");
    let files = run_files(&root);
    let mut host = FakeHost::new(spawned_status("starting"));
    host.exit_after = Some((100, "helper exited with code 1".into()));
    let LaunchResult::Failed(failure) = launch(&host, &files, Launcher::Protontricks, &Timings::default()) else { panic!("expected a failure") };
    assert_eq!(failure.message, "Native patch helper timed out before activation completed.");
    assert!(!failure.cancellation_acknowledged, "the helper may still be running");
    assert!(host.now.get() >= 120_000);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_status_of_another_run_does_not_count_as_a_status_of_this_run() {
    let root = temp_dir("other-run");
    let files = run_files(&root);
    let mut host = FakeHost::new(Box::new(|spawned, _, _| {
        std::fs::write(&spawned.files.status_path, "{\"protocol\":1,\"runId\":\"someone-else\",\"state\":\"activated\"}").unwrap();
    }));
    host.exit_after = Some((100, "helper exited with code 1".into()));
    let LaunchResult::Failed(failure) = launch(&host, &files, Launcher::Protontricks, &Timings::default()) else { panic!("expected a failure") };
    assert!(failure.cancellation_acknowledged);
    assert!(failure.message.starts_with("Native patch helper exited before reporting any state"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_windows_exit_fails_fast() {
    let root = temp_dir("windows-exit");
    let files = run_files(&root);
    let mut host = FakeHost::new(Box::new(|_, _, _| {}));
    host.exit_after = Some((100, "helper exited with code 7".into()));
    let LaunchResult::Failed(failure) = launch(&host, &files, Launcher::Windows, &Timings::default()) else { panic!("expected a failure") };
    assert_eq!(failure.message, "helper exited with code 7");
    assert!(failure.cancellation_acknowledged);
    assert!(host.now.get() < 2000, "failed after {} ms", host.now.get());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_released_status_seen_while_waiting_for_the_cancel_acknowledgement_is_a_start() {
    let root = temp_dir("cancel-sees-released");
    let files = run_files(&root);
    let host = FakeHost::new(Box::new(|spawned, _, _| {
        if !spawned.files.release_path.exists() {
            write_status(spawned, "activated", "");
        } else if spawned.files.cancel_path.exists() {
            write_status(spawned, "released", "");
        }
    }));
    let result = launch(&host, &files, Launcher::Windows, &Timings::default());
    let LaunchResult::Started { status } = result else { panic!("expected a start, got {result:?}") };
    assert_eq!(status.get("state").and_then(Json::as_str), Some("released"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_committed_release_is_waited_for_and_otherwise_reported_unacknowledged() {
    // The helper asks for the decision, the manager releases, but `released` shows up only after the release window.
    let behaviour = |released_at: Option<u64>| -> Behaviour {
        Box::new(move |spawned, elapsed, _| {
            if !spawned.files.release_path.exists() {
                write_status(spawned, "activated", "");
            } else if released_at.is_some_and(|at| elapsed >= at) {
                write_status(spawned, "released", "");
            } else {
                write_status(spawned, "release_ready", "");
            }
        })
    };
    let root = temp_dir("committed-late");
    let files = run_files(&root);
    let host = FakeHost::new(behaviour(Some(15_300)));
    let result = launch(&host, &files, Launcher::Windows, &Timings::default());
    assert!(matches!(result, LaunchResult::Started { .. }), "{result:?}");
    assert_eq!(std::fs::read_to_string(&files.decision_path).unwrap(), "{\"protocol\":1,\"runId\":\"run-1\",\"decision\":\"release\"}".to_string());
    let _ = std::fs::remove_dir_all(&root);

    let root = temp_dir("committed-never");
    let files = run_files(&root);
    let host = FakeHost::new(behaviour(None));
    let LaunchResult::Failed(failure) = launch(&host, &files, Launcher::Windows, &Timings::default()) else { panic!("expected a failure") };
    assert_eq!(failure.message, "The game release decision was already committed, but the helper did not acknowledge it.");
    assert!(!failure.cancellation_acknowledged);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_helper_failure_is_acknowledged_unless_the_termination_is_unconfirmed() {
    for (confirmed, expected) in [("true", true), ("false", false)] {
        let root = temp_dir("failed-status");
        let files = run_files(&root);
        let extra = format!(",\"message\":\"boom\",\"failedPackageIds\":[\"p.a\"],\"terminationConfirmed\":{confirmed},\"retryable\":false");
        let host = FakeHost::new(Box::new(move |spawned, _, _| write_status(spawned, "failed", &extra)));
        let LaunchResult::Failed(failure) = launch(&host, &files, Launcher::Windows, &Timings::default()) else { panic!("expected a failure") };
        assert_eq!((failure.message.as_str(), failure.cancellation_acknowledged), ("boom", expected));
        assert_eq!(failure.failed_package_ids, Some(vec!["p.a".to_string()]));
        assert_eq!(failure.retryable, Some(false));
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[test]
fn a_failed_write_of_the_run_files_removes_only_the_folder_it_created() {
    let root = temp_dir("write-fails");
    // A block whose bytes do not match its size fails after the folders exist.
    let broken = {
        let mut item = (*package("p.a", "abort", b"abcd")).clone();
        item.blocks[0].size = 9.0;
        Arc::new(item)
    };
    let plan = plan_of("run-orphan", vec![broken]);
    let input = WriteFilesInput { plan: &plan, app_data_path: &root, platform: &Platform::Win32, game_arguments: &[], game_working_directory: "K:\\game" };
    let error = write_launch_files(&input).unwrap_err();
    assert_eq!(error, "Prepared block p.a.state changed size");
    assert!(!root.join("nativePatchRuns").join("run-orphan").exists(), "the folder this call created is removed");
    assert!(root.join("nativePatchRuns").exists(), "the runs root stays");

    // A folder that already exists is somebody else's: EEXIST, and it stays untouched.
    let existing = root.join("nativePatchRuns").join("run-existing");
    std::fs::create_dir_all(&existing).unwrap();
    std::fs::write(existing.join("keep.txt"), "x").unwrap();
    let plan = plan_of("run-existing", vec![package("p.a", "abort", b"abcd")]);
    let error = write_launch_files(&WriteFilesInput { plan: &plan, app_data_path: &root, platform: &Platform::Win32, game_arguments: &[], game_working_directory: "K:\\game" }).unwrap_err();
    assert!(error.starts_with("EEXIST: file already exists, mkdir '"), "{error}");
    assert!(existing.join("keep.txt").exists());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn plan_json_keeps_the_manifest_key_order_with_integer_like_keys_first() {
    let root = temp_dir("plan-json");
    let manifest = parse_json_without_duplicate_keys(
        "{\"package\":{\"id\":\"p.a\",\"version\":\"1.0.0\"},\"target\":{\"sha256\":\"ab\"},\"allocation_policy\":{\"type\":\"module_window\",\"2\":\"two\",\"1\":\"one\",\"a\":1.5},\"symbols\":{\"b\":\"0x10\",\"10\":\"ten\",\"9\":\"nine\"},\"guards\":[],\"writes\":[{\"z\":1,\"7\":2}],\"fixups\":[],\"runtime_functions\":[]}",
    )
    .unwrap();
    let prepared = Arc::new(PreparedPackage {
        manifest_path: String::new(),
        source_pack_path: String::new(),
        source_pack_paths: None,
        source_mod_name: None,
        content_hash: String::new(),
        manifest,
        blocks: vec![PreparedBlock { id: "state".into(), size: 4.0, alignment: 16.0, protection: "rw".into(), bytes: vec![1, 2, 3, 4] }],
    });
    let plan = NativePatchLaunchPlan { protocol: 1, run_id: "run-json".into(), target_path: "K:\\g\\Warhammer3.exe".into(), target_sha256: Some("ab".into()), packages: vec![prepared] };
    let arguments = [utf16_units("a\"b\\c"), vec![0x6c, 0xD800, 0x73], utf16_units("\u{dc}\u{1F600}"), Vec::new()];
    let files = write_launch_files(&WriteFilesInput { plan: &plan, app_data_path: &root, platform: &Platform::Win32, game_arguments: &arguments, game_working_directory: "K:\\g" }).unwrap();
    let text = std::fs::read_to_string(&files.plan_path).unwrap();
    let payload = files.run_directory.join("payloads").join("p0_b0.bin");
    let sha = crate::hashing::sha256_hex(&[1, 2, 3, 4]);
    let expected = format!(
        "{{\"protocol\":1,\"runId\":\"run-json\",\"targetPath\":\"K:\\\\g\\\\Warhammer3.exe\",\"targetWorkingDirectory\":\"K:\\\\g\",\"targetSha256\":\"ab\",\"targetArguments\":[\"a\\\"b\\\\c\",\"l\\ud800s\",\"\u{dc}\u{1F600}\",\"\"],\"sessionTimeoutMs\":120000,\"packages\":[{{\"id\":\"p.a\",\"version\":\"1.0.0\",\"targetSha256\":\"ab\",\"allocation_policy\":{{\"1\":\"one\",\"2\":\"two\",\"type\":\"module_window\",\"a\":1.5}},\"signatures\":[],\"symbols\":{{\"9\":\"nine\",\"10\":\"ten\",\"b\":\"0x10\"}},\"guards\":[],\"writes\":[{{\"7\":2,\"z\":1}}],\"fixups\":[],\"runtime_functions\":[],\"blocks\":[{{\"id\":\"state\",\"size\":4,\"alignment\":16,\"protection\":\"rw\",\"payload_path\":{},\"sha256\":\"{sha}\"}}]}}]}}",
        Json::Str(payload.to_string_lossy().into_owned()).to_json_string()
    );
    assert_eq!(text, expected);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn wine_paths_are_z_plus_the_host_path_with_backslashes() {
    #[cfg(windows)]
    {
        assert_eq!(to_wine_path("C:\\Users\\a\\..\\b\\file.json"), "Z:C:\\Users\\b\\file.json");
        assert_eq!(to_wine_path("C:/x/y"), "Z:C:\\x\\y");
    }
    #[cfg(not(windows))]
    {
        assert_eq!(to_wine_path("/home/u/./a/../b/file.json"), "Z:\\home\\u\\b\\file.json");
    }
}

#[test]
fn the_launcher_argv_is_protontricks_first_then_flatpak_and_only_the_five_file_arguments_are_wine_paths() {
    let root = temp_dir("argv");
    let source = root.join("source").join("WH3NativePatchHelper.exe");
    std::fs::create_dir_all(source.parent().unwrap()).unwrap();
    std::fs::write(&source, "helper bytes").unwrap();
    let app_data = root.join("app");
    let files = LaunchFiles::in_directory(&app_data.join("nativePatchRuns").join("run-x"));
    let platform = Platform::Linux;
    let input = InvocationInput { app_data_path: &app_data, helper_resource_path: &source, plan_files: &files, platform: &platform, steam_id: "1142710" };
    let wine_args: Vec<String> = [("--plan", &files.plan_path), ("--status", &files.status_path), ("--release", &files.release_path), ("--cancel", &files.cancel_path), ("--decision", &files.decision_path)]
        .iter()
        .flat_map(|(flag, path)| [flag.to_string(), to_wine_path(&path.to_string_lossy())])
        .collect();
    let helper = app_data.join("nativePatchHelper").join("WH3NativePatchHelper.exe").to_string_lossy().into_owned();

    let mut host = FakeHost::new(Box::new(|_, _, _| {}));
    host.finder = vec![("protontricks-launch", "/usr/bin/protontricks-launch"), ("flatpak", "/usr/bin/flatpak")];
    host.probe = true;
    let native = resolve_launch_invocation(&host, &input).unwrap();
    assert_eq!(native.command, "/usr/bin/protontricks-launch");
    assert_eq!(native.launcher, Launcher::Protontricks);
    let mut expected: Vec<String> = ["--cwd-app", "--appid", "1142710"].iter().map(|text| text.to_string()).collect();
    expected.push(helper.clone());
    expected.extend(wine_args.clone());
    assert_eq!(native.args, expected);
    assert!(!native.args[3].starts_with("Z:"), "the helper path itself is a host path");

    host.finder = vec![("flatpak", "/usr/bin/flatpak")];
    let flatpak = resolve_launch_invocation(&host, &input).unwrap();
    assert_eq!(flatpak.command, "/usr/bin/flatpak");
    assert_eq!(flatpak.launcher, Launcher::FlatpakProtontricks);
    let mut expected: Vec<String> = vec![
        "run".into(),
        format!("--filesystem={}:rw", Path::new(&helper).parent().unwrap().to_string_lossy()),
        format!("--filesystem={}:rw", files.run_directory.to_string_lossy()),
        "--command=protontricks-launch".into(),
        "com.github.Matoking.protontricks".into(),
        "--cwd-app".into(),
        "--appid".into(),
        "1142710".into(),
        helper,
    ];
    expected.extend(wine_args);
    assert_eq!(flatpak.args, expected);

    host.probe = false;
    assert_eq!(resolve_launch_invocation(&host, &input).unwrap_err(), "Native patch startup requires native or Flatpak Protontricks for Steam app 1142710.");
    let darwin = Platform::Other("darwin".into());
    let error = resolve_launch_invocation(&host, &InvocationInput { platform: &darwin, ..input }).unwrap_err();
    assert_eq!(error, "Native patch startup is supported on Windows and Linux only (received darwin).");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_retry_loop_skips_a_failed_optional_package_cleans_up_each_attempt_and_starts() {
    let root = temp_dir("retry");
    let source = root.join("source").join("WH3NativePatchHelper.exe");
    std::fs::create_dir_all(source.parent().unwrap()).unwrap();
    std::fs::write(&source, "helper bytes").unwrap();
    let app_data = root.join("app");
    let plan = plan_of("ignored", vec![package("p.warn", "warn", b"aaaa"), package("p.abort", "abort", b"bbbb"), package("p.other", "warn", b"cccc")]);
    let host = FakeHost::new(Box::new(|spawned, _, attempt| {
        if attempt == 0 {
            write_status(spawned, "failed", ",\"message\":\"first; second\",\"failedPackageIds\":[\"p.warn\",\"p.other\"],\"failedPackageMessages\":{\"p.warn\":\"first\",\"p.other\":\"second\"}");
        } else if !spawned.files.release_path.exists() {
            write_status(spawned, "activated", "");
        } else if spawned.files.decision_path.exists() {
            write_status(spawned, "released", "");
        } else {
            write_status(spawned, "release_ready", "");
        }
    }));
    *host.run_ids.borrow_mut() = VecDeque::from(["attempt-1".to_string(), "attempt-2".to_string()]);
    let input = LaunchPlanInput { plan: &plan, app_data_path: &app_data, platform: &Platform::Win32, steam_id: "1142710", game_arguments: &[], game_working_directory: root.to_str().unwrap(), helper_resource_path: &source, timings: Timings::default() };
    let mut notices = Vec::new();
    let mut attempts = 0;
    let outcome = launch_plan(&host, &input, &mut |notice| notices.push((notice.identity.package_id, notice.policy, notice.message)), &mut |_| attempts += 1);
    assert_eq!(outcome, LaunchOutcome::Started);
    // Both failures are handled by one restart, each with its own message.
    assert_eq!(notices, vec![("p.warn".to_string(), "warn".to_string(), "first".to_string()), ("p.other".to_string(), "warn".to_string(), "second".to_string())]);
    assert_eq!(attempts, 2);
    let runs = app_data.join("nativePatchRuns");
    assert!(!runs.join("attempt-1").exists() && !runs.join("attempt-2").exists(), "every attempt's folder is cleaned up");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_timings_line_reads_the_optional_field() {
    let line = |json: &str| HelperStatus { raw: Json::parse(json).unwrap() }.timings_line();
    assert_eq!(
        line(r#"{"state":"released","timings":{"startupMs":300,"scanMs":800,"patchMs":20}}"#).as_deref(),
        Some("Native patch timings: startup 300 ms, signature scan 800 ms, patching 20 ms.")
    );
    assert_eq!(line(r#"{"state":"failed","timings":{"startupMs":300,"scanMs":800}}"#).as_deref(), Some("Native patch timings: startup 300 ms, signature scan 800 ms."));
    assert_eq!(line(r#"{"state":"activated"}"#), None);
    assert_eq!(line(r#"{"state":"failed","timings":{"scanMs":"slow"}}"#), None);
}
