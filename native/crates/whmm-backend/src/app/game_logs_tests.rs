// Frozen fixtures: the Vitest writers of the recorded TypeScript answers under `test/` were removed with Electron
// (tag `last-electron`). Do not edit a golden to make a test pass.
//! Game log host tests. The fixtures `search.json` and `ipc.json` were generated from the TypeScript (`gameLogIpc.ts`,
//! `gameLogErrorCounts.ts`) before it was deleted (T2b step 0); `tail.json` and `errorCountResume.json` pin the byte
//! level in `crate::game_logs`.
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::Value;

use super::super::state::test_support::{temp_dir, Recorder};
use super::super::state::AppState;
use super::*;

const SEARCH: &str = include_str!("../../../../../test/fixtures/gameLogs/search.json");
const IPC: &str = include_str!("../../../../../test/fixtures/gameLogs/ipc.json");

/// JavaScript wrote a lone surrogate (`\ud83d`) into the fixture where it cut a pair; a Rust string cannot hold one and
/// the host answers U+FFFD there. The fixture is read with that substitution.
fn parse_fixture(text: &str) -> Value {
    let mut out = String::with_capacity(text.len());
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        let is_escape = |at: usize, low: bool| {
            bytes.get(at..at + 6).is_some_and(|slice| {
                slice[0] == b'\\' && slice[1] == b'u' && slice[2] == b'd' && (if low { matches!(slice[3], b'c'..=b'f' | b'C'..=b'F') } else { matches!(slice[3], b'8'..=b'9' | b'a'..=b'b' | b'A'..=b'B') }) && slice[4].is_ascii_hexdigit() && slice[5].is_ascii_hexdigit()
            })
        };
        if is_escape(index, false) {
            if is_escape(index + 6, true) {
                out.push_str(&text[index..index + 12]);
                index += 12;
            } else {
                out.push_str("\\ufffd");
                index += 6;
            }
        } else if is_escape(index, true) {
            out.push_str("\\ufffd");
            index += 6;
        } else {
            let ch = text[index..].chars().next().unwrap();
            out.push(ch);
            index += ch.len_utf8();
        }
    }
    serde_json::from_str(&out).unwrap()
}

fn base64(text: &str) -> Vec<u8> {
    let value = |byte: u8| match byte {
        b'A'..=b'Z' => byte - b'A',
        b'a'..=b'z' => byte - b'a' + 26,
        b'0'..=b'9' => byte - b'0' + 52,
        b'+' => 62,
        _ => 63,
    };
    let mut out = Vec::new();
    let (mut buffer, mut bits) = (0u32, 0);
    for byte in text.bytes().filter(|byte| *byte != b'=') {
        buffer = (buffer << 6) | u32::from(value(byte));
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
            buffer &= (1 << bits) - 1;
        }
    }
    out
}

fn set_mtime(path: &Path, mtime_ms: f64) {
    let file = fs::OpenOptions::new().write(true).open(path).unwrap();
    file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_millis(mtime_ms as u64)).unwrap();
}

fn booted(game_dir: Option<&Path>, user_data: &Path) -> (Arc<AppState>, Arc<Recorder>) {
    let recorder = Arc::new(Recorder::default());
    let state = Arc::new(AppState::new(recorder.clone()));
    state.test_boot(&user_data.to_string_lossy(), &fields(game_dir)).unwrap();
    (state, recorder)
}

fn fields(game_dir: Option<&Path>) -> whmm_core::json::JsonObject {
    let path = game_dir.map(|dir| dir.to_string_lossy().into_owned()).unwrap_or_default();
    let body = serde_json::json!({ "currentGame": "wh3", "gamesToGameFolderPaths": { "wh3": { "gamePath": path } } });
    match whmm_core::json::Json::parse(&body.to_string()) {
        Ok(whmm_core::json::Json::Obj(fields)) => fields,
        _ => unreachable!(),
    }
}

