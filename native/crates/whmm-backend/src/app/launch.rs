//! The game launch (`startGame`, T6a1: the launch core). Shell-agnostic: it reads the
//! game and folders from [`AppState`], sends `handleLog` / `addToast` to the main window through the state's event
//! queue, reports its outcome to the control hub (`app_control/hub.rs`) and asks the shell to quit through
//! [`crate::events::EventSink::exit_requested`] for close-on-play.
//!
//! What this slice covers: the single-flight guard shared with the hub, cancellation on quit
//! ([`crate::backend::Backend::cancel_launch`]), the running-game refusal, the game and folders captured once and
//! compared again before the process starts, enabled-mod sorting, the working-directory lines, the modding-folder pack
//! copy, the mod list (`used_mods.txt`, falling back to `my_mods.txt`), the launch plan (Windows: the executable;
//! Linux: steam, flatpak, snap and protontricks candidates, probed off the async threads), `steam_appid.txt` and
//! starting the process with the early-exit rule.
//!
//! The orchestrator includes pack preparation, launch flows, native patches, workshop staging and optimizer cleanup.
//! The shell calls [`AppApi::start_game`].
use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use whmm_core::json::Json;

use super::epic;
use super::games;
use super::state::AppState;
use super::AppApi;
use crate::app_control::hub::{LaunchOutcome, LaunchSlot};
use crate::backend::{Backend, CancelToken};
use crate::error::CommandError;
use types::{LaunchMod, LaunchOptions};
use crate::launch_io::{
    self, ExtraModListLine, ModdingPackCopy, StageModdingPacksArgs, StageModdingPacksResult,
    StartProcessResult,
};

/// `GAME_ALREADY_RUNNING_MESSAGE` (`src/utility/gameLaunch.ts`).
pub const GAME_ALREADY_RUNNING_MESSAGE: &str =
    "The game is already running. Close it before launching again (the headless launch with restart stops it first).";
/// A second launch while one is in progress.
pub const LAUNCH_IN_PROGRESS_MESSAGE: &str = "A game launch is already in progress.";
/// `NO_LINUX_LAUNCHER_MESSAGE`.
pub const NO_LINUX_LAUNCHER_MESSAGE: &str =
    "Unable to launch the game: no usable native, Flatpak, Snap, or Protontricks Steam launcher was found.";
const STOPPED_MESSAGE: &str = "The launch stopped before the game started.";
const CANCELED_MESSAGE: &str = "The game launch was canceled.";
/// `WORKSHOP_MOD_STAGING_FOLDER`: where staged Workshop mods go (T6a4 owns the staging itself).
const WORKSHOP_MOD_STAGING_FOLDER: &str = "whmm_copied_mods";
/// Where the flows write their packs (`whmm_flows` of the game folder).
const WHMM_FLOWS_FOLDER: &str = "whmm_flows";

#[cfg(windows)]
const PROCESS_PLATFORM: &str = "win32";
#[cfg(not(windows))]
const PROCESS_PLATFORM: &str = "linux";

/// How the game is started: `Direct` runs the executable (Windows, and any non-Linux system), `Linux` goes through a
/// Steam front end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchPlatform {
    Direct,
    Linux,
}

/// What a launch needs from the machine, injectable so tests can run it on a disposable game folder.
#[derive(Clone)]
pub struct LaunchEnv {
    pub platform: LaunchPlatform,
    /// The `PATH` the Linux launchers are searched on (`None`: the process environment).
    pub search_path: Option<OsString>,
    /// `earlyExitMs` of `launchGame`.
    pub early_exit_ms: u32,
    /// The limit of the flatpak/snap availability probes.
    pub probe_timeout: Duration,
    /// Ask the OS process list as well as the polled flag whether the game runs (tests turn it off: the list is
    /// machine-wide and parallel tests start look-alike processes).
    pub check_process_list: bool,
    /// How long close-on-play waits before it asks the shell to quit.
    pub close_delay: Duration,
    /// Called with a step name at the points where a test may cancel or change the world (`captured`,
    /// `option-pack-retry`, `before-mod-list`, `before-start`).
    pub checkpoint: Option<Checkpoint>,
    /// How long the option pack write waits between lock retries (`OPTION_PACK_RETRY_DELAY_MS`).
    pub option_pack_retry_delay: Duration,
    /// The limit of the Mixer startpos build (`WORKER_TIMEOUT_MS`).
    pub mixer_timeout: Duration,
    /// The LuaSocket DLL to copy (`None`: the packaged copy beside the executable, else `tools/luaSocket`).
    pub lua_socket_dll: Option<PathBuf>,
    /// The mimalloc DLL to copy (`None`: the packaged copy beside the executable, else `tools/mimalloc`).
    pub mimalloc_dll: Option<PathBuf>,
    /// Stops the game when the option pack stays locked (`None`: `taskkill` / `pkill`; T6b1 owns the real one).
    pub terminate_game: Option<Arc<dyn Fn() + Send + Sync>>,
    /// `-new Date().getTimezoneOffset()` for the flows' clock (`utcOffsetMinutes` in the request JSON); `None`: UTC.
    pub utc_offset_minutes: Option<f64>,
    /// The native patch helper to run in place of the packaged one (tests use the fake helper). `None`: the packaged copy
    /// (`<exe dir>/resources` or `<exe dir>`), else `tools/nativePatchHelper` of the repository. T6c owns the packaging.
    pub native_patch_helper: Option<PathBuf>,
    /// `process.platform` as the helper protocol sees it (`None`: the real one). Tests on Linux use `win32` to run the
    /// fake helper directly.
    pub native_patch_platform: Option<String>,
    /// The WH3AssetHost executable the optimizer runs (`None`: `WH3_ASSET_HOST_PATH`, the packaged copy, the development copies).
    pub asset_host: Option<PathBuf>,
    /// The vanilla compression table (`None`: the packaged copy or the repository's `scripts/out`).
    pub compression_csv: Option<PathBuf>,
    /// The processes, URL opening and starting of the Epic Games launch handoff.
    pub epic: Arc<dyn epic_launch::EpicHost>,
    /// How long Epic has to start the game, and how often its processes are looked at.
    pub epic_timeout: Duration,
    pub epic_poll: Duration,
}

