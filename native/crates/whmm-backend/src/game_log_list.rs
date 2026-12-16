//! Game log discovery (S24-1a): `listGameLogs`, `findLatestScriptLog`, `isGameLogFileName`, the script-log environment
//! head cache and the local-time filename timestamp, ported from `src/utility/logPaths.ts`. Returned paths are strings
//! (lossy for non-UTF-8 names); inputs travel as UTF-16 units like the other commands.
//!
//! Differences from the TypeScript (user decisions, S24-A / S24-0): name ties sort with `whmm_core::collation`
//! (D-COLLATION) and the local time zone comes from the OS through [`LocalClock`] (D-LOCALTIME).

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use whmm_core::collation;

use crate::backend::CommandContext;
use crate::collect_commands;
use crate::config_io::error_code;
use crate::error::CommandError;
use crate::game_paths::path_from_units;
use crate::node_fs_error::node_fs_error_message;
use crate::registry::Command;

const SCRIPT_LOG_PREFIX: &str = "script_log_";
const LUA_MOD_LOG_NAME: &str = "lua_mod_log.txt";
const ENVIRONMENT_HEAD_BYTES: usize = 8 * 1024;
const ENVIRONMENT_PREFIX: &[u8] = b"script libraries reloaded in ";
const ENVIRONMENT_SUFFIX: &[u8] = b" configuration";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum GameLogEnvironment {
    Frontend,
    Campaign,
    Battle,
}

#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GameLogInfo {
    pub name: String,
    pub path: String,
    #[specta(type = f64)]
    pub size: u64,
    pub mtime_ms: f64,
    /// Local time parsed from a `script_log_DDMMYY_HHMM` filename, as epoch ms.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub parsed_date: Option<f64>,
    pub is_script_log: bool,
    /// Script environment from the log's lib_header line; absent until the game writes it.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub environment: Option<GameLogEnvironment>,
}

// ---------------------------------------------------------------------------------------------------------------
// Local time

/// Wall-clock fields of an instant in the local time zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalFields {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
}

/// The one OS primitive the filename timestamp needs: epoch seconds to local wall-clock fields. Tests inject zones.
pub trait LocalClock {
    fn local_fields(&self, epoch_secs: i64) -> Option<LocalFields>;
}

/// The process's local zone: `localtime_r` on unix, `SystemTimeToTzSpecificLocalTime` on Windows.
pub struct SystemClock;

#[cfg(unix)]
extern "C" {
    /// POSIX `tzset`: re-reads TZ; the `libc` crate does not bind it on every unix target.
    fn tzset();
}

#[cfg(unix)]
impl LocalClock for SystemClock {
    #[allow(unsafe_code)]
    fn local_fields(&self, epoch_secs: i64) -> Option<LocalFields> {
        let time = libc::time_t::try_from(epoch_secs).ok()?;
        // SAFETY: `tm` is plain data, fully written by localtime_r on success; tzset has no preconditions.
        unsafe {
            tzset();
            let mut tm: libc::tm = std::mem::zeroed();
            if libc::localtime_r(&time, &mut tm).is_null() {
                return None;
            }
            Some(LocalFields {
                year: tm.tm_year + 1900,
                month: u32::try_from(tm.tm_mon + 1).ok()?,
                day: u32::try_from(tm.tm_mday).ok()?,
                hour: u32::try_from(tm.tm_hour).ok()?,
                minute: u32::try_from(tm.tm_min).ok()?,
            })
        }
    }
}

