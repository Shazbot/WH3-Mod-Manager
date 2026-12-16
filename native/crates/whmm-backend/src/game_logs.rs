//! Game Log byte reads (C8, T2b): the tail's reads and polling loop and the error counter. `app::game_logs` owns the logs
//! (path validation, the open tail, the list watcher, the error-count cache, the search) and calls these.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::backend::CancelToken;
use crate::config_io::error_code;
use crate::error::CommandError;

const ERROR_GROUP_LINES: u64 = 6;
const ERROR_LINES_SENTINEL: u64 = ERROR_GROUP_LINES + 1;
const MAX_SAFE_JS_INTEGER: u64 = 9_007_199_254_740_991;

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GameLogReadTailResult {
    /// One decoded chunk of whole lines.
    pub text: String,
    pub offset: u64,
}

/// The resumable count state; also the `resume` of a cache entry (`game-log-error-counts.bin`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GameLogErrorCountState {
    pub errors: u64,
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GameLogCountErrorsResult {
    /// Includes a non-empty trailing partial line, like the Game Log tab's current count.
    pub errors: u64,
    /// Count state only through the last complete line; the partial line is counted again when it completes.
    pub resume: GameLogErrorCountState,
    /// Absolute byte offset through the last complete line.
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

pub(crate) fn read_tail(path: &Path, offset: u64) -> Result<GameLogReadTailResult, CommandError> {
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

pub(crate) fn count_errors(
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

/// `read_tail` on the blocking pool.
async fn read_tail_async(path: std::path::PathBuf, offset: u64) -> Result<GameLogReadTailResult, CommandError> {
    tokio::task::spawn_blocking(move || read_tail(&path, offset))
        .await
        .map_err(|error| CommandError::internal(format!("log read task failed: {error}")))?
}

/// The whole lines of `text` (every `\n` ends one, a `\r` before it goes).
pub(crate) fn tail_lines(text: &str) -> Vec<String> {
    split_complete_lines(text)
}

/// The first read of a followed log: the complete lines from the start, and where the next read goes on.
pub(crate) async fn tail_first_read(path: &Path) -> Result<(Vec<String>, u64), CommandError> {
    let first = read_tail_async(path.to_path_buf(), 0).await?;
    Ok((tail_lines(&first.text), first.offset))
}

/// Follows a log from `offset` until `token` is cancelled: polls the size every `interval` and calls `emit(lines,
/// is_reset)` with the new whole lines, or with the whole file again after it shrank. Read errors are swallowed until the
/// next tick (the file may be mid-rotation or locked). A partial last line waits for its newline.
pub(crate) async fn follow_tail(
    path: std::path::PathBuf,
    mut offset: u64,
    interval: Duration,
    token: CancelToken,
    emit: impl Fn(Vec<String>, bool),
) {
    loop {
        tokio::select! {
            _ = token.cancelled() => return,
            _ = tokio::time::sleep(interval) => {}
        }
        let size = {
            let path = path.clone();
            match tokio::task::spawn_blocking(move || std::fs::metadata(&path).map(|meta| meta.len())).await {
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
            _ = token.cancelled() => return,
            result = read_tail_async(path.clone(), offset) => result,
        };
        let Ok(result) = result else { continue };
        offset = result.offset;
        let lines = tail_lines(&result.text);
        if token.is_cancelled() {
            return;
        }
        if reset || !lines.is_empty() {
            emit(lines, reset);
        }
    }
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

    type Seen = std::sync::Arc<std::sync::Mutex<Vec<(Vec<String>, bool)>>>;

    fn spawn_follow(path: std::path::PathBuf, offset: u64, token: CancelToken) -> (Seen, tokio::task::JoinHandle<()>) {
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = seen.clone();
        let task = tokio::spawn(follow_tail(path, offset, Duration::from_millis(20), token, move |lines, reset| {
            sink.lock().unwrap().push((lines, reset));
        }));
        (seen, task)
    }

    async fn wait_for(seen: &std::sync::Mutex<Vec<(Vec<String>, bool)>>, count: usize) -> Vec<(Vec<String>, bool)> {
        for _ in 0..400 {
            {
                let events = seen.lock().unwrap();
                if events.len() >= count {
                    return events.clone();
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("timed out waiting for {count} tail events");
    }

    #[tokio::test]
    async fn follow_reads_whole_lines_appends_resets_and_stops() {
        let directory = temp_dir("tail-follow");
        let path = directory.join("log.txt");
        fs::write(&path, b"one\r\ntwo\npartial").unwrap();
        let (lines, offset) = tail_first_read(&path).await.unwrap();
        assert_eq!(lines, ["one", "two"]);
        let token = CancelToken::new();
        let (seen, task) = spawn_follow(path.clone(), offset, token.clone());
        // The partial line is held until its newline arrives; nothing is sent for it.
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(seen.lock().unwrap().is_empty());
        OpenOptions::new().append(true).open(&path).unwrap().write_all(b" line\nthree\n").unwrap();
        let events = wait_for(&seen, 1).await;
        assert_eq!(events[0], (vec!["partial line".to_owned(), "three".to_owned()], false));
        // A shrink re-reads from the start as a reset.
        fs::write(&path, b"new\n").unwrap();
        let events = wait_for(&seen, 2).await;
        assert_eq!(events[1], (vec!["new".to_owned()], true));
        token.cancel();
        task.await.unwrap();
        let count = seen.lock().unwrap().len();
        OpenOptions::new().append(true).open(&path).unwrap().write_all(b"after\n").unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(seen.lock().unwrap().len(), count);
        fs::remove_dir_all(directory).unwrap();
    }

    #[tokio::test]
    async fn first_read_fails_for_a_missing_file() {
        let path = std::env::temp_dir().join("whmm-missing-tail-log.txt");
        assert!(tail_first_read(&path).await.is_err());
    }
}
