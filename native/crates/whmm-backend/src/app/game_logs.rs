//! The Game Log tab's app side (T2b): the followed log and the error counts.
//!
//! One [`GameLogHost`] in the `AppState` owns what the main window can have open: at most one followed log (the tail),
//! one watcher of the game folder's log list, and the error-count cache. The game folder is the current game's
//! `gamePath`. Events go to the main window as legacy channels: `gameLogAppend` `{ path, lines, isReset }`,
//! `gameLogErrorCounts` `{ path: count }` and `gameLogListChanged`.
//!
//! The rules, as the TypeScript had them:
//! - the renderer only names a log; it must be one of the game's own logs directly in the game folder;
//! - the newest `open` wins: an older one answers "Game log open was cancelled.";
//! - the list watcher polls the game folder (depth 0, `.txt`, every second) and a game log's change is told to the
//!   renderer once, 300 ms after the last one;
//! - the error counts of `gameLogList` come from `game-log-error-counts.bin` (zstd level 1 JSON, version 1, valid while
//!   size and mtime match, a script log resumes from its last complete line); the rest is counted in the background and
//!   arrives through `gameLogErrorCounts`;
//! - everything stops when the main window closes, on quit (`stop_all`) and on a game switch.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use regress::{Flags, Regex};
use serde::ser::SerializeMap;
use serde::{Deserialize, Serialize, Serializer};
use tokio::task::JoinHandle;
use whmm_core::json::Json;

use super::folders::node_join;
use super::state::AppState;
use crate::backend::CancelToken;
use crate::events::WindowTarget;
use crate::game_log_list::{is_game_log_file_name, list_error, list_game_logs, GameLogInfo};
use crate::game_logs::{count_errors, follow_tail, tail_first_read, GameLogErrorCountState};
use crate::pack_headers::{self, PackHeadersScanArgs};
use crate::watch::{watch_run, WatchEventItem, WatchEventKind, WatchOut, WatchPollingArgs, WatchRootArgs, WatchStartArgs};

const MAX_MATCHES_PER_FILE: usize = 200;
const MAX_MATCHES_TOTAL: usize = 2000;
const MAX_MATCH_TEXT_UNITS: usize = 500;
const MAX_SCRIPT_LOOKUPS: usize = 500;
const MAX_SCRIPT_PATH_BYTES: usize = 500;
const LIST_CHANGED_DEBOUNCE: Duration = Duration::from_millis(300);
const TAIL_INTERVAL: Duration = Duration::from_millis(250);
const LIST_POLL_MS: u32 = 1000;
/// How long a stop waits for the tail and the watcher tasks to end.
const STOP_WAIT: Duration = Duration::from_secs(2);
const CACHE_FILE_NAME: &str = "game-log-error-counts.bin";
const CACHE_VERSION: u64 = 1;
const CACHE_COMPRESSION_LEVEL: i32 = 1;
const ERROR_LINES_SENTINEL: u64 = 7;
const NOT_CONFIGURED: &str = "The game folder is not configured.";
const OPEN_CANCELLED: &str = "Game log open was cancelled.";

// ---- Results of the five invokes ---------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GameLogListResult {
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub logs: Option<Vec<GameLogInfo>>,
    /// Log path -> error count, for logs already counted at their current size; the rest arrive via `gameLogErrorCounts`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub error_counts: Option<HashMap<String, u32>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GameLogOpenResult {
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub lines: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GameLogDone {
    pub success: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GameLogSearchMatch {
    pub file: String,
    pub line_number: u32,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GameLogSearchResult {
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub matches: Option<Vec<GameLogSearchMatch>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub truncated: Option<bool>,
}

/// What the renderer sent. A field of the wrong type counts as absent; the flags only count when exactly `true`.
#[derive(Debug, Clone, Default, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GameLogSearchArgs {
    #[serde(default, deserialize_with = "lenient")]
    #[specta(type = Option<String>)]
    pub query: Option<String>,
    #[serde(default, deserialize_with = "lenient")]
    #[specta(type = Option<bool>)]
    pub is_regex: Option<bool>,
    #[serde(default, deserialize_with = "lenient")]
    #[specta(type = Option<bool>)]
    pub case_sensitive: Option<bool>,
}

fn lenient<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).ok())
}