#[cfg(windows)]
impl LocalClock for SystemClock {
    #[allow(unsafe_code)]
    fn local_fields(&self, epoch_secs: i64) -> Option<LocalFields> {
        use windows_sys::Win32::Foundation::SYSTEMTIME;
        use windows_sys::Win32::System::Time::SystemTimeToTzSpecificLocalTime;

        let (year, month, day) = civil_from_days(epoch_secs.div_euclid(86_400));
        let second_of_day = epoch_secs.rem_euclid(86_400);
        let utc = SYSTEMTIME {
            wYear: u16::try_from(year).ok()?,
            wMonth: month as u16,
            wDayOfWeek: 0,
            wDay: day as u16,
            wHour: (second_of_day / 3600) as u16,
            wMinute: (second_of_day % 3600 / 60) as u16,
            wSecond: (second_of_day % 60) as u16,
            wMilliseconds: 0,
        };
        // SAFETY: both pointers reference live SYSTEMTIME values; a null zone means the current one.
        let local = unsafe {
            let mut local: SYSTEMTIME = std::mem::zeroed();
            if SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) == 0 {
                return None;
            }
            local
        };
        Some(LocalFields {
            year: i32::from(local.wYear),
            month: u32::from(local.wMonth),
            day: u32::from(local.wDay),
            hour: u32::from(local.wHour),
            minute: u32::from(local.wMinute),
        })
    }
}

/// Days since 1970-01-01 of a proleptic Gregorian date (Hinnant's algorithm).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let day_of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

#[cfg(any(windows, test))]
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z - era * 146_097;
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_part = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_part + 2) / 5 + 1;
    let month = if month_part < 10 { month_part + 3 } else { month_part - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        _ => 28,
    }
}

fn naive_epoch(fields: LocalFields) -> i64 {
    days_from_civil(i64::from(fields.year), i64::from(fields.month), i64::from(fields.day)) * 86_400
        + i64::from(fields.hour) * 3600
        + i64::from(fields.minute) * 60
}

/// `new Date(y, m - 1, d, h, min)` for fields that already satisfy the calendar. Mirrors V8: a wall time inside a
/// DST gap does not exist here (the caller's `getHours` check rejects it) and an ambiguous one takes the earlier
/// instant. Candidate offsets come from the zone just before and after the wall time, each verified by converting
/// back.
pub fn resolve_local_epoch_secs(clock: &dyn LocalClock, fields: LocalFields) -> Option<i64> {
    let naive = naive_epoch(fields);
    let mut best: Option<i64> = None;
    for probe in [naive - 86_400, naive, naive + 86_400] {
        let Some(at_probe) = clock.local_fields(probe) else { continue };
        let candidate = naive - (naive_epoch(at_probe) - probe);
        if clock.local_fields(candidate) == Some(fields) {
            best = Some(best.map_or(candidate, |current| current.min(candidate)));
        }
    }
    best
}

fn ascii_digits(bytes: &[u8]) -> Option<u32> {
    bytes.iter().try_fold(0u32, |acc, byte| byte.is_ascii_digit().then(|| acc * 10 + u32::from(byte - b'0')))
}

/// `script_log_DDMMYY_HHMM.txt` (any ASCII case) to local epoch ms, or `None` when the name does not match or is not
/// a real local date and time.
pub fn parse_script_log_timestamp_with(clock: &dyn LocalClock, file_name: &str) -> Option<f64> {
    let bytes = file_name.as_bytes();
    if bytes.len() != SCRIPT_LOG_PREFIX.len() + 11 + 4 {
        return None;
    }
    let (prefix, rest) = bytes.split_at(SCRIPT_LOG_PREFIX.len());
    if !prefix.eq_ignore_ascii_case(SCRIPT_LOG_PREFIX.as_bytes()) || rest[6] != b'_' || !rest[11..].eq_ignore_ascii_case(b".txt")
    {
        return None;
    }
    let day = ascii_digits(&rest[0..2])?;
    let month = ascii_digits(&rest[2..4])?;
    let year = 2000 + ascii_digits(&rest[4..6])? as i32;
    let hour = ascii_digits(&rest[7..9])?;
    let minute = ascii_digits(&rest[9..11])?;
    if !(1..=12).contains(&month) || day < 1 || day > days_in_month(year, month) || hour > 23 || minute > 59 {
        return None;
    }
    let secs = resolve_local_epoch_secs(clock, LocalFields { year, month, day, hour, minute })?;
    Some(secs as f64 * 1000.0)
}

/// [`parse_script_log_timestamp_with`] in the OS's local zone.
#[cfg(test)]
pub fn parse_script_log_timestamp(file_name: &str) -> Option<f64> {
    parse_script_log_timestamp_with(&SystemClock, file_name)
}

