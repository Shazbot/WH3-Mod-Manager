//! One-shot `WH3AssetHost.exe` runs on Linux, through Protontricks in the game's Proton prefix (experimental).
//!
//! The host runs with `protontricks -c "exec wine ..."`, not `protontricks-launch`: that one starts the program with
//! `wine start`, which gives it a console of its own, so its standard output never reaches us.
//!
//! Everything that differs from Windows is done here, at the runner boundary: the request file and the vanilla index
//! get `Z:\` paths, the paths in the host's answers are turned back, and the planning, cache and comparison code sees
//! only Linux paths.
#![cfg_attr(windows, allow(dead_code))]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use whmm_core::json::{Json, JsonObject};
use whmm_core::vanilla_pack_files_cache::{Entry, VanillaPackFilesCache};
use whmm_native_patches::helper::protontricks::{find_protontricks, flatpak_run_args, Protontricks};

use crate::workshop_optimizer::host_lines::parse_host_version_line;

const STEAM_APP_ID: &str = "1142710";
const INDEX_PATH_KEY: &str = "vanillaFileIndexPath";
/// The same index in the `serve` protocol's `initialize`.
const SERVE_INDEX_KEY: &str = "vanillaPackFilesCachePath";

/// Whether `executable` is a Windows program that this system can only run under Proton. A native program or script
/// (a development build of the host, a test double) is started directly.
pub(crate) fn needs_proton(executable: &Path) -> bool {
    use std::io::Read;
    if cfg!(windows) {
        return false;
    }
    let mut magic = [0u8; 2];
    std::fs::File::open(executable).and_then(|mut file| file.read_exact(&mut magic)).is_ok() && &magic == b"MZ"
}

/// Native `protontricks`, else the Flatpak. Runs `flatpak info` in the second case (at most 3 s).
pub(crate) fn find() -> Option<Protontricks> {
    use whmm_native_patches::helper::host::{find_executable_on_path, probe_flatpak_protontricks};
    find_protontricks("protontricks", find_executable_on_path, probe_flatpak_protontricks)
}

/// `/a/b` as Wine sees it: `Z:\a\b`. Anything else (virtual pack paths, options) is left alone.
pub(crate) fn to_wine(path: &str) -> Option<String> {
    path.starts_with('/').then(|| format!("Z:{}", path.replace('/', "\\")))
}

/// `Z:\a\b` back to `/a/b`.
pub(crate) fn from_wine(path: &str) -> Option<String> {
    let rest = path.strip_prefix("Z:").or_else(|| path.strip_prefix("z:"))?;
    (rest.starts_with('\\') || rest.starts_with('/')).then(|| rest.replace('\\', "/"))
}

fn map_strings(value: &Json, map: fn(&str) -> Option<String>) -> Json {
    match value {
        Json::Str(text) => Json::Str(map(text).unwrap_or_else(|| text.clone())),
        Json::Arr(items) => Json::Arr(items.iter().map(|item| map_strings(item, map)).collect()),
        Json::Obj(object) => {
            let mut mapped = JsonObject::new();
            for (key, item) in object.iter() {
                mapped.insert(key.clone(), map_strings(item, map));
            }
            Json::Obj(mapped)
        }
        other => other.clone(),
    }
}

/// A line of the host's protocol with Linux paths; `None` for everything else on stdout (Proton and Wine noise).
pub(crate) fn host_line(line: &str) -> Option<(String, String)> {
    let value = Json::parse(line.trim()).ok()?;
    let kind = value.get("type").and_then(Json::as_str)?.to_string();
    if !matches!(kind.as_str(), "progress" | "result" | "probe" | "check" | "error") {
        return None;
    }
    let mapped = map_strings(&value, from_wine);
    let text = if mapped == value { line.to_string() } else { mapped.to_json_string() };
    Some((kind, text))
}

/// The host's `--version` answer: `<version> output=<n> scan=<n> ...`.
pub(crate) fn is_version_line(line: &str) -> bool {
    line.trim().starts_with(|first: char| first.is_ascii_digit()) && parse_host_version_line(line).is_some()
}

/// Proton can exit with 0 and lose the output: what a run of `args` must have answered. `None`: it did.
pub(crate) fn missing_answer(args: &[String], seen: &[String], version_text: &str) -> Option<&'static str> {
    let has = |kind: &str| seen.iter().any(|item| item == kind);
    if has("error") {
        return None;
    }
    match args.first().map(String::as_str) {
        Some("--version") => version_text.is_empty().then_some("version"),
        Some("check") => (!has("check")).then_some("check"),
        _ => (!has("result") && !has("probe")).then_some("result"),
    }
}

