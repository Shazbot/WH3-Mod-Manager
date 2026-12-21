//! `native_patches_protocol_run` (S8-2): a diagnostic command that runs one step of the native patch helper protocol for
//! the S8-0 parity fixtures (`test/nativePatchParity.node.test.ts`). Main-only like every `native_patches_*` command.
//!
//! The steps are `writeFiles`, `resolveInvocation`, `ensureHelper`, `launchHelper`, `launchPlan` and `messages`. A plan
//! comes as JSON with Base64 block bytes. Every field that only tests use starts with `test`: a fake helper (any program
//! plus a script argument, so a Node process can play `WH3NativePatchHelper.exe`), injected PATH answers and Flatpak
//! probe, scaled time, and the run ids to use instead of random UUIDs. The two launch steps refuse to run without a fake
//! helper, so this command can never start the real helper.
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use whmm_core::json::{obj, Json};
use whmm_native_patches::failure::{NativePatchIdentity, SkippedNotice};
use whmm_native_patches::hashing::base64_decode_lenient;
use whmm_native_patches::helper::host::{exit_status_text, random_uuid, spawn_detached};
use whmm_native_patches::helper::{
    ensure_helper_in_app_data, launch_helper, launch_plan, resolve_launch_invocation, write_launch_files, HelperLaunch, HelperProcess, LaunchFiles, LaunchHost, LaunchOutcome, LaunchPlanInput, LaunchResult,
    Launcher, Platform, SpawnRequest, Timings, WriteFilesInput,
};
use whmm_native_patches::helper::invocation::InvocationInput;
use whmm_native_patches::jsonparse::parse_json_without_duplicate_keys;
use whmm_native_patches::messages::{native_patch_user_message, Outcome};
use whmm_native_patches::payloads::{PreparedBlock, PreparedPackage};
use whmm_native_patches::plan::NativePatchLaunchPlan;
use std::sync::Arc;