// ---------------------------------------------------------------------------------------------------------------
// Names and environment

/// Only the game's own log names may be opened or tailed.
pub fn is_game_log_file_name(file_name: &str) -> bool {
    file_name == LUA_MOD_LOG_NAME || (file_name.starts_with(SCRIPT_LOG_PREFIX) && file_name.ends_with(".txt"))
}

/// The environment named in the start of a script log (`/script libraries reloaded in (frontend|campaign|battle)
/// configuration/`, first match).
pub fn parse_game_log_environment(head: &[u8]) -> Option<GameLogEnvironment> {
    let mut from = 0;
    while let Some(found) = head.get(from..)?.windows(ENVIRONMENT_PREFIX.len()).position(|window| window == ENVIRONMENT_PREFIX) {
        let after = from + found + ENVIRONMENT_PREFIX.len();
        for (word, environment) in [
            (&b"frontend"[..], GameLogEnvironment::Frontend),
            (&b"campaign"[..], GameLogEnvironment::Campaign),
            (&b"battle"[..], GameLogEnvironment::Battle),
        ] {
            let rest = &head[after..];
            if rest.starts_with(word) && rest[word.len()..].starts_with(ENVIRONMENT_SUFFIX) {
                return Some(environment);
            }
        }
        from += found + 1;
    }
    None
}

type EnvironmentCache = Mutex<HashMap<String, Option<GameLogEnvironment>>>;

fn environment_cache() -> &'static EnvironmentCache {
    static CACHE: OnceLock<EnvironmentCache> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// path -> environment. Only settled results are kept (never evicted, like the TypeScript module cache): a found
/// marker, or a head already full without one.
fn read_game_log_environment(path: &Path, size: u64) -> Option<GameLogEnvironment> {
    let key = path.to_string_lossy().into_owned();
    if let Some(cached) = environment_cache().lock().ok()?.get(&key) {
        return *cached;
    }
    let mut file = File::open(path).ok()?;
    let mut head = vec![0u8; usize::try_from(size.min(ENVIRONMENT_HEAD_BYTES as u64)).ok()?];
    let mut filled = 0;
    while filled < head.len() {
        match file.read(&mut head[filled..]) {
            Ok(0) => break,
            Ok(read) => filled += read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return None,
        }
    }
    let environment = parse_game_log_environment(&head[..filled]);
    if environment.is_some() || filled >= ENVIRONMENT_HEAD_BYTES {
        environment_cache().lock().ok()?.insert(key, environment);
    }
    environment
}

// ---------------------------------------------------------------------------------------------------------------
// Listing

pub(crate) fn mtime_ms(time: SystemTime) -> f64 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(since) => duration_ms(since),
        Err(before) => -duration_ms(before.duration()),
    }
}

fn duration_ms(duration: Duration) -> f64 {
    duration.as_secs() as f64 * 1000.0 + f64::from(duration.subsec_nanos()) / 1e6
}

/// Names of the regular files directly inside `dir` (symlinks are not files, like `Dirent.isFile`).
fn read_file_names(dir: &Path) -> io::Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            if let Ok(name) = entry.file_name().into_string() {
                names.push(name);
            }
        }
    }
    Ok(names)
}

/// All `script_log_*` files plus `lua_mod_log.txt` in the game folder, newest first. A file whose `stat` fails is
/// dropped. `with_environment` reads (and caches) the head of each script log.
pub(crate) fn list_game_logs_with(
    game_path: &Path,
    clock: &dyn LocalClock,
    with_environment: bool,
) -> io::Result<Vec<GameLogInfo>> {
    let mut logs = Vec::new();
    for name in read_file_names(game_path)? {
        if !is_game_log_file_name(&name) {
            continue;
        }
        let path = game_path.join(&name);
        let Ok(meta) = fs::metadata(&path) else { continue };
        let is_script_log = name != LUA_MOD_LOG_NAME;
        let environment =
            if is_script_log && with_environment { read_game_log_environment(&path, meta.len()) } else { None };
        logs.push(GameLogInfo {
            parsed_date: parse_script_log_timestamp_with(clock, &name),
            path: path.to_string_lossy().into_owned(),
            size: meta.len(),
            mtime_ms: meta.modified().map(mtime_ms).unwrap_or(0.0),
            is_script_log,
            environment,
            name,
        });
    }
    logs.sort_by(|a, b| {
        let key = |log: &GameLogInfo| log.parsed_date.unwrap_or(log.mtime_ms);
        key(b).partial_cmp(&key(a)).unwrap_or(std::cmp::Ordering::Equal).then_with(|| collation::compare(&b.name, &a.name))
    });
    Ok(logs)
}