fn fail_list(error: impl Into<String>) -> GameLogListResult {
    GameLogListResult { success: false, error: Some(error.into()), logs: None, error_counts: None }
}

fn fail_open(error: impl Into<String>) -> GameLogOpenResult {
    GameLogOpenResult { success: false, error: Some(error.into()), lines: None }
}

fn fail_search(error: impl Into<String>) -> GameLogSearchResult {
    GameLogSearchResult { success: false, error: Some(error.into()), matches: None, truncated: None }
}

// ---- Paths --------------------------------------------------------------------------------------------------------

/// Node's `path.resolve(value)` (lexical): a relative path is taken from the current folder; no trailing separator.
fn resolve_path(value: &str) -> String {
    let separator = std::path::MAIN_SEPARATOR;
    let mut out = if Path::new(value).is_absolute() {
        node_join(&[value])
    } else {
        let cwd = std::env::current_dir().map(|dir| dir.to_string_lossy().into_owned()).unwrap_or_default();
        node_join(&[&cwd, value])
    };
    let root_length = root_length(&out);
    while out.len() > root_length && out.ends_with(['/', '\\']) {
        out.pop();
    }
    if out.is_empty() {
        out.push(separator);
    }
    out
}

/// Length of the root (`C:\`, `C:`, `/`) at the start of `path`.
fn root_length(path: &str) -> usize {
    let bytes = path.as_bytes();
    let drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    let after = if drive { 2 } else { 0 };
    if bytes.get(after).is_some_and(|byte| matches!(byte, b'/' | b'\\')) {
        after + 1
    } else {
        after
    }
}

/// Node's `path.dirname` and `path.basename` of a resolved path.
fn split_resolved(path: &str) -> (&str, &str) {
    let root = root_length(path);
    match path[root..].rfind(['/', '\\']) {
        Some(index) => (&path[..root + index], &path[root + index + 1..]),
        None => (&path[..root], &path[root..]),
    }
}

/// The renderer only gets to name a log; it must be one of the game's own logs directly in the game folder. Returns the
/// resolved path.
fn resolve_log_path(game_path: &str, value: Option<&str>) -> Option<String> {
    if game_path.is_empty() {
        return None;
    }
    let resolved = resolve_path(value?);
    let (dir, name) = split_resolved(&resolved);
    (dir == resolve_path(game_path) && is_game_log_file_name(name)).then(|| resolved.clone())
}

// ---- Error-count cache --------------------------------------------------------------------------------------------

/// One cache entry; the field order is the file's (`JSON.stringify` of the TypeScript entry).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Entry {
    /// Shown count, including a trailing partial line.
    errors: u64,
    /// Count state up to `scanned_bytes`, which a resumed scan continues from.
    resume: GameLogErrorCountState,
    size: u64,
    #[serde(serialize_with = "js_number")]
    mtime_ms: f64,
    /// Bytes counted so far: up to the last complete line, so a growing log resumes from here.
    scanned_bytes: u64,
}

/// A whole number is written without a fraction, like `JSON.stringify` does.
fn js_number<S: Serializer>(value: &f64, serializer: S) -> Result<S::Ok, S::Error> {
    if value.is_finite() && value.fract() == 0.0 && value.abs() < 9_007_199_254_740_992.0 {
        serializer.serialize_i64(*value as i64)
    } else {
        serializer.serialize_f64(*value)
    }
}

impl Entry {
    fn is_current(&self, log: &GameLogInfo) -> bool {
        self.size == log.size && self.mtime_ms == log.mtime_ms
    }
}

/// The entries in insertion order (the file lists them that way).
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Entries(Vec<(String, Entry)>);

impl Entries {
    fn get(&self, path: &str) -> Option<&Entry> {
        self.0.iter().find(|(key, _)| key == path).map(|(_, entry)| entry)
    }

    fn set(&mut self, path: &str, entry: Entry) {
        match self.0.iter_mut().find(|(key, _)| key == path) {
            Some(slot) => slot.1 = entry,
            None => self.0.push((path.to_owned(), entry)),
        }
    }

    /// `entries.delete` of every path in the game folder that is not listed.
    fn drop_unlisted(&mut self, game_path: &str, listed: &[GameLogInfo]) -> bool {
        let folder = resolve_path(game_path);
        let before = self.0.len();
        self.0.retain(|(path, _)| split_resolved(&resolve_path(path)).0 != folder || listed.iter().any(|log| &log.path == path));
        self.0.len() != before
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }

    #[cfg(test)]
    pub(crate) fn paths(&self) -> Vec<&str> {
        self.0.iter().map(|(path, _)| path.as_str()).collect()
    }
}

impl Serialize for Entries {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (path, entry) in &self.0 {
            map.serialize_entry(path, entry)?;
        }
        map.end()
    }
}

#[derive(Serialize)]
struct CacheFile<'a> {
    version: u64,
    entries: &'a Entries,
}

/// The cache file's text: version 1 and the entries, as the TypeScript wrote it.
pub(crate) fn cache_json(entries: &Entries) -> String {
    serde_json::to_string(&CacheFile { version: CACHE_VERSION, entries }).unwrap_or_default()
}

/// The entries of a cache file's JSON, in the file's order; a wrong version or text is an empty cache and a broken
/// entry is not kept.
pub(crate) fn parse_cache_json(text: &[u8]) -> Entries {
    use whmm_core::json::Json;
    let Some(Ok(Json::Obj(root))) = std::str::from_utf8(text).ok().map(Json::parse) else { return Entries::default() };
    if !matches!(root.get("version"), Some(Json::Num(version)) if *version == CACHE_VERSION as f64) {
        return Entries::default();
    }
    let Some(Json::Obj(entries)) = root.get("entries") else { return Entries::default() };
    Entries(entries.iter().filter_map(|(path, value)| Some((path.clone(), serde_json::from_str::<Entry>(&value.to_json_string()).ok()?))).collect())
}

/// Reads a cache file; a missing, unreadable or corrupt one is an empty cache.
pub(crate) fn read_cache_file(path: &Path) -> Entries {
    let Ok(compressed) = std::fs::read(path) else { return Entries::default() };
    match whmm_core::zstd_codec::decompress(&compressed) {
        Ok(json) => parse_cache_json(&json),
        Err(_) => Entries::default(),
    }
}

fn write_cache_file(path: &Path, entries: &Entries) {
    let result = whmm_core::zstd_codec::compress(cache_json(entries).as_bytes(), CACHE_COMPRESSION_LEVEL).and_then(|bytes| std::fs::write(path, bytes).map_err(|error| error.to_string()));
    if let Err(error) = result {
        log::error!("Failed to write cache {}: {error}", path.display());
    }
}

/// Counts one log from the start, or from where the cached entry stopped (a script log only ever grows;
/// `lua_mod_log.txt` is rewritten each launch, so it is always counted again).
pub(crate) fn scan_entry(log: &GameLogInfo, previous: Option<&Entry>) -> Result<Entry, String> {
    let resumable = previous.filter(|previous| log.is_script_log && log.size >= previous.scanned_bytes);
    let start = resumable.map_or(0, |previous| previous.scanned_bytes);
    if log.size < start {
        return Err("Game log size is outside the safe byte range".to_owned());
    }
    let prior = resumable.map_or(GameLogErrorCountState { errors: 0, lines_since_match: ERROR_LINES_SENTINEL }, |previous| previous.resume.clone());
    let result = count_errors(Path::new(&log.path), start, log.size, prior).map_err(|error| error.message)?;
    if result.scanned_bytes < start || result.scanned_bytes > log.size || result.resume.lines_since_match > ERROR_LINES_SENTINEL {
        return Err("Rust returned an invalid game log error count".to_owned());
    }
    Ok(Entry { errors: result.errors, resume: result.resume, size: log.size, mtime_ms: log.mtime_ms, scanned_bytes: result.scanned_bytes })
}

// ---- Search -------------------------------------------------------------------------------------------------------

/// `query.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")`.
fn escape_literal(query: &str) -> Vec<u16> {
    let mut out = Vec::new();
    let mut buffer = [0u16; 2];
    for ch in query.chars() {
        if matches!(ch, '.' | '*' | '+' | '?' | '^' | '$' | '{' | '}' | '(' | ')' | '|' | '[' | ']' | '\\') {
            out.push(u16::from(b'\\'));
        }
        out.extend_from_slice(ch.encode_utf16(&mut buffer));
    }
    out
}