pub type Checkpoint = Arc<dyn Fn(&str) + Send + Sync>;

impl LaunchEnv {
    pub fn production() -> Self {
        Self {
            platform: if cfg!(target_os = "linux") {
                LaunchPlatform::Linux
            } else {
                LaunchPlatform::Direct
            },
            search_path: None,
            early_exit_ms: 1500,
            probe_timeout: Duration::from_secs(3),
            check_process_list: true,
            close_delay: Duration::from_secs(5),
            checkpoint: None,
            option_pack_retry_delay: Duration::from_millis(500),
            mixer_timeout: Duration::from_secs(180),
            lua_socket_dll: None,
            mimalloc_dll: None,
            terminate_game: None,
            utc_offset_minutes: None,
            native_patch_helper: None,
            native_patch_platform: None,
            asset_host: None,
            compression_csv: None,
            epic: Arc::new(epic_launch::SystemEpicHost),
            epic_timeout: Duration::from_secs(90),
            epic_poll: Duration::from_millis(200),
        }
    }

    fn at(&self, step: &str) {
        if let Some(checkpoint) = &self.checkpoint {
            checkpoint(step);
        }
    }
}

/// The renderer's arguments of `startGame`.
pub struct StartGameRequest {
    /// The renderer's `Mod[]` (every mod; the enabled ones launch).
    mods: Vec<LaunchMod>,
    options: LaunchOptions,
    /// A save to load (`game_startup_mode campaign_load <save> ;`).
    pub save_name: Option<String>,
    /// The staging run id the renderer generated.
    pub run_id: Option<String>,
    /// The window that started the launch; only it may cancel or skip the staging.
    pub sender_id: Option<String>,
    /// A staging run the shell owns (the foreground optimizer run) is active: a launch that stages is refused.
    pub external_staging_run: bool,
    /// Explicit resource paths of the shell (WH3AssetHost and the vanilla compression table).
    pub asset_host_path: Option<String>,
    pub compression_csv_path: Option<String>,
    /// The shell's time zone offset for flow execution.
    pub utc_offset_minutes: Option<f64>,
}

impl StartGameRequest {
    /// `{ "mods": [...], "options": {...}, "saveName"?: string, "runId"?: string }`.
    pub fn from_json(text: &str) -> Result<Self, CommandError> {
        let value = Json::parse(text).map_err(|error| {
            CommandError::invalid_args(format!("The launch request is not valid JSON: {error}"))
        })?;
        let mods = value
            .get("mods")
            .and_then(Json::as_arr)
            .ok_or_else(|| CommandError::invalid_args("The launch request has no mods array"))?
            .iter()
            .map(LaunchMod::from_json)
            .collect();
        let options = LaunchOptions::from_json(value.get("options").unwrap_or(&Json::Null));
        let text_of = |key: &str| value.get(key).and_then(Json::as_str).map(str::to_owned);
        Ok(Self {
            mods,
            options,
            save_name: text_of("saveName"),
            run_id: text_of("runId"),
            sender_id: text_of("senderId"),
            external_staging_run: value.get("externalStagingRun").is_some_and(Json::is_truthy),
            asset_host_path: text_of("assetHostPath"),
            compression_csv_path: text_of("compressionCsvPath"),
            utc_offset_minutes: match value.get("utcOffsetMinutes") {
                Some(Json::Num(offset)) => Some(*offset),
                _ => None,
            },
        })
    }
}

/// What `startGame` ended with (the same facts the control hub gets).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartGameResult {
    pub started: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// What this launch changed about the staging cleanup the game's exit owes (`workshopStagingCleanupPending` and
    /// `workshopStagingCleanupGamePath`); the shells that keep that state themselves apply it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub staging_cleanup: Option<StagingCleanup>,
    /// The savings line of this launch's optimizer run (`lastOptimizerRunText`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_optimizer_run_text: Option<String>,
}

/// `{ pending, gamePath? }`: the staging folder of `gamePath` is removed after the game exits, or no removal is owed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StagingCleanup {
    pub pending: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub game_path: Option<String>,
}

impl StartGameResult {
    fn started() -> Self {
        Self {
            started: true,
            message: None,
            staging_cleanup: None,
            last_optimizer_run_text: None,
        }
    }

    fn failed(message: impl Into<String>) -> Self {
        Self {
            started: false,
            message: Some(message.into()),
            staging_cleanup: None,
            last_optimizer_run_text: None,
        }
    }
}

/// The launch in progress, so a quit can cancel it.
#[derive(Default)]
pub(crate) struct LaunchHost {
    active: Mutex<Option<CancelToken>>,
    /// The Workshop staging run, the cleanup the game's exit owes and the optimizer's last savings line.
    pub(crate) staging: staging::StagingHost,
}

impl LaunchHost {
    fn set(&self, token: Option<CancelToken>) {
        *self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = token;
    }

    /// Cancels the launch in progress (and the close-on-play wait of the last one).
    pub(crate) fn cancel(&self) {
        let token = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        if let Some(token) = token {
            token.cancel();
        }
    }
}

impl Backend {
    /// Cancels the game launch in progress, if any: the application is quitting. A game that already started is not
    /// touched. Called from the shell's quit handler.
    pub fn cancel_launch(&self) {
        self.shared.app.launch.cancel();
    }

    /// Cancels an in-flight launch and waits for its cleanup, bounded by the shell's quit deadline.
    pub async fn cancel_launch_and_wait(&self, timeout: Duration) {
        let waiter = self.shared.app_control.wait_for_active_launch();
        self.cancel_launch();
        if let Some(mut waiter) = waiter {
            let _ = tokio::time::timeout(timeout, &mut waiter.rx).await;
        }
    }
}