/// What a failure message is made of: stderr without the noise of a successful run, then what else came on stdout
/// (Protontricks prints its own errors there). The message takes the last lines, so stdout goes last.
pub(crate) fn failure_tail(stderr: &str, stdout: &[String]) -> String {
    let noise = |line: &str| {
        line.is_empty()
            || line.contains("fixme:")
            || line.starts_with("pressure-vessel-")
            || line.starts_with("protontricks - ")
            || line.starts_with("fsync: ")
            || line.starts_with("esync: ")
    };
    let mut lines: Vec<&str> = stderr.lines().map(str::trim).filter(|line| !noise(line)).collect();
    lines.extend(stdout.iter().map(String::as_str));
    lines.join("\n")
}

/// One argument of a POSIX shell command line.
pub(crate) fn shell_quote(argument: &str) -> String {
    format!("'{}'", argument.replace('\'', r"'\''"))
}

/// The command `protontricks -c` runs. `wine` is the wrapper Protontricks puts first on `PATH`; `exec` leaves one
/// process less to stop.
pub(crate) fn wine_command(executable: &str, args: &[String]) -> String {
    let mut command = format!("exec wine {}", shell_quote(executable));
    for argument in args {
        command.push(' ');
        command.push_str(&shell_quote(argument));
    }
    command
}

/// The program and arguments that run `command` in the game's prefix. No background wineserver: it would outlive the
/// run and Steam waits for the prefix before it starts the game.
pub(crate) fn invocation(protontricks: &Protontricks, grants: &[String], command: String) -> (String, Vec<String>) {
    let (program, mut args) = match protontricks {
        Protontricks::Native(program) => (program.clone(), Vec::new()),
        Protontricks::Flatpak(flatpak) => (flatpak.clone(), flatpak_run_args(grants, "protontricks")),
    };
    args.extend(["--no-background-wineserver".to_string(), "-c".to_string(), command, STEAM_APP_ID.to_string()]);
    (program, args)
}

/// The folders the Flatpak may see: `true` where the run writes.
#[derive(Default)]
pub(crate) struct Grants(BTreeMap<String, bool>);

impl Grants {
    fn folder(&mut self, folder: &Path, writes: bool) {
        // Every Workshop item has a folder of its own; grant the folder of all of them once.
        let workshop = folder.parent().filter(|parent| parent.ends_with(format!("content/{STEAM_APP_ID}")));
        let folder = workshop.unwrap_or(folder).to_string_lossy().into_owned();
        if folder.is_empty() || folder == "/" {
            return;
        }
        *self.0.entry(folder).or_insert(false) |= writes;
    }

    /// The whole filesystem Flatpak can share, read only: for a run that does not know yet which packs it will open.
    fn host_read_only(&mut self) {
        self.0.entry("host".to_string()).or_insert(false);
    }

    fn parent(&mut self, file: &str, writes: bool) {
        if let Some(parent) = Path::new(file).parent() {
            self.folder(parent, writes);
        }
    }

    /// `--filesystem` values; a `:` in a path is escaped as Flatpak reads it.
    pub(crate) fn specs(&self) -> Vec<String> {
        self.0.iter().map(|(folder, writes)| format!("{}:{}", folder.replace(':', r"\:"), if *writes { "rw" } else { "ro" })).collect()
    }

    fn add_request(&mut self, request: &Json) {
        let text = |key: &str| request.get(key).and_then(Json::as_str);
        if let Some(folder) = text("gameDirectory") {
            self.folder(Path::new(folder), false);
        }
        for key in ["sourcePackPath", "dbSchemaPath", INDEX_PATH_KEY] {
            if let Some(file) = text(key) {
                self.parent(file, false);
            }
        }
        for key in ["consumerPackPaths", "dependencyPackPaths", "probeSources"] {
            for file in request.get(key).and_then(Json::as_arr).into_iter().flatten().filter_map(Json::as_str) {
                self.parent(file, false);
            }
        }
        for key in ["outputPackPath", "reportPath"] {
            if let Some(file) = text(key) {
                self.parent(file, true);
            }
        }
        if let Some(folder) = text("cacheDirectory") {
            self.folder(Path::new(folder), true);
        }
    }
}