/// The first parenthesis fault of a pattern, in parse order: a `)` with no open group, or a group still open at the end.
fn paren_fault(pattern: &str) -> Option<&'static str> {
    let (mut depth, mut in_class, mut escaped) = (0usize, false, false);
    for ch in pattern.chars() {
        if escaped {
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if in_class {
            in_class = ch != ']';
        } else if ch == '[' {
            in_class = true;
        } else if ch == '(' {
            depth += 1;
        } else if ch == ')' {
            if depth == 0 {
                return Some("Unmatched ')'");
            }
            depth -= 1;
        }
    }
    (depth > 0).then_some("Unterminated group")
}

/// V8's reason for what `regress` words differently (`Invalid regular expression: /<source>/<flags>: <reason>`). A fault
/// without a V8 equivalent here keeps `regress`'s own text.
fn v8_reason(error: &str, pattern: &str) -> String {
    match error {
        "Unbalanced parenthesis" => paren_fault(pattern).unwrap_or("Unterminated group").to_owned(),
        "Unbalanced bracket" => "Unterminated character class".to_owned(),
        "Invalid atom character" => "Nothing to repeat".to_owned(),
        "Incomplete escape" => "\\ at end of pattern".to_owned(),
        "Invalid quantifier" => "numbers out of order in {} quantifier".to_owned(),
        text if text.starts_with("Range values reversed") => "Range out of order in character class".to_owned(),
        text if text.contains("named capture group") => (if pattern.contains("(?<") { "Invalid capture group name" } else { "Invalid group" }).to_owned(),
        text => text.to_owned(),
    }
}

fn compile_query(query: &str, is_regex: bool, case_sensitive: bool) -> Result<Regex, String> {
    let units: Vec<u16> = if is_regex { query.encode_utf16().collect() } else { escape_literal(query) };
    let flags = Flags { icase: !case_sensitive, ..Flags::default() };
    Regex::from_unicode(units.iter().map(|&unit| u32::from(unit)), flags)
        .map_err(|error| format!("Invalid regular expression: /{query}/{}: {}", if case_sensitive { "" } else { "i" }, v8_reason(&error.to_string(), query)))
}

/// The lines of a file, split like Node's `readline` does (`\n`, `\r\n`, a lone `\r`), as lossy UTF-8. The last line
/// counts only when it is not empty. A read error ends the iteration.
struct Lines<R: std::io::Read> {
    input: R,
    buffer: Vec<u8>,
    start: usize,
    searched: usize,
    eof: bool,
}

impl<R: std::io::Read> Lines<R> {
    fn new(input: R) -> Self {
        Self { input, buffer: Vec::new(), start: 0, searched: 0, eof: false }
    }
}

impl<R: std::io::Read> Iterator for Lines<R> {
    type Item = String;

    fn next(&mut self) -> Option<String> {
        loop {
            let found = self.buffer[self.searched..].iter().position(|byte| matches!(byte, b'\n' | b'\r')).map(|index| self.searched + index);
            match found {
                // A `\r` at the very end waits for the next byte: it may be the `\r` of a `\r\n`.
                Some(index) if self.buffer[index] == b'\r' && index + 1 == self.buffer.len() && !self.eof => self.searched = index,
                Some(index) => {
                    let line = String::from_utf8_lossy(&self.buffer[self.start..index]).into_owned();
                    let crlf = self.buffer[index] == b'\r' && self.buffer.get(index + 1) == Some(&b'\n');
                    self.start = index + if crlf { 2 } else { 1 };
                    self.searched = self.start;
                    return Some(line);
                }
                None => {
                    self.searched = self.buffer.len();
                    if self.eof {
                        if self.start >= self.buffer.len() {
                            return None;
                        }
                        let line = String::from_utf8_lossy(&self.buffer[self.start..]).into_owned();
                        self.start = self.buffer.len();
                        return Some(line);
                    }
                }
            }
            if self.start > 0 {
                self.buffer.drain(..self.start);
                self.searched -= self.start;
                self.start = 0;
            }
            let mut chunk = [0u8; 64 * 1024];
            match self.input.read(&mut chunk) {
                Ok(0) | Err(_) => self.eof = true,
                Ok(read) => self.buffer.extend_from_slice(&chunk[..read]),
            }
        }
    }
}