impl AppApi<'_> {
    /// Terminates the current game's process without relying on a shell-side process utility.
    pub async fn terminate_game(&self) -> Result<(), CommandError> {
        let game = self.state().current_game();
        let Some(process_name) = games::process_name(&game) else {
            return Err(CommandError::invalid_args("The current game has no process name"));
        };
        let process_name = process_name.to_owned();
        let platform = if cfg!(windows) { "win32" } else if cfg!(target_os = "macos") { "darwin" } else { "linux" };
        self.backend
            .spawn_cpu(move || crate::launch_io::terminate_game_process(&process_name, platform))
            .await?
    }

    /// `startGame` (see the module comment for what runs and what is still a seam). `request_json` is
    /// `{ mods, options, saveName?, runId? }`; the result is `{ started, message? }`.
    pub async fn start_game(&self, request_json: &str) -> Result<String, CommandError> {
        let request = StartGameRequest::from_json(request_json)?;
        let mut env = LaunchEnv::production();
        env.asset_host = request.asset_host_path.as_ref().map(PathBuf::from);
        env.compression_csv = request.compression_csv_path.as_ref().map(PathBuf::from);
        env.utc_offset_minutes = request.utc_offset_minutes;
        let result = start_game(self.backend, request, env).await;
        serde_json::to_string(&result).map_err(|error| CommandError::internal(error.to_string()))
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The orchestrator

/// The game and its folders as they were when the launch began.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Captured {
    game: String,
    game_path: String,
    data_folder: String,
    /// The game is an Epic Games Store install.
    epic: bool,
}