fn events(recorder: &Recorder, channel: &str) -> Vec<Value> {
    recorder.0.lock().unwrap().iter().filter(|event| event.0 == "window:main" && event.1 == channel).map(|event| serde_json::from_str(&event.2).unwrap()).collect()
}

async fn until(what: &str, condition: impl Fn() -> bool) {
    for _ in 0..600 {
        if condition() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out waiting for {what}");
}

fn name_of(path: &str) -> String {
    Path::new(path).file_name().unwrap().to_string_lossy().into_owned()
}

fn expected_search(expected: &Value) -> GameLogSearchResult {
    GameLogSearchResult {
        success: expected["success"].as_bool().unwrap(),
        error: expected.get("error").map(|error| error.as_str().unwrap().to_owned()),
        matches: expected.get("matches").map(|list| {
            list.as_array().unwrap().iter().map(|m| GameLogSearchMatch { file: m["file"].as_str().unwrap().to_owned(), line_number: m["lineNumber"].as_u64().unwrap() as u32, text: m["text"].as_str().unwrap().to_owned() }).collect()
        }),
        truncated: expected.get("truncated").map(|flag| flag.as_bool().unwrap()),
    }
}

/// The result with `file` reduced to the base name.
fn by_name(mut result: GameLogSearchResult) -> GameLogSearchResult {
    for item in result.matches.iter_mut().flatten() {
        item.file = name_of(&item.file);
    }
    result
}

fn search_directory(tag: &str) -> PathBuf {
    let fixture = parse_fixture(SEARCH);
    let dir = temp_dir(tag);
    for file in fixture["files"].as_array().unwrap() {
        let path = dir.join(file["name"].as_str().unwrap());
        fs::write(&path, base64(file["base64"].as_str().unwrap())).unwrap();
        set_mtime(&path, file["mtimeMs"].as_f64().unwrap());
    }
    dir
}

#[test]
fn search_equals_the_frozen_typescript_results() {
    let fixture = parse_fixture(SEARCH);
    let dir = search_directory("search");
    for case in fixture["cases"].as_array().unwrap() {
        let request = &case["request"];
        let actual = by_name(search_logs(&dir.to_string_lossy(), request["query"].as_str().unwrap(), request["isRegex"].as_bool().unwrap(), request["caseSensitive"].as_bool().unwrap()));
        assert_eq!(actual, expected_search(&case["expected"]), "{}", case["name"]);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn search_stops_at_the_total_cap_and_per_file_cap() {
    let fixture = parse_fixture(SEARCH);
    let dir = temp_dir("search-total");
    for file in fixture["total"]["files"].as_array().unwrap() {
        fs::write(dir.join(file["name"].as_str().unwrap()), base64(file["base64"].as_str().unwrap())).unwrap();
    }
    let request = &fixture["total"]["request"];
    let actual = by_name(search_logs(&dir.to_string_lossy(), request["query"].as_str().unwrap(), false, false));
    let expected = expected_search(&fixture["total"]["expected"]);
    assert_eq!(actual.matches.as_ref().unwrap().len(), 2000);
    assert_eq!(actual, expected);
    fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn search_arguments_are_validated_like_the_typescript() {
    let fixture = parse_fixture(SEARCH);
    let user_data = temp_dir("search-args-user");
    let (nothing, _) = booted(None, &user_data);
    assert_eq!(nothing.game_log_search(GameLogSearchArgs { query: Some("x".into()), ..Default::default() }).await, expected_search(&fixture["noGame"]));
    let dir = search_directory("search-args");
    let (state, _) = booted(Some(&dir), &user_data);
    for case in fixture["invalid"].as_array().unwrap() {
        let args: GameLogSearchArgs = serde_json::from_value(if case["request"].is_object() { case["request"].clone() } else { serde_json::json!({}) }).unwrap();
        assert_eq!(state.game_log_search(args).await, expected_search(&case["expected"]), "{}", case["request"]);
    }
    // `{ query: 5 }` is no search at all; the flags only count when exactly true.
    let args: GameLogSearchArgs = serde_json::from_value(fixture["looseFlags"]["request"].clone()).unwrap();
    assert_eq!(args.is_regex, None);
    assert_eq!(by_name(state.game_log_search(args).await), expected_search(&fixture["looseFlags"]["expected"]));
    fs::remove_dir_all(dir).unwrap();
    fs::remove_dir_all(user_data).unwrap();
}

/// Reads one byte at a time, so every chunk boundary of the splitter is tried.
struct OneByte<'a>(&'a [u8]);
impl Read for OneByte<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        match self.0.split_first() {
            Some((first, rest)) => {
                buffer[0] = *first;
                self.0 = rest;
                Ok(1)
            }
            None => Ok(0),
        }
    }
}

#[test]
fn lines_split_like_readline() {
    let cases: [(&[u8], &[&str]); 9] = [
        (b"a\nb\n", &["a", "b"]),
        (b"a\r\nb", &["a", "b"]),
        (b"a\rb\r", &["a", "b"]),
        (b"a\r\r\nb", &["a", "", "b"]),
        (b"\n\n", &["", ""]),
        (b"", &[]),
        (b"last", &["last"]),
        (b"x\r\n\r\n", &["x", ""]),
        (b"bad \xe9 byte\n", &["bad \u{fffd} byte"]),
    ];
    for (bytes, expected) in cases {
        let whole: Vec<String> = Lines::new(bytes).collect();
        let split: Vec<String> = Lines::new(OneByte(bytes)).collect();
        assert_eq!(whole, expected, "{bytes:?}");
        assert_eq!(split, expected, "{bytes:?} one byte at a time");
    }
}

#[test]
fn a_regex_that_is_not_valid_reports_the_v8_text() {
    for (query, reason) in [
        ("(", "Unterminated group"),
        ("[", "Unterminated character class"),
        ("a**", "Nothing to repeat"),
        ("*a", "Nothing to repeat"),
        ("abc\\", "\\ at end of pattern"),
        ("[z-a]", "Range out of order in character class"),
        ("a)", "Unmatched ')'"),
        ("a{2,1}", "numbers out of order in {} quantifier"),
    ] {
        let error = compile_query(query, true, false).err().unwrap_or_else(|| panic!("{query} compiled"));
        assert_eq!(error, format!("Invalid regular expression: /{query}/i: {reason}"));
    }
    assert!(compile_query("a", true, true).is_ok());
}

// ---- Open validation, list and the error-count cache --------------------------------------------------------------

#[cfg(windows)]
#[tokio::test]
async fn open_validation_equals_the_frozen_typescript_results() {
    let fixture = parse_fixture(IPC);
    let dir = temp_dir("open");
    let user_data = temp_dir("open-user");
    for file in fixture["files"].as_array().unwrap() {
        let path = dir.join(file["name"].as_str().unwrap());
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, file["text"].as_str().unwrap()).unwrap();
    }
    // The frozen results were taken after the steps of the list test: its changes are applied first.
    for changes in fixture["stepChanges"].as_object().unwrap().values() {
        apply_changes(&dir, changes);
    }
    let (state, _) = booted(Some(&dir), &user_data);
    let dir_text = dir.to_string_lossy().into_owned();
    let fill = |text: &str| text.replace("{dir}", &dir_text);
    let lower_drive = format!("{}{}", dir_text[..1].to_lowercase(), &dir_text[1..]);
    for case in fixture["open"].as_array().unwrap() {
        let key = case["key"].as_str().unwrap();
        let path = match key {
            "slash" => Some(format!("{}/script_log_010124_1200.txt", dir_text.replace('\\', "/"))),
            "parent" => Some(dir.parent().unwrap().join("script_log_010124_1200.txt").to_string_lossy().into_owned()),
            "lowercase drive letter" => Some(format!("{lower_drive}\\script_log_010124_1200.txt")),
            key if key.starts_with("non-string") => None,
            _ => case["path"].as_str().map(fill),
        };
        let result = state.game_log_open(path).await;
        let expected = &case["result"];
        assert_eq!(result.success, expected["success"].as_bool().unwrap(), "{key}");
        assert_eq!(result.error, expected.get("error").map(|error| fill(error.as_str().unwrap())), "{key}");
        assert_eq!(result.lines.as_ref().map(Vec::len), expected.get("lines").map(|lines| lines.as_array().unwrap().len()), "{key}");
        state.game_log_close();
    }
    let (nothing, _) = booted(None, &user_data);
    assert_eq!(nothing.game_log_open(Some(dir.join("script_log_010124_1200.txt").to_string_lossy().into_owned())).await, fail_open(fixture["noGameOpen"]["error"].as_str().unwrap()));
    assert_eq!(nothing.game_log_list().await, fail_list(fixture["noGameList"]["error"].as_str().unwrap()));
    fs::remove_dir_all(dir).unwrap();
    fs::remove_dir_all(user_data).unwrap();
}

