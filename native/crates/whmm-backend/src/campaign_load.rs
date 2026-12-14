//! Campaign load timing (S24-1a): parses the `WHMM: campaign load ...` lines of a script log and waits for them,
//! ported from `src/appControl/campaignLoadTiming.ts`.
//!
//! Differences from the TypeScript (user decisions): the poll reads each log incrementally from a byte offset and
//! carries the last-match state (D-CAMPAIGN-INCREMENTAL); a "took X seconds" match that is not a finite number is
//! skipped instead of discarding an earlier valid one (D-CAMPAIGN-NAN); an unreadable log is skipped and the next
//! older log is tried in the same poll (D-CAMPAIGN-UNREADABLE); a non-finite timeout falls back to the default and a
//! huge one is capped at 7 days (D-NUMERIC-EDGE).
//!
//! The core is a step function over [`CampaignEnv`], so tests drive it with a virtual clock. The game-running flag is
//! pushed by TypeScript (`campaign_load_set_game_running`); S24-1b's state push writes the same flag.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use whmm_flows::js_coerce::string_to_number;

use crate::backend::CommandContext;
use crate::collect_commands;
use crate::error::CommandError;
use crate::game_log_list::{list_game_logs_with, mtime_ms, SystemClock};
use crate::game_paths::path_from_units;
use crate::registry::Command;

pub const DEFAULT_POLL_INTERVAL_MS: f64 = 1000.0;
pub const DEFAULT_EXIT_GRACE_MS: f64 = 5000.0;
pub const DEFAULT_TIMEOUT_MS: f64 = 10.0 * 60.0 * 1000.0;
pub const MAX_TIMEOUT_MS: f64 = 7.0 * 24.0 * 3600.0 * 1000.0;

const TOOK_PREFIX: &[u8] = b"WHMM: campaign load took ";
const TOOK_SUFFIX: &[u8] = b" seconds";
const MISSING_START: &[u8] = b"WHMM: campaign load start time missing";
const CONTINUE_NOT_FOUND: &[u8] = b"WHMM: loading screen continue button not found";

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CampaignLoadParse {
    Seconds(f64),
    MissingStart,
    ContinueNotFound,
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|window| window == needle)
}

/// What a script log has said so far; scanning more bytes only ever adds to it.
#[derive(Debug, Clone, Default)]
pub struct ParseState {
    last_seconds: Option<f64>,
    missing_start: bool,
    continue_not_found: bool,
}

impl ParseState {
    /// Folds in `/WHMM: campaign load took ([\d.]+) seconds/g` matches (the last finite one wins) and the two
    /// failure lines.
    pub fn scan(&mut self, bytes: &[u8]) {
        let mut from = 0;
        while let Some(found) = bytes.get(from..).and_then(|rest| rest.windows(TOOK_PREFIX.len()).position(|w| w == TOOK_PREFIX)) {
            let start = from + found + TOOK_PREFIX.len();
            let run = bytes[start..].iter().take_while(|byte| byte.is_ascii_digit() || **byte == b'.').count();
            if run > 0 && bytes[start + run..].starts_with(TOOK_SUFFIX) {
                let seconds = string_to_number(std::str::from_utf8(&bytes[start..start + run]).unwrap_or(""));
                if seconds.is_finite() {
                    self.last_seconds = Some(seconds);
                }
                from = start + run + TOOK_SUFFIX.len();
            } else {
                from += found + 1;
            }
        }
        self.missing_start |= contains(bytes, MISSING_START);
        self.continue_not_found |= contains(bytes, CONTINUE_NOT_FOUND);
    }

    pub fn outcome(&self) -> Option<CampaignLoadParse> {
        if let Some(seconds) = self.last_seconds {
            Some(CampaignLoadParse::Seconds(seconds))
        } else if self.missing_start {
            Some(CampaignLoadParse::MissingStart)
        } else if self.continue_not_found {
            Some(CampaignLoadParse::ContinueNotFound)
        } else {
            None
        }
    }
}