fn capture(state: &AppState) -> Option<Captured> {
    let game = state.current_game();
    let (game_path, data_folder, is_epic) = state.read(|inner| {
        let paths = inner
            .fields
            .get("gamesToGameFolderPaths")
            .and_then(|all| all.get(&game));
        let text = |key: &str| {
            paths
                .and_then(|paths| paths.get(key))
                .and_then(Json::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        (text("gamePath"), text("dataFolder"), paths.and_then(Json::as_obj).is_some_and(epic::is_epic))
    });
    (!game_path.is_empty() && !data_folder.is_empty()).then_some(Captured {
        game,
        game_path,
        data_folder,
        epic: is_epic,
    })
}

struct Launch<'a> {
    backend: &'a Backend,
    state: &'a Arc<AppState>,
    env: &'a LaunchEnv,
    token: CancelToken,
    slot: LaunchSlot,
    reporter: Reporter,
    /// `nativePatchContributionsHandle` / `nativePatchPlanHandle`: native patch data in backend memory, dropped when
    /// the launch ends whatever its outcome.
    contributions_handle: Option<String>,
    plan_handle: Option<String>,
    /// `nativeHelperMayBeRunning`: the helper may still hold or have started the game, so the launch files and the
    /// staged mods stay where they are.
    helper_may_run: bool,
    /// Workshop staging of this launch.
    staging: staging::LaunchStaging,
}

/// What the launch tells the user, cloneable into the worker threads that report while they work.
#[derive(Clone)]
struct Reporter {
    state: Arc<AppState>,
    last_error: Arc<Mutex<Option<String>>>,
}

impl Reporter {
    fn log(&self, text: &str) {
        self.state.send_to_main("handleLog", &text);
    }

    fn toast(&self, kind: &str, message: &str) {
        self.toasts(kind, std::slice::from_ref(&message.to_owned()));
    }

    /// One toast with several messages.
    fn toasts(&self, kind: &str, messages: &[String]) {
        let toast = serde_json::json!({ "type": kind, "messages": messages, "startTime": super::log::now_ms() });
        self.state.send_to_main("addToast", &toast);
    }

    /// `reportGameLaunchError(message, error, userMessage)`: the log line says `message`, the toast and the outcome
    /// `user_message`.
    fn report_error_with(&self, message: &str, user_message: &str) {
        *self
            .last_error
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(user_message.to_owned());
        log::error!("{message}");
        self.log(message);
        self.toast("warning", user_message);
    }

    fn last_error(&self) -> Option<String> {
        self.last_error
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

impl Launch<'_> {
    fn log(&self, text: &str) {
        self.reporter.log(text);
    }

    fn toast(&self, kind: &str, message: &str) {
        self.reporter.toast(kind, message);
    }

    /// `reportGameLaunchError`: log line, warning toast, and the message the outcome carries.
    fn report_error(&mut self, message: &str) {
        self.reporter.report_error_with(message, message);
    }

    fn last_error(&self) -> Option<String> {
        self.reporter.last_error()
    }

    fn finish(mut self, result: StartGameResult) -> StartGameResult {
        if result.started {
            self.slot.report(LaunchOutcome {
                started: true,
                message: None,
            });
        } else {
            let message = result
                .message
                .clone()
                .or_else(|| self.reporter.last_error())
                .unwrap_or_else(|| STOPPED_MESSAGE.to_owned());
            self.slot.report(LaunchOutcome {
                started: false,
                message: Some(message),
            });
        }
        self.backend.shared.app.launch.set(None);
        result
    }

    fn canceled(&self) -> bool {
        self.token.is_cancelled()
    }
}

/// Runs one launch. Never fails: every problem is a result, a toast and an outcome.
pub(crate) async fn start_game(
    backend: &Backend,
    request: StartGameRequest,
    env: LaunchEnv,
) -> StartGameResult {
    let state = &backend.shared.app;
    // Preparing a launch reads and writes packs, off the pool as well.
    let _collect = crate::backend::CollectAfter;
    let Some(slot) = backend.shared.app_control.try_begin_launch() else {
        state.send_to_main("handleLog", &LAUNCH_IN_PROGRESS_MESSAGE);
        let toast = serde_json::json!({ "type": "warning", "messages": [LAUNCH_IN_PROGRESS_MESSAGE], "startTime": super::log::now_ms() });
        state.send_to_main("addToast", &toast);
        // A launch that stages tells its progress card too (`alreadyRunning`), as the second staging run did.
        if request.options.staging_mode != "disabled" {
            let run_id = staging::run_id_for(request.run_id.as_deref());
            staging::send_already_running(state, &run_id);
        }
        // Not this launch's outcome to report: the running one owns it.
        return StartGameResult::failed(LAUNCH_IN_PROGRESS_MESSAGE);
    };
    let token = CancelToken::new();
    state.launch.set(Some(token.clone()));
    let mut launch = Launch {
        backend,
        state,
        env: &env,
        token,
        slot,
        reporter: Reporter {
            state: state.clone(),
            last_error: Arc::new(Mutex::new(None)),
        },
        contributions_handle: None,
        plan_handle: None,
        helper_may_run: false,
        staging: staging::LaunchStaging::default(),
    };
    let mut result = run(&mut launch, &request).await;
    staging::finish(&mut launch, &result).await;
    result.staging_cleanup = launch.staging.cleanup_change.clone().map(|change| StagingCleanup {
        pending: change.is_some(),
        game_path: change,
    });
    result.last_optimizer_run_text = launch.staging.optimizer_run_text();
    // `discardNativePatchHandle` in the `finally`: a handle the prepare or the launch did not consume.
    for handle in [
        launch.contributions_handle.take(),
        launch.plan_handle.take(),
    ]
    .into_iter()
    .flatten()
    {
        crate::native_patch_handles::discard(&handle);
    }
    let started = result.started;
    let close_on_play = started && request.options.closed_on_play;
    let token = launch.token.clone();
    let result = launch.finish(result);
    if close_on_play {
        // The outcome is out; the wait for quitting runs on its own, and a quit cancels it.
        let state = state.clone();
        let (delay, host_token) = (env.close_delay, token.clone());
        state.launch.set(Some(token));
        tokio::spawn(async move {
            tokio::select! {
                () = tokio::time::sleep(delay) => state.sink.exit_requested(),
                () = host_token.cancelled() => {}
            }
        });
    }
    result
}

async fn run(launch: &mut Launch<'_>, request: &StartGameRequest) -> StartGameResult {
    let backend = launch.backend;
    let state = launch.state.clone();

    // 1. The running-game refusal, before anything is written: the polled flag, then the process list.
    if let Some(message) = already_running(launch).await {
        launch.log(&message);
        launch.toast("warning", &message);
        return StartGameResult::failed(message);
    }
    if launch.canceled() {
        return StartGameResult::failed(CANCELED_MESSAGE);
    }

    // 1b. A launch that stages gets its run record (and is refused while another staging run is active).
    if let Err(early) = staging::begin_run(
        launch,
        &request.options,
        request.run_id.as_deref(),
        request.sender_id.as_deref(),
        request.external_staging_run,
    ) {
        return early;
    }

    // 2. The game and its folders, once. A missing game folder or data folder ends the launch without a toast.
    let Some(captured) = capture(&state) else {
        return StartGameResult::failed(STOPPED_MESSAGE);
    };
    let Some(info) = games::game(&captured.game) else {
        return StartGameResult::failed(STOPPED_MESSAGE);
    };
    launch.env.at("captured");
    // The options the game does not support are switched off for this launch.
    let mut options = request.options.clone();
    options.strip_unsupported(&captured.game);

    // 3. The mods to load, in load order (the load order rules refine the name sort).
    let enabled_in_ui: Vec<LaunchMod> = request
        .mods
        .iter()
        .filter(|m| m.is_enabled)
        .cloned()
        .collect();
    let sorted = LaunchMod::sorted(&state, enabled_in_ui.clone());
    // Workshop staging, compression and the optimizer (the working-directory lines change with what was staged).
    if let Err(early) = staging::stage_mods(launch, &captured, &options, &sorted).await {
        return early;
    }
    // Modding-folder packs, the option pack (LuaSocket, units as generals, Mixer) and the data overwrite packs.
    let prepared = match prep::prepare_packs(launch, &captured, &mut options, sorted).await {
        Ok(prepared) => prepared,
        Err(early) => return early,
    };
    // Flows (they read `prepared.sorted_mods` and `prepared.pack_path_substitutes`), then the packs they replaced leave
    // the list.
    let flows = match flow::run_flows(launch, &captured, &enabled_in_ui, &prepared, &options).await
    {
        Ok(flows) => flows,
        Err(early) => return early,
    };
    launch.contributions_handle = flows.contributions_handle.clone();
    let replaced_pack_paths: HashSet<String> = flows.replaced_pack_paths.iter().cloned().collect();
    let (loaded, held_back) = apply_flow_replacements(
        &prepared.mods_to_load,
        |m| m.path_str().unwrap_or_default(),
        &prepared.overwrite_entries,
        |entry| entry.source_path.as_str(),
        &replaced_pack_paths,
    );
    let mut extras: Vec<ExtraModListLine> = prepared.extras;
    for entry in &held_back {
        extras.push(ExtraModListLine::Mod {
            name_units: entry.name.encode_utf16().collect(),
        });
    }
    // The flow packs, in a directory of their own.
    if !flows.created_flow_packs.is_empty() {
        let linux_bit = if launch.env.platform == LaunchPlatform::Linux {
            "Z:"
        } else {
            ""
        };
        extras.push(ExtraModListLine::Directory {
            path_units: format!(
                "{linux_bit}{}",
                Path::new(&captured.game_path)
                    .join(WHMM_FLOWS_FOLDER)
                    .display()
            )
            .encode_utf16()
            .collect(),
        });
        for pack in &flows.created_flow_packs {
            let name = pack.rsplit(['/', '\\']).next().unwrap_or(pack);
            log::info!("Added flow pack to mod list: {name}");
            extras.push(ExtraModListLine::Mod {
                name_units: name.encode_utf16().collect(),
            });
        }
    }

    // 4. The mod list's working-directory lines and names.
    let linux_bit = if launch.env.platform == LaunchPlatform::Linux {
        "Z:"
    } else {
        ""
    };
    let destination = launch.staging_destination(&captured.game_path);
    let mut working_directory_lines = build_working_directory_lines(&WorkingDirectoryInput {
        data_folder: &captured.data_folder,
        destination_path: &destination,
        staged_mod_names: &launch.staging.staged_mod_names,
        real_data_pack_names: &launch.staging.real_data_pack_names,
        path_prefix: linux_bit,
        staged_directories: &launch.staging.staged_directories,
        mods: &loaded,
    });

    // 5. Modding-folder packs are copied into the data folder; a newer copy there stops the launch.
    if let Some(early) = stage_modding_packs(launch, &captured, &loaded).await {
        return early;
    }

    // The low-detail copies: of the mods' assets listed before every mod, so that they win over the mods' own, of the
    // game's listed last, so that every other pack wins over them.
    let low_detail = if options.low_detail_assets {
        let mods = low_detail::ModsInput {
            listed: low_detail_listed(launch, &captured, &options, &prepared.sorted_mods, &loaded, &held_back),
            flow_packs: flows.created_flow_packs.clone(),
            sharp_sources: low_detail_listed(launch, &captured, &options, &prepared.sorted_mods, &prepared.sorted_mods, &[])
                .into_iter()
                .zip(&prepared.sorted_mods)
                .filter(|(listed, _)| listed.sharp)
                .map(|(_, m)| m.path.clone())
                .collect(),
            replaced_pack_paths: flows.replaced_pack_paths.clone(),
            shrink_mods: options.low_detail_mod_assets,
        };
        Some(mods)
    } else {
        None
    };
    let Ok(low_detail) = low_detail::prepare(launch, &captured, request, low_detail).await else {
        launch.clean_staging_after_failed_launch().await;
        return StartGameResult::failed(CANCELED_MESSAGE);
    };
    working_directory_lines.extend(low_detail.directory);
    extras.extend(low_detail.last);

    // 6. The mod list file.
    launch.env.at("before-mod-list");
    if launch.canceled() {
        return StartGameResult::failed(CANCELED_MESSAGE);
    }
    launch.log("writing used_mods.txt");
    let list = {
        let (game, game_path) = (captured.game.clone(), PathBuf::from(&captured.game_path));
        let working: Vec<Vec<u16>> = working_directory_lines
            .iter()
            .map(|line| line.encode_utf16().collect())
            .collect();
        let names: Vec<Vec<u16>> = low_detail
            .first
            .into_iter()
            .chain(loaded.iter().map(|m| m.name.clone()))
            .map(|name| name.encode_utf16().collect())
            .collect();
        backend
            .spawn_cpu(move || {
                let text = launch_io::build_structured_mod_list(working, names, extras);
                launch_io::write_mod_list(&game_path, &text, &game)
            })
            .await
    };
    let mod_list_file = match list {
        Ok(Ok(written)) => {
            if written.used_fallback {
                launch.log("failed writing to used_mods.txt, trying to use my_mods.txt");
            }
            written.file_name
        }
        Ok(Err(error)) => {
            // A failure of the fallback too: logged only, the outcome stays generic (as the TypeScript catch did).
            log::error!("Could not write the mod list: {error}");
            launch.clean_staging_after_failed_launch().await;
            return StartGameResult::failed(STOPPED_MESSAGE);
        }
        Err(error) => {
            log::error!("Could not write the mod list: {}", error.message);
            return StartGameResult::failed(STOPPED_MESSAGE);
        }
    };

    // 7. The executable.
    let executable = Path::new(&captured.game_path).join(info.process);
    if !executable.exists() {
        launch.report_error(&format!(
            "Game executable not found: {}",
            executable.display()
        ));
        launch.clean_staging_after_failed_launch().await;
        return StartGameResult::failed(launch.last_error().unwrap_or_default());
    }

    // 8. What to run. Linux probes run external programs, so the plan is made on a CPU thread.
    let plan_request = PlanRequest {
        executable: executable.to_string_lossy().into_owned(),
        steam_id: info.steam_id.to_owned(),
        mod_list_file,
        save_name: request.save_name.clone().filter(|name| !name.is_empty()),
    };
    let plan = {
        let request = PlanRequest {
            executable: plan_request.executable.clone(),
            steam_id: plan_request.steam_id.clone(),
            mod_list_file: plan_request.mod_list_file.clone(),
            save_name: plan_request.save_name.clone(),
        };
        let env = launch.env.clone();
        match backend
            .spawn_cpu(move || resolve_launch_plan(&request, &env))
            .await
        {
            Ok(plan) => plan,
            Err(error) => LaunchPlan::Error(error.message),
        }
    };

    // 9. steam_appid.txt (a failure is a warning; the launch goes on).
    if !captured.epic && matches!(captured.game.as_str(), "attila" | "rome2" | "shogun2") {
        write_steam_appid(launch, &captured, info.steam_id).await;
    }
    launch.log("starting game:");
    if let LaunchPlan::Launch(candidates) = &plan {
        for candidate in candidates {
            let description = describe(candidate);
            log::info!("Game launch candidate: {description}");
            launch.log(&description);
        }
    }

    // 10. Nothing changed under the launch? Then start the process.
    launch.env.at("before-start");
    if launch.canceled() {
        launch.clean_staging_after_failed_launch().await;
        return StartGameResult::failed(CANCELED_MESSAGE);
    }
    if capture(&state).as_ref() != Some(&captured) {
        launch.report_error("The game or its folders changed while preparing the launch.");
        launch.clean_staging_after_failed_launch().await;
        return StartGameResult::failed(launch.last_error().unwrap_or_default());
    }
    // Steam may wait for the game's prefix to be free: nothing of ours may be running in it.
    if launch.env.platform == LaunchPlatform::Linux {
        stop_prefix_runs(backend).await;
    }
    // WH3 hands the packs to the native patch helper, which starts the game itself when a patch applies.
    let mut failure_user_message: Option<String> = None;
    // An Epic game is handed over through the Epic launcher instead of being started directly (Windows).
    let by_epic = captured.epic && launch.env.platform == LaunchPlatform::Direct;
    let started = if captured.game == "wh3" {
        let staged_view = launch.staging.view();
        let input = native::NativeInput {
            captured: &captured,
            executable: &executable,
            mod_list_file: &plan_request.mod_list_file,
            save_name: plan_request.save_name.as_deref(),
            mods: &loaded,
            overwrite_entries: &held_back,
            substitutes: &prepared.pack_path_substitutes,
            temp_pack: prepared.temp_pack_path.as_deref(),
            created_flow_packs: &flows.created_flow_packs,
            request_mods: &request.mods,
            staging: &staged_view,
            epic: by_epic,
        };
        match native::launch_wh3(launch, &input).await {
            native::NativeResult::Started => Ok(()),
            native::NativeResult::Failed(early) => return early,
            native::NativeResult::Unpatched if by_epic => match start_by_epic(launch, &captured, &executable, &plan_request).await {
                Ok(started) => started,
                Err(early) => return early,
            },
            native::NativeResult::Unpatched => {
                start_plain(backend, plan, &captured, launch.env.early_exit_ms).await
            }
            native::NativeResult::LaunchFailed {
                message,
                user_message,
            } => {
                failure_user_message = Some(user_message);
                Err(message)
            }
        }
    } else if by_epic {
        match start_by_epic(launch, &captured, &executable, &plan_request).await {
            Ok(started) => started,
            Err(early) => return early,
        }
    } else {
        start_plain(backend, plan, &captured, launch.env.early_exit_ms).await
    };
    if let Err(message) = started {
        let message = if message.is_empty() {
            "Game launch failed.".to_owned()
        } else {
            message
        };
        let user_message = failure_user_message.unwrap_or_else(|| message.clone());
        launch.reporter.report_error_with(&message, &user_message);
        launch.clean_staging_after_failed_launch().await;
        return StartGameResult::failed(user_message);
    }

    // The staged mods are removed after the game exits, when the option is on. (The shell resets what the launch made
    // stale: the pack and compatibility data it holds.)
    staging::note_launch_started(launch, &captured.game_path);
    StartGameResult::started()
}

/// The Epic handoff. `Err` ends a canceled launch; a failure is reported like any other start failure.
async fn start_by_epic(
    launch: &mut Launch<'_>,
    captured: &Captured,
    executable: &Path,
    plan: &PlanRequest,
) -> Result<Result<(), String>, StartGameResult> {
    let args = game_arguments(&plan.mod_list_file, plan.save_name.as_deref());
    match epic_launch::start_game(launch, captured, executable, args).await {
        Ok(()) => Ok(Ok(())),
        Err(epic_launch::EpicError::Failed(message)) => Ok(Err(message)),
        Err(epic_launch::EpicError::Canceled) => {
            launch.clean_staging_after_failed_launch().await;
            Err(StartGameResult::failed(CANCELED_MESSAGE))
        }
    }
}

/// `checkGameNotRunning`: the polled flag, then the process list (whose failure only logs).
async fn already_running(launch: &Launch<'_>) -> Option<String> {
    let polled = launch.state.read(|inner| {
        inner
            .fields
            .get("isWH3Running")
            .is_some_and(Json::is_truthy)
    });
    if polled {
        return Some(GAME_ALREADY_RUNNING_MESSAGE.to_owned());
    }
    if !launch.env.check_process_list {
        return None;
    }
    let game = launch.state.current_game();
    let name = games::process_name(&game)?;
    match launch
        .backend
        .spawn_cpu(move || launch_io::find_game_processes(name, PROCESS_PLATFORM))
        .await
    {
        Ok(Ok(pids)) if !pids.is_empty() => Some(GAME_ALREADY_RUNNING_MESSAGE.to_owned()),
        Ok(Ok(_)) => None,
        Ok(Err(error)) | Err(error) => {
            log::error!("Could not check for a running game: {}", error.message);
            None
        }
    }
}

/// The mods' packs as the game loads them, in the order of the mod list (the option pack, which the launch writes and
/// which holds no assets, aside): what the low-detail copies of the mods' assets are made of.
fn low_detail_listed(
    launch: &Launch<'_>,
    captured: &Captured,
    options: &LaunchOptions,
    sorted_mods: &[LaunchMod],
    loaded: &[LaunchMod],
    held_back: &[prep::OverwritePack],
) -> Vec<low_detail::ListedMod> {
    let staging = launch.staging.view();
    let data_folder = normalize_path(&captured.data_folder);
    // with or without `.pack`, which the name of a modding folder may lack
    let pack_name = |name: &str| name.to_lowercase().trim_end_matches(".pack").to_owned();
    let excluded: HashSet<String> = options.low_detail_excluded_mods.iter().map(|name| pack_name(name)).collect();
    let listed = |m: &LaunchMod| {
        let path = native::loaded_pack_path(m, &staging, &captured.data_folder);
        let in_data = Path::new(&path)
            .parent()
            .is_some_and(|folder| normalize_path(&folder.to_string_lossy()) == data_folder);
        let data = m.is_in_data || m.is_in_modding || m.is_from_modding_folder() || in_data;
        low_detail::ListedMod {
            sharp: (options.low_detail_skip_data_mods && data) || excluded.contains(&pack_name(&m.name)),
            generated: m.is_from_modding_folder(),
            path: PathBuf::from(path),
        }
    };
    let overwrites = held_back.iter().filter_map(|entry| {
        let source = sorted_mods.iter().find(|m| m.path_str() == Some(entry.source_path.as_str()));
        // a data overwrite copy stays as sharp as the pack it was made from
        source.map(|m| low_detail::ListedMod {
            path: PathBuf::from(&entry.target_path),
            generated: true,
            ..listed(m)
        })
    });
    loaded.iter().map(listed).chain(overwrites).collect()
}

/// `stageLaunchModdingPacks`: enabled modding-folder packs go into the data folder. `Some` ends the launch.
async fn stage_modding_packs(
    launch: &mut Launch<'_>,
    captured: &Captured,
    mods: &[LaunchMod],
) -> Option<StartGameResult> {
    let sources: Vec<&LaunchMod> = mods.iter().filter(|m| m.is_in_modding).collect();
    if sources.is_empty() {
        return None;
    }
    let copies: Vec<ModdingPackCopy> = sources
        .iter()
        .map(|m| ModdingPackCopy {
            source_units: m.path.encode_utf16().collect(),
            target_units: Path::new(&captured.data_folder)
                .join(&m.name)
                .to_string_lossy()
                .encode_utf16()
                .collect(),
        })
        .collect();
    let outcome = launch
        .backend
        .spawn_cpu(move || launch_io::stage_modding_packs(StageModdingPacksArgs { copies }))
        .await;
    match outcome {
        Ok(Ok(StageModdingPacksResult::Staged)) => None,
        Ok(Ok(StageModdingPacksResult::TargetNewer { copy_index })) => {
            let blocked = sources
                .get(copy_index as usize)
                .map_or_else(String::new, |m| m.name.clone());
            let message = format!("Mod {blocked} in modding is older than the one in data!");
            launch.toast("warning", &message);
            log::error!("Mod {blocked} is older than the one in data, user needs to resolve this!");
            launch.clean_staging_after_failed_launch().await;
            Some(StartGameResult::failed(STOPPED_MESSAGE))
        }
        Ok(Err(error)) | Err(error) => {
            log::error!("Could not copy the modding packs: {}", error.message);
            launch.clean_staging_after_failed_launch().await;
            Some(StartGameResult::failed(STOPPED_MESSAGE))
        }
    }
}

/// Stops the background optimizer, a visual check and the preview host, and waits for their WH3AssetHost processes to end.
async fn stop_prefix_runs(backend: &Backend) {
    let scheduler = &backend.shared.workshop_optimizer_background;
    scheduler.hold_for_launch();
    crate::workshop_optimizer::visual_check::cancel_running();
    let done = scheduler.cancel();
    backend.shared.asset_host_manager.suspend().await;
    let stopped = async {
        if let Some(mut done) = done {
            let _ = done.wait_for(|finished| *finished).await;
        }
        while crate::asset_host_proton::active_runs() > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    };
    if tokio::time::timeout(std::time::Duration::from_secs(15), stopped).await.is_err() {
        log::warn!("A WH3AssetHost run did not stop before the game launch.");
    }
    tokio::time::sleep(crate::asset_host_proton::settle_time()).await;
}

async fn write_steam_appid(launch: &Launch<'_>, captured: &Captured, steam_id: &str) {
    let path = Path::new(&captured.game_path).join("steam_appid.txt");
    let text = steam_id.to_owned();
    let target = path.clone();
    let written = launch
        .backend
        .spawn_cpu(move || std::fs::write(target, text))
        .await;
    let error = match written {
        Ok(Ok(())) => return,
        Ok(Err(error)) => error.to_string(),
        Err(error) => error.message,
    };
    let message = format!(
        "Could not write steam_appid.txt ({}): {error}",
        path.display()
    );
    log::error!("Failed to create steam_appid.txt: {error}");
    launch.log(&message);
    launch.toast("warning", &message);
}

/// `launchNormally`.
async fn start_plain(
    backend: &Backend,
    plan: LaunchPlan,
    captured: &Captured,
    early_exit_ms: u32,
) -> Result<(), String> {
    match plan {
        LaunchPlan::Error(message) => Err(message),
        LaunchPlan::Launch(candidates) => {
            start_candidates(backend, candidates, &captured.game_path, early_exit_ms).await
        }
    }
}

async fn start_candidates(
    backend: &Backend,
    candidates: Vec<Candidate>,
    cwd: &str,
    early_exit_ms: u32,
) -> Result<(), String> {
    let mut failures: Vec<String> = Vec::new();
    for candidate in candidates {
        let (command, args, cwd) = (
            candidate.command.clone(),
            candidate.args.clone(),
            PathBuf::from(cwd),
        );
        let result = backend
            .spawn_cpu(move || launch_io::start_process(&command, &args, &cwd, early_exit_ms))
            .await;
        match result {
            Ok(StartProcessResult::Started) => return Ok(()),
            Ok(StartProcessResult::Failed {
                error,
                spawn_failed,
            }) => {
                let error = if error.is_empty() {
                    "failed to start".to_owned()
                } else {
                    error
                };
                failures.push(format!("{}: {error}", candidate.launcher));
                if !spawn_failed {
                    break;
                }
            }
            Err(error) => {
                failures.push(format!("{}: {}", candidate.launcher, error.message));
                break;
            }
        }
    }
    Err(format!(
        "Unable to launch the game. {}",
        failures.join("; ")
    ))
}

// ---------------------------------------------------------------------------------------------------------------
// Mods and the mod list

struct WorkingDirectoryInput<'a> {
    data_folder: &'a str,
    destination_path: &'a str,
    staged_mod_names: &'a [String],
    real_data_pack_names: &'a [String],
    path_prefix: &'a str,
    /// Already resolved and lower-cased.
    staged_directories: &'a [String],
    mods: &'a [LaunchMod],
}

/// A path as Node's `path.resolve`/`path.relative` compare it: separators unified, `.` and `..` folded, case folded on
/// Windows.
fn normalize_path(path: &str) -> String {
    let unified = path.replace('\\', "/");
    let absolute = unified.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for part in unified.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if parts.last().is_some_and(|last| *last != "..") {
                    parts.pop();
                } else if !absolute {
                    parts.push("..");
                }
            }
            other => parts.push(other),
        }
    }
    let joined = format!("{}{}", if absolute { "/" } else { "" }, parts.join("/"));
    if cfg!(windows) {
        joined.to_lowercase()
    } else {
        joined
    }
}