/// `searchLogs`: every game log of the folder, newest first, in turn.
pub(crate) fn search_logs(game_path: &str, query: &str, is_regex: bool, case_sensitive: bool) -> GameLogSearchResult {
    if query.is_empty() {
        return GameLogSearchResult { success: true, error: None, matches: Some(Vec::new()), truncated: Some(false) };
    }
    let regex = match compile_query(query, is_regex, case_sensitive) {
        Ok(regex) => regex,
        Err(error) => return fail_search(error),
    };
    let logs = match list_game_logs(Path::new(game_path)) {
        Ok(logs) => logs,
        Err(error) => return fail_search(list_error(&error, "scandir", Path::new(game_path)).message),
    };
    let mut matches: Vec<GameLogSearchMatch> = Vec::new();
    let mut truncated = false;
    for log in logs {
        if matches.len() >= MAX_MATCHES_TOTAL {
            truncated = true;
            break;
        }
        // An unreadable log (locked or removed mid-search) is skipped.
        let Ok(file) = std::fs::File::open(&log.path) else { continue };
        let mut file_matches = 0;
        for (index, line) in Lines::new(file).enumerate() {
            let units: Vec<u16> = line.encode_utf16().collect();
            if regex.find_from_ucs2(&units, 0).next().is_none() {
                continue;
            }
            if file_matches >= MAX_MATCHES_PER_FILE || matches.len() >= MAX_MATCHES_TOTAL {
                truncated = true;
                break;
            }
            file_matches += 1;
            // The cut is in UTF-16 units; a cut inside a surrogate pair leaves a lone surrogate, which a Rust string
            // keeps as U+FFFD.
            let text = if units.len() > MAX_MATCH_TEXT_UNITS { String::from_utf16_lossy(&units[..MAX_MATCH_TEXT_UNITS]) } else { line };
            matches.push(GameLogSearchMatch { file: log.path.clone(), line_number: (index + 1) as u32, text });
        }
    }
    GameLogSearchResult { success: true, error: None, matches: Some(matches), truncated: Some(truncated) }
}

// ---- The host -----------------------------------------------------------------------------------------------------

struct TailHandle {
    id: u64,
    token: CancelToken,
    task: Option<JoinHandle<()>>,
}

struct ListHandle {
    path: String,
    token: CancelToken,
    task: JoinHandle<()>,
}

#[derive(Default)]
struct HostInner {
    /// Counts `open` requests and stops: only the newest request may start a tail.
    open_seq: u64,
    tail: Option<TailHandle>,
    list: Option<ListHandle>,
    /// Counts the list-changed timers; only the newest fires.
    debounce_seq: u64,
}

#[derive(Default)]
struct Scans {
    running: bool,
    pending: Option<(String, Vec<GameLogInfo>)>,
}

#[derive(Default)]
pub(crate) struct GameLogHost {
    inner: Mutex<HostInner>,
    cache: Mutex<Option<Entries>>,
    cache_dirty: Mutex<bool>,
    scans: Mutex<Scans>,
}

impl GameLogHost {
    /// Whether a log is open or the list watcher runs.
    #[cfg(test)]
    pub(crate) fn is_active(&self) -> bool {
        let inner = locked(&self.inner);
        inner.tail.is_some() || inner.list.is_some()
    }
}

fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Reports what the list watcher sees; a game log's change schedules the debounced notification.
struct ListOut {
    state: Arc<AppState>,
}

impl WatchOut for ListOut {
    fn ready(&self, _root_id: &str) {}

    fn events(&self, _root_id: &str, events: Vec<WatchEventItem>) {
        for item in events {
            if matches!(item.kind, WatchEventKind::AddedDir | WatchEventKind::RemovedDir) {
                continue;
            }
            let path = String::from_utf16_lossy(&item.path_units);
            let name = Path::new(&path).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            if is_game_log_file_name(&name) {
                self.state.schedule_list_changed();
            }
        }
    }

    fn error(&self, _root_id: &str, code: String, message: String) {
        log::info!("Game log watcher error: {code} {message}");
    }
}

impl AppState {
    fn emit_game_log(&self, channel: &str, payload: serde_json::Value) {
        self.sink.emit_window(WindowTarget::Main, channel, payload.to_string());
    }