/// The copy of the vanilla index keyed by the `Z:\` pack paths the host looks up, beside the original. Written again
/// when the original changed (the copy carries its modification time). `None`: there is no readable original, and the
/// host reports that itself.
pub(crate) fn derived_index(original: &Path) -> Result<Option<PathBuf>, String> {
    let Ok(modified) = std::fs::metadata(original).and_then(|metadata| metadata.modified()) else {
        return Ok(None);
    };
    let derived = original.with_extension("wine.bin");
    if std::fs::metadata(&derived).and_then(|metadata| metadata.modified()).is_ok_and(|stamp| stamp == modified) {
        return Ok(Some(derived));
    }
    let Some(entries) = VanillaPackFilesCache::open_path(original).ok().and_then(|cache| cache.decode_all()) else {
        return Ok(None);
    };
    let entries: Vec<(String, Entry)> = entries.into_iter().map(|(path, entry)| (to_wine(&path).unwrap_or(path), entry)).collect();
    let bytes = whmm_core::zstd_codec::compress(&whmm_core::vanilla_pack_files_cache::encode(&entries)?, 1)?;
    let temporary = original.with_extension(format!("wine-{}.tmp", whmm_native_patches::helper::host::random_uuid()));
    let written = (|| {
        use std::io::Write;
        let mut file = std::fs::File::create(&temporary)?;
        file.write_all(&bytes)?;
        file.set_modified(modified)?;
        drop(file);
        std::fs::rename(&temporary, &derived)
    })();
    if let Err(error) = written {
        let _ = std::fs::remove_file(&temporary);
        return Err(format!("Could not write the vanilla index for Proton: {error}"));
    }
    Ok(Some(derived))
}

/// Rewrites the request file for the host and notes the folders it needs.
pub(crate) fn prepare_request(request_path: &Path, grants: &mut Grants) -> Result<(), String> {
    let failed = |error: String| format!("Could not prepare the WH3AssetHost request for Proton: {error}");
    let text = std::fs::read_to_string(request_path).map_err(|error| failed(error.to_string()))?;
    let mut request = Json::parse(&text).map_err(|error| failed(error.to_string()))?;
    let index = request.get(INDEX_PATH_KEY).and_then(Json::as_str).map(str::to_owned);
    if let Some(derived) = index.map(|path| derived_index(Path::new(&path))).transpose()?.flatten() {
        if let Json::Obj(object) = &mut request {
            object.insert(INDEX_PATH_KEY, Json::Str(derived.to_string_lossy().into_owned()));
        }
    }
    grants.add_request(&request);
    grants.parent(&request_path.to_string_lossy(), false);
    std::fs::write(request_path, map_strings(&request, to_wine).to_json_string()).map_err(|error| failed(error.to_string()))
}

/// The host as copied into the app-data folder, which the Flatpak can be given access to. Copied again when the
/// bundled file changed (size or modification time).
pub(crate) fn copy_host(app_data: &Path, source: &Path) -> Result<PathBuf, String> {
    let folder = app_data.join("assetHost");
    let target = folder.join("WH3AssetHost.exe");
    let failed = |error: std::io::Error| format!("Could not copy WH3AssetHost.exe to '{}': {error}", target.display());
    let original = std::fs::metadata(source).map_err(failed)?;
    let modified = original.modified().map_err(failed)?;
    let current = std::fs::metadata(&target)
        .is_ok_and(|copy| copy.len() == original.len() && copy.modified().is_ok_and(|stamp| stamp == modified));
    if !current {
        std::fs::create_dir_all(&folder).map_err(failed)?;
        let temporary = folder.join(format!("{}.tmp", whmm_native_patches::helper::host::random_uuid()));
        let copied = std::fs::copy(source, &temporary)
            .and_then(|_| std::fs::File::options().write(true).open(&temporary)?.set_modified(modified))
            .and_then(|()| std::fs::rename(&temporary, &target));
        if let Err(error) = copied {
            let _ = std::fs::remove_file(&temporary);
            return Err(failed(error));
        }
    }
    Ok(target)
}

/// What to start for the host's command line `args` (a verb and its options).
pub(crate) struct Prepared {
    pub program: String,
    pub args: Vec<String>,
}

