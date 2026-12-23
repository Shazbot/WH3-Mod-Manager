//! What the helper protocol needs from the machine: a clock, a process spawner, a PATH search and the Flatpak probe.
//! [`SystemHost`] is the real one; tests and the diagnostic command bring their own.
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use super::LaunchFiles;

/// The helper (or launcher) process of one attempt. The protocol never kills it: a started helper keeps running.
pub trait HelperProcess {
    /// `childExit`: set once the process ended (`helper exited with code <n|null>[ (<signal>)]`) or could not run
    /// (`helper error: <message>`). Never blocks.
    fn exit_text(&mut self) -> Option<String>;
    /// `child.unref()`: stop watching, the helper goes on by itself.
    fn detach(&mut self) {}
}

/// One spawn of the helper (or its launcher). `run_id` and `files` let a test double know which run it plays.
pub struct SpawnRequest<'a> {
    pub command: &'a str,
    pub args: &'a [String],
    pub cwd: &'a str,
    pub run_id: &'a str,
    pub files: &'a LaunchFiles,
}

pub trait LaunchHost {
    fn now_ms(&self) -> u64;
    fn sleep_ms(&self, ms: u64);
    /// `findExecutableOnPath`.
    fn find_executable(&self, command: &str) -> Option<String>;
    /// `flatpak info com.github.Matoking.protontricks` (3 s timeout; any error is absent).
    fn probe_flatpak(&self, flatpak: &str) -> bool;
    /// A failure to spawn is the error text (`launchNativePatchHelper` reports it as an acknowledged failure).
    fn spawn(&self, request: &SpawnRequest) -> Result<Box<dyn HelperProcess>, String>;
    /// `crypto.randomUUID()`, one per attempt.
    fn new_run_id(&self) -> String;
    /// Called with the run folder just before it is removed.
    fn before_cleanup(&self, _run_directory: &Path) {}
    /// The caller gave up (the application is quitting): the state machine stops waiting, cancels the helper like any
    /// other failure and does not retry. Checked between polls only; a helper that cannot confirm still reports so.
    fn cancelled(&self) -> bool {
        false
    }
}

/// Windows `DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW`, as `launch_io::start_process` spawns.
#[cfg(windows)]
const DETACHED_FLAGS: u32 = 0x0000_0008 | 0x0000_0200 | 0x0800_0000;

/// A detached process with null stdio, in the same flags as `launch_io::start_process`.
pub fn spawn_detached(command: &str, args: &[String], cwd: &str) -> std::io::Result<Child> {
    let mut process = Command::new(command);
    process.args(args).current_dir(cwd).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    whmm_core::host_env::restore(&mut process);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        process.creation_flags(DETACHED_FLAGS);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Node's `detached` is setsid(); std offers setpgid only (own process group), as `start_process` does.
        process.process_group(0);
    }
    process.spawn()
}

#[cfg(unix)]
fn signal_name(signal: i32) -> String {
    match signal {
        1 => "SIGHUP".into(),
        2 => "SIGINT".into(),
        3 => "SIGQUIT".into(),
        6 => "SIGABRT".into(),
        9 => "SIGKILL".into(),
        11 => "SIGSEGV".into(),
        13 => "SIGPIPE".into(),
        15 => "SIGTERM".into(),
        other => format!("SIG{other}"),
    }
}

/// The text `launchNativePatchHelper` keeps for an exited child.
pub fn exit_status_text(status: &std::process::ExitStatus) -> String {
    let code = status.code().map_or_else(|| "null".to_string(), |code| code.to_string());
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut text = format!("helper exited with code {code}");
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            text.push_str(&format!(" ({})", signal_name(signal)));
        }
    }
    text
}

/// A real child. Dropping it never kills the process; a thread reaps it when it ends (no zombie on Linux).
pub struct ChildProcess {
    child: Option<Child>,
    exit: Option<String>,
}

impl ChildProcess {
    pub fn new(child: Child) -> Self {
        Self { child: Some(child), exit: None }
    }

    fn release(&mut self) {
        if let Some(mut child) = self.child.take() {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
    }
}

impl HelperProcess for ChildProcess {
    fn exit_text(&mut self) -> Option<String> {
        if self.exit.is_none() {
            if let Some(child) = self.child.as_mut() {
                match child.try_wait() {
                    Ok(Some(status)) => self.exit = Some(exit_status_text(&status)),
                    Ok(None) => {}
                    Err(error) => self.exit = Some(format!("helper error: {error}")),
                }
            }
        }
        self.exit.clone()
    }

    fn detach(&mut self) {
        self.release();
    }
}

impl Drop for ChildProcess {
    fn drop(&mut self) {
        self.release();
    }
}

/// `findExecutableOnPath`: the first PATH directory holding a regular, executable file of that name.
pub fn find_executable_on_path(command: &str) -> Option<String> {
    let search = std::env::var_os("PATH")?;
    for directory in std::env::split_paths(&search) {
        if directory.as_os_str().is_empty() {
            continue;
        }
        let candidate = directory.join(command);
        let Ok(meta) = std::fs::metadata(&candidate) else { continue };
        if !meta.is_file() {
            continue;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if meta.permissions().mode() & 0o111 == 0 {
                continue;
            }
        }
        return Some(candidate.to_string_lossy().into_owned());
    }
    None
}

/// `execFileSync(flatpak, ["info", "com.github.Matoking.protontricks"], { stdio: "ignore", timeout: 3000 })`.
pub fn probe_flatpak_protontricks(flatpak: &str) -> bool {
    let mut probe = Command::new(flatpak);
    probe.args(["info", "com.github.Matoking.protontricks"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    whmm_core::host_env::restore(&mut probe);
    let Ok(mut child) = probe.spawn() else {
        return false;
    };
    let deadline = Instant::now() + Duration::from_millis(3000);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                // The probe is our own child process: stop it, it did not answer in time.
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

/// A random version 4 UUID from the standard library's randomly seeded hasher (no new dependency).
pub fn random_uuid() -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    let mut bytes = [0u8; 16];
    for half in bytes.chunks_mut(8) {
        let mut hasher = RandomState::new().build_hasher();
        hasher.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_nanos()));
        half.copy_from_slice(&hasher.finish().to_le_bytes());
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &hex[0..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..32])
}

/// The real machine.
pub struct SystemHost {
    started: Instant,
}

impl SystemHost {
    pub fn new() -> Self {
        Self { started: Instant::now() }
    }
}

impl Default for SystemHost {
    fn default() -> Self {
        Self::new()
    }
}

impl LaunchHost for SystemHost {
    fn now_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    fn sleep_ms(&self, ms: u64) {
        std::thread::sleep(Duration::from_millis(ms));
    }

    fn find_executable(&self, command: &str) -> Option<String> {
        find_executable_on_path(command)
    }

    fn probe_flatpak(&self, flatpak: &str) -> bool {
        probe_flatpak_protontricks(flatpak)
    }

    fn spawn(&self, request: &SpawnRequest) -> Result<Box<dyn HelperProcess>, String> {
        spawn_detached(request.command, request.args, request.cwd).map(|child| Box::new(ChildProcess::new(child)) as Box<dyn HelperProcess>).map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => format!("spawn {} ENOENT", request.command),
            std::io::ErrorKind::PermissionDenied => format!("spawn {} EACCES", request.command),
            _ => error.to_string(),
        })
    }

    fn new_run_id(&self) -> String {
        random_uuid()
    }
}