#[test]
fn resolve_log_path_keeps_to_the_game_folder() {
    let game = if cfg!(windows) { r"C:\Games\WH3" } else { "/games/wh3" };
    let sep = std::path::MAIN_SEPARATOR;
    let log = format!("{game}{sep}script_log_010124_1200.txt");
    assert_eq!(resolve_log_path(game, Some(&log)), Some(log.clone()));
    assert_eq!(resolve_log_path(&format!("{game}{sep}"), Some(&log)), Some(log.clone()));
    assert_eq!(resolve_log_path(game, Some(&format!("{game}{sep}sub{sep}..{sep}lua_mod_log.txt"))), Some(format!("{game}{sep}lua_mod_log.txt")));
    assert_eq!(resolve_log_path(game, Some(&format!("{game}{sep}sub{sep}script_log_010124_1200.txt"))), None);
    assert_eq!(resolve_log_path(game, Some(&format!("{game}{sep}other.txt"))), None);
    assert_eq!(resolve_log_path(game, Some(&format!("{game}{sep}SCRIPT_LOG_010124_1200.txt"))), None);
    assert_eq!(resolve_log_path(game, Some("script_log_010124_1200.txt")), None);
    assert_eq!(resolve_log_path(game, None), None);
    assert_eq!(resolve_log_path("", Some(&log)), None);
}

