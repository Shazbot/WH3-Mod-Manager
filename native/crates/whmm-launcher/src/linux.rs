use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::Duration;

use crate::update::{self, APPLY_FLAG, REPAIR_FLAG};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const TITLE: &str = "WH3 Mod Manager";
const APP: &str = "wh3mm-app";
/// Exit code of `wh3mm-app` when GTK cannot be initialised (`whmm-tauri`, `linux.rs`).
const EXIT_NO_DISPLAY: i32 = 78;
const MARKER_PREFIX: &str = "WHMM_HOST_ENV_";
const START_VARIABLE: &str = "WHMM_START";
/// Without these the app cannot show a page; checked to say which file a broken copy lacks.
const REQUIRED_FILES: [&str; 4] = [
    "lib/libwebkit2gtk-4.1.so.0",
    "lib/webkit2gtk-4.1/WebKitWebProcess",
    "lib/webkit2gtk-4.1/WebKitNetworkProcess",
    "lib/webkit2gtk-4.1/injected-bundle/libwebkit2gtkinjectedbundle.so",
];
const SYSTEM_LIBRARY_DIRS: [&str; 4] = [
    "/usr/lib/x86_64-linux-gnu",
    "/usr/lib64",
    "/usr/lib",
    "/usr/local/lib",
];

const SIGHUP: i32 = 1;
const SIGINT: i32 = 2;
const SIGTERM: i32 = 15;

extern "C" {
    fn signal(signum: i32, handler: usize) -> usize;
    fn kill(pid: i32, signum: i32) -> i32;
    fn raise(signum: i32) -> i32;
}

/// The last signal sent to the launcher, not yet passed on.
static PENDING: AtomicI32 = AtomicI32::new(0);

extern "C" fn remember_signal(signum: i32) {
    PENDING.store(signum, Ordering::SeqCst);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Normal,
    Safe,
    System,
}

impl Mode {
    fn name(self) -> &'static str {
        match self {
            Mode::Normal => "normal",
            Mode::Safe => "safe",
            Mode::System => "system",
        }
    }

    fn parse(name: &str) -> Option<Self> {
        [Mode::Normal, Mode::Safe, Mode::System]
            .into_iter()
            .find(|mode| mode.name() == name)
    }

    fn description(self) -> &'static str {
        match self {
            Mode::Normal => "normal start",
            Mode::Safe => "safer graphics settings",
            Mode::System => "the system's WebKitGTK",
        }
    }
}

/// The attempts of this start: a mode chosen by hand alone, else the one that worked for this version first.
fn attempts(chosen: Option<Mode>, remembered: Option<Mode>, has_system: bool) -> Vec<Mode> {
    if let Some(mode) = chosen {
        return vec![mode];
    }
    let mut order = vec![Mode::Normal, Mode::Safe];
    if has_system {
        order.push(Mode::System);
    }
    if let Some(mode) = remembered.filter(|mode| order.contains(mode)) {
        order.retain(|other| *other != mode);
        order.insert(0, mode);
    }
    order
}

/// `<version> <mode>`; an entry of another version does not count, so an update tries the normal start again.
fn parse_remembered(text: &str, version: &str) -> Option<Mode> {
    let (saved, mode) = text.trim().split_once(' ')?;
    (saved == version).then(|| Mode::parse(mode)).flatten()
}