/// `buildWorkshopStagingWorkingDirectoryLines`: the `add_working_directory` lines of the mod list, in first-use order.
fn build_working_directory_lines(input: &WorkingDirectoryInput<'_>) -> Vec<String> {
    let staged_folders: HashSet<&str> = input
        .staged_directories
        .iter()
        .map(String::as_str)
        .collect();
    let staged_names: HashSet<String> = input
        .staged_mod_names
        .iter()
        .map(|name| name.to_lowercase())
        .collect();
    let data_names: HashSet<String> = input
        .real_data_pack_names
        .iter()
        .map(|name| name.to_lowercase())
        .collect();
    let mut directories: Vec<String> = Vec::new();
    let mut add = |directory: String| {
        if !directories.contains(&directory) {
            directories.push(directory);
        }
    };
    if !staged_names.is_empty() {
        add(format!("{}{}", input.path_prefix, input.destination_path));
    }
    let data_folder = normalize_path(input.data_folder);
    for m in input.mods {
        let name = m.name.to_lowercase();
        if m.is_in_modding {
            continue;
        }
        if m.is_workshop && (staged_names.contains(&name) || data_names.contains(&name)) {
            continue;
        }
        let resolved = normalize_path(&m.mod_directory).to_lowercase();
        if !staged_folders.is_empty() && staged_folders.contains(resolved.as_str()) {
            continue;
        }
        if normalize_path(&m.mod_directory) == data_folder {
            continue;
        }
        add(format!("{}{}", input.path_prefix, m.mod_directory));
    }
    directories
        .into_iter()
        .map(|directory| format!("add_working_directory \"{directory}\";"))
        .collect()
}