pub(crate) fn prepare(protontricks: &Protontricks, app_data: Option<&Path>, executable: &Path, args: &[String]) -> Result<Prepared, String> {
    let executable = match app_data {
        Some(app_data) => copy_host(app_data, executable)?,
        None => executable.to_path_buf(),
    };
    let mut grants = Grants::default();
    grants.parent(&executable.to_string_lossy(), false);
    let mut host_args = Vec::new();
    let mut rest = args.iter();
    while let Some(argument) = rest.next() {
        match argument.as_str() {
            // The host cancels itself at once when it cannot find that process, and it cannot see Linux processes.
            "--parent-pid" => {
                rest.next();
            }
            "--request" => {
                let path = rest.next().ok_or("--request needs a file")?;
                prepare_request(Path::new(path), &mut grants)?;
                host_args.push(argument.clone());
                host_args.push(to_wine(path).unwrap_or_else(|| path.clone()));
            }
            _ => host_args.push(argument.clone()),
        }
    }
    let executable = executable.to_string_lossy();
    let command = wine_command(&to_wine(&executable).unwrap_or_else(|| executable.to_string()), &host_args);
    let (program, args) = invocation(protontricks, &grants.specs(), command);
    Ok(Prepared { program, args })
}

/// Turns the absolute paths of a `serve` request into the ones Wine sees. Only `initialize` carries any: the other
/// commands name virtual pack paths and paths below the output root.
pub(crate) fn serve_request_fields(command: &str, fields_json: &str) -> Result<String, String> {
    if command != "initialize" {
        return Ok(fields_json.to_string());
    }
    let failed = |error: String| format!("Could not prepare the WH3AssetHost request for Proton: {error}");
    let mut request = Json::parse(fields_json).map_err(|error| failed(error.to_string()))?;
    let index = request.get(SERVE_INDEX_KEY).and_then(Json::as_str).map(str::to_owned);
    let derived = index.map(|path| derived_index(Path::new(&path))).transpose()?.flatten();
    if let Json::Obj(object) = &mut request {
        if let Some(derived) = derived {
            object.insert(SERVE_INDEX_KEY, Json::Str(derived.to_string_lossy().into_owned()));
        }
        for key in ["packPaths", "outputRoot", SERVE_INDEX_KEY] {
            if let Some(value) = object.get(key).map(|value| map_strings(value, to_wine)) {
                object.insert(key, value);
            }
        }
    }
    Ok(request.to_json_string())
}

/// A `serve` response with Linux paths. Virtual pack paths and relative paths do not start with `Z:`.
pub(crate) fn serve_response(payload: String) -> String {
    match Json::parse(&payload) {
        Ok(value) => {
            let mapped = map_strings(&value, from_wine);
            if mapped == value { payload } else { mapped.to_json_string() }
        }
        // The session core has already accepted it; leave anything unexpected for the manager to report.
        Err(_) => payload,
    }
}

/// How the host is started in `serve --connect` mode.
#[cfg(unix)]
pub(crate) struct ServeLaunch {
    pub(crate) command: tokio::process::Command,
    /// Through Protontricks: paths are translated and the run is stopped as a process group.
    pub(crate) proton: bool,
}

/// A Windows host runs under Proton; anything else (a native build, a test double) is started directly. Blocking.
#[cfg(unix)]
pub(crate) fn serve_launch(
    executable: &Path,
    app_data: &Path,
    connect_file: &Path,
    find: impl FnOnce() -> Option<Protontricks>,
) -> Result<ServeLaunch, String> {
    let connect_file = connect_file.to_string_lossy();
    if !needs_proton(executable) {
        let args = ["serve".to_string(), "--connect".to_string(), connect_file.into_owned()];
        let mut command = crate::asset_host_run::host_command(executable, &args, false);
        command.stdout(std::process::Stdio::null());
        return Ok(ServeLaunch { command, proton: false });
    }
    let protontricks = find().ok_or("Protontricks was not found.")?;
    let executable = copy_host(app_data, executable)?.to_string_lossy().into_owned();
    let mut grants = Grants::default();
    // The output root is below the app data and is replaced before the first export, so grant its parent.
    grants.folder(app_data, true);
    grants.host_read_only();
    let args = [
        "serve".to_string(),
        "--connect".to_string(),
        to_wine(&connect_file).unwrap_or_else(|| connect_file.clone().into_owned()),
    ];
    let command = wine_command(&to_wine(&executable).unwrap_or(executable.clone()), &args);
    let (program, args) = invocation(&protontricks, &grants.specs(), command);
    let command = crate::asset_host_run::host_command(Path::new(&program), &args, false);
    Ok(ServeLaunch { command, proton: true })
}

#[cfg(unix)]
pub(crate) use run::{active_runs, run, settle_time, stop, Group};