fn apply_changes(dir: &Path, changes: &Value) {
    for change in changes.as_array().unwrap() {
        let path = dir.join(change["name"].as_str().unwrap());
        if change.get("remove").is_some() {
            fs::remove_file(&path).unwrap();
            continue;
        }
        if let Some(append) = change.get("append") {
            fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(append.as_str().unwrap().as_bytes()).unwrap();
        } else {
            fs::write(&path, change["text"].as_str().unwrap()).unwrap();
        }
        set_mtime(&path, change["mtimeMs"].as_f64().unwrap());
    }
}

fn expected_counts(value: &Value, dir: &str) -> serde_json::Map<String, Value> {
    value.as_object().unwrap().iter().map(|(path, count)| (path.replace("{dir}\\", &format!("{dir}{}", std::path::MAIN_SEPARATOR)).replace("{dir}", dir), count.clone())).collect()
}

fn cache_value(entries: &Entries) -> Value {
    serde_json::from_str(&cache_json(entries)).unwrap()
}

#[tokio::test]
async fn list_and_error_counts_follow_the_frozen_typescript_steps() {
    let fixture = parse_fixture(IPC);
    let dir = temp_dir("list");
    let user_data = temp_dir("list-user");
    let dir_text = dir.to_string_lossy().into_owned();
    for file in fixture["files"].as_array().unwrap() {
        let path = dir.join(file["name"].as_str().unwrap());
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, file["text"].as_str().unwrap()).unwrap();
        set_mtime(&path, file["mtimeMs"].as_f64().unwrap());
    }
    // A cache from another game folder and a log that is gone.
    let seed = |errors: u64| Entry { errors, resume: GameLogErrorCountState { errors, lines_since_match: 7 }, size: 1, mtime_ms: 2.0, scanned_bytes: 1 };
    let foreign = std::env::temp_dir().join("whmm-t2b-foreign-game").join("script_log_010124_1200.txt").to_string_lossy().into_owned();
    let stale = dir.join("script_log_090124_1200.txt").to_string_lossy().into_owned();
    let mut seeded = Entries::default();
    seeded.set(&foreign, seed(5));
    seeded.set(&stale, seed(6));
    let cache_file = user_data.join(CACHE_FILE_NAME);
    write_cache_file(&cache_file, &seeded);
    let (state, recorder) = booted(Some(&dir), &user_data);

    for step in fixture["steps"].as_array().unwrap() {
        let name = step["name"].as_str().unwrap();
        if let Some(changes) = fixture["stepChanges"].get(name) {
            apply_changes(&dir, changes);
        }
        let before = events(&recorder, "gameLogErrorCounts").len();
        let result = state.game_log_list().await;
        assert!(result.success, "{name}");
        let logs = result.logs.as_ref().unwrap();
        let expected_logs = step["result"]["logs"].as_array().unwrap();
        assert_eq!(logs.iter().map(|log| (log.name.as_str(), log.size, log.is_script_log)).collect::<Vec<_>>(), expected_logs.iter().map(|log| (log["name"].as_str().unwrap(), log["size"].as_u64().unwrap(), log["isScriptLog"].as_bool().unwrap())).collect::<Vec<_>>(), "{name}: logs");
        let known: serde_json::Map<String, Value> = result.error_counts.as_ref().unwrap().iter().map(|(path, count)| (path.clone(), Value::from(*count))).collect();
        assert_eq!(known, expected_counts(&step["result"]["errorCounts"], &dir_text), "{name}: counts known at once");
        let wanted = step.get("counts").map_or(0, |counts| counts.as_array().unwrap().len());
        until(&format!("{name}: the background counts"), || events(&recorder, "gameLogErrorCounts").len() >= before + wanted).await;
        if let Some(counts) = step.get("counts") {
            let seen: Vec<Value> = events(&recorder, "gameLogErrorCounts")[before..].to_vec();
            let expected: Vec<Value> = counts.as_array().unwrap().iter().map(|count| Value::Object(expected_counts(count, &dir_text))).collect();
            assert_eq!(seen, expected, "{name}: events");
        }
        if let Some(cache) = step.get("cache").filter(|cache| !cache.is_null()) {
            // The file is written when the scan ends.
            let expected = Value::Object(expected_counts(&cache["entries"], &dir_text).into_iter().map(|(path, entry)| (path.replace("{tmp}", &std::env::temp_dir().to_string_lossy()), entry)).collect());
            let mut expected = expected;
            // The foreign entry was written with the generating machine's temp folder.
            if let Some(object) = expected.as_object_mut() {
                let foreign_key = object.keys().find(|key| key.contains("whmm-t2b-foreign-game")).cloned();
                if let Some(key) = foreign_key {
                    let entry = object.remove(&key).unwrap();
                    object.insert(foreign.clone(), entry);
                }
            }
            until(&format!("{name}: the cache file"), || cache_value(&read_cache_file(&cache_file))["entries"] == expected).await;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        if step.get("counts").is_none() {
            assert_eq!(events(&recorder, "gameLogErrorCounts").len(), before, "{name}: no new counts");
        }
    }
    fs::remove_dir_all(dir).unwrap();
    fs::remove_dir_all(user_data).unwrap();
}

