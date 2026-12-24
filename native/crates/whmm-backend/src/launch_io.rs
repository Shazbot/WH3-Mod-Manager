//! Launch I/O (C7 part 1): the mod-list files, `steam_appid.txt` and the process checks. TypeScript keeps the launch
//! order, building the mod-list text, the running-game poll, native patches, the outcome, toasts and `isClosedOnPlay`
//! (`src/utility/gameLaunch.ts`, `src/utility/gameProcess.ts`); Rust writes the bytes and runs the same OS commands
//! with the same arguments as the Node code did, parsing their output the same way.
//!
//! Part 2 starts the game: `launch_start_process` spawns one launch candidate detached with ignored stdio and applies
//! the early-exit rule committed in `f704e097` (see `start_process`).
//!
//! Paths and the mod-list text travel as UTF-16 units: Node's `utf8` writer turns a lone surrogate into U+FFFD
//! (`EF BF BD`) and its `utf16le` writer keeps it, and JSON cannot carry a lone surrogate in a string.

use std::fs;
use std::io;
use std::path::Path;
use std::process::{Command as Process, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::backend::CommandContext;
use crate::collect_commands;
use crate::config_io::error_code;
use crate::error::CommandError;
use crate::game_paths::path_from_units;
use crate::registry::Command;

/// `MINIMUM_GAME_RSS_KB` in `src/utility/gameProcess.ts`.
const MINIMUM_GAME_RSS_KB: f64 = 10_000.0;
/// Node's `execFile` default `maxBuffer` (1 MiB); `ps` raised it to 4 MiB.
const DEFAULT_MAX_BUFFER: usize = 1024 * 1024;
const PS_MAX_BUFFER: usize = 4 * 1024 * 1024;
/// `CREATE_NO_WINDOW`.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn invalid_path() -> CommandError {
    CommandError::new("INVALID_PATH", "The path is not valid on this platform")
}

fn io_error(error: &io::Error) -> CommandError {
    CommandError::new(error_code(error).unwrap_or_else(|| "IO".to_owned()), error.to_string())
}

// ---- mod-list files -------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WriteModListArgs {
    pub game_path_units: Vec<u16>,
    /// The whole mod-list text as UTF-16 units.
    pub text_units: Vec<u16>,
    /// The game id (`appData.currentGame`); only `shogun2` changes the encoding.
    pub game: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WriteModListResult {
    /// `used_mods.txt` or `my_mods.txt`: the file the game is told to read.
    pub file_name: String,
    /// True when `used_mods.txt` could not be written and `my_mods.txt` was.
    pub used_fallback: bool,
}

/// Node's `utf16le` writer: every unit little endian, lone surrogates kept, no BOM.
fn encode_utf16le(units: &[u16]) -> Vec<u8> {
    units.iter().flat_map(|unit| unit.to_le_bytes()).collect()
}

/// Node's `utf8` writer: each lone surrogate becomes one U+FFFD.
fn encode_utf8(units: &[u16]) -> Vec<u8> {
    String::from_utf16_lossy(units).into_bytes()
}

/// `used_mods.txt` (utf16le for Shogun 2, utf8 otherwise); if that fails, `my_mods.txt` as utf8 for every game, Shogun 2
/// included (as the Node code always did). A failure of the fallback is the error.
pub(crate) fn write_mod_list(game_path: &Path, units: &[u16], game: &str) -> Result<WriteModListResult, io::Error> {
    let primary = if game == "shogun2" { encode_utf16le(units) } else { encode_utf8(units) };
    match fs::write(game_path.join("used_mods.txt"), primary) {
        Ok(()) => Ok(WriteModListResult { file_name: "used_mods.txt".to_owned(), used_fallback: false }),
        Err(_) => {
            fs::write(game_path.join("my_mods.txt"), encode_utf8(units))?;
            Ok(WriteModListResult { file_name: "my_mods.txt".to_owned(), used_fallback: true })
        }
    }
}

/// Writes the mod-list file the launch tells the game to read. Rejects with the OS error code when even the fallback fails.
#[specta::specta]
pub async fn launch_write_mod_list(ctx: CommandContext, args: WriteModListArgs) -> Result<WriteModListResult, CommandError> {
    ctx.backend()
        .spawn_cpu(move || {
            let game_path = path_from_units(&args.game_path_units).ok_or_else(invalid_path)?;
            write_mod_list(&game_path, &args.text_units, &args.game).map_err(|error| io_error(&error))
        })
        .await?
}

#[derive(Debug, Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ExtraModListLine {
    Directory { path_units: Vec<u16> },
    Mod { name_units: Vec<u16> },
}

#[derive(Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WriteStructuredModListArgs {
    pub game_path_units: Vec<u16>,
    pub game: String,
    pub working_directory_lines: Vec<Vec<u16>>,
    pub mod_names: Vec<Vec<u16>>,
    pub extras: Vec<ExtraModListLine>,
}