#[cfg(windows)]
pub(crate) fn active_runs() -> usize {
    0
}

#[cfg(windows)]
pub(crate) fn settle_time() -> std::time::Duration {
    std::time::Duration::ZERO
}

#[cfg(unix)]
mod run {
    use std::future::Future;
    use std::path::{Path, PathBuf};
    use std::pin::Pin;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    use tokio::io::{AsyncBufReadExt, BufReader};
    use whmm_native_patches::helper::protontricks::Protontricks;

    use crate::asset_host_run::{host_command, read_tail, tail_text, AssetHostExit, HostEvent};
    use crate::error::CommandError;
    use crate::steam_worker::{exit_of, spawn_error};

    const MAX_STDERR_CHARS: usize = 16 * 1024;
    /// How long the pipes are still read after the launcher ended: processes Wine leaves running can keep them open.
    const DRAIN_AFTER_EXIT: Duration = Duration::from_secs(5);
    const STOP_GRACE: Duration = Duration::from_secs(3);
    /// The wineserver and the container stay for about 2 s after Protontricks has ended.
    const LINGER: Duration = Duration::from_millis(2500);
    /// The last lines of stdout that are neither protocol nor version, kept for a failure message.
    const MAX_OTHER_LINES: usize = 5;

    static ACTIVE: AtomicUsize = AtomicUsize::new(0);
    static LAST_END: Mutex<Option<Instant>> = Mutex::new(None);

    /// How much longer the prefix may be busy with a run that just ended.
    pub(crate) fn settle_time() -> Duration {
        let last = LAST_END.lock().ok().and_then(|last| *last);
        last.map_or(Duration::ZERO, |ended| LINGER.saturating_sub(ended.elapsed()))
    }

    /// How many host runs under Proton are alive.
    pub(crate) fn active_runs() -> usize {
        ACTIVE.load(Ordering::SeqCst)
    }

    /// The process group of one run. Dropped before the run ended (the future was dropped), it kills the group:
    /// `kill_on_drop` would stop only the launcher.
    pub(crate) struct Group {
        id: libc::pid_t,
        /// The launcher has exited by itself: what is left of the group is not killed.
        pub(crate) done: bool,
    }

    impl Group {
        pub(crate) fn new(id: libc::pid_t) -> Self {
            ACTIVE.fetch_add(1, Ordering::SeqCst);
            Self { id, done: false }
        }

        /// Signal 0 only asks whether any process of the group is left.
        #[allow(unsafe_code)]
        fn signal(&self, signal: libc::c_int) -> bool {
            // SAFETY: `killpg` takes no pointers. The group is the one this run created.
            self.id > 1 && unsafe { libc::killpg(self.id, signal) } == 0
        }
    }

    impl Drop for Group {
        fn drop(&mut self) {
            if !self.done {
                self.signal(libc::SIGKILL);
            }
            if let Ok(mut last) = LAST_END.lock() {
                *last = Some(Instant::now());
            }
            ACTIVE.fetch_sub(1, Ordering::SeqCst);
        }
    }

    #[allow(unsafe_code)]
    fn lower_group_priority(group: libc::pid_t) {
        // SAFETY: no pointers. Best effort; processes started later inherit the value.
        unsafe {
            libc::setpriority(libc::PRIO_PGRP, group as libc::id_t, 10);
        }
    }