/// The folder rules of `whmm-tauri`'s `user_data.rs` for a release build on Linux.
fn user_data_dir(var: impl Fn(&str) -> Option<OsString>) -> PathBuf {
    let set = |name: &str| {
        var(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    if let Some(path) = set("WHMM_USER_DATA") {
        return path;
    }
    set("XDG_CONFIG_HOME")
        .filter(|path| path.is_absolute())
        .or_else(|| set("HOME").map(|home| home.join(".config")))
        .unwrap_or_else(std::env::temp_dir)
        .join("wh3mm")
}

/// A module cache of GTK or gdk-pixbuf for the folder the package is in: both want absolute paths in quoted strings.
fn fill_template(template: &str, lib: &Path) -> String {
    let lib = lib
        .to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    template.replace("@DIR@", &lib)
}

fn prepend(first: &Path, rest: Option<OsString>, fallback: &str) -> OsString {
    let mut value = first.as_os_str().to_owned();
    let rest = rest
        .filter(|rest| !rest.is_empty())
        .unwrap_or_else(|| fallback.into());
    if !rest.is_empty() {
        value.push(":");
        value.push(rest);
    }
    value
}

/// Sets `name` for the app and records the user's value, which the app gives back to every program it starts.
fn set(command: &mut Command, name: &str, value: impl AsRef<OsStr>) {
    let record = match std::env::var_os(name) {
        Some(original) => {
            let mut record = OsString::from("=");
            record.push(original);
            record
        }
        None => "-".into(),
    };
    command.env(format!("{MARKER_PREFIX}{name}"), record);
    command.env(name, value);
}

struct Launcher {
    root: PathBuf,
    user_data: PathBuf,
}

impl Launcher {
    fn runtime_dir(&self) -> PathBuf {
        self.user_data.join("linux-runtime")
    }

    fn log_path(&self) -> PathBuf {
        self.user_data.join("linux-start.log")
    }

    /// Always on stderr and in the log; a log that cannot be written is not a reason to stop.
    fn log(&self, message: &str) {
        eprintln!("wh3mm: {message}");
        let path = self.log_path();
        let _ = std::fs::create_dir_all(&self.user_data);
        let fresh = std::fs::metadata(&path)
            .map(|meta| meta.len() > 64 * 1024)
            .unwrap_or(false);
        let file = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .append(!fresh)
            .truncate(fresh)
            .open(path);
        if let Ok(mut file) = file {
            let time = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|since| since.as_secs())
                .unwrap_or_default();
            let _ = writeln!(file, "{time} {VERSION} {message}");
        }
    }

    fn remembered(&self) -> Option<Mode> {
        let text = std::fs::read_to_string(self.user_data.join("linux-start.txt")).ok()?;
        parse_remembered(&text, VERSION)
    }

    fn remember(&self, mode: Mode) {
        let path = self.user_data.join("linux-start.txt");
        if let Err(error) = std::fs::write(path, format!("{VERSION} {}\n", mode.name())) {
            self.log(&format!("could not remember the working start: {error}"));
        }
    }

    /// The variables that point GTK and WebKitGTK at the files of the package.
    fn use_bundle(&self, command: &mut Command) {
        let lib = self.root.join("lib");
        let runtime = self.runtime_dir();
        command.env("WHMM_BUNDLE", &lib);
        set(
            command,
            "LD_LIBRARY_PATH",
            prepend(&lib, std::env::var_os("LD_LIBRARY_PATH"), ""),
        );
        set(
            command,
            "WEBKIT_INJECTED_BUNDLE_PATH",
            lib.join("webkit2gtk-4.1/injected-bundle"),
        );
        set(command, "GTK_PATH", lib.join("gtk-3.0"));
        // Folders without modules of ours: the host's are built against its own, newer libraries.
        set(command, "GIO_MODULE_DIR", lib.join("gio/modules"));
        set(
            command,
            "GST_PLUGIN_SYSTEM_PATH_1_0",
            lib.join("gstreamer-1.0"),
        );
        set(command, "GST_REGISTRY_1_0", runtime.join("gstreamer.bin"));
        set(
            command,
            "GSETTINGS_SCHEMA_DIR",
            self.root.join("share/glib-2.0/schemas"),
        );
        let share = self.root.join("share");
        let data = prepend(
            &share,
            std::env::var_os("XDG_DATA_DIRS"),
            "/usr/local/share:/usr/share",
        );
        set(command, "XDG_DATA_DIRS", data);
        for (variable, template, name) in [
            (
                "GDK_PIXBUF_MODULE_FILE",
                "gdk-pixbuf/loaders.cache.in",
                "loaders.cache",
            ),
            (
                "GTK_IM_MODULE_FILE",
                "gtk-3.0/immodules.cache.in",
                "immodules.cache",
            ),
        ] {
            let target = runtime.join(name);
            let written = std::fs::read_to_string(lib.join(template)).and_then(|text| {
                std::fs::create_dir_all(&runtime)?;
                let partial = runtime.join(format!("{name}.{}", std::process::id()));
                std::fs::write(&partial, fill_template(&text, &lib))?;
                std::fs::rename(partial, &target)
            });
            match written {
                Ok(()) => set(command, variable, target),
                Err(error) => self.log(&format!("could not write {name}: {error}")),
            }
        }
    }

    fn command(&self, mode: Mode) -> Command {
        let mut command = Command::new(self.root.join(APP));
        command.arg0("wh3mm");
        command.env("WHMM_LAUNCHER", self.root.join("wh3mm"));
        if mode != Mode::System {
            self.use_bundle(&mut command);
        }
        if mode == Mode::Safe {
            set(&mut command, "WEBKIT_DISABLE_DMABUF_RENDERER", "1");
            if Path::new("/proc/driver/nvidia/version").exists()
                || Path::new("/sys/module/nvidia").exists()
            {
                set(&mut command, "__NV_DISABLE_EXPLICIT_SYNC", "1");
            }
        }
        command
    }

    /// Libraries the loader does not find for the app or a helper process of the package.
    fn missing_libraries(&self) -> Vec<String> {
        let mut missing = Vec::new();
        for program in [APP, REQUIRED_FILES[1], REQUIRED_FILES[2]] {
            let path = self.root.join(program);
            if !path.is_file() {
                continue;
            }
            let Ok(output) = Command::new("/lib64/ld-linux-x86-64.so.2")
                .arg(path)
                // As `ldd` does: the loader lists the libraries, those it cannot find too, and runs nothing.
                .env("LD_TRACE_LOADED_OBJECTS", "1")
                .env("LD_LIBRARY_PATH", self.root.join("lib"))
                .output()
            else {
                continue;
            };
            for line in String::from_utf8_lossy(&output.stdout).lines() {
                if let Some(name) = line.trim().strip_suffix(" => not found") {
                    if !missing.iter().any(|other| other == name) {
                        missing.push(name.to_owned());
                    }
                }
            }
        }
        missing
    }

    fn failure_message(&self, tried: &[Mode], no_display: bool) -> String {
        let mut text = format!("{TITLE} could not start.\n\n");
        if no_display {
            text.push_str("No graphical display is available (DISPLAY or WAYLAND_DISPLAY).\n");
        } else {
            let absent: Vec<&str> = REQUIRED_FILES
                .into_iter()
                .filter(|file| !self.root.join(file).is_file())
                .collect();
            if !absent.is_empty() {
                text.push_str(&format!(
                    "The program folder is incomplete, unpack the download again. Missing: {}\n",
                    absent.join(", ")
                ));
            }
            let missing = self.missing_libraries();
            if !missing.is_empty() {
                text.push_str(&format!(
                    "These system libraries are missing, install them with your package manager: {}\n",
                    missing.join(", ")
                ));
            }
            let tried: Vec<&str> = tried.iter().map(|mode| mode.description()).collect();
            text.push_str(&format!("Tried: {}.\n", tried.join(", ")));
        }
        text.push_str(&format!("\nDetails: {}", self.log_path().display()));
        text
    }

    /// Shows the message with whatever can: zenity, kdialog, then a GTK dialog of the app itself.
    fn show(&self, message: &str) {
        let title = format!("--title={TITLE}");
        let shown = |command: &mut Command| {
            matches!(
                command.status().map(|status| status.code()),
                Ok(Some(0 | 1))
            )
        };
        let text = format!("--text={message}");
        if shown(Command::new("zenity").args([
            "--error",
            "--no-markup",
            "--width=480",
            &title,
            &text,
        ])) {
            return;
        }
        if shown(Command::new("kdialog").args(["--title", TITLE, "--error", message])) {
            return;
        }
        for mode in [Mode::Normal, Mode::System] {
            let mut command = self.command(mode);
            command.args(["--show-start-error", message]);
            if command.status().is_ok_and(|status| status.success()) {
                return;
            }
        }
    }

    fn tell(&self, message: &str) {
        self.log(message);
        self.show(message);
    }

    /// Ends the launcher while an update is being installed, or after one was interrupted.
    fn require_whole_installation(&self) {
        // Released at once: the lock only tells whether a helper is at work.
        if update::lock(&self.root, false).is_none() {
            self.tell("An update of WH3 Mod Manager is being installed. Start it again in a moment.");
            std::process::exit(1);
        }
        if let Some(backup) = update::interrupted(&self.root) {
            self.tell(&update::broken_message(&self.root, &backup));
            std::process::exit(1);
        }
    }

    /// `--repair-update`: puts the previous version back after an interrupted update.
    fn repair(&self) -> i32 {
        let Some(_lock) = update::lock(&self.root, true) else {
            self.tell("An update of WH3 Mod Manager is being installed.");
            return 1;
        };
        let Some(backup) = update::interrupted(&self.root) else {
            self.log("there is no interrupted update to repair");
            return 0;
        };
        let _ = std::fs::create_dir_all(&self.user_data);
        let log = update::Log {
            path: self.user_data.join("update.log"),
            home: std::env::var_os("HOME"),
        };
        match update::repair(&self.root, &backup, &log) {
            Ok(()) => {
                self.log("the previous version was restored");
                0
            }
            Err(error) => {
                self.tell(&format!(
                    "The previous version could not be restored: {error}. Its files are in {}; see {}.",
                    backup.join("files").display(),
                    log.path.display()
                ));
                1
            }
        }
    }

    /// One start. `Err` when the app cannot even be executed.
    fn attempt(&self, mode: Mode, args: &[OsString], remember: bool) -> Result<Attempt, String> {
        let ready_file = self
            .runtime_dir()
            .join(format!("ready-{}", std::process::id()));
        let _ = std::fs::create_dir_all(self.runtime_dir());
        let _ = std::fs::remove_file(&ready_file);
        let mut command = self.command(mode);
        command.args(args).env("WHMM_READY_FILE", &ready_file);
        let mut child = command
            .spawn()
            .map_err(|error| format!("could not run {APP}: {error}"))?;
        let mut ready = false;
        let mut stopped_by_user = false;
        // No time limit: a slow start is waited for, so that two instances never write the user's settings.
        let status = loop {
            let ended = child.try_wait().map_err(|error| error.to_string())?;
            if !ready && ready_file.exists() {
                ready = true;
                if remember {
                    self.remember(mode);
                }
            }
            if let Some(status) = ended {
                break status;
            }
            let pending = PENDING.swap(0, Ordering::SeqCst);
            if pending != 0 {
                stopped_by_user = true;
                // SAFETY: the child has not been reaped, so its process id is still its own.
                unsafe { kill(child.id() as i32, pending) };
            }
            std::thread::sleep(Duration::from_millis(if ready { 200 } else { 50 }));
        };
        let _ = std::fs::remove_file(&ready_file);
        Ok(Attempt {
            status,
            ready,
            stopped_by_user,
        })
    }
}

struct Attempt {
    status: ExitStatus,
    ready: bool,
    stopped_by_user: bool,
}

impl Attempt {
    /// Failed: ended before the page was ready, and not on purpose (exit 0 is also the second instance).
    fn failed(&self) -> bool {
        !self.ready
            && !self.stopped_by_user
            && !self.status.success()
            && !matches!(self.status.signal(), Some(SIGHUP | SIGINT | SIGTERM))
    }
}

fn pass_on(status: ExitStatus) -> ! {
    if let Some(code) = status.code() {
        std::process::exit(code);
    }
    let signum = status.signal().unwrap_or(9);
    // SAFETY: default disposition (0) and a signal to the launcher itself.
    unsafe {
        signal(signum, 0);
        raise(signum);
    }
    std::process::exit(128 + signum);
}

pub fn run() {
    for signum in [SIGHUP, SIGINT, SIGTERM] {
        // SAFETY: the handler only stores into an atomic.
        unsafe { signal(signum, remember_signal as extern "C" fn(i32) as usize) };
    }
    let root = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
        .unwrap_or_default();
    let launcher = Launcher {
        root,
        user_data: user_data_dir(|name| std::env::var_os(name)),
    };
    // The updater's helper: this program in another role (`update.rs`).
    let mut given = std::env::args_os().skip(1);
    match given.next().as_deref().and_then(OsStr::to_str) {
        Some(APPLY_FLAG) => {
            let plan = PathBuf::from(given.next().unwrap_or_default());
            let code = update::run_helper(&plan, |message| launcher.tell(message));
            std::process::exit(code);
        }
        Some(REPAIR_FLAG) => std::process::exit(launcher.repair()),
        _ => {}
    }
    launcher.require_whole_installation();

    let mut chosen = std::env::var(START_VARIABLE)
        .ok()
        .and_then(|name| Mode::parse(&name));
    let mut args = Vec::new();
    for arg in std::env::args_os().skip(1) {
        match arg.as_bytes() {
            b"--safe-graphics" => chosen = Some(Mode::Safe),
            b"--system-webkit" => chosen = Some(Mode::System),
            b"--normal-graphics" => chosen = Some(Mode::Normal),
            _ => args.push(arg),
        }
    }
    let has_system = SYSTEM_LIBRARY_DIRS
        .iter()
        .any(|dir| Path::new(dir).join("libwebkit2gtk-4.1.so.0").exists());

    let mut tried = Vec::new();
    let mut no_display = false;
    let mut last = None;
    for mode in attempts(chosen, launcher.remembered(), has_system) {
        tried.push(mode);
        match launcher.attempt(mode, &args, chosen.is_none()) {
            Ok(attempt) => {
                if attempt.status.code() == Some(EXIT_NO_DISPLAY) && !attempt.ready {
                    no_display = true;
                    last = Some(attempt.status);
                    break;
                }
                if !attempt.failed() {
                    pass_on(attempt.status);
                }
                launcher.log(&format!(
                    "{} failed before the window was ready: {}",
                    mode.description(),
                    attempt.status
                ));
                last = Some(attempt.status);
            }
            Err(error) => launcher.log(&error),
        }
    }
    let message = launcher.failure_message(&tried, no_display);
    launcher.log(&message);
    if !no_display {
        launcher.show(&message);
    }
    match last {
        Some(status) if status.code().is_some_and(|code| code != 0) => pass_on(status),
        _ => std::process::exit(1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_remembered_start_comes_first_and_a_chosen_one_alone() {
        use Mode::{Normal, Safe, System};
        assert_eq!(attempts(None, None, true), [Normal, Safe, System]);
        assert_eq!(attempts(None, None, false), [Normal, Safe]);
        assert_eq!(attempts(None, Some(Safe), true), [Safe, Normal, System]);
        assert_eq!(attempts(None, Some(System), false), [Normal, Safe]);
        assert_eq!(attempts(Some(Safe), Some(System), true), [Safe]);
    }

    #[test]
    fn an_update_forgets_the_remembered_start() {
        assert_eq!(parse_remembered("3.0.0 safe\n", "3.0.0"), Some(Mode::Safe));
        assert_eq!(parse_remembered("3.0.0 safe\n", "3.0.1"), None);
        assert_eq!(parse_remembered("garbage", "3.0.0"), None);
    }

    #[test]
    fn the_user_data_folder_follows_the_app() {
        let dir = |pairs: &[(&str, &str)]| {
            user_data_dir(|name| {
                pairs
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| value.into())
            })
        };
        assert_eq!(
            dir(&[("WHMM_USER_DATA", "/d"), ("HOME", "/h")]),
            Path::new("/d")
        );
        assert_eq!(
            dir(&[("XDG_CONFIG_HOME", "/c"), ("HOME", "/h")]),
            Path::new("/c/wh3mm")
        );
        assert_eq!(
            dir(&[("XDG_CONFIG_HOME", "relative"), ("HOME", "/h")]),
            Path::new("/h/.config/wh3mm")
        );
    }

    #[test]
    fn module_caches_name_the_package_folder() {
        assert_eq!(
            fill_template("\"@DIR@/a.so\"", Path::new("/a b/\"q\"")),
            "\"/a b/\\\"q\\\"/a.so\""
        );
    }
}