pub(crate) fn build_structured_mod_list(
    working_directory_lines: Vec<Vec<u16>>,
    mod_names: Vec<Vec<u16>>,
    extras: Vec<ExtraModListLine>,
) -> Vec<u16> {
    let append_named = |text: &mut Vec<u16>, prefix: &str, units: Vec<u16>| {
        text.extend(prefix.encode_utf16());
        text.extend(units);
        text.extend("\";".encode_utf16());
    };
    let has_working_directories = !working_directory_lines.is_empty();
    let mut text = Vec::new();
    for (index, line) in working_directory_lines.into_iter().enumerate() {
        if index != 0 {
            text.push(b'\n' as u16);
        }
        text.extend(line);
    }
    for (index, name) in mod_names.into_iter().enumerate() {
        if has_working_directories || index != 0 {
            text.push(b'\n' as u16);
        }
        append_named(&mut text, "mod \"", name);
    }
    for line in extras {
        text.push(b'\n' as u16);
        match line {
            ExtraModListLine::Directory { path_units } => append_named(&mut text, "add_working_directory \"", path_units),
            ExtraModListLine::Mod { name_units } => append_named(&mut text, "mod \"", name_units),
        }
    }
    text
}

/// Builds and writes the launch mod list, preserving all UTF-16 code units.
#[specta::specta]
pub async fn launch_write_structured_mod_list(
    ctx: CommandContext,
    args: WriteStructuredModListArgs,
) -> Result<WriteModListResult, CommandError> {
    ctx.backend().spawn_cpu(move || {
        let path = path_from_units(&args.game_path_units).ok_or_else(invalid_path)?;
        let text = build_structured_mod_list(args.working_directory_lines, args.mod_names, args.extras);
        write_mod_list(&path, &text, &args.game).map_err(|error| io_error(&error))
    }).await?
}

#[derive(Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ModdingPackCopy {
    pub source_units: Vec<u16>,
    pub target_units: Vec<u16>,
}

#[derive(Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct StageModdingPacksArgs {
    pub copies: Vec<ModdingPackCopy>,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(tag = "status", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum StageModdingPacksResult {
    Staged,
    TargetNewer { copy_index: u32 },
}

/// Node's Stats Date getters round to the nearest millisecond, with ties rounded toward positive infinity.
fn stats_date(time: std::time::SystemTime) -> std::time::SystemTime {
    use std::time::UNIX_EPOCH;
    match time.duration_since(UNIX_EPOCH) {
        Ok(value) => UNIX_EPOCH + Duration::from_millis(((value.as_nanos() + 500_000) / 1_000_000) as u64),
        Err(error) => UNIX_EPOCH - Duration::from_millis(((error.duration().as_nanos() + 499_999) / 1_000_000) as u64),
    }
}

fn set_copy_times(target: &Path, accessed: std::time::SystemTime, modified: std::time::SystemTime) -> io::Result<()> {
    #[cfg(windows)]
    let file = {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_WRITE_ATTRIBUTES: u32 = 0x100;
        fs::OpenOptions::new().access_mode(FILE_WRITE_ATTRIBUTES).open(target)?
    };
    #[cfg(not(windows))]
    let file = fs::File::open(target)?;
    file.set_times(fs::FileTimes::new().set_accessed(accessed).set_modified(modified))
}

pub(crate) fn stage_modding_packs(args: StageModdingPacksArgs) -> Result<StageModdingPacksResult, CommandError> {
    for (index, copy) in args.copies.into_iter().enumerate() {
        let source = path_from_units(&copy.source_units).ok_or_else(invalid_path)?;
        let target = path_from_units(&copy.target_units).ok_or_else(invalid_path)?;
        let io = |error| io_error(&error);
        let source_stat = fs::metadata(&source).map_err(io)?;
        let modified = stats_date(source_stat.modified().map_err(io)?);
        let accessed = stats_date(source_stat.accessed().map_err(io)?);
        if target.exists() {
            let target_stat = fs::metadata(&target).map_err(io)?;
            if stats_date(target_stat.modified().map_err(io)?) > modified {
                return Ok(StageModdingPacksResult::TargetNewer { copy_index: index as u32 });
            }
        }
        fs::copy(source, &target).map_err(io)?;
        set_copy_times(&target, accessed, modified).map_err(io)?;
    }
    Ok(StageModdingPacksResult::Staged)
}

/// Copies the enabled modding-folder packs in launch order, stopping at the first newer target or I/O error.
#[specta::specta]
pub async fn launch_stage_modding_packs(
    ctx: CommandContext,
    args: StageModdingPacksArgs,
) -> Result<StageModdingPacksResult, CommandError> {
    ctx.backend().spawn_cpu(move || stage_modding_packs(args)).await?
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WriteSteamAppIdArgs {
    /// The full path of `steam_appid.txt`.
    pub path_units: Vec<u16>,
    pub text: String,
}

/// A refused write is a result, not a rejection: TypeScript turns it into the warning it always showed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum WriteSteamAppIdResult {
    Ok,
    Error { code: Option<String>, message: String },
}

/// Writes `steam_appid.txt` in place (utf8, no newline), like `fs.writeFileSync(path, id)`.
#[specta::specta]
pub async fn launch_write_steam_appid(
    ctx: CommandContext,
    args: WriteSteamAppIdArgs,
) -> Result<WriteSteamAppIdResult, CommandError> {
    ctx.backend()
        .spawn_cpu(move || match path_from_units(&args.path_units) {
            Some(path) => match fs::write(path, args.text.as_bytes()) {
                Ok(()) => WriteSteamAppIdResult::Ok,
                Err(error) => WriteSteamAppIdResult::Error { code: error_code(&error), message: error.to_string() },
            },
            None => WriteSteamAppIdResult::Error { code: None, message: "The path is not valid on this platform".to_owned() },
        })
        .await
}

// ---- process checks -------------------------------------------------------------------------------------------

/// Node's `\s` (the characters a JavaScript regular expression calls white space).
fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | ' ' | '\u{A0}' | '\u{1680}' | '\u{2000}'..='\u{200A}'
            | '\u{2028}' | '\u{2029}' | '\u{202F}' | '\u{205F}' | '\u{3000}' | '\u{FEFF}'
    )
}