    /// Runs the host as `asset_host_run::run_host` does, with the differences of Proton: a process group of its own,
    /// only protocol lines and the version line taken from stdout, and exit code 0 without an answer is an error.
    pub(crate) async fn run<C: Future<Output = ()> + Send>(
        protontricks: Protontricks,
        app_data: Option<PathBuf>,
        executable: &Path,
        args: &[String],
        low_priority: bool,
        mut on_event: Box<dyn FnMut(HostEvent) + Send>,
        cancel: C,
    ) -> Result<AssetHostExit, CommandError> {
        let prepare = {
            let (executable, args) = (executable.to_path_buf(), args.to_vec());
            tokio::task::spawn_blocking(move || super::prepare(&protontricks, app_data.as_deref(), &executable, &args))
        };
        let prepared = prepare
            .await
            .map_err(|error| CommandError::internal(error.to_string()))?
            .map_err(CommandError::internal)?;
        let mut cancel: Pin<Box<C>> = Box::pin(cancel);
        let program = PathBuf::from(&prepared.program);
        let mut command = host_command(&program, &prepared.args, false);
        command.process_group(0);
        let mut child = command.spawn().map_err(|error| spawn_error(&program, &error))?;
        let pid = child.id();
        let mut group = Group::new(pid.and_then(|pid| libc::pid_t::try_from(pid).ok()).unwrap_or(0));
        if low_priority {
            lower_group_priority(group.id);
        }
        on_event(HostEvent::Started(pid));
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let mut seen: Vec<String> = Vec::new();
        let mut version_text = String::new();
        let mut other: Vec<String> = Vec::new();
        let stderr_bytes = Mutex::new(Vec::new());
        let status = {
            let pipes = async {
                let out = async {
                    let Some(stdout) = stdout else { return };
                    let mut reader = BufReader::new(stdout);
                    let mut buffer = Vec::new();
                    loop {
                        buffer.clear();
                        match reader.read_until(b'\n', &mut buffer).await {
                            Ok(0) | Err(_) => return,
                            Ok(_) => {}
                        }
                        let line = String::from_utf8_lossy(&buffer);
                        let line = line.trim_end_matches(['\r', '\n']);
                        if let Some((kind, line)) = super::host_line(line) {
                            if kind != "progress" {
                                seen.push(kind);
                            }
                            on_event(HostEvent::Line(line));
                        } else if super::is_version_line(line) {
                            version_text = line.trim().to_string();
                        } else if !line.trim().is_empty() {
                            if other.len() == MAX_OTHER_LINES {
                                other.remove(0);
                            }
                            other.push(line.trim().to_string());
                        }
                    }
                };
                let err = async {
                    if let Some(stderr) = stderr {
                        read_tail(stderr, MAX_STDERR_CHARS, &stderr_bytes).await;
                    }
                };
                tokio::join!(out, err);
            };
            let finished = async {
                tokio::pin!(pipes);
                let early = tokio::select! {
                    status = child.wait() => Some(status),
                    () = &mut pipes => None,
                };
                match early {
                    Some(status) => {
                        let _ = tokio::time::timeout(DRAIN_AFTER_EXIT, &mut pipes).await;
                        status
                    }
                    None => child.wait().await,
                }
            };
            tokio::select! {
                status = finished => Some(status),
                () = &mut cancel => None,
            }
        };
        let Some(status) = status else {
            stop(&mut group, &mut child).await;
            return Err(CommandError::cancelled());
        };
        group.done = true;
        let exit = exit_of(status.map_err(|error| CommandError::internal(format!("WH3AssetHost wait failed: {error}")))?);
        let stderr = tail_text(&stderr_bytes.into_inner().unwrap_or_else(|poisoned| poisoned.into_inner()), MAX_STDERR_CHARS);
        let stderr_tail = super::failure_tail(&stderr, &other);
        let last_lines = || {
            let lines: Vec<&str> = stderr_tail.lines().collect();
            lines[lines.len().saturating_sub(3)..].join(" ")
        };
        if exit.code != Some(0) {
            log::warn!("WH3AssetHost under Proton failed ({:?}). stderr: {stderr} stdout: {other:?}", exit.code);
            // The version run has no other way to say why it failed.
            if version_text.is_empty() && args.first().is_some_and(|verb| verb == "--version") {
                return Err(CommandError::internal(format!("WH3AssetHost could not be run under Proton: {}", last_lines())));
            }
        } else if let Some(answer) = super::missing_answer(args, &seen, &version_text) {
            log::warn!("WH3AssetHost under Proton ended without its {answer}. stderr: {stderr} stdout: {other:?}");
            return Err(CommandError::internal(format!(
                "WH3AssetHost ended without its {answer} line; Proton may have lost the output. {}",
                last_lines()
            )));
        }
        Ok(AssetHostExit { code: exit.code, signal: exit.signal, version_text, stderr_tail })
    }

    /// Ends every process of the run: interrupted first, which lets Protontricks remove its temporary folder, then
    /// killed. Returns when the launcher is reaped.
    pub(crate) async fn stop(group: &mut Group, child: &mut tokio::process::Child) {
        group.signal(libc::SIGINT);
        let deadline = tokio::time::Instant::now() + STOP_GRACE;
        while tokio::time::Instant::now() < deadline {
            if matches!(child.try_wait(), Ok(Some(_))) && !group.signal(0) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        group.signal(libc::SIGKILL);
        let _ = child.wait().await;
        group.done = true;
    }
}

#[cfg(test)]
#[path = "asset_host_proton_tests.rs"]
mod tests;