use crate::backend::CommandContext;
use crate::collect_commands;
use crate::error::CommandError;
use crate::native_patches::{plan_for_protocol, NativePatchesInspectPlanArgs};
use crate::registry::Command;

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ProtocolBlock {
    pub id: String,
    pub size: f64,
    pub alignment: f64,
    pub protection: String,
    pub bytes_base64: String,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ProtocolPackage {
    /// `JSON.stringify(manifest)` of the prepared package.
    pub manifest_json: String,
    pub source_pack_path: String,
    #[serde(default)]
    #[specta(optional)]
    pub source_mod_name: Option<String>,
    pub blocks: Vec<ProtocolBlock>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ProtocolPlan {
    pub run_id: String,
    pub target_path: String,
    #[serde(default)]
    #[specta(optional)]
    pub target_sha256: Option<String>,
    pub packages: Vec<ProtocolPackage>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ProtocolPackageIdentity {
    pub package_id: String,
    #[serde(default)]
    #[specta(optional)]
    pub package_name: Option<String>,
    #[serde(default)]
    #[specta(optional)]
    pub source_pack_path: Option<String>,
    #[serde(default)]
    #[specta(optional)]
    pub source_mod_name: Option<String>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ProtocolMessageCase {
    /// `skipped`, `stopped` or `unknown`.
    pub outcome: String,
    pub packages: Vec<ProtocolPackageIdentity>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ProtocolFinderEntry {
    pub command: String,
    #[serde(default)]
    #[specta(optional)]
    pub path: Option<String>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct NativePatchesProtocolRunArgs {
    pub step: String,
    #[serde(default)]
    #[specta(optional)]
    pub app_data_path: Option<String>,
    #[serde(default)]
    #[specta(optional)]
    pub platform: Option<String>,
    #[serde(default)]
    #[specta(optional)]
    pub plan: Option<ProtocolPlan>,
    /// The game arguments as UTF-16 code units (JSON cannot carry a lone surrogate in a string).
    #[serde(default)]
    #[specta(optional)]
    pub game_argument_units: Option<Vec<Vec<u16>>>,
    #[serde(default)]
    #[specta(optional)]
    pub game_working_directory: Option<String>,
    #[serde(default)]
    #[specta(optional)]
    pub helper_resource_path: Option<String>,
    #[serde(default)]
    #[specta(optional)]
    pub steam_id: Option<String>,
    /// `resolveInvocation`: the run folder whose five protocol files the invocation names.
    #[serde(default)]
    #[specta(optional)]
    pub run_directory: Option<String>,
    #[serde(default)]
    #[specta(optional)]
    pub message_cases: Option<Vec<ProtocolMessageCase>>,
    /// `launchHelper`: `windows`, `protontricks` or `flatpak-protontricks`.
    #[serde(default)]
    #[specta(optional)]
    pub test_launcher: Option<String>,
    /// `launchHelper`: the activation window in virtual milliseconds.
    #[serde(default)]
    #[specta(optional)]
    pub test_timeout_ms: Option<f64>,
    /// The fake helper: this program is run in place of every spawn, with `testHelperArgs`, then one JSON argument.
    #[serde(default)]
    #[specta(optional)]
    pub test_helper_program: Option<String>,
    #[serde(default)]
    #[specta(optional)]
    pub test_helper_args: Option<Vec<String>>,
    /// One JSON array of scripted steps per spawned helper (the last one repeats).
    #[serde(default)]
    #[specta(optional)]
    pub test_attempts: Option<Vec<String>>,
    /// A folder the fake helper writes a `ready-<n>` file in when it runs; the scaled clock stands still until then.
    #[serde(default)]
    #[specta(optional)]
    pub test_ready_dir: Option<String>,
    #[serde(default)]
    #[specta(optional)]
    pub test_finder: Option<Vec<ProtocolFinderEntry>>,
    /// `ok` or `throws`.
    #[serde(default)]
    #[specta(optional)]
    pub test_flatpak_probe: Option<String>,
    /// Virtual time runs this many times faster than real time (default 1).
    #[serde(default)]
    #[specta(optional)]
    pub test_time_scale: Option<f64>,
    #[serde(default)]
    #[specta(optional)]
    pub test_run_ids: Option<Vec<String>>,
    #[serde(default)]
    #[specta(optional)]
    pub test_spawn_throws: Option<bool>,
    /// Frozen parity fixtures can ask Rust to plan and feed the result directly to this inert protocol diagnostic.
    /// This test-only field is omitted from generated app bindings and never returns prepared block bytes.
    #[serde(default)]
    #[specta(skip)]
    pub test_planner_args_json: Option<String>,
    /// Optional `[package, block]` pair for the frozen fixture that deliberately corrupts one prepared block.
    #[serde(default)]
    #[specta(skip)]
    pub test_corrupt_block: Option<Vec<usize>>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct NativePatchesProtocolRunResult {
    /// Always `rust`: the parity harness refuses a result that does not carry it.
    pub engine: String,
    /// The observation of the step (JSON text; paths are the real ones, the harness labels them).
    pub result_json: String,
}

fn text(value: &str) -> Json {
    Json::Str(value.to_string())
}

fn list(items: Vec<Json>) -> Json {
    Json::Arr(items)
}

fn error_json(message: &str) -> Json {
    obj([("class", text("Error")), ("message", text(message))])
}

fn identity_json(identity: &NativePatchIdentity) -> Json {
    let mut members = vec![("packageId", text(&identity.package_id))];
    if let Some(name) = &identity.package_name {
        members.push(("packageName", text(name)));
    }
    if let Some(path) = &identity.source_pack_path {
        members.push(("sourcePackPath", text(path)));
    }
    if let Some(name) = &identity.source_mod_name {
        members.push(("sourceModName", text(name)));
    }
    let mut object = whmm_core::json::JsonObject::new();
    for (key, value) in members {
        object.insert(key, value);
    }
    Json::Obj(object)
}

fn notice_json(notice: &SkippedNotice) -> Json {
    let Json::Obj(mut object) = identity_json(&notice.identity) else { unreachable!() };
    object.insert("policy", text(&notice.policy));
    object.insert("message", text(&notice.message));
    Json::Obj(object)
}

fn files_json(files: &LaunchFiles) -> Json {
    let path = |value: &Path| text(&value.to_string_lossy());
    obj([
        ("runDirectory", path(&files.run_directory)),
        ("planPath", path(&files.plan_path)),
        ("statusPath", path(&files.status_path)),
        ("releasePath", path(&files.release_path)),
        ("cancelPath", path(&files.cancel_path)),
        ("decisionPath", path(&files.decision_path)),
    ])
}

fn launch_result_json(result: &Result<LaunchResult, String>) -> Json {
    match result {
        Err(message) => obj([("threw", error_json(message))]),
        Ok(LaunchResult::Started { status }) => obj([("started", Json::Bool(true)), ("status", status.clone())]),
        Ok(LaunchResult::Failed(failure)) => {
            let mut object = whmm_core::json::JsonObject::new();
            object.insert("started", Json::Bool(false));
            object.insert("message", text(&failure.message));
            object.insert("cancellationAcknowledged", Json::Bool(failure.cancellation_acknowledged));
            if let Some(ids) = &failure.failed_package_ids {
                object.insert("failedPackageIds", list(ids.iter().map(|id| text(id)).collect()));
            }
            if let Some(retryable) = failure.retryable {
                object.insert("retryable", Json::Bool(retryable));
            }
            Json::Obj(object)
        }
    }
}

fn outcome_json(outcome: &LaunchOutcome) -> Json {
    match outcome {
        LaunchOutcome::Started => obj([("kind", text("started"))]),
        LaunchOutcome::Unpatched => obj([("kind", text("unpatched"))]),
        LaunchOutcome::Failed { message, cancellation_acknowledged, packages } => obj([
            ("kind", text("failed")),
            ("message", text(message)),
            ("cancellationAcknowledged", Json::Bool(*cancellation_acknowledged)),
            ("packages", list(packages.iter().map(identity_json).collect())),
        ]),
    }
}

/// The plan of a request, with its Base64 block bytes decoded and its manifests parsed.
fn build_plan(plan: &ProtocolPlan) -> Result<NativePatchLaunchPlan, String> {
    let mut packages = Vec::new();
    for item in &plan.packages {
        let manifest = parse_json_without_duplicate_keys(&item.manifest_json)?;
        packages.push(Arc::new(PreparedPackage {
            manifest_path: String::new(),
            source_pack_path: item.source_pack_path.clone(),
            source_pack_paths: None,
            source_mod_name: item.source_mod_name.clone(),
            content_hash: String::new(),
            manifest,
            blocks: item
                .blocks
                .iter()
                .map(|block| PreparedBlock { id: block.id.clone(), size: block.size, alignment: block.alignment, protection: block.protection.clone(), bytes: base64_decode_lenient(&block.bytes_base64) })
                .collect(),
        }));
    }
    Ok(NativePatchLaunchPlan { protocol: 1, run_id: plan.run_id.clone(), target_path: plan.target_path.clone(), target_sha256: plan.target_sha256.clone(), packages })
}

/// Real time scaled by `scale`; waiting for a fake helper to start does not count (the S8-2 flake fix: under load a Node
/// child can take longer to start than a scaled release window lasts).
struct ScaledClock {
    start: Instant,
    scale: f64,
    paused_ms: Cell<f64>,
}

impl ScaledClock {
    fn new(scale: f64) -> Self {
        Self { start: Instant::now(), scale: if scale > 0.0 { scale } else { 1.0 }, paused_ms: Cell::new(0.0) }
    }
    fn now(&self) -> u64 {
        ((self.start.elapsed().as_secs_f64() * 1000.0 - self.paused_ms.get()).max(0.0) * self.scale) as u64
    }
    fn sleep(&self, ms: u64) {
        std::thread::sleep(Duration::from_secs_f64(ms as f64 / self.scale / 1000.0));
    }
    fn exclude_real(&self, ms: f64) {
        self.paused_ms.set(self.paused_ms.get() + ms);
    }
}

/// The fake helper child. Only a process this host started is ever killed, when the attempt is over.
struct FakeProcess {
    child: Child,
    exit: Option<String>,
}

impl HelperProcess for FakeProcess {
    fn exit_text(&mut self) -> Option<String> {
        if self.exit.is_none() {
            if let Ok(Some(status)) = self.child.try_wait() {
                self.exit = Some(exit_status_text(&status));
            }
        }
        self.exit.clone()
    }
}

impl Drop for FakeProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct TestSetup {
    program: Option<String>,
    program_args: Vec<String>,
    attempts: Vec<Json>,
    ready_dir: Option<PathBuf>,
    finder: Vec<(String, Option<String>)>,
    probe_throws: bool,
    spawn_throws: bool,
}

struct ProtocolHost {
    clock: ScaledClock,
    setup: TestSetup,
    run_ids: RefCell<VecDeque<String>>,
    spawns: RefCell<Vec<Json>>,
    finder_calls: RefCell<Vec<Json>>,
    probe_calls: RefCell<Vec<Json>>,
    snapshots: RefCell<Vec<(String, Json)>>,
}

impl ProtocolHost {
    fn new(args: &NativePatchesProtocolRunArgs) -> Self {
        let attempts = args.test_attempts.iter().flatten().map(|text| Json::parse(text).unwrap_or(Json::Arr(Vec::new()))).collect();
        Self {
            clock: ScaledClock::new(args.test_time_scale.unwrap_or(1.0)),
            setup: TestSetup {
                program: args.test_helper_program.clone(),
                program_args: args.test_helper_args.clone().unwrap_or_default(),
                attempts,
                ready_dir: args.test_ready_dir.as_ref().map(PathBuf::from),
                finder: args.test_finder.iter().flatten().map(|entry| (entry.command.clone(), entry.path.clone())).collect(),
                probe_throws: args.test_flatpak_probe.as_deref() == Some("throws"),
                spawn_throws: args.test_spawn_throws.unwrap_or(false),
            },
            run_ids: RefCell::new(args.test_run_ids.iter().flatten().cloned().collect()),
            spawns: RefCell::new(Vec::new()),
            finder_calls: RefCell::new(Vec::new()),
            probe_calls: RefCell::new(Vec::new()),
            snapshots: RefCell::new(Vec::new()),
        }
    }
}

/// Every file under `directory`: size, and the text of the small protocol files.
fn snapshot_folder(directory: &Path) -> Json {
    fn walk(current: &Path, root: &Path, out: &mut Vec<(String, Json)>) {
        let Ok(entries) = std::fs::read_dir(current) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, root, out);
                continue;
            }
            let relative = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().replace('\\', "/");
            let size = std::fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
            let textual = ["status.json", "release.signal", "cancel.signal", "decision.json"].contains(&relative.as_str());
            let mut object = whmm_core::json::JsonObject::new();
            object.insert("size", Json::Num(size as f64));
            if textual {
                object.insert("text", text(&String::from_utf8_lossy(&std::fs::read(&path).unwrap_or_default())));
            }
            out.push((relative, Json::Obj(object)));
        }
    }
    let mut files = Vec::new();
    walk(directory, directory, &mut files);
    files.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
    Json::Obj(files.into_iter().collect())
}

impl LaunchHost for ProtocolHost {
    fn now_ms(&self) -> u64 {
        self.clock.now()
    }

    fn sleep_ms(&self, ms: u64) {
        self.clock.sleep(ms);
    }

    fn find_executable(&self, command: &str) -> Option<String> {
        self.finder_calls.borrow_mut().push(text(command));
        self.setup.finder.iter().find(|(name, _)| name == command).and_then(|(_, path)| path.clone())
    }

    fn probe_flatpak(&self, flatpak: &str) -> bool {
        self.probe_calls.borrow_mut().push(obj([("file", text(flatpak)), ("args", list(vec![text("info"), text("com.github.Matoking.protontricks")]))]));
        !self.setup.probe_throws
    }

    fn spawn(&self, request: &SpawnRequest) -> Result<Box<dyn HelperProcess>, String> {
        if self.setup.spawn_throws {
            return Err("spawn EACCES".into());
        }
        let Some(program) = self.setup.program.as_deref() else {
            return Err("native_patches_protocol_run never starts the real helper: pass a test helper".into());
        };
        let index = self.spawns.borrow().len();
        self.spawns.borrow_mut().push(obj([
            ("index", Json::from(index)),
            ("command", text(request.command)),
            ("args", list(request.args.iter().map(|arg| text(arg)).collect())),
            ("cwd", text(request.cwd)),
            ("detached", Json::Bool(true)),
            ("stdio", text("ignore")),
            ("windowsHide", Json::Bool(true)),
        ]));
        let steps = self.setup.attempts.get(index.min(self.setup.attempts.len().saturating_sub(1))).cloned().unwrap_or(Json::Arr(Vec::new()));
        let ready = self.setup.ready_dir.as_ref().map(|dir| dir.join(format!("ready-{index}")));
        let path = |value: &Path| text(&value.to_string_lossy());
        let mut config = whmm_core::json::JsonObject::new();
        config.insert("runId", text(request.run_id));
        config.insert(
            "paths",
            obj([
                ("status", path(&request.files.status_path)),
                ("release", path(&request.files.release_path)),
                ("cancel", path(&request.files.cancel_path)),
                ("decision", path(&request.files.decision_path)),
            ]),
        );
        config.insert("steps", steps);
        if let Some(ready) = &ready {
            config.insert("ready", path(ready));
        }
        let mut args = self.setup.program_args.clone();
        args.push(Json::Obj(config).to_json_string());
        let started = Instant::now();
        let child = spawn_detached(program, &args, request.cwd).map_err(|error| error.to_string())?;
        if let Some(ready) = ready {
            while !ready.exists() && started.elapsed() < Duration::from_secs(15) {
                std::thread::sleep(Duration::from_millis(2));
            }
            self.clock.exclude_real(started.elapsed().as_secs_f64() * 1000.0);
        }
        Ok(Box::new(FakeProcess { child, exit: None }))
    }

    fn new_run_id(&self) -> String {
        self.run_ids.borrow_mut().pop_front().unwrap_or_else(random_uuid)
    }

    fn before_cleanup(&self, run_directory: &Path) {
        let name = run_directory.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        self.snapshots.borrow_mut().push((name, obj([("removed", Json::Bool(true)), ("files", snapshot_folder(run_directory))])));
    }
}

fn required<'a>(value: &'a Option<String>, name: &str) -> Result<&'a str, CommandError> {
    value.as_deref().ok_or_else(|| CommandError::invalid_args(format!("{name} is required for this step")))
}

fn protocol_plan(args: &NativePatchesProtocolRunArgs) -> Result<NativePatchLaunchPlan, CommandError> {
    if let Some(json) = &args.test_planner_args_json {
        let planner: NativePatchesInspectPlanArgs = serde_json::from_str(json).map_err(|error| CommandError::invalid_args(error.to_string()))?;
        let mut plan = plan_for_protocol(planner)
            .map_err(CommandError::invalid_args)?
            .ok_or_else(|| CommandError::invalid_args("frozen planner fixture produced no protocol plan"))?;
        if let Some(indices) = &args.test_corrupt_block {
            if indices.len() != 2 {
                return Err(CommandError::invalid_args("testCorruptBlock requires package and block indices"));
            }
            let package = plan.packages.get_mut(indices[0]).ok_or_else(|| CommandError::invalid_args("testCorruptBlock indices are out of range"))?;
            let block = Arc::make_mut(package).blocks.get_mut(indices[1])
                .ok_or_else(|| CommandError::invalid_args("testCorruptBlock indices are out of range"))?;
            block.bytes.push(1);
        }
        return Ok(plan);
    }
    build_plan(args.plan.as_ref().ok_or_else(|| CommandError::invalid_args("plan is required for this step"))?).map_err(CommandError::invalid_args)
}

fn invocation_json(invocation: &whmm_native_patches::helper::Invocation) -> Json {
    obj([
        ("command", text(&invocation.command)),
        ("args", list(invocation.args.iter().map(|arg| text(arg)).collect())),
        ("helperPath", text(&invocation.helper_path)),
        ("launcher", text(invocation.launcher.name())),
    ])
}

fn run_step(args: &NativePatchesProtocolRunArgs) -> Result<Json, CommandError> {
    let host = ProtocolHost::new(args);
    let platform = Platform::parse(args.platform.as_deref().unwrap_or("win32"));
    let game_arguments = args.game_argument_units.clone().unwrap_or_default();
    match args.step.as_str() {
        "writeFiles" => {
            let plan = protocol_plan(args)?;
            let app_data = PathBuf::from(required(&args.app_data_path, "appDataPath")?);
            let working = required(&args.game_working_directory, "gameWorkingDirectory")?;
            Ok(match write_launch_files(&WriteFilesInput { plan: &plan, app_data_path: &app_data, platform: &platform, game_arguments: &game_arguments, game_working_directory: working }) {
                Ok(files) => obj([("files", files_json(&files))]),
                Err(message) => obj([("error", error_json(&message))]),
            })
        }
        "ensureHelper" => {
            let app_data = PathBuf::from(required(&args.app_data_path, "appDataPath")?);
            let source = PathBuf::from(required(&args.helper_resource_path, "helperResourcePath")?);
            Ok(match ensure_helper_in_app_data(&app_data, &source) {
                Ok(path) => obj([("helperPath", text(&path.to_string_lossy()))]),
                Err(message) => obj([("error", error_json(&message))]),
            })
        }
        "resolveInvocation" => {
            let app_data = PathBuf::from(required(&args.app_data_path, "appDataPath")?);
            let source = PathBuf::from(required(&args.helper_resource_path, "helperResourcePath")?);
            let files = LaunchFiles::in_directory(Path::new(required(&args.run_directory, "runDirectory")?));
            let outcome = resolve_launch_invocation(&host, &InvocationInput { app_data_path: &app_data, helper_resource_path: &source, plan_files: &files, platform: &platform, steam_id: required(&args.steam_id, "steamId")? });
            Ok(obj([
                ("result", match outcome {
                    Ok(invocation) => invocation_json(&invocation),
                    Err(message) => obj([("error", error_json(&message))]),
                }),
                ("finderCalls", list(host.finder_calls.borrow().clone())),
                ("probeCalls", list(host.probe_calls.borrow().clone())),
            ]))
        }
        "launchHelper" => {
            let plan = protocol_plan(args)?;
            let app_data = PathBuf::from(required(&args.app_data_path, "appDataPath")?);
            let working = required(&args.game_working_directory, "gameWorkingDirectory")?;
            let files = write_launch_files(&WriteFilesInput { plan: &plan, app_data_path: &app_data, platform: &Platform::Win32, game_arguments: &[], game_working_directory: working }).map_err(CommandError::invalid_args)?;
            let launcher = match args.test_launcher.as_deref() {
                Some("protontricks") => Launcher::Protontricks,
                Some("flatpak-protontricks") => Launcher::FlatpakProtontricks,
                _ => Launcher::Windows,
            };
            let invocation = whmm_native_patches::helper::Invocation { command: "fake-helper".into(), args: vec!["--fake".into()], helper_path: "fake-helper".into(), launcher };
            let mut timings = Timings::default();
            if let Some(timeout) = args.test_timeout_ms {
                timings.activation_timeout_ms = timeout as u64;
            }
            let result = launch_helper(&host, &HelperLaunch { invocation: &invocation, files: &files, run_id: &plan.run_id, cwd: working }, &timings);
            Ok(obj([
                ("result", launch_result_json(&result)),
                ("spawns", list(host.spawns.borrow().clone())),
                ("attemptCallbacks", Json::from(0usize)),
                ("skipped", list(Vec::new())),
                ("removed", Json::Obj(Default::default())),
            ]))
        }
        "launchPlan" => {
            let plan = protocol_plan(args)?;
            let app_data = PathBuf::from(required(&args.app_data_path, "appDataPath")?);
            let working = required(&args.game_working_directory, "gameWorkingDirectory")?;
            let source = PathBuf::from(required(&args.helper_resource_path, "helperResourcePath")?);
            let skipped = RefCell::new(Vec::new());
            let attempts = Cell::new(0usize);
            let outcome = launch_plan(
                &host,
                &LaunchPlanInput { plan: &plan, app_data_path: &app_data, platform: &platform, steam_id: required(&args.steam_id, "steamId")?, game_arguments: &game_arguments, game_working_directory: working, helper_resource_path: &source, timings: Timings::default() },
                &mut |notice| skipped.borrow_mut().push(notice_json(&notice)),
                &mut |_| attempts.set(attempts.get() + 1),
            );
            let removed: whmm_core::json::JsonObject = host.snapshots.borrow().iter().cloned().collect();
            Ok(obj([
                ("result", outcome_json(&outcome)),
                ("spawns", list(host.spawns.borrow().clone())),
                ("attemptCallbacks", Json::from(attempts.get())),
                ("skipped", list(skipped.into_inner())),
                ("removed", Json::Obj(removed)),
            ]))
        }
        "messages" => {
            let cases = args.message_cases.clone().unwrap_or_default();
            let messages = cases
                .iter()
                .map(|case| {
                    let packages: Vec<NativePatchIdentity> = case
                        .packages
                        .iter()
                        .map(|item| NativePatchIdentity { package_id: item.package_id.clone(), package_name: item.package_name.clone(), source_pack_path: item.source_pack_path.clone(), source_mod_name: item.source_mod_name.clone() })
                        .collect();
                    let outcome = match case.outcome.as_str() {
                        "skipped" => Outcome::Skipped,
                        "unknown" => Outcome::Unknown,
                        _ => Outcome::Stopped,
                    };
                    text(&native_patch_user_message(&packages, outcome))
                })
                .collect();
            Ok(obj([("messages", list(messages))]))
        }
        other => Err(CommandError::invalid_args(format!("unknown protocol step '{other}'"))),
    }
}

/// Runs one step of the helper protocol (see the module comment). Blocks on a worker thread: the launch steps wait.
#[specta::specta]
pub async fn native_patches_protocol_run(ctx: CommandContext, args: NativePatchesProtocolRunArgs) -> Result<NativePatchesProtocolRunResult, CommandError> {
    let result = ctx.backend().spawn_cpu(move || run_step(&args)).await??;
    Ok(NativePatchesProtocolRunResult { engine: "rust".into(), result_json: result.to_json_string() })
}

pub fn commands() -> Vec<Command> {
    collect_commands![native_patches_protocol_run]
}