/// `applyFlowReplacements`: a pack a flow replaced wholesale leaves the mod list, and the overwrite copy held back for
/// it goes with it. A pack whose replacement was withheld is not in `replaced_pack_paths`, so it stays.
pub(crate) fn apply_flow_replacements<M: Clone, E: Clone>(
    mods: &[M],
    mod_path: impl Fn(&M) -> &str,
    overwrite_entries: &[E],
    entry_source_path: impl Fn(&E) -> &str,
    replaced_pack_paths: &HashSet<String>,
) -> (Vec<M>, Vec<E>) {
    (
        mods.iter()
            .filter(|m| !replaced_pack_paths.contains(mod_path(m)))
            .cloned()
            .collect(),
        overwrite_entries
            .iter()
            .filter(|entry| !replaced_pack_paths.contains(entry_source_path(entry)))
            .cloned()
            .collect(),
    )
}

// ---------------------------------------------------------------------------------------------------------------
// The launch plan

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Candidate {
    pub launcher: &'static str,
    pub command: String,
    pub args: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LaunchPlan {
    Launch(Vec<Candidate>),
    Error(String),
}

pub(crate) struct PlanRequest {
    pub executable: String,
    pub steam_id: String,
    /// `used_mods.txt` or `my_mods.txt`.
    pub mod_list_file: String,
    pub save_name: Option<String>,
}

/// `buildGameLaunchArguments`: separate argv values (the semicolons are game arguments).
fn game_arguments(mod_list_file: &str, save_name: Option<&str>) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(save) = save_name {
        args.extend(["game_startup_mode", "campaign_load"].map(str::to_owned));
        args.push(save.to_owned());
        args.push(";".to_owned());
    }
    args.push(format!("{mod_list_file};"));
    args
}