#[test]
fn the_cache_file_is_the_one_the_typescript_wrote_and_writes_the_same_bytes() {
    let fixture = parse_fixture(IPC);
    let bytes = base64(fixture["fixedCache"]["base64"].as_str().unwrap());
    let entries = parse_cache_json(&whmm_core::zstd_codec::decompress(&bytes).unwrap());
    assert_eq!(entries.len(), 2);
    assert_eq!(cache_value(&entries), fixture["fixedCache"]["value"]);
    assert_eq!(entries.paths(), ["C:\\fixture\\game\\script_log_010124_1200.txt", "C:\\fixture\\game\\lua_mod_log.txt"]);
    // Written back, the same bytes: key order, whole numbers without a fraction, the fractional mtime, zstd level 1.
    assert_eq!(whmm_core::zstd_codec::compress(cache_json(&entries).as_bytes(), CACHE_COMPRESSION_LEVEL).unwrap(), bytes);
}

#[test]
fn a_cache_of_another_version_or_with_broken_entries_is_not_trusted() {
    assert_eq!(parse_cache_json(br#"{"version":2,"entries":{}}"#), Entries::default());
    assert_eq!(parse_cache_json(b"not json"), Entries::default());
    let entries = parse_cache_json(br#"{"version":1,"entries":{"a":{"errors":1},"b":{"errors":2,"resume":{"errors":2,"linesSinceMatch":7},"size":3,"mtimeMs":4.5,"scannedBytes":3}}}"#);
    assert_eq!(entries.paths(), ["b"]);
    assert!(read_cache_file(Path::new("does-not-exist.bin")).paths().is_empty());
}

// ---- The tail -------------------------------------------------------------------------------------------------------

fn logs_directory(tag: &str) -> (PathBuf, PathBuf, PathBuf) {
    let dir = temp_dir(tag);
    let user_data = temp_dir(&format!("{tag}-user"));
    fs::write(dir.join("script_log_010124_1200.txt"), "one\r\ntwo\npartial").unwrap();
    fs::write(dir.join("script_log_020124_1200.txt"), "other\n").unwrap();
    (dir, user_data, PathBuf::new())
}

fn log_path(dir: &Path, name: &str) -> String {
    dir.join(name).to_string_lossy().into_owned()
}

#[tokio::test]
async fn the_tail_follows_a_partial_line_then_its_newline_and_resets_after_a_truncation() {
    let (dir, user_data, _) = logs_directory("tail");
    let (state, recorder) = booted(Some(&dir), &user_data);
    let path = log_path(&dir, "script_log_010124_1200.txt");
    let opened = state.game_log_open(Some(path.clone())).await;
    assert_eq!(opened, GameLogOpenResult { success: true, error: None, lines: Some(vec!["one".into(), "two".into()]) });
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(events(&recorder, "gameLogAppend").is_empty(), "a partial line is held back");
    fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(b" line\n").unwrap();
    until("the completed line", || !events(&recorder, "gameLogAppend").is_empty()).await;
    assert_eq!(events(&recorder, "gameLogAppend")[0], serde_json::json!({ "path": path, "lines": ["partial line"], "isReset": false }));
    fs::write(&path, "new\n").unwrap();
    until("the reset", || events(&recorder, "gameLogAppend").len() >= 2).await;
    assert_eq!(events(&recorder, "gameLogAppend")[1], serde_json::json!({ "path": path, "lines": ["new"], "isReset": true }));
    assert_eq!(state.game_log_close(), GameLogDone { success: true });
    let count = events(&recorder, "gameLogAppend").len();
    fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(b"after\n").unwrap();
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(events(&recorder, "gameLogAppend").len(), count, "a closed tail sends nothing");
    fs::remove_dir_all(dir).unwrap();
    fs::remove_dir_all(user_data).unwrap();
}

#[tokio::test]
async fn the_newest_open_wins_and_the_older_one_is_cancelled() {
    let (dir, user_data, _) = logs_directory("newest");
    let (state, recorder) = booted(Some(&dir), &user_data);
    let first = log_path(&dir, "script_log_010124_1200.txt");
    let second = log_path(&dir, "script_log_020124_1200.txt");
    let older = {
        let state = state.clone();
        tokio::spawn(async move { state.game_log_open(Some(first)).await })
    };
    // The older open has registered its tail when the newer one takes over.
    until("the older open to register", || locked(&state.game_logs.inner).tail.is_some()).await;
    let newer = state.game_log_open(Some(second.clone())).await;
    assert_eq!(newer.lines, Some(vec!["other".to_owned()]));
    let older = older.await.unwrap();
    // The older open may have finished its read before the newer one began; then it is cancelled on the next check or
    // simply the older tail is the one that was replaced. Either way only the second log is followed.
    assert!(older.success || older.error.as_deref() == Some(OPEN_CANCELLED), "{older:?}");
    fs::OpenOptions::new().append(true).open(&second).unwrap().write_all(b"more\n").unwrap();
    until("the second log's line", || !events(&recorder, "gameLogAppend").is_empty()).await;
    assert!(events(&recorder, "gameLogAppend").iter().all(|event| event["path"] == second.as_str()));
    state.stop_game_logs().await;
    assert!(locked(&state.game_logs.inner).tail.is_none());
    fs::remove_dir_all(dir).unwrap();
    fs::remove_dir_all(user_data).unwrap();
}

#[tokio::test]
async fn a_close_during_an_open_cancels_it() {
    let (dir, user_data, _) = logs_directory("close-during");
    let (state, _) = booted(Some(&dir), &user_data);
    let path = log_path(&dir, "script_log_010124_1200.txt");
    // The close lands between the request and its first read.
    let task = {
        let state = state.clone();
        tokio::spawn(async move { state.game_log_open(Some(path)).await })
    };
    until("the open to register", || locked(&state.game_logs.inner).tail.is_some()).await;
    state.game_log_close();
    let result = task.await.unwrap();
    assert!(result.success || result.error.as_deref() == Some(OPEN_CANCELLED), "{result:?}");
    assert!(locked(&state.game_logs.inner).tail.is_none());
    fs::remove_dir_all(dir).unwrap();
    fs::remove_dir_all(user_data).unwrap();
}

#[tokio::test]
async fn a_failed_open_leaves_no_tail() {
    let (dir, user_data, _) = logs_directory("missing");
    let (state, _) = booted(Some(&dir), &user_data);
    let result = state.game_log_open(Some(log_path(&dir, "script_log_080124_1200.txt"))).await;
    assert!(!result.success && result.error.is_some());
    assert!(locked(&state.game_logs.inner).tail.is_none());
    fs::remove_dir_all(dir).unwrap();
    fs::remove_dir_all(user_data).unwrap();
}

// ---- The list watcher -----------------------------------------------------------------------------------------------

#[tokio::test]
async fn the_list_watcher_tells_once_per_burst_and_only_for_game_logs() {
    let (dir, user_data, _) = logs_directory("watch");
    fs::write(dir.join("other.txt"), "x").unwrap();
    let (state, recorder) = booted(Some(&dir), &user_data);
    assert!(state.game_log_list().await.success);
    // The watcher polls: give it a first look at the folder.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(events(&recorder, "gameLogListChanged").is_empty(), "the initial state is not a change");
    fs::write(dir.join("other.txt"), "changed").unwrap();
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert!(events(&recorder, "gameLogListChanged").is_empty(), "a text file that is not a game log");
    for index in 0..3 {
        fs::write(dir.join(format!("script_log_0{}0124_1300.txt", index + 3)), "new log\n").unwrap();
    }
    until("the list change", || !events(&recorder, "gameLogListChanged").is_empty()).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(events(&recorder, "gameLogListChanged").len(), 1, "one notification for the burst");
    assert_eq!(events(&recorder, "gameLogListChanged")[0], Value::Null);
    // After the stop nothing is told.
    assert_eq!(state.game_log_stop_watching(), GameLogDone { success: true });
    fs::write(dir.join("script_log_090124_1300.txt"), "new log\n").unwrap();
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert_eq!(events(&recorder, "gameLogListChanged").len(), 1);
    fs::remove_dir_all(dir).unwrap();
    fs::remove_dir_all(user_data).unwrap();
}

#[tokio::test]
async fn stopping_everything_ends_the_tail_and_the_watcher() {
    let (dir, user_data, _) = logs_directory("stop-all");
    let (state, recorder) = booted(Some(&dir), &user_data);
    assert!(state.game_log_list().await.success);
    let path = log_path(&dir, "script_log_010124_1200.txt");
    assert!(state.game_log_open(Some(path.clone())).await.success);
    assert!(locked(&state.game_logs.inner).list.is_some());
    state.stop_game_logs().await;
    {
        let inner = locked(&state.game_logs.inner);
        assert!(inner.tail.is_none() && inner.list.is_none());
    }
    fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(b" late\nmore\n").unwrap();
    fs::write(dir.join("script_log_090124_1300.txt"), "x\n").unwrap();
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert!(events(&recorder, "gameLogAppend").is_empty() && events(&recorder, "gameLogListChanged").is_empty());
    // A list after the stop starts the watcher again (the renderer asks again when its tab opens).
    assert!(state.game_log_list().await.success);
    assert!(locked(&state.game_logs.inner).list.is_some());
    state.stop_game_logs().await;
    fs::remove_dir_all(dir).unwrap();
    fs::remove_dir_all(user_data).unwrap();
}

/// A pack holding these names, each a one byte file.
fn script_pack(path: &Path, names: &[&str]) {
    let mut index = Vec::new();
    for name in names {
        index.extend_from_slice(&1i32.to_le_bytes());
        index.push(0);
        index.extend_from_slice(name.as_bytes());
        index.push(0);
    }
    let mut bytes = b"PFH5".to_vec();
    for value in [0, 0, 0, names.len() as i32, index.len() as i32, 0] {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    bytes.extend(index);
    bytes.extend(names.iter().map(|_| b'x'));
    fs::write(path, bytes).unwrap();
}

#[tokio::test]
async fn script_mods_are_listed_in_load_order_and_bad_requests_are_dropped() {
    let dir = temp_dir("script-mods");
    let (state, _) = booted(Some(&dir), &dir);
    let pack = |name: &str| dir.join(name).to_string_lossy().into_owned();
    let mut mods = Vec::new();
    for (name, enabled, deleted) in [("c.pack", true, false), ("a.pack", false, false), ("b.pack", true, false), ("gone.pack", true, true)] {
        script_pack(&dir.join(name), &["script\\campaign\\mod\\x.lua", "script\\a.txt", "db\\x.lua"]);
        mods.push(serde_json::json!({ "name": name, "path": pack(name), "isEnabled": enabled, "isDeleted": deleted }));
    }
    mods.push(serde_json::json!({ "name": "no-path.pack", "path": "" }));
    state.txn(|tx| {
        tx.set("allMods", Json::parse(&Value::Array(mods).to_string()).unwrap());
    });
    let sent = "Script/Campaign/Mod/X.lua";
    let scripts = [sent, "script\\vanilla.lua", "script\\a.txt", "db\\x.lua"].map(String::from).to_vec();
    let found = state.game_log_script_mods(scripts).await;
    // Disabled mods are included: the renderer puts the enabled ones first.
    assert_eq!(found, HashMap::from([(sent.to_owned(), vec![pack("a.pack"), pack("b.pack"), pack("c.pack")])]));
    assert!(state.game_log_script_mods(Vec::new()).await.is_empty());
    let long = format!("script\\{}.lua", "x".repeat(MAX_SCRIPT_PATH_BYTES));
    assert!(state.game_log_script_mods(vec![long]).await.is_empty());
    let mut too_many = vec!["script\\vanilla.lua".to_owned(); MAX_SCRIPT_LOOKUPS];
    too_many.push(sent.to_owned());
    assert!(state.game_log_script_mods(too_many).await.is_empty());
    fs::remove_dir_all(dir).unwrap();
}
