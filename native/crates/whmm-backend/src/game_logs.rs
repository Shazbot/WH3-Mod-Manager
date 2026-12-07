//! Stateless Game Log reads (C8). TypeScript keeps ownership, path validation, polling, searches and caching;
//! these commands read bounded byte ranges and match the existing TypeScript tail/error-count rules.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::backend::CommandContext;
use crate::collect_commands;
use crate::config_io::error_code;
use crate::error::CommandError;
use crate::events::BackendEvent;
use crate::game_paths::path_from_units;
use crate::registry::Command;

const ERROR_GROUP_LINES: u64 = 6;
const ERROR_LINES_SENTINEL: u64 = ERROR_GROUP_LINES + 1;
const MAX_SAFE_JS_INTEGER: u64 = 9_007_199_254_740_991;

fn invalid_path() -> CommandError {
    CommandError::new("INVALID_PATH", "The path is not valid on this platform")
}

fn io_error(error: &io::Error) -> CommandError {
    CommandError::new(
        error_code(error).unwrap_or_else(|| "IO".to_owned()),
        error.to_string(),
    )
}

fn invalid_range() -> CommandError {
    CommandError::invalid_args("The log byte range is invalid")
}

fn allocation_error(error: impl std::fmt::Display) -> CommandError {
    CommandError::new(
        "IO",
        format!("Unable to allocate the requested log byte range: {error}"),
    )
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GameLogReadTailArgs {
    /// UTF-16 code units preserve Windows paths without transcoding through UTF-8.
    pub path_units: Vec<u16>,
    #[specta(type = f64)]
    pub offset: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GameLogReadTailResult {
    /// One decoded chunk avoids serializing a JSON string for every line; TypeScript splits the final newlines.
    pub text: String,
    #[specta(type = f64)]
    pub offset: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GameLogErrorCountState {
    #[specta(type = f64)]
    pub errors: u64,
    #[specta(type = f64)]
    pub lines_since_match: u64,
}

impl GameLogErrorCountState {
    #[cfg(test)]
    fn initial() -> Self {
        Self {
            errors: 0,
            lines_since_match: ERROR_LINES_SENTINEL,
        }
    }

    fn advance(&mut self, line: &[u8]) {
        self.lines_since_match = self.lines_since_match.saturating_add(1);
        if !is_error_line(line) {
            return;
        }
        if contains_ascii_case_insensitive(line, b"script error")
            || self.lines_since_match > ERROR_GROUP_LINES
        {
            self.errors = self.errors.saturating_add(1);
        }
        self.lines_since_match = 0;
    }

    fn finish_chunk(&mut self) {
        self.lines_since_match = self.lines_since_match.min(ERROR_LINES_SENTINEL);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GameLogCountErrorsArgs {
    /// UTF-16 code units preserve Windows paths without transcoding through UTF-8.
    pub path_units: Vec<u16>,
    #[specta(type = f64)]
    pub start: u64,
    #[specta(type = f64)]
    pub end: u64,
    pub prior_state: GameLogErrorCountState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GameLogCountErrorsResult {
    /// Includes a non-empty trailing partial line, like the Game Log tab's current count.
    #[specta(type = f64)]
    pub errors: u64,
    /// Count state only through the last complete line; the partial line is counted again when it completes.
    pub resume: GameLogErrorCountState,
    /// Absolute byte offset through the last complete line.
    #[specta(type = f64)]
    pub scanned_bytes: u64,
}

/// Node's `TextDecoder("utf-8", { fatal: true }).decode(bytes).replace(/^\uFEFF/, "")`.
/// TextDecoder removes one leading BOM itself; the explicit replace removes one more.
fn decode_log_bytes(bytes: Vec<u8>) -> String {
    match String::from_utf8(bytes) {
        Ok(mut text) => {
            for _ in 0..2 {
                if !text.starts_with('\u{FEFF}') {
                    break;
                }
                text.drain(..'\u{FEFF}'.len_utf8());
            }
            text
        }
        Err(error) => {
            // Buffer.toString("latin1") maps each byte to the same-valued Unicode code point and does not strip a BOM.
            error.into_bytes().into_iter().map(char::from).collect()
        }
    }
}

fn split_complete_lines(text: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut start = 0;
    for (newline, _) in text.match_indices('\n') {
        let end = if newline > start && text.as_bytes()[newline - 1] == b'\r' {
            newline - 1
        } else {
            newline
        };
        lines.push(text[start..end].to_owned());
        start = newline + 1;
    }
    lines
}

fn read_tail(path: &Path, offset: u64) -> Result<GameLogReadTailResult, CommandError> {
    if offset > MAX_SAFE_JS_INTEGER {
        return Err(invalid_range());
    }
    let mut file = File::open(path).map_err(|error| io_error(&error))?;
    let size = file.metadata().map_err(|error| io_error(&error))?.len();
    if size > MAX_SAFE_JS_INTEGER {
        return Err(invalid_range());
    }
    if size <= offset {
        return Ok(GameLogReadTailResult {
            text: String::new(),
            offset,
        });
    }

    let requested = size.checked_sub(offset).ok_or_else(invalid_range)?;
    let length = usize::try_from(requested)
        .map_err(|_| allocation_error("byte range exceeds addressable memory"))?;
    let mut buffer = Vec::new();
    buffer.try_reserve_exact(length).map_err(allocation_error)?;
    buffer.resize(length, 0);
    file.seek(SeekFrom::Start(offset))
        .map_err(|error| io_error(&error))?;
    let bytes_read = file.read(&mut buffer).map_err(|error| io_error(&error))?;
    buffer.truncate(bytes_read);

    let Some(last_newline) = buffer.iter().rposition(|byte| *byte == b'\n') else {
        return Ok(GameLogReadTailResult {
            text: String::new(),
            offset,
        });
    };
    let complete_length = last_newline + 1;
    buffer.truncate(complete_length);
    let text = decode_log_bytes(buffer);
    Ok(GameLogReadTailResult {
        text,
        offset: offset + complete_length as u64,
    })
}

/// Shared tail operation for the JSON backend command and the Node-only direct N-API adapter.
pub fn read_tail_from_units(
    path_units: &[u16],
    offset: u64,
) -> Result<GameLogReadTailResult, CommandError> {
    let path = path_from_units(path_units).ok_or_else(invalid_path)?;
    read_tail(&path, offset)
}

#[specta::specta]
pub async fn game_log_read_tail(
    ctx: CommandContext,
    args: GameLogReadTailArgs,
) -> Result<GameLogReadTailResult, CommandError> {
    ctx.backend()
        .spawn_cpu(move || {
            read_tail_from_units(&args.path_units, args.offset)
        })
        .await?
}

fn contains_ascii_case_insensitive(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window.eq_ignore_ascii_case(needle))
}

fn starts_with_ascii_case_insensitive(bytes: &[u8], prefix: &[u8]) -> bool {
    bytes.len() >= prefix.len() && bytes[..prefix.len()].eq_ignore_ascii_case(prefix)
}

fn is_error_line(line: &[u8]) -> bool {
    // Error lines are rare. Dispatch on the first byte so ordinary log lines are scanned once
    // instead of making a separate full-line pass for every alternative in ERROR_PATTERN.
    for (start, byte) in line.iter().enumerate() {
        let suffix = &line[start..];
        // ASCII letters differ only by bit 0x20; masking the case bit is cheaper than a per-byte lowercase branch.
        match byte | 0x20 {
            b's' if starts_with_ascii_case_insensitive(suffix, b"script error")
                || starts_with_ascii_case_insensitive(suffix, b"stack traceback") =>
            {
                return true;
            }
            b'a' if starts_with_ascii_case_insensitive(suffix, b"attempt to index")
                || starts_with_ascii_case_insensitive(suffix, b"attempt to call")
                || starts_with_ascii_case_insensitive(suffix, b"attempt to perform")
                || starts_with_ascii_case_insensitive(suffix, b"attempt to compare")
                || starts_with_ascii_case_insensitive(suffix, b"attempt to concatenate") =>
            {
                return true;
            }
            b'.' if starts_with_ascii_case_insensitive(suffix, b".lua:") => {
                let mut end = start + 5;
                while end < line.len() && line[end].is_ascii_digit() {
                    end += 1;
                }
                if end > start + 5 && line.get(end) == Some(&b':') {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

/// Bytes in a latin1 Buffer.toString result that JavaScript String.trim() removes.
fn is_js_latin1_trim_space(byte: u8) -> bool {
    matches!(byte, 0x09..=0x0d | 0x20 | 0xa0)
}

fn has_non_trimmed_bytes(bytes: &[u8]) -> bool {
    bytes.iter().any(|byte| !is_js_latin1_trim_space(*byte))
}

fn read_range(path: &Path, start: u64, end: u64) -> Result<Vec<u8>, CommandError> {
    if start > MAX_SAFE_JS_INTEGER || end > MAX_SAFE_JS_INTEGER {
        return Err(invalid_range());
    }
    let requested = end.checked_sub(start).ok_or_else(invalid_range)?;
    let length = usize::try_from(requested)
        .map_err(|_| allocation_error("byte range exceeds addressable memory"))?;
    let mut file = File::open(path).map_err(|error| io_error(&error))?;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(length).map_err(allocation_error)?;
    bytes.resize(length, 0);
    if start > 0 {
        file.seek(SeekFrom::Start(start))
            .map_err(|error| io_error(&error))?;
    }
    let bytes_read = file.read(&mut bytes).map_err(|error| io_error(&error))?;
    bytes.truncate(bytes_read);
    Ok(bytes)
}

fn count_errors_from_bytes(
    bytes: &[u8],
    start: u64,
    prior_state: GameLogErrorCountState,
) -> GameLogCountErrorsResult {
    let complete_length = bytes
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map_or(0, |last_newline| last_newline + 1);

    let mut resume = prior_state;
    let mut line_start = 0;
    for (newline, _) in bytes[..complete_length]
        .iter()
        .enumerate()
        .filter(|(_, byte)| **byte == b'\n')
    {
        let mut line = &bytes[line_start..newline];
        if line.ends_with(b"\r") {
            line = &line[..line.len() - 1];
        }
        resume.advance(line);
        line_start = newline + 1;
    }
    resume.finish_chunk();

    let mut counted = resume.clone();
    let partial = &bytes[complete_length..];
    if has_non_trimmed_bytes(partial) {
        counted.advance(partial);
        counted.finish_chunk();
    }

    GameLogCountErrorsResult {
        errors: counted.errors,
        resume,
        scanned_bytes: start + complete_length as u64,
    }
}

fn count_errors(
    path: &Path,
    start: u64,
    end: u64,
    prior_state: GameLogErrorCountState,
) -> Result<GameLogCountErrorsResult, CommandError> {
    if prior_state.errors > MAX_SAFE_JS_INTEGER
        || prior_state.lines_since_match > ERROR_LINES_SENTINEL
    {
        return Err(invalid_range());
    }
    let bytes = read_range(path, start, end)?;
    Ok(count_errors_from_bytes(&bytes, start, prior_state))
}

#[specta::specta]
pub async fn game_log_count_errors(
    ctx: CommandContext,
    args: GameLogCountErrorsArgs,
) -> Result<GameLogCountErrorsResult, CommandError> {
    ctx.backend()
        .spawn_cpu(move || {
            let path = path_from_units(&args.path_units).ok_or_else(invalid_path)?;
            count_errors(&path, args.start, args.end, args.prior_state)
        })
        .await?
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GameLogTailStartArgs {
    pub path_units: Vec<u16>,
    pub interval_ms: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GameLogTailStartResult {}

/// Whole lines of a followed log. The first event of a request carries the file's initial lines (as a reset);
/// later ones are appends, or resets with the full contents after the file shrank.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GameLogTail {
    pub request_id: String,
    pub lines: Vec<String>,
    pub is_reset: bool,
}
impl BackendEvent for GameLogTail {
    const NAME: &'static str = "game_log_tail";
}

async fn read_tail_async(
    backend: &crate::backend::Backend,
    path: std::path::PathBuf,
    offset: u64,
) -> Result<GameLogReadTailResult, CommandError> {
    backend.spawn_cpu(move || read_tail(&path, offset)).await?
}

fn tail_lines(text: &str) -> Vec<String> {
    split_complete_lines(text)
}

/// Follows one log until the request is cancelled: reads the whole file, then polls its size every `intervalMs`.
/// A failed initial read fails the command; later errors are swallowed until the next tick (the file may be
/// mid-rotation or locked).
#[specta::specta]
pub async fn game_log_tail_start(
    ctx: CommandContext,
    args: GameLogTailStartArgs,
) -> Result<GameLogTailStartResult, CommandError> {
    let Some(request_id) = ctx.request_id().map(str::to_string) else {
        return Err(CommandError::invalid_args("game_log_tail_start needs a request id"));
    };
    let path = path_from_units(&args.path_units).ok_or_else(invalid_path)?;
    let interval = Duration::from_millis(u64::from(args.interval_ms.max(1)));
    let backend = ctx.backend();
    let first = tokio::select! {
        _ = ctx.cancelled() => return Err(CommandError::cancelled()),
        result = read_tail_async(backend, path.clone(), 0) => result?,
    };
    let mut offset = first.offset;
    ctx.emit(&GameLogTail { request_id: request_id.clone(), lines: tail_lines(&first.text), is_reset: true });
    loop {
        tokio::select! {
            _ = ctx.cancelled() => return Err(CommandError::cancelled()),
            _ = tokio::time::sleep(interval) => {}
        }
        let size = {
            let path = path.clone();
            match backend.spawn_cpu(move || std::fs::metadata(&path).map(|meta| meta.len())).await {
                Ok(Ok(size)) => size,
                _ => continue,
            }
        };
        if size == offset {
            continue;
        }
        let reset = size < offset;
        if reset {
            offset = 0;
        }
        let result = tokio::select! {
            _ = ctx.cancelled() => return Err(CommandError::cancelled()),
            result = read_tail_async(backend, path.clone(), offset) => result,
        };
        let Ok(result) = result else { continue };
        offset = result.offset;
        let lines = tail_lines(&result.text);
        if reset || !lines.is_empty() {
            ctx.emit(&GameLogTail { request_id: request_id.clone(), lines, is_reset: reset });
        }
    }
}

pub fn commands() -> Vec<Command> {
    collect_commands![game_log_read_tail, game_log_count_errors, game_log_tail_start]
}

#[cfg(test)]
mod tests {
    use std::fs::{self, OpenOptions};
    use std::io::Write;

    use serde::Deserialize;

    use super::*;

    const TAIL_FIXTURES: &str = include_str!("../../../../test/fixtures/gameLogs/tail.json");
    const ERROR_FIXTURES: &str =
        include_str!("../../../../test/fixtures/gameLogs/errorCountResume.json");

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "whmm-game-log-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct TailFixtureSet {
        version: u8,
        cases: Vec<TailFixture>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct TailFixture {
        name: String,
        initial_bytes: Vec<u8>,
        expected_open_lines: Vec<String>,
        append_bytes: Vec<u8>,
        expected_append_lines: Vec<String>,
    }

    #[test]
    fn tail_decoding_matches_shared_fixtures() {
        let fixtures: TailFixtureSet = serde_json::from_str(TAIL_FIXTURES).unwrap();
        assert_eq!(fixtures.version, 1);
        let directory = temp_dir("tail-fixtures");
        for (index, fixture) in fixtures.cases.iter().enumerate() {
            let path = directory.join(format!("case-{index}.txt"));
            fs::write(&path, &fixture.initial_bytes).unwrap();
            let opened = read_tail(&path, 0).unwrap();
            assert_eq!(
                split_complete_lines(&opened.text), fixture.expected_open_lines,
                "{} initial",
                fixture.name
            );

            if !fixture.append_bytes.is_empty() {
                OpenOptions::new()
                    .append(true)
                    .open(&path)
                    .unwrap()
                    .write_all(&fixture.append_bytes)
                    .unwrap();
                let appended = read_tail(&path, opened.offset).unwrap();
                assert_eq!(
                    split_complete_lines(&appended.text), fixture.expected_append_lines,
                    "{} appended",
                    fixture.name
                );
            } else {
                assert!(
                    fixture.expected_append_lines.is_empty(),
                    "{} has unexpected append output",
                    fixture.name
                );
            }
        }
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn tail_reads_from_the_supplied_offset_across_size_changes() {
        let directory = temp_dir("tail-rotation");
        let path = directory.join("script_log_010126_1200.txt");
        fs::write(&path, b"old\n").unwrap();
        let opened = read_tail(&path, 0).unwrap();
        assert_eq!(split_complete_lines(&opened.text), ["old"]);
        assert_eq!(opened.offset, 4);

        fs::write(&path, b"new\n").unwrap();
        let same_size = read_tail(&path, opened.offset).unwrap();
        assert_eq!(
            same_size,
            GameLogReadTailResult {
                text: String::new(),
                offset: 4
            }
        );

        fs::remove_file(&path).unwrap();
        assert_eq!(
            read_tail(&path, same_size.offset).unwrap_err().code,
            "ENOENT"
        );

        fs::write(&path, b"new content\n").unwrap();
        let replaced = read_tail(&path, same_size.offset).unwrap();
        assert_eq!(split_complete_lines(&replaced.text), ["content"]);
        assert_eq!(replaced.offset, 12);

        fs::write(&path, b"fresh\n").unwrap();
        // TypeScript observes the truncation and resets its offset before issuing this read.
        let reset = read_tail(&path, 0).unwrap();
        assert_eq!(split_complete_lines(&reset.text), ["fresh"]);
        assert_eq!(reset.offset, 6);
        fs::remove_dir_all(directory).unwrap();
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct ErrorFixtureSet {
        version: u8,
        cases: Vec<ErrorFixture>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct ErrorFixture {
        name: String,
        file_name: String,
        is_script_log: bool,
        steps: Vec<ErrorFixtureStep>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct ErrorFixtureStep {
        mode: String,
        text: String,
        expected: GameLogCountErrorsResult,
    }

    #[test]
    fn error_count_resume_matches_shared_fixtures() {
        let fixtures: ErrorFixtureSet = serde_json::from_str(ERROR_FIXTURES).unwrap();
        assert_eq!(fixtures.version, 1);
        let directory = temp_dir("error-fixtures");
        for (case_index, fixture) in fixtures.cases.iter().enumerate() {
            let path = directory.join(format!("{case_index}-{}", fixture.file_name));
            let mut previous: Option<GameLogCountErrorsResult> = None;
            for (step_index, step) in fixture.steps.iter().enumerate() {
                match step.mode.as_str() {
                    "replace" => fs::write(&path, step.text.as_bytes()).unwrap(),
                    "append" => OpenOptions::new()
                        .append(true)
                        .open(&path)
                        .unwrap()
                        .write_all(step.text.as_bytes())
                        .unwrap(),
                    other => panic!("unsupported fixture operation {other:?}"),
                }
                let size = fs::metadata(&path).unwrap().len();
                let can_resume = fixture.is_script_log
                    && previous
                        .as_ref()
                        .is_some_and(|entry| size >= entry.scanned_bytes);
                let start = if can_resume {
                    previous.as_ref().unwrap().scanned_bytes
                } else {
                    0
                };
                let prior_state = if can_resume {
                    previous.as_ref().unwrap().resume.clone()
                } else {
                    GameLogErrorCountState::initial()
                };
                let scanned = count_errors(&path, start, size, prior_state).unwrap();
                assert_eq!(
                    scanned,
                    step.expected,
                    "{} step {}",
                    fixture.name,
                    step_index + 1
                );
                previous = Some(scanned);
            }
        }
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn count_errors_rejects_reversed_and_unaddressable_ranges() {
        let directory = temp_dir("error-range");
        let path = directory.join("log.txt");
        fs::write(&path, b"line\n").unwrap();
        let state = GameLogErrorCountState::initial();
        assert_eq!(
            count_errors(&path, 2, 1, state.clone()).unwrap_err().code,
            "INVALID_ARGS"
        );
        assert_eq!(
            count_errors(&path, 0, u64::MAX, state).unwrap_err().code,
            "INVALID_ARGS"
        );
        fs::remove_dir_all(directory).unwrap();
    }

    #[derive(Default)]
    struct Recorder(std::sync::Mutex<Vec<String>>);
    impl crate::EventSink for Recorder {
        fn emit(&self, name: &str, payload_json: String) {
            if name == "game_log_tail" {
                self.0.lock().unwrap().push(payload_json);
            }
        }
    }

    async fn wait_for(recorder: &Recorder, count: usize) -> Vec<serde_json::Value> {
        for _ in 0..400 {
            {
                let events = recorder.0.lock().unwrap();
                if events.len() >= count {
                    return events.iter().map(|json| serde_json::from_str(json).unwrap()).collect();
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("timed out waiting for {count} tail events");
    }

    #[tokio::test]
    async fn tail_start_reads_whole_lines_appends_resets_and_stops() {
        let directory = temp_dir("tail-start");
        let path = directory.join("log.txt");
        fs::write(&path, b"one\r\ntwo\npartial").unwrap();
        let recorder = std::sync::Arc::new(Recorder::default());
        let backend = crate::Backend::with_commands("t", recorder.clone(), commands());
        let args = serde_json::json!({"pathUnits": path.to_string_lossy().encode_utf16().collect::<Vec<u16>>(), "intervalMs": 20}).to_string();
        let (b, id) = (backend.clone(), "tail-test".to_string());
        let task = tokio::spawn(async move { b.call("game_log_tail_start", &args, Some(&id)).await });
        let events = wait_for(&recorder, 1).await;
        assert_eq!(events[0]["lines"], serde_json::json!(["one", "two"]));
        assert_eq!(events[0]["isReset"], true);
        assert_eq!(events[0]["requestId"], "tail-test");
        // The partial line is held until its newline arrives; nothing is sent for it.
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(recorder.0.lock().unwrap().len(), 1);
        OpenOptions::new().append(true).open(&path).unwrap().write_all(b" line\nthree\n").unwrap();
        let events = wait_for(&recorder, 2).await;
        assert_eq!(events[1]["lines"], serde_json::json!(["partial line", "three"]));
        assert_eq!(events[1]["isReset"], false);
        // A shrink re-reads from the start as a reset.
        fs::write(&path, b"new\n").unwrap();
        let events = wait_for(&recorder, 3).await;
        assert_eq!(events[2]["lines"], serde_json::json!(["new"]));
        assert_eq!(events[2]["isReset"], true);
        backend.cancel("tail-test");
        assert_eq!(task.await.unwrap().unwrap_err().code, "CANCELLED");
        let count = recorder.0.lock().unwrap().len();
        OpenOptions::new().append(true).open(&path).unwrap().write_all(b"after\n").unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(recorder.0.lock().unwrap().len(), count);
        fs::remove_dir_all(directory).unwrap();
    }

    #[tokio::test]
    async fn tail_start_fails_for_a_missing_file() {
        let recorder = std::sync::Arc::new(Recorder::default());
        let backend = crate::Backend::with_commands("t", recorder, commands());
        let path = std::env::temp_dir().join("whmm-missing-tail-log.txt");
        let args = serde_json::json!({"pathUnits": path.to_string_lossy().encode_utf16().collect::<Vec<u16>>(), "intervalMs": 20}).to_string();
        assert!(backend.call("game_log_tail_start", &args, Some("tail-missing")).await.is_err());
    }
}