/// `findExecutableOnPath`: the first `PATH` entry with a regular file of that name that this user can execute
/// (symbolic links are followed; a directory of that name does not count).
fn find_executable_on_path(command: &str, search_path: &OsString) -> Option<PathBuf> {
    std::env::split_paths(search_path)
        .filter(|directory| !directory.as_os_str().is_empty())
        .map(|directory| directory.join(command))
        .find(|candidate| {
            std::fs::metadata(candidate).is_ok_and(|meta| meta.is_file())
                && is_executable(candidate)
        })
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    std::ffi::CString::new(path.as_os_str().as_bytes())
        // SAFETY: a valid NUL-terminated path; `access` only reads it.
        .is_ok_and(|path| unsafe { libc::access(path.as_ptr(), libc::X_OK) } == 0)
}

#[cfg(not(unix))]
fn is_executable(_path: &Path) -> bool {
    true
}

/// `isLinuxLauncherAvailable`: steam and protontricks always; flatpak and snap only when Steam is installed beneath
/// them (`flatpak info com.valvesoftware.Steam`, `snap list steam`), within `timeout`.
pub(crate) fn launcher_available(launcher: &str, executable: &Path, timeout: Duration) -> bool {
    let args: &[&str] = match launcher {
        "flatpak" => &["info", "com.valvesoftware.Steam"],
        "snap" => &["list", "steam"],
        _ => return true,
    };
    let mut probe = std::process::Command::new(executable);
    probe.args(args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    whmm_core::host_env::restore(&mut probe);
    let Ok(mut child) = probe.spawn() else {
        return false;
    };
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

/// `resolveGameLaunchPlan`.
pub(crate) fn resolve_launch_plan(request: &PlanRequest, env: &LaunchEnv) -> LaunchPlan {
    let game_args = game_arguments(&request.mod_list_file, request.save_name.as_deref());
    if env.platform != LaunchPlatform::Linux {
        return LaunchPlan::Launch(vec![Candidate {
            launcher: "direct",
            command: request.executable.clone(),
            args: game_args,
        }]);
    }
    let search_path = env
        .search_path
        .clone()
        .or_else(|| std::env::var_os("PATH"))
        .unwrap_or_default();
    let find = |command: &str, launcher: &'static str| {
        find_executable_on_path(command, &search_path)
            .filter(|path| launcher_available(launcher, path, env.probe_timeout))
    };
    let with_game_args = |prefix: &[&str]| -> Vec<String> {
        prefix
            .iter()
            .map(|part| (*part).to_owned())
            .chain(game_args.iter().cloned())
            .collect()
    };
    let id = request.steam_id.as_str();
    let mut candidates = Vec::new();
    if let Some(path) = find("steam", "steam") {
        candidates.push(Candidate {
            launcher: "steam",
            command: path.to_string_lossy().into_owned(),
            args: with_game_args(&["-applaunch", id]),
        });
    }
    // Flatpak Steam does not necessarily expose a `steam` executable to native applications.
    if let Some(path) = find("flatpak", "flatpak") {
        candidates.push(Candidate {
            launcher: "flatpak",
            command: path.to_string_lossy().into_owned(),
            args: with_game_args(&["run", "com.valvesoftware.Steam", "-applaunch", id]),
        });
    }
    if let Some(path) = find("snap", "snap") {
        candidates.push(Candidate {
            launcher: "snap",
            command: path.to_string_lossy().into_owned(),
            args: with_game_args(&["run", "steam", "-applaunch", id]),
        });
    }
    // Protontricks remains a fallback for systems where no Steam CLI is on PATH.
    if let Some(path) = find("protontricks-launch", "protontricks-launch") {
        candidates.push(Candidate {
            launcher: "protontricks-launch",
            command: path.to_string_lossy().into_owned(),
            args: with_game_args(&["--cwd-app", "--appid", id, &request.executable]),
        });
    }
    if candidates.is_empty() {
        LaunchPlan::Error(NO_LINUX_LAUNCHER_MESSAGE.to_owned())
    } else {
        LaunchPlan::Launch(candidates)
    }
}

/// `[command, ...args].map(JSON.stringify).join(" ")`.
fn describe(candidate: &Candidate) -> String {
    std::iter::once(&candidate.command)
        .chain(candidate.args.iter())
        .map(|part| serde_json::to_string(part).unwrap_or_default())
        .collect::<Vec<_>>()
        .join(" ")
}

#[path = "launch_epic.rs"]
pub mod epic_launch;
#[path = "launch_flows.rs"]
mod flow;
#[path = "launch_low_detail.rs"]
mod low_detail;
#[path = "launch_native.rs"]
mod native;
#[path = "launch_prep.rs"]
mod prep;
#[path = "launch_staging.rs"]
mod staging;
#[path = "launch_types.rs"]
mod types;

#[cfg(test)]
#[path = "launch_tests.rs"]
mod tests;
#[cfg(test)]
#[path = "launch_types_tests.rs"]
mod types_tests;