/// `parseCampaignLoadTime`: the campaign load result in a whole script log's text.
#[cfg(test)]
pub fn parse_campaign_load_time(text: &str) -> Option<CampaignLoadParse> {
    let mut state = ParseState::default();
    state.scan(text.as_bytes());
    state.outcome()
}

#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CampaignLoadMeasured {
    /// Always `true`.
    pub measured: bool,
    pub seconds: f64,
    pub script_log: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CampaignLoadFailed {
    /// Always `false`.
    pub measured: bool,
    pub reason: String,
}

/// `AppControlCampaignLoad`.
#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(untagged)]
pub enum CampaignLoadResult {
    Measured(CampaignLoadMeasured),
    Failed(CampaignLoadFailed),
}

fn failed(reason: &str) -> CampaignLoadResult {
    CampaignLoadResult::Failed(CampaignLoadFailed { measured: false, reason: reason.to_owned() })
}

pub const REASON_MISSING_START: &str = "The campaign script could not find the saved start time.";
pub const REASON_CONTINUE_NOT_FOUND: &str = "The loading screen Continue button was not found.";
pub const REASON_GAME_EXITED: &str = "The game exited before the campaign load time was logged.";
pub const REASON_TIMED_OUT: &str = "Timed out waiting for the campaign load time in the script log.";

/// A script log that may hold the result (modified at or after the launch).
#[derive(Debug, Clone)]
pub struct LogRef {
    pub name: String,
    pub path: PathBuf,
    pub mtime_ms: f64,
}

/// Bytes of a log from an offset to its end, plus the file's size at the time.
pub struct LogChunk {
    pub bytes: Vec<u8>,
    pub size: u64,
}

/// Everything a poll touches, so tests can script time, files and the game.
pub trait CampaignEnv {
    fn now_ms(&mut self) -> f64;
    /// Script logs modified at or after `sinceMs`, newest first.
    fn list_script_logs(&mut self) -> io::Result<Vec<LogRef>>;
    fn read_from(&mut self, log: &LogRef, offset: u64) -> io::Result<LogChunk>;
    fn is_game_running(&mut self) -> bool;
}

#[derive(Debug, Clone, Copy)]
pub struct WaitOptions {
    pub timeout_ms: f64,
    pub poll_interval_ms: f64,
    pub exit_grace_ms: f64,
}

/// A non-finite timeout is the default; a huge one is capped (a negative or zero one still means one poll).
pub fn normalize_timeout_ms(raw: f64) -> f64 {
    if raw.is_finite() {
        raw.min(MAX_TIMEOUT_MS)
    } else {
        DEFAULT_TIMEOUT_MS
    }
}

#[derive(Debug, Default)]
struct LogProgress {
    offset: u64,
    state: ParseState,
}

pub enum Step {
    Done(CampaignLoadResult),
    Sleep(f64),
}

pub struct CampaignWaiter {
    options: WaitOptions,
    deadline: f64,
    stopped_since: Option<f64>,
    progress: HashMap<PathBuf, LogProgress>,
}

impl CampaignWaiter {
    pub fn new(now_ms: f64, options: WaitOptions) -> Self {
        let options = WaitOptions { timeout_ms: normalize_timeout_ms(options.timeout_ms), ..options };
        Self { deadline: now_ms + options.timeout_ms, options, stopped_since: None, progress: HashMap::new() }
    }