/// What a JavaScript `.` does not match.
fn is_js_line_terminator(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

fn take_digits(text: &str) -> Option<(&str, &str)> {
    let end = text.find(|c: char| !c.is_ascii_digit()).unwrap_or(text.len());
    (end > 0).then(|| text.split_at(end))
}

fn take_spaces(text: &str) -> Option<&str> {
    let rest = text.trim_start_matches(is_js_space);
    (rest.len() < text.len()).then_some(rest)
}

/// `/^\s*(\d+)\s+(\d+)\s+(.*)$/` on one line: pid, rss, rest. Greedy runs cannot be improved by backtracking: a
/// shorter whitespace run only moves more whitespace into `(.*)`, which cannot remove a line terminator from it.
fn match_ps_line(line: &str) -> Option<(&str, &str, &str)> {
    let line = line.trim_start_matches(is_js_space);
    let (pid, rest) = take_digits(line)?;
    let rest = take_spaces(rest)?;
    let (rss, rest) = take_digits(rest)?;
    let rest = take_spaces(rest)?;
    (!rest.contains(is_js_line_terminator)).then_some((pid, rss, rest))
}

/// `output.split(/\r?\n/)`: a `\r` goes only when it is directly followed by the `\n` that ends the line.
fn split_lines(output: &str) -> Vec<&str> {
    let mut parts: Vec<&str> = output.split('\n').collect();
    let last = parts.len() - 1;
    for part in &mut parts[..last] {
        if let Some(stripped) = part.strip_suffix('\r') {
            *part = stripped;
        }
    }
    parts
}

/// `parseLinuxProcesses`: the pids whose rss is above the limit and whose lower-cased command line contains the
/// lower-cased name. Pids are JavaScript numbers, so a absurdly long digit string stays a (rounded) float.
pub fn parse_linux_processes(output: &str, process_name: &str) -> Vec<f64> {
    let normalized_name = process_name.to_lowercase();
    let mut pids = Vec::new();
    for line in split_lines(output) {
        let Some((pid, rss, command_line)) = match_ps_line(line) else { continue };
        let (Ok(pid), Ok(rss)) = (pid.parse::<f64>(), rss.parse::<f64>()) else { continue };
        if rss > MINIMUM_GAME_RSS_KB && command_line.to_lowercase().contains(&normalized_name) {
            pids.push(pid);
        }
    }
    pids
}

/// The Windows `findGameProcessIds` rule: the quirk is that a real pid is never returned, only `-1` for "running".
pub fn parse_windows_find(output: &str, process_name: &str) -> Vec<f64> {
    if output.contains(process_name) { vec![-1.0] } else { Vec::new() }
}

/// `isWindowsProcessRunning` on a successful `tasklist`.
pub fn parse_windows_running(output: &str, image_name: &str) -> bool {
    output.to_lowercase().contains(&image_name.to_lowercase())
}

/// What `execFile` does: no shell, the file name and arguments as given. A non-zero exit, a spawn failure and output
/// above `max_buffer` are errors (`code`: the OS error name, the exit code, or `ERR_CHILD_PROCESS_STDIO_MAXBUFFER`).
/// Differences from Node: stdin is the null device, output is read in full before the size check, and Windows
/// consoles are hidden (`CREATE_NO_WINDOW`; Node's default `windowsHide: false` lets one flash up).
fn run_tool(program: &str, args: &[String], max_buffer: usize) -> Result<String, CommandError> {
    let mut process = Process::new(program);
    process.args(args).stdin(Stdio::null());
    // `ps`, `pkill` and `renice` are the user's programs: none of the Linux package's variables.
    whmm_core::host_env::restore(&mut process);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        process.creation_flags(CREATE_NO_WINDOW);
    }
    let output = process.output().map_err(|error| io_error(&error))?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    let command_line = std::iter::once(program).chain(args.iter().map(String::as_str)).collect::<Vec<_>>().join(" ");
    if output.stdout.len() > max_buffer {
        return Err(CommandError::new("ERR_CHILD_PROCESS_STDIO_MAXBUFFER", "stdout maxBuffer length exceeded"));
    }
    if output.stderr.len() > max_buffer {
        return Err(CommandError::new("ERR_CHILD_PROCESS_STDIO_MAXBUFFER", "stderr maxBuffer length exceeded"));
    }
    if !output.status.success() {
        let code = output.status.code().map(|code| code.to_string()).unwrap_or_else(|| "SIGNAL".to_owned());
        return Err(CommandError::new(code, format!("Command failed: {command_line}\n{stderr}")));
    }
    Ok(stdout)
}

fn tasklist_find_args(process_name: &str) -> Vec<String> {
    vec![
        "/nh".to_owned(),
        "/fi".to_owned(),
        format!("IMAGENAME eq {process_name}"),
        "/fi".to_owned(),
        format!("MEMUSAGE gt {}", MINIMUM_GAME_RSS_KB as u32),
    ]
}

pub(crate) fn find_game_processes(process_name: &str, platform: &str) -> Result<Vec<f64>, CommandError> {
    if platform == "win32" {
        let stdout = run_tool("tasklist", &tasklist_find_args(process_name), DEFAULT_MAX_BUFFER)?;
        return Ok(parse_windows_find(&stdout, process_name));
    }
    let stdout = run_tool("ps", &["-eo".to_owned(), "pid=,rss=,args=".to_owned()], PS_MAX_BUFFER)?;
    Ok(parse_linux_processes(&stdout, process_name))
}