pub fn list_game_logs(game_path: &Path) -> io::Result<Vec<GameLogInfo>> {
    list_game_logs_with(game_path, &SystemClock, true)
}

/// The newest `script_log_*` file (any extension) by mtime, then path descending. A `stat` failure fails the call.
pub fn find_latest_script_log(game_path: &Path) -> io::Result<Option<PathBuf>> {
    let mut candidates = Vec::new();
    for name in read_file_names(game_path)? {
        if name.starts_with(SCRIPT_LOG_PREFIX) {
            let path = game_path.join(&name);
            let modified = mtime_ms(fs::metadata(&path)?.modified()?);
            candidates.push((path, modified));
        }
    }
    candidates.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| collation::compare(&b.0.to_string_lossy(), &a.0.to_string_lossy()))
    });
    Ok(candidates.into_iter().next().map(|(path, _)| path))
}

// ---------------------------------------------------------------------------------------------------------------
// Commands

pub(crate) fn list_error(error: &io::Error, syscall: &str, path: &Path) -> CommandError {
    CommandError::new(error_code(error).unwrap_or_else(|| "IO".to_owned()), node_fs_error_message(error, syscall, path))
}

fn game_path(units: &[u16]) -> Result<PathBuf, CommandError> {
    path_from_units(units).ok_or_else(|| CommandError::new("INVALID_PATH", "The path is not valid on this platform"))
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GameLogListArgs {
    pub game_path_units: Vec<u16>,
}

/// `listGameLogs`: a missing or unreadable folder is an error carrying Node's `scandir` text.
#[specta::specta]
pub async fn game_log_list(ctx: CommandContext, args: GameLogListArgs) -> Result<Vec<GameLogInfo>, CommandError> {
    let path = game_path(&args.game_path_units)?;
    ctx.backend()
        .spawn_cpu(move || list_game_logs(&path).map_err(|error| list_error(&error, "scandir", &path)))
        .await?
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GameLogFindLatestArgs {
    pub game_path_units: Vec<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GameLogFindLatestResult {
    /// `null` when the folder has no script log.
    pub path: Option<String>,
}

/// `findLatestScriptLog`.
#[specta::specta]
pub async fn game_log_find_latest_script(
    ctx: CommandContext,
    args: GameLogFindLatestArgs,
) -> Result<GameLogFindLatestResult, CommandError> {
    let path = game_path(&args.game_path_units)?;
    ctx.backend()
        .spawn_cpu(move || {
            find_latest_script_log(&path)
                .map(|latest| GameLogFindLatestResult { path: latest.map(|p| p.to_string_lossy().into_owned()) })
                .map_err(|error| list_error(&error, "scandir", &path))
        })
        .await?
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GameLogFileNameArgs {
    pub names: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GameLogFileNameResult {
    /// One flag per name, in order.
    pub is_game_log_file_name: Vec<bool>,
}

/// `isGameLogFileName` over a batch of names.
#[specta::specta]
pub async fn game_log_is_file_name(
    _ctx: CommandContext,
    args: GameLogFileNameArgs,
) -> Result<GameLogFileNameResult, CommandError> {
    Ok(GameLogFileNameResult { is_game_log_file_name: args.names.iter().map(|name| is_game_log_file_name(name)).collect() })
}

pub fn commands() -> Vec<Command> {
    collect_commands![game_log_list, game_log_find_latest_script, game_log_is_file_name]
}

#[cfg(test)]
#[path = "game_log_list_tests.rs"]
mod tests;