    fn cache_path(&self) -> Option<PathBuf> {
        self.facts().map(|facts| Path::new(&facts.user_data_dir).join(CACHE_FILE_NAME))
    }

    // ---- list ----

    /// `gameLogList`: the logs, the counts already known, and (in the background) the counts still missing.
    pub(crate) async fn game_log_list(self: &Arc<Self>) -> GameLogListResult {
        let game_path = self.current_game_path();
        if game_path.is_empty() {
            return fail_list(NOT_CONFIGURED);
        }
        let folder = PathBuf::from(&game_path);
        let listed = tokio::task::spawn_blocking(move || list_game_logs(&folder).map_err(|error| list_error(&error, "scandir", &folder).message)).await;
        let logs = match listed {
            Ok(Ok(logs)) => logs,
            Ok(Err(message)) => return fail_list(message),
            Err(error) => return fail_list(error.to_string()),
        };
        self.ensure_list_watcher(&game_path);
        let error_counts = self.cached_error_counts(&logs).await;
        self.schedule_error_scan(game_path, logs.clone());
        GameLogListResult { success: true, error: None, logs: Some(logs), error_counts: Some(error_counts) }
    }

    fn ensure_list_watcher(self: &Arc<Self>, game_path: &str) {
        let mut inner = locked(&self.game_logs.inner);
        if inner.list.as_ref().is_some_and(|list| list.path == game_path) {
            return;
        }
        if let Some(old) = inner.list.take() {
            old.token.cancel();
        }
        inner.debounce_seq += 1;
        // The game holds the live log open, so native fs events are unreliable: poll.
        let args = WatchStartArgs {
            roots: vec![WatchRootArgs { root_id: "0".to_owned(), path_units: crate::watch::units_of(Path::new(game_path)), depth: 0, follow_symlinks: false, settle: None }],
            atomic_ms: 0,
            polling: Some(WatchPollingArgs { interval_ms: LIST_POLL_MS }),
            ignore_substrings: Vec::new(),
            file_extensions: vec![".txt".to_owned()],
        };
        let token = CancelToken::new();
        let out: Arc<dyn WatchOut> = Arc::new(ListOut { state: self.clone() });
        let task_token = token.clone();
        let task = tokio::spawn(async move {
            match watch_run(args, task_token, out).await {
                Ok(()) => {}
                Err(error) if error.code == "CANCELLED" => {}
                Err(error) => log::info!("Game log watcher error: {}", error.message),
            }
        });
        inner.list = Some(ListHandle { path: game_path.to_owned(), token, task });
    }