/// Real process IDs for post-launch actions. The legacy Windows presence probe intentionally returns -1.
pub(crate) fn find_game_process_ids(process_name: &str, platform: &str) -> Result<Vec<u32>, CommandError> {
    if platform != "win32" {
        return Ok(find_game_processes(process_name, platform)?
            .into_iter()
            .filter(|pid| *pid >= 1.0 && *pid <= u32::MAX as f64)
            .map(|pid| pid as u32)
            .collect());
    }
    let args = [
        "/nh".to_owned(),
        "/fo".to_owned(),
        "csv".to_owned(),
        "/fi".to_owned(),
        format!("IMAGENAME eq {process_name}"),
        "/fi".to_owned(),
        format!("MEMUSAGE gt {}", MINIMUM_GAME_RSS_KB as u32),
    ];
    let output = run_tool("tasklist", &args, DEFAULT_MAX_BUFFER)?;
    Ok(parse_windows_tasklist_ids(&output, process_name))
}

fn parse_windows_tasklist_ids(output: &str, process_name: &str) -> Vec<u32> {
    output
        .lines()
        .filter_map(|line| {
            let mut fields = line.split(',').map(|field| field.trim_matches([' ', '\"']));
            (fields.next()? == process_name).then(|| fields.next()?.parse::<u32>().ok()).flatten()
        })
        .collect()
}

pub(crate) fn raise_game_priority(pid: u32, platform: &str) -> Result<(), CommandError> {
    match platform {
        "win32" => {
            let command = format!("$p = Get-Process -Id {pid}; $p.PriorityClass = 'High'");
            run_tool(
                "powershell.exe",
                &["-NoProfile".into(), "-NonInteractive".into(), "-Command".into(), command],
                DEFAULT_MAX_BUFFER,
            )
            .map(|_| ())
        }
        "linux" | "darwin" => run_tool("renice", &["-n".into(), "-10".into(), "-p".into(), pid.to_string()], DEFAULT_MAX_BUFFER).map(|_| ()),
        _ => Ok(()),
    }
}

pub(crate) fn is_windows_process_running(image_name: &str) -> Option<bool> {
    let args = vec!["/nh".to_owned(), "/fi".to_owned(), format!("IMAGENAME eq {image_name}")];
    run_tool("tasklist", &args, DEFAULT_MAX_BUFFER).ok().map(|stdout| parse_windows_running(&stdout, image_name))
}