    /// Reads what is new in `log` and returns what it says so far. The incomplete last line is scanned but not
    /// consumed, so a marker split across polls is only matched once it is whole.
    fn scan_log(&mut self, env: &mut dyn CampaignEnv, log: &LogRef) -> io::Result<Option<CampaignLoadParse>> {
        let progress = self.progress.entry(log.path.clone()).or_default();
        let mut chunk = env.read_from(log, progress.offset)?;
        if chunk.size < progress.offset {
            *progress = LogProgress::default();
            chunk = env.read_from(log, 0)?;
        }
        let complete = chunk.bytes.iter().rposition(|byte| *byte == b'\n').map_or(0, |last| last + 1);
        progress.state.scan(&chunk.bytes[..complete]);
        progress.offset += complete as u64;
        let mut probe = progress.state.clone();
        probe.scan(&chunk.bytes[complete..]);
        Ok(probe.outcome())
    }

    pub fn step(&mut self, env: &mut dyn CampaignEnv) -> Step {
        let mut found = None;
        if let Ok(logs) = env.list_script_logs() {
            for log in &logs {
                if let Ok(Some(parse)) = self.scan_log(env, log) {
                    found = Some((parse, log.name.clone()));
                    break;
                }
            }
        }
        match found {
            Some((CampaignLoadParse::Seconds(seconds), script_log)) => {
                return Step::Done(CampaignLoadResult::Measured(CampaignLoadMeasured { measured: true, seconds, script_log }));
            }
            Some((CampaignLoadParse::MissingStart, _)) => return Step::Done(failed(REASON_MISSING_START)),
            Some((CampaignLoadParse::ContinueNotFound, _)) => return Step::Done(failed(REASON_CONTINUE_NOT_FOUND)),
            None => {}
        }

        if env.is_game_running() {
            self.stopped_since = None;
        } else {
            let stopped_since = *self.stopped_since.get_or_insert_with(|| env.now_ms());
            if env.now_ms() - stopped_since >= self.options.exit_grace_ms {
                return Step::Done(failed(REASON_GAME_EXITED));
            }
        }
        let now = env.now_ms();
        if now >= self.deadline {
            return Step::Done(failed(REASON_TIMED_OUT));
        }
        Step::Sleep(self.options.poll_interval_ms.min((self.deadline - now).max(0.0)))
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Real environment

static GAME_RUNNING: AtomicBool = AtomicBool::new(true);

/// The Electron side's `isWH3Running` flag (polled there about every 2 s). Starts true so a wait that begins before
/// the first push does not mistake silence for an exit.
pub(crate) fn set_game_running(running: bool) {
    GAME_RUNNING.store(running, Ordering::Relaxed);
}

struct FsEnv {
    game_path: PathBuf,
    since_ms: f64,
}

impl CampaignEnv for FsEnv {
    fn now_ms(&mut self) -> f64 {
        mtime_ms(SystemTime::now())
    }

    fn list_script_logs(&mut self) -> io::Result<Vec<LogRef>> {
        let mut logs: Vec<LogRef> = list_game_logs_with(&self.game_path, &SystemClock, false)?
            .into_iter()
            .filter(|log| log.is_script_log && log.mtime_ms >= self.since_ms)
            .map(|log| LogRef { path: PathBuf::from(&log.path), name: log.name, mtime_ms: log.mtime_ms })
            .collect();
        logs.sort_by(|a, b| b.mtime_ms.partial_cmp(&a.mtime_ms).unwrap_or(std::cmp::Ordering::Equal));
        Ok(logs)
    }

    fn read_from(&mut self, log: &LogRef, offset: u64) -> io::Result<LogChunk> {
        let mut file = File::open(&log.path)?;
        let size = file.metadata()?.len();
        let mut bytes = Vec::new();
        if size > offset {
            file.seek(SeekFrom::Start(offset))?;
            file.read_to_end(&mut bytes)?;
        }
        Ok(LogChunk { bytes, size })
    }

    fn is_game_running(&mut self) -> bool {
        GAME_RUNNING.load(Ordering::Relaxed)
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Commands

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CampaignLoadWaitArgs {
    pub game_path_units: Vec<u16>,
    /// Only script logs modified at or after this time (epoch ms) are read.
    pub since_ms: f64,
    /// Default 10 minutes; a non-finite value falls back to it and anything above 7 days is capped.
    #[serde(default)]
    #[specta(optional)]
    pub timeout_ms: Option<f64>,
    #[serde(default)]
    #[specta(optional)]
    pub poll_interval_ms: Option<f64>,
    /// How long the game may look stopped before giving up (default 5 s).
    #[serde(default)]
    #[specta(optional)]
    pub exit_grace_ms: Option<f64>,
}

/// Polls the script logs of `game_path` modified at or after `since_ms` until a result, the game exiting or the
/// timeout. Cancellable through the command's request id. Shared with the control server (S24-1b).
pub(crate) async fn wait_for_campaign_load(
    ctx: &CommandContext,
    game_path: PathBuf,
    since_ms: f64,
    timeout_ms: f64,
) -> Result<CampaignLoadResult, CommandError> {
    wait_with_options(
        ctx,
        game_path,
        since_ms,
        WaitOptions {
            timeout_ms,
            poll_interval_ms: DEFAULT_POLL_INTERVAL_MS,
            exit_grace_ms: DEFAULT_EXIT_GRACE_MS,
        },
    )
    .await
}

async fn wait_with_options(
    ctx: &CommandContext,
    game_path: PathBuf,
    since_ms: f64,
    options: WaitOptions,
) -> Result<CampaignLoadResult, CommandError> {
    let mut env = FsEnv { game_path, since_ms };
    let mut waiter = CampaignWaiter::new(env.now_ms(), options);
    let backend = ctx.backend();
    loop {
        let (returned_waiter, returned_env, step) = tokio::select! {
            _ = ctx.cancelled() => return Err(CommandError::cancelled()),
            result = backend.spawn_cpu(move || {
                let step = waiter.step(&mut env);
                (waiter, env, step)
            }) => result?,
        };
        (waiter, env) = (returned_waiter, returned_env);
        match step {
            Step::Done(result) => return Ok(result),
            Step::Sleep(ms) => tokio::select! {
                _ = ctx.cancelled() => return Err(CommandError::cancelled()),
                _ = tokio::time::sleep(Duration::from_secs_f64(ms / 1000.0)) => {}
            },
        }
    }
}

/// Waits for the campaign load time in the script logs, polling until a result, the game exiting or the timeout.
/// Cancellable with the request id.
#[specta::specta]
pub async fn campaign_load_wait(
    ctx: CommandContext,
    args: CampaignLoadWaitArgs,
) -> Result<CampaignLoadResult, CommandError> {
    let game_path = path_from_units(&args.game_path_units)
        .ok_or_else(|| CommandError::new("INVALID_PATH", "The path is not valid on this platform"))?;
    let options = WaitOptions {
        timeout_ms: args.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS),
        poll_interval_ms: args.poll_interval_ms.filter(|ms| ms.is_finite()).unwrap_or(DEFAULT_POLL_INTERVAL_MS).max(1.0),
        exit_grace_ms: args.exit_grace_ms.filter(|ms| ms.is_finite()).unwrap_or(DEFAULT_EXIT_GRACE_MS),
    };
    wait_with_options(&ctx, game_path, args.since_ms, options).await
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CampaignLoadSetGameRunningArgs {
    pub running: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CampaignLoadSetGameRunningResult {}

/// Pushes the game-running flag a running [`campaign_load_wait`] reads each poll.
#[specta::specta]
pub async fn campaign_load_set_game_running(
    _ctx: CommandContext,
    args: CampaignLoadSetGameRunningArgs,
) -> Result<CampaignLoadSetGameRunningResult, CommandError> {
    set_game_running(args.running);
    Ok(CampaignLoadSetGameRunningResult {})
}

pub fn commands() -> Vec<Command> {
    collect_commands![campaign_load_wait, campaign_load_set_game_running]
}

#[cfg(test)]
#[path = "campaign_load_tests.rs"]
mod tests;