    /// Tells the renderer the list changed, 300 ms after the last change.
    fn schedule_list_changed(self: &Arc<Self>) {
        let sequence = {
            let mut inner = locked(&self.game_logs.inner);
            inner.debounce_seq += 1;
            inner.debounce_seq
        };
        let state = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(LIST_CHANGED_DEBOUNCE).await;
            if locked(&state.game_logs.inner).debounce_seq == sequence {
                state.emit_game_log("gameLogListChanged", serde_json::Value::Null);
            }
        });
    }

    fn stop_list_watcher(&self) -> Option<JoinHandle<()>> {
        let mut inner = locked(&self.game_logs.inner);
        inner.debounce_seq += 1;
        inner.list.take().map(|list| {
            list.token.cancel();
            list.task
        })
    }

    // ---- tail ----

    /// `gameLogOpen`: the log's complete lines now, and `gameLogAppend` for what follows. The newest open wins.
    pub(crate) async fn game_log_open(self: &Arc<Self>, value: Option<String>) -> GameLogOpenResult {
        let request = {
            let mut inner = locked(&self.game_logs.inner);
            inner.open_seq += 1;
            inner.open_seq
        };
        let Some(path) = resolve_log_path(&self.current_game_path(), value.as_deref()) else { return fail_open("Not a game log file.") };
        let token = CancelToken::new();
        {
            let mut inner = locked(&self.game_logs.inner);
            if inner.open_seq != request {
                return fail_open(OPEN_CANCELLED);
            }
            if let Some(previous) = inner.tail.replace(TailHandle { id: request, token: token.clone(), task: None }) {
                previous.token.cancel();
            }
        }
        let read = tail_first_read(Path::new(&path)).await;
        let mut inner = locked(&self.game_logs.inner);
        if inner.tail.as_ref().map(|tail| tail.id) != Some(request) {
            return fail_open(OPEN_CANCELLED);
        }
        match read {
            Err(error) => {
                inner.tail = None;
                fail_open(error.message)
            }
            Ok((lines, offset)) => {
                let state = self.clone();
                let followed = path.clone();
                let task = tokio::spawn(follow_tail(PathBuf::from(&path), offset, TAIL_INTERVAL, token, move |lines, is_reset| {
                    state.emit_game_log("gameLogAppend", serde_json::json!({ "path": followed, "lines": lines, "isReset": is_reset }));
                }));
                if let Some(tail) = inner.tail.as_mut() {
                    tail.task = Some(task);
                }
                GameLogOpenResult { success: true, error: None, lines: Some(lines) }
            }
        }
    }

    fn stop_tail(&self) -> Option<JoinHandle<()>> {
        let mut inner = locked(&self.game_logs.inner);
        // An open still checking the log name must not start a tail after this.
        inner.open_seq += 1;
        inner.tail.take().and_then(|tail| {
            tail.token.cancel();
            tail.task
        })
    }

    pub(crate) fn game_log_close(&self) -> GameLogDone {
        drop(self.stop_tail());
        GameLogDone { success: true }
    }

    pub(crate) fn game_log_stop_watching(&self) -> GameLogDone {
        drop(self.stop_list_watcher());
        GameLogDone { success: true }
    }

    /// Closes the open tail and the list watcher (main window closed, quit, game switch) and waits for them to end.
    pub(crate) async fn stop_game_logs(&self) {
        for task in [self.stop_tail(), self.stop_list_watcher()].into_iter().flatten() {
            let _ = tokio::time::timeout(STOP_WAIT, task).await;
        }
    }

    /// A game switch: the same stop, without waiting.
    pub(crate) fn stop_game_logs_detached(&self) {
        drop(self.stop_tail());
        drop(self.stop_list_watcher());
    }

    // ---- search ----

    pub(crate) async fn game_log_search(self: &Arc<Self>, args: GameLogSearchArgs) -> GameLogSearchResult {
        let game_path = self.current_game_path();
        if game_path.is_empty() {
            return fail_search(NOT_CONFIGURED);
        }
        let Some(query) = args.query else { return fail_search("Invalid search.") };
        let (is_regex, case_sensitive) = (args.is_regex == Some(true), args.case_sensitive == Some(true));
        match tokio::task::spawn_blocking(move || search_logs(&game_path, &query, is_regex, case_sensitive)).await {
            Ok(result) => result,
            Err(error) => fail_search(error.to_string()),
        }
    }

    // ---- the mods a script comes from ----

    /// `gameLogScriptMods`: for each script a log's errors name, the installed mods that contain it, in load order
    /// (the first wins). The renderer knows which of them are enabled.
    pub(crate) async fn game_log_script_mods(self: &Arc<Self>, scripts: Vec<String>) -> HashMap<String, Vec<String>> {
        // Keyed by the normalised name; the answer uses each name as it was sent.
        let mut requested: HashMap<String, Vec<String>> = HashMap::new();
        for script in scripts.into_iter().take(MAX_SCRIPT_LOOKUPS) {
            if script.len() > MAX_SCRIPT_PATH_BYTES {
                continue;
            }
            if let Some(name) = pack_headers::script_name(&script) {
                requested.entry(name).or_default().push(script);
            }
        }
        let game = self.current_game();
        let Some(user_data_path) = self.facts().map(|facts| facts.user_data_dir) else { return HashMap::new() };
        if requested.is_empty() {
            return HashMap::new();
        }
        let mods = self.read(|inner| inner.fields.get("allMods").and_then(Json::as_arr).cloned().unwrap_or_default());
        let paths = self
            .sort_by_name_and_load_order(mods.into_iter().filter(|m| !m.get("isDeleted").is_some_and(Json::is_truthy)).collect())
            .iter()
            .filter_map(|m| m.get("path").and_then(Json::as_str))
            .filter(|path| !path.is_empty())
            .map(str::to_owned)
            .collect();
        let args = PackHeadersScanArgs { game: game.clone(), user_data_path, paths };
        let wanted: Vec<String> = requested.keys().cloned().collect();
        let found = tokio::task::spawn_blocking(move || pack_headers::find_scripts(args, &wanted).map(|found| (wanted, found))).await;
        let (wanted, found) = match found {
            Ok(Ok(found)) => found,
            Ok(Err(error)) => {
                log::warn!("Script lookup failed: {}", error.message);
                return HashMap::new();
            }
            Err(error) => {
                log::warn!("Script lookup failed: {error}");
                return HashMap::new();
            }
        };
        if self.current_game() != game {
            return HashMap::new();
        }
        let mut result = HashMap::new();
        for (name, packs) in wanted.into_iter().zip(found) {
            if packs.is_empty() {
                continue;
            }
            for script in requested.remove(&name).unwrap_or_default() {
                result.insert(script, packs.clone());
            }
        }
        result
    }

    // ---- error counts ----

    async fn ensure_cache_loaded(&self) {
        if locked(&self.game_logs.cache).is_some() {
            return;
        }
        let path = self.cache_path();
        let loaded = tokio::task::spawn_blocking(move || path.map(|path| read_cache_file(&path)).unwrap_or_default()).await.unwrap_or_default();
        locked(&self.game_logs.cache).get_or_insert(loaded);
    }

    /// Counts already known for these logs at their current size and mtime.
    async fn cached_error_counts(&self, logs: &[GameLogInfo]) -> HashMap<String, u32> {
        self.ensure_cache_loaded().await;
        let cache = locked(&self.game_logs.cache);
        let entries = cache.as_ref();
        logs.iter()
            .filter_map(|log| entries?.get(&log.path).filter(|entry| entry.is_current(log)).map(|entry| (log.path.clone(), entry.errors.min(u64::from(u32::MAX)) as u32)))
            .collect()
    }

    /// Counts errors in every log whose size or mtime changed since it was last counted, in the background, and drops
    /// cached logs that are gone from the game folder. A call while a scan runs restarts it with the newer listing.
    fn schedule_error_scan(self: &Arc<Self>, game_path: String, logs: Vec<GameLogInfo>) {
        {
            let mut scans = locked(&self.game_logs.scans);
            scans.pending = Some((game_path, logs));
            if scans.running {
                return;
            }
            scans.running = true;
        }
        let state = self.clone();
        tokio::spawn(async move {
            loop {
                let next = {
                    let mut scans = locked(&state.game_logs.scans);
                    let next = scans.pending.take();
                    if next.is_none() {
                        scans.running = false;
                    }
                    next
                };
                let Some((game_path, logs)) = next else { return };
                state.run_error_scan(&game_path, &logs).await;
            }
        });
    }

    async fn run_error_scan(self: &Arc<Self>, game_path: &str, logs: &[GameLogInfo]) {
        self.ensure_cache_loaded().await;
        if locked(&self.game_logs.cache).as_mut().is_some_and(|entries| entries.drop_unlisted(game_path, logs)) {
            *locked(&self.game_logs.cache_dirty) = true;
        }
        for log in logs {
            if locked(&self.game_logs.scans).pending.is_some() {
                break;
            }
            let previous = locked(&self.game_logs.cache).as_ref().and_then(|entries| entries.get(&log.path).cloned());
            if previous.as_ref().is_some_and(|entry| entry.is_current(log)) {
                continue;
            }
            let counted = log.clone();
            // Locked or removed mid-scan: it is tried again on the next listing.
            if let Ok(Ok(entry)) = tokio::task::spawn_blocking(move || scan_entry(&counted, previous.as_ref())).await {
                let errors = entry.errors;
                locked(&self.game_logs.cache).get_or_insert_with(Entries::default).set(&log.path, entry);
                *locked(&self.game_logs.cache_dirty) = true;
                let mut counts = serde_json::Map::new();
                counts.insert(log.path.clone(), errors.into());
                self.emit_game_log("gameLogErrorCounts", serde_json::Value::Object(counts));
            }
        }
        let dirty = std::mem::take(&mut *locked(&self.game_logs.cache_dirty));
        if dirty {
            let entries = locked(&self.game_logs.cache).clone().unwrap_or_default();
            if let Some(path) = self.cache_path() {
                let _ = tokio::task::spawn_blocking(move || write_cache_file(&path, &entries)).await;
            }
        }
    }
}

#[cfg(test)]
#[path = "game_logs_tests.rs"]
mod tests;