pub(crate) fn terminate_game_process(process_name: &str, platform: &str) -> Result<(), CommandError> {
    let (program, args): (&str, Vec<String>) = match platform {
        "win32" => ("taskkill", vec!["/f".into(), "/t".into(), "/im".into(), process_name.to_owned()]),
        "linux" => ("pkill", vec!["-f".into(), process_name.to_owned()]),
        _ => return Ok(()),
    };
    run_tool(program, &args, DEFAULT_MAX_BUFFER).map(|_| ())
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GameProcessArgs {
    pub process_name: String,
    /// Node's `process.platform`: `win32` runs `tasklist`/`taskkill`, `linux` runs `ps`/`pkill`.
    pub platform: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GameProcessIds {
    /// JavaScript numbers; `[-1]` is the Windows "running" answer (no real pid is ever returned there).
    pub pids: Vec<f64>,
}

/// `findGameProcessIds`. A failing tool is a rejection, as it is in Node.
#[specta::specta]
pub async fn launch_find_game_processes(ctx: CommandContext, args: GameProcessArgs) -> Result<GameProcessIds, CommandError> {
    ctx.backend()
        .spawn_cpu(move || find_game_processes(&args.process_name, &args.platform).map(|pids| GameProcessIds { pids }))
        .await?
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WindowsProcessArgs {
    pub image_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WindowsProcessRunning {
    /// `None` when `tasklist` itself could not answer.
    pub running: Option<bool>,
}

/// `isWindowsProcessRunning`.
#[specta::specta]
pub async fn launch_is_windows_process_running(
    ctx: CommandContext,
    args: WindowsProcessArgs,
) -> Result<WindowsProcessRunning, CommandError> {
    ctx.backend().spawn_cpu(move || WindowsProcessRunning { running: is_windows_process_running(&args.image_name) }).await
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TerminateResult {}

/// `terminateGameProcess`: `taskkill /f /t /im NAME` or `pkill -f NAME`; a tool that fails (nothing matched) rejects.
#[specta::specta]
pub async fn launch_terminate_game_process(ctx: CommandContext, args: GameProcessArgs) -> Result<TerminateResult, CommandError> {
    ctx.backend()
        .spawn_cpu(move || terminate_game_process(&args.process_name, &args.platform).map(|()| TerminateResult {}))
        .await?
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum ProcessOutputKind {
    /// `ps -eo pid=,rss=,args=`
    Ps,
    /// `tasklist` with the memory filter (`findGameProcessIds`)
    TasklistFind,
    /// `tasklist` without it (`isWindowsProcessRunning`)
    TasklistRunning,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ParseProcessOutputArgs {
    pub kind: ProcessOutputKind,
    pub output: String,
    pub process_name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ParsedProcessOutput {
    pub pids: Vec<f64>,
    pub running: bool,
}

/// The pure parsers on given output, without running anything. Exists for the parity test against the Node parsers.
#[specta::specta]
pub async fn launch_parse_process_output(
    _ctx: CommandContext,
    args: ParseProcessOutputArgs,
) -> Result<ParsedProcessOutput, CommandError> {
    Ok(match args.kind {
        ProcessOutputKind::Ps => {
            let pids = parse_linux_processes(&args.output, &args.process_name);
            ParsedProcessOutput { running: !pids.is_empty(), pids }
        }
        ProcessOutputKind::TasklistFind => {
            let pids = parse_windows_find(&args.output, &args.process_name);
            ParsedProcessOutput { running: !pids.is_empty(), pids }
        }
        ProcessOutputKind::TasklistRunning => {
            ParsedProcessOutput { pids: Vec::new(), running: parse_windows_running(&args.output, &args.process_name) }
        }
    })
}

// ---- starting the game ----------------------------------------------------------------------------------------

/// libuv's `DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP` for `detached: true`, plus `CREATE_NO_WINDOW` which libuv adds
/// for `windowsHide` when no stdio is inherited (all of it is `ignore` here).
#[cfg(windows)]
const DETACHED_LAUNCH_FLAGS: u32 = 0x0000_0008 | 0x0000_0200 | CREATE_NO_WINDOW;

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct StartProcessArgs {
    pub command: String,
    pub args: Vec<String>,
    pub cwd_units: Vec<u16>,
    /// `earlyExitMs` of `launchGame` (1500).
    pub early_exit_ms: u32,
}

/// `Failed.spawn_failed` is true when the program could not be started at all (the only case that moves on to the next
/// candidate); false when it started and exited with a non-zero code before `earlyExitMs`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum StartProcessResult {
    Started,
    #[serde(rename_all = "camelCase")]
    Failed { error: String, spawn_failed: bool },
}

#[cfg(unix)]
fn signal_name(signal: i32) -> String {
    match signal {
        1 => "SIGHUP".to_owned(),
        2 => "SIGINT".to_owned(),
        3 => "SIGQUIT".to_owned(),
        6 => "SIGABRT".to_owned(),
        9 => "SIGKILL".to_owned(),
        11 => "SIGSEGV".to_owned(),
        13 => "SIGPIPE".to_owned(),
        14 => "SIGALRM".to_owned(),
        15 => "SIGTERM".to_owned(),
        other => format!("signal {other}"),
    }
}

/// Spawns `command args` in `cwd`, detached, stdio the null device, no handle kept. Like Node's `spawn` with
/// `{ detached: true, stdio: "ignore", windowsHide }` followed by the early-exit rule: an exit with code 0 before
/// `early_exit_ms` is a start, any other early exit is an error (`spawn_failed: false`), and a child still running
/// after `early_exit_ms` is a start. Only a failure to spawn is `spawn_failed: true`. The started child is left alone
/// (a thread only reaps it when it ends, so no zombie stays on Linux).
pub(crate) fn start_process(command: &str, args: &[String], cwd: &Path, early_exit_ms: u32) -> StartProcessResult {
    let mut process = Process::new(command);
    process.args(args).current_dir(cwd).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    whmm_core::host_env::restore(&mut process);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        process.creation_flags(DETACHED_LAUNCH_FLAGS);
    }
    #[cfg(unix)]
    whmm_core::host_env::detach(&mut process);
    let mut child = match process.spawn() {
        Ok(child) => child,
        Err(error) => {
            let code = error_code(&error).unwrap_or_else(|| "UNKNOWN".to_owned());
            return StartProcessResult::Failed { error: format!("spawn {command} {code}"), spawn_failed: true };
        }
    };
    let deadline = Instant::now() + Duration::from_millis(u64::from(early_exit_ms));
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return StartProcessResult::Started,
            Ok(Some(status)) => {
                #[cfg_attr(not(unix), allow(unused_mut))]
                let mut detail = match status.code() {
                    Some(code) => format!("exited with code {code}"),
                    None => "exited with code null".to_owned(),
                };
                #[cfg(unix)]
                {
                    use std::os::unix::process::ExitStatusExt;
                    if let Some(signal) = status.signal() {
                        detail.push_str(&format!(" ({})", signal_name(signal)));
                    }
                }
                return StartProcessResult::Failed { error: detail, spawn_failed: false };
            }
            Ok(None) if Instant::now() >= deadline => break,
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            // The status cannot be read: the child exists, so treat it as started (Node would also have kept waiting).
            Err(_) => break,
        }
    }
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    StartProcessResult::Started
}

/// Starts one launch candidate. Never a rejection for a launch problem: the result says what happened.
#[specta::specta]
pub async fn launch_start_process(ctx: CommandContext, args: StartProcessArgs) -> Result<StartProcessResult, CommandError> {
    ctx.backend()
        .spawn_cpu(move || match path_from_units(&args.cwd_units) {
            Some(cwd) => start_process(&args.command, &args.args, &cwd, args.early_exit_ms),
            None => StartProcessResult::Failed { error: "The path is not valid on this platform".to_owned(), spawn_failed: true },
        })
        .await
}

pub fn commands() -> Vec<Command> {
    collect_commands![
        launch_write_mod_list,
        launch_write_structured_mod_list,
        launch_stage_modding_packs,
        launch_write_steam_appid,
        launch_find_game_processes,
        launch_is_windows_process_running,
        launch_terminate_game_process,
        launch_parse_process_output,
        launch_start_process
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "whmm-launch-io-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    #[test]
    fn encodings_follow_the_game_and_the_fallback_is_always_utf8() {
        let dir = temp_dir("enc");
        let text = units("mod \"Zwölf ü.pack\";\nmod \"日本語.pack\";");
        let result = write_mod_list(&dir, &text, "shogun2").unwrap();
        assert_eq!(result, WriteModListResult { file_name: "used_mods.txt".into(), used_fallback: false });
        let bytes = fs::read(dir.join("used_mods.txt")).unwrap();
        assert_eq!(bytes, "mod \"Zwölf ü.pack\";\nmod \"日本語.pack\";".encode_utf16().flat_map(|u| u.to_le_bytes()).collect::<Vec<_>>());
        assert_ne!(&bytes[..2], &[0xFF, 0xFE]);
        write_mod_list(&dir, &text, "wh3").unwrap();
        assert_eq!(fs::read(dir.join("used_mods.txt")).unwrap(), "mod \"Zwölf ü.pack\";\nmod \"日本語.pack\";".as_bytes());
        // an empty list is an empty file
        write_mod_list(&dir, &[], "wh3").unwrap();
        assert!(fs::read(dir.join("used_mods.txt")).unwrap().is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn lone_surrogates_match_nodes_writers() {
        // utf8: one U+FFFD per lone surrogate (Node: Buffer.from("a\ud800b\udc00", "utf8") = 61 efbfbd 62 efbfbd)
        let lone = [0x61, 0xD800, 0x62, 0xDC00, 0xD83D, 0xDE00];
        assert_eq!(encode_utf8(&lone), [0x61, 0xEF, 0xBF, 0xBD, 0x62, 0xEF, 0xBF, 0xBD, 0xF0, 0x9F, 0x98, 0x80]);
        // utf16le keeps the units as they are
        assert_eq!(
            encode_utf16le(&lone),
            [0x61, 0, 0x00, 0xD8, 0x62, 0, 0x00, 0xDC, 0x3D, 0xD8, 0x00, 0xDE]
        );
    }

    #[test]
    fn a_failing_used_mods_falls_back_to_utf8_my_mods_even_for_shogun2() {
        let dir = temp_dir("fallback");
        fs::create_dir(dir.join("used_mods.txt")).unwrap();
        let result = write_mod_list(&dir, &units("mod \"é.pack\";"), "shogun2").unwrap();
        assert_eq!(result, WriteModListResult { file_name: "my_mods.txt".into(), used_fallback: true });
        assert_eq!(fs::read(dir.join("my_mods.txt")).unwrap(), "mod \"é.pack\";".as_bytes());
        // the fallback failing too is the error, with the OS error code
        fs::remove_file(dir.join("my_mods.txt")).unwrap();
        fs::create_dir(dir.join("my_mods.txt")).unwrap();
        let error = write_mod_list(&dir, &units("x"), "wh3").unwrap_err();
        assert!(error_code(&error).is_some());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn steam_appid_is_written_in_place_without_a_newline() {
        let dir = temp_dir("appid");
        let path = dir.join("steam_appid.txt");
        fs::write(&path, "a much longer old value").unwrap();
        fs::write(&path, "34330".as_bytes()).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"34330");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn ps_parsing_matches_the_javascript_regex() {
        let out = "  101   20000 /usr/bin/wine Warhammer3.exe -x\n 102 9000 /x/warhammer3.exe\n\
                   103 20000 /y/WARHAMMER3.EXE\r\n104\t30000\tnothing\n  x 5 6 warhammer3.exe\n105 30000 \n\
                   106 30000 a\rwarhammer3.exe\n107 30000 \u{2028} warhammer3.exe\n108 10000 warhammer3.exe\n\
                   109 10001 warhammer3.exe";
        // 101, 103 match; 102 is too small; 104 has no name; 106 has a line terminator inside the command line;
        // 107's separators are all white space so the name still matches; 108 is exactly the limit; 109 is above it.
        assert_eq!(parse_linux_processes(out, "Warhammer3.exe"), [101.0, 103.0, 107.0, 109.0]);
        assert!(parse_linux_processes("", "Warhammer3.exe").is_empty());
        assert!(parse_linux_processes("\n\n", "Warhammer3.exe").is_empty());
        assert_eq!(parse_linux_processes("007 0020000 warhammer3.exe", "warhammer3.exe"), [7.0]);
        assert_eq!(parse_linux_processes("1 20000 ", ""), [1.0]);
        assert!(parse_linux_processes("1 20000", "").is_empty());
    }

    #[test]
    fn tasklist_parsing_keeps_the_minus_one_quirk() {
        let listed = "Warhammer3.exe                9876 Console                    1    1,234,567 K\r\n";
        assert_eq!(parse_windows_find(listed, "Warhammer3.exe"), [-1.0]);
        assert!(parse_windows_find("INFO: No tasks are running which match the specified criteria.\r\n", "Warhammer3.exe").is_empty());
        // find is case sensitive, running is not
        assert!(parse_windows_find("warhammer3.exe 1", "Warhammer3.exe").is_empty());
        assert!(parse_windows_running("warhammer3.exe 1", "Warhammer3.exe"));
        assert!(!parse_windows_running("", "Warhammer3.exe"));
    }

    #[cfg(windows)]
    fn shell(script: &str) -> (&'static str, Vec<String>) {
        ("cmd", vec!["/c".into(), script.into()])
    }
    #[cfg(not(windows))]
    fn shell(script: &str) -> (&'static str, Vec<String>) {
        ("sh", vec!["-c".into(), script.into()])
    }

    #[test]
    fn run_tool_reports_exit_codes_missing_programs_and_oversized_output() {
        let (program, args) = shell("exit 0");
        assert_eq!(run_tool(program, &args, 1024).unwrap(), "");
        let (program, args) = shell("echo hello");
        assert_eq!(run_tool(program, &args, 1024).unwrap().trim(), "hello");
        let (program, args) = shell("exit 7");
        let error = run_tool(program, &args, 1024).unwrap_err();
        assert_eq!(error.code, "7");
        assert!(error.message.starts_with("Command failed: "));
        let missing = run_tool("whmm-no-such-program-4f1c9a", &[], 1024).unwrap_err();
        assert_eq!(missing.code, "ENOENT");
        let (program, args) = shell("echo 0123456789");
        assert_eq!(run_tool(program, &args, 4).unwrap_err().code, "ERR_CHILD_PROCESS_STDIO_MAXBUFFER");
    }

    #[test]
    fn terminating_an_image_that_cannot_exist_rejects_and_other_platforms_do_nothing() {
        let fake = format!("whmm-launch-io-no-such-image-{}-{}.exe", std::process::id(), 0x5eed_u32);
        #[cfg(windows)]
        assert_eq!(terminate_game_process(&fake, "win32").unwrap_err().code, "128");
        #[cfg(unix)]
        assert_eq!(terminate_game_process(&fake, "linux").unwrap_err().code, "1");
        assert!(terminate_game_process(&fake, "darwin").is_ok());
        #[cfg(windows)]
        assert_eq!(is_windows_process_running(&fake), Some(false));
    }

    #[cfg(windows)]
    fn exit_with(code: u32) -> (String, Vec<String>) {
        ("cmd".to_owned(), vec!["/c".into(), format!("exit {code}")])
    }
    #[cfg(not(windows))]
    fn exit_with(code: u32) -> (String, Vec<String>) {
        ("sh".to_owned(), vec!["-c".into(), format!("exit {code}")])
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_started_program_has_a_session_of_its_own() {
        let dir = temp_dir("session");
        // The shell's pid and its session id (field 6 of its stat line), with the quoting the game's arguments need.
        let script = "echo \"$$ $(cut -d' ' -f6 /proc/$$/stat)\" > session; printf '%s\\n' \"$0\" \"$@\" > args";
        let args: Vec<String> = ["-c", script, "Räum \"2\".save", ";", "used_mods.txt;"]
            .iter()
            .map(|part| (*part).to_owned())
            .collect();
        assert_eq!(start_process("/bin/sh", &args, &dir, 5_000), StartProcessResult::Started);
        let session = fs::read_to_string(dir.join("session")).unwrap();
        let (pid, sid) = session.trim().split_once(' ').unwrap();
        assert_eq!(pid, sid, "the child must lead a new session");
        assert_eq!(
            fs::read_to_string(dir.join("args")).unwrap(),
            "Räum \"2\".save\n;\nused_mods.txt;\n"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn early_exit_rule_zero_is_started_nonzero_is_an_error_missing_is_a_spawn_failure() {
        let cwd = std::env::temp_dir();
        let (program, args) = exit_with(0);
        assert_eq!(start_process(&program, &args, &cwd, 1500), StartProcessResult::Started);
        let (program, args) = exit_with(7);
        assert_eq!(
            start_process(&program, &args, &cwd, 1500),
            StartProcessResult::Failed { error: "exited with code 7".into(), spawn_failed: false }
        );
        assert_eq!(
            start_process("whmm-no-such-program-4f1c9a", &[], &cwd, 1500),
            StartProcessResult::Failed { error: "spawn whmm-no-such-program-4f1c9a ENOENT".into(), spawn_failed: true }
        );
        // a missing working folder cannot start anything either
        let (program, args) = exit_with(0);
        let gone = cwd.join("whmm-launch-io-no-such-folder-4f1c9a");
        assert!(matches!(
            start_process(&program, &args, &gone, 1500),
            StartProcessResult::Failed { spawn_failed: true, .. }
        ));
    }

    #[test]
    fn a_child_still_running_after_the_early_exit_time_is_started_and_left_running() {
        let dir = temp_dir("longrun");
        let marker = dir.join("alive.txt");
        // writes its working folder and arguments, then sleeps about 3 s
        #[cfg(windows)]
        let (program, args) = ("cmd".to_owned(), vec!["/c".to_owned(), format!("cd > {} & ping -n 4 127.0.0.1 > nul", marker.display())]);
        #[cfg(not(windows))]
        let (program, args) = ("sh".to_owned(), vec!["-c".to_owned(), format!("pwd > '{}'; sleep 3", marker.display())]);
        let started = Instant::now();
        assert_eq!(start_process(&program, &args, &dir, 300), StartProcessResult::Started);
        assert!(started.elapsed() < Duration::from_millis(2500), "must return at the early-exit time, not wait for the child");
        let wait = Instant::now();
        while !marker.exists() && wait.elapsed() < Duration::from_secs(3) {
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(100));
        let written = fs::read_to_string(&marker).unwrap();
        assert_eq!(fs::canonicalize(written.trim()).unwrap(), fs::canonicalize(&dir).unwrap());
        std::thread::sleep(Duration::from_millis(3500));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn tasklist_priority_lookup_returns_real_pids() {
        assert_eq!(
            parse_windows_tasklist_ids(
                r#""Warhammer3.exe","1234","Console","1","22,000 K"
"Other.exe","44","Console","1","20,000 K""#,
                "Warhammer3.exe"
            ),
            vec![1234]
        );
    }

    #[test]
    fn commands_are_registered() {
        let names: Vec<&str> = commands().iter().map(|command| command.name).collect();
        assert!(names.contains(&"launch_write_mod_list") && names.contains(&"launch_parse_process_output"));
    }

    /// `launchIo` "launch modding-folder staging": copies keep their times, in order, up to the first newer target.
    #[test]
    fn modding_packs_copy_in_order_with_their_times_and_stop_at_a_newer_target() {
        use std::time::{Duration, UNIX_EPOCH};
        let dir = temp_dir("modding");
        let (source, data) = (dir.join("modding"), dir.join("data"));
        fs::create_dir_all(&source).unwrap();
        fs::create_dir_all(&data).unwrap();
        let set = |path: &std::path::Path, micros: u64| {
            let at = UNIX_EPOCH + Duration::from_micros(1_600_000_000_000_000 + micros);
            fs::OpenOptions::new().write(true).open(path).unwrap().set_modified(at).unwrap();
        };
        let units = |path: &std::path::Path| path.to_string_lossy().encode_utf16().collect::<Vec<u16>>();
        let copies: Vec<ModdingPackCopy> = ["first.pack", "blocked.pack", "later.pack"]
            .iter()
            .map(|name| {
                fs::write(source.join(name), name).unwrap();
                set(&source.join(name), 654_000);
                ModdingPackCopy { source_units: units(&source.join(name)), target_units: units(&data.join(name)) }
            })
            .collect();
        fs::write(data.join("blocked.pack"), "newer data").unwrap();
        let outcome = stage_modding_packs(StageModdingPacksArgs { copies }).unwrap();
        assert!(matches!(outcome, StageModdingPacksResult::TargetNewer { copy_index: 1 }));
        assert_eq!(fs::read_to_string(data.join("first.pack")).unwrap(), "first.pack");
        assert_eq!(
            fs::metadata(data.join("first.pack")).unwrap().modified().unwrap(),
            fs::metadata(source.join("first.pack")).unwrap().modified().unwrap()
        );
        assert_eq!(fs::read_to_string(data.join("blocked.pack")).unwrap(), "newer data");
        assert!(!data.join("later.pack").exists());

        // Times in the same millisecond count as equal, so the copy goes ahead.
        set(&source.join("first.pack"), 100);
        fs::write(data.join("first.pack"), "destination").unwrap();
        set(&data.join("first.pack"), 200);
        let copy = ModdingPackCopy { source_units: units(&source.join("first.pack")), target_units: units(&data.join("first.pack")) };
        let outcome = stage_modding_packs(StageModdingPacksArgs { copies: vec![copy] }).unwrap();
        assert!(matches!(outcome, StageModdingPacksResult::Staged));
        assert_eq!(fs::read_to_string(data.join("first.pack")).unwrap(), "first.pack");
        fs::remove_dir_all(dir).unwrap();
    }

    /// `launchIo` "mod-list files": the bytes of `used_mods.txt`, and of the `my_mods.txt` fallback, for every game.
    #[test]
    fn mod_list_files_match_the_goldens_for_every_game() {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../test/fixtures/launchIo");
        let manifest: Vec<serde_json::Value> =
            serde_json::from_slice(&fs::read(fixtures.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(manifest.len(), 80);
        let units = |text: &str| text.encode_utf16().collect::<Vec<u16>>();
        let dir = temp_dir("modlist-goldens");
        for entry in manifest {
            let field = |name: &str| entry[name].as_str().unwrap().to_owned();
            let (id, game, kind) = (field("id"), field("game"), field("kind"));
            let mods = ["!!!first.pack", "Zwölf Mönche ü.pack", "mod with spaces.pack", "日本語.pack"].map(units).to_vec();
            let working = [
                "add_working_directory \"Z:/synthetic/workshop/1234\";",
                "add_working_directory \"C:\\synthetic\\data folder\\mods\";",
            ]
            .map(units)
            .to_vec();
            let extras = |prefix: &str| {
                let folder = |path: &str| ExtraModListLine::Directory { path_units: units(&format!("{prefix}{path}")) };
                let pack = |name: &str| ExtraModListLine::Mod { name_units: units(name) };
                vec![
                    folder("/synthetic/user data/tempPacks"),
                    pack("!!!!out.pack"),
                    folder("/synthetic/overwrites ü"),
                    pack("overwrite_one.pack"),
                    folder("/synthetic/flows"),
                    pack("flow_one.pack"),
                ]
            };
            let text = if id.contains("-empty-") {
                build_structured_mod_list(Vec::new(), Vec::new(), Vec::new())
            } else if id.contains("-mods-only-") {
                build_structured_mod_list(Vec::new(), mods, Vec::new())
            } else {
                build_structured_mod_list(working, mods, extras(if id.contains("-full-linux-") { "Z:" } else { "" }))
            };
            let game_path = dir.join(&id);
            fs::create_dir_all(&game_path).unwrap();
            if kind == "fallback" {
                fs::create_dir(game_path.join("used_mods.txt")).unwrap();
            }
            let written = write_mod_list(&game_path, &text, &game).unwrap();
            assert_eq!(written.used_fallback, kind == "fallback", "{id}");
            let golden = fs::read(fixtures.join(format!("{id}.txt"))).unwrap();
            assert_eq!(fs::read(game_path.join(written.file_name)).unwrap(), golden, "{id}");
        }
        let _ = fs::remove_dir_all(dir);
    }
}
