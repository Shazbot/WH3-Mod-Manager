// Frozen fixtures: the Vitest writers of the recorded TypeScript answers under `test/` were removed with Electron
// (tag `last-electron`). Do not edit a golden to make a test pass.
//! Replays test/fixtures/s24LogPathsGolden.json (S24-0, produced by the TypeScript `logPaths.ts`).
//!
//! Intentional differences from the frozen TypeScript, each asserted explicitly below:
//! - D-COLLATION: `same-key-non-ascii-name` lists and finds `script_log_é.txt` first (code point order after the
//!   ASCII letters) where ICU put it between `e` and `f`.
//! - Time zones are injected rule-based zones (the Windows OS zone cannot be switched per case); the OS clocks
//!   themselves are covered by `system_clock_*`.
use std::fs;
use std::path::Path;

use serde_json::Value;

use super::*;
use crate::s24_test_support::*;

const FIXTURE: &str = include_str!("../../../../test/fixtures/s24LogPathsGolden.json");

fn fixture() -> Value {
    let value: Value = serde_json::from_str(FIXTURE).unwrap();
    assert_eq!(value["schema"], "s24-log-paths/1");
    value
}

/// Rule-based zones for the fixture's four time zones (2007+ rules; every fixture date is 2000-2099 winter or 2025).
#[derive(Clone, Copy)]
enum Zone {
    Utc,
    Berlin,
    NewYork,
    Kolkata,
}

fn zone(name: &str) -> Zone {
    match name {
        "UTC" => Zone::Utc,
        "Europe/Berlin" => Zone::Berlin,
        "America/New_York" => Zone::NewYork,
        "Asia/Kolkata" => Zone::Kolkata,
        other => panic!("unknown zone {other}"),
    }
}

/// Epoch seconds (UTC) of the `n`th (1-based, 0 = last) Sunday of a month at `hour:00` UTC.
fn sunday(year: i64, month: i64, nth: i64, hour: i64) -> i64 {
    let weekday = |days: i64| (days + 4).rem_euclid(7); // 0 = Sunday
    let days = if nth == 0 {
        let last = days_from_civil(year, month, days_in_month(year as i32, month as u32) as i64);
        last - weekday(last)
    } else {
        let first = days_from_civil(year, month, 1);
        first + (7 - weekday(first)) % 7 + (nth - 1) * 7
    };
    days * 86_400 + hour * 3600
}

impl LocalClock for Zone {
    fn local_fields(&self, epoch_secs: i64) -> Option<LocalFields> {
        let year = civil_from_days(epoch_secs.div_euclid(86_400)).0;
        let offset = match self {
            Zone::Utc => 0,
            Zone::Kolkata => 19_800,
            Zone::Berlin => {
                if (sunday(year, 3, 0, 1)..sunday(year, 10, 0, 1)).contains(&epoch_secs) {
                    7200
                } else {
                    3600
                }
            }
            Zone::NewYork => {
                if (sunday(year, 3, 2, 7)..sunday(year, 11, 1, 6)).contains(&epoch_secs) {
                    -14_400
                } else {
                    -18_000
                }
            }
        };
        let local = epoch_secs + offset;
        let (year, month, day) = civil_from_days(local.div_euclid(86_400));
        let second_of_day = local.rem_euclid(86_400);
        Some(LocalFields {
            year: year as i32,
            month: month as u32,
            day: day as u32,
            hour: (second_of_day / 3600) as u32,
            minute: (second_of_day % 3600 / 60) as u32,
        })
    }
}

#[test]
fn file_name_filter_matches_the_fixture() {
    let fixture = fixture();
    for row in fixture["fileNameFilter"].as_array().unwrap() {
        let name = row["name"].as_str().unwrap();
        assert_eq!(is_game_log_file_name(name), row["isGameLogFileName"].as_bool().unwrap(), "{name:?}");
    }
}

#[test]
fn timestamps_match_the_fixture_in_every_zone() {
    let fixture = fixture();
    for block in fixture["timestamps"].as_array().unwrap() {
        let tz = block["tz"].as_str().unwrap();
        for row in block["rows"].as_array().unwrap() {
            let name = row["name"].as_str().unwrap();
            let expected = row["epochMs"].as_f64();
            assert_eq!(parse_script_log_timestamp_with(&zone(tz), name), expected, "{tz} {name}");
        }
    }
}

#[test]
fn environment_heads_match_the_fixture() {
    let fixture = fixture();
    for row in fixture["environmentHeads"].as_array().unwrap() {
        let expected = row["environment"].as_str().map(|text| match text {
            "frontend" => GameLogEnvironment::Frontend,
            "campaign" => GameLogEnvironment::Campaign,
            "battle" => GameLogEnvironment::Battle,
            other => panic!("{other}"),
        });
        assert_eq!(parse_game_log_environment(row["head"].as_str().unwrap().as_bytes()), expected, "{}", row["id"]);
    }
}

fn describe(log: &GameLogInfo, root: &Path) -> Value {
    serde_json::json!({
        "name": log.name,
        "path": normalize_root(&log.path, root),
        "size": log.size,
        "mtimeMs": log.mtime_ms,
        "parsedDate": log.parsed_date,
        "isScriptLog": log.is_script_log,
        "environment": log.environment,
    })
}

fn assert_listing(case: &str, actual: &[Value], expected: &[Value]) {
    assert_eq!(actual.len(), expected.len(), "{case}: entry count");
    for (index, (got, want)) in actual.iter().zip(expected).enumerate() {
        for key in ["name", "path", "size", "isScriptLog", "environment"] {
            assert_eq!(got[key], want[key], "{case}[{index}].{key}");
        }
        assert!(approx(got["mtimeMs"].as_f64().unwrap(), want["mtimeMs"].as_f64().unwrap()), "{case}[{index}].mtimeMs");
        match (got["parsedDate"].as_f64(), want["parsedDate"].as_f64()) {
            (Some(a), Some(b)) => assert!(approx(a, b), "{case}[{index}].parsedDate"),
            (None, None) => {}
            other => panic!("{case}[{index}].parsedDate {other:?}"),
        }
    }
}

#[test]
fn list_cases_match_the_fixture() {
    let fixture = fixture();
    for case in fixture["listCases"].as_array().unwrap() {
        let id = case["id"].as_str().unwrap();
        let clock = zone(case["tz"].as_str().unwrap());
        let root = TempRoot::new("logs");
        make_dirs(root.path(), &case["dirs"]);
        // The fixture was generated on Windows, where `Z1` and `z1` are one file: the first name is kept and the later
        // content and mtime win. A case-sensitive file system gets the same file.
        let mut first_spelling: std::collections::HashMap<String, String> = std::collections::HashMap::new();
        for file in case["files"].as_array().unwrap() {
            let name = file["name"].as_str().unwrap();
            let name = first_spelling.entry(name.to_lowercase()).or_insert_with(|| name.to_owned());
            write_file(root.path(), name, &file["content"], file["mtimeMs"].as_f64());
        }
        let results = case["results"].as_array().unwrap();
        let steps = case["steps"].as_array().unwrap();
        assert_eq!(results.len(), steps.len());
        for (step, result) in steps.iter().zip(results) {
            match step["op"].as_str().unwrap() {
                "list" => {
                    let logs = list_game_logs_with(root.path(), &clock, true).unwrap();
                    let actual: Vec<Value> = logs.iter().map(|log| describe(log, root.path())).collect();
                    let mut expected = result["result"].as_array().unwrap().clone();
                    let mut latest = result["findLatest"]["path"].as_str().map(str::to_owned);
                    if id == "same-key-non-ascii-name" {
                        // D-COLLATION: é (U+00E9) sorts after every ASCII letter; ICU placed it between e and f.
                        expected.sort_by_key(|row| match row["name"].as_str().unwrap() {
                            "script_log_\u{e9}.txt" => 0,
                            "script_log_f.txt" => 1,
                            _ => 2,
                        });
                        latest = Some("$ROOT/script_log_\u{e9}.txt".to_owned());
                    }
                    assert_listing(id, &actual, &expected);
                    let found = find_latest_script_log(root.path()).unwrap();
                    assert_eq!(found.map(|path| normalize_root(&path.to_string_lossy(), root.path())), latest, "{id} findLatest");
                }
                op @ ("append" | "rewrite") => {
                    let name = step["name"].as_str().unwrap();
                    let path = root.join(name);
                    let mut bytes = if op == "append" { fs::read(&path).unwrap() } else { Vec::new() };
                    bytes.extend(materialize(&step["content"]));
                    fs::write(&path, bytes).unwrap();
                    if let Some(ms) = step["mtimeMs"].as_f64() {
                        set_mtime_ms(&path, ms);
                    }
                }
                "remove" => fs::remove_file(root.join(step["name"].as_str().unwrap())).unwrap(),
                other => panic!("{other}"),
            }
        }
    }
}

#[test]
fn find_latest_cases_match_the_fixture() {
    let fixture = fixture();
    for case in fixture["findLatestCases"].as_array().unwrap() {
        let root = TempRoot::new("latest");
        make_dirs(root.path(), &case["dirs"]);
        for file in case["files"].as_array().unwrap() {
            write_file(root.path(), file["name"].as_str().unwrap(), &file["content"], file["mtimeMs"].as_f64());
        }
        let found = find_latest_script_log(root.path()).unwrap();
        assert_eq!(
            found.map(|path| normalize_root(&path.to_string_lossy(), root.path())),
            case["result"]["path"].as_str().map(str::to_owned),
            "{}",
            case["id"]
        );
    }
}

#[test]
fn missing_folder_errors_carry_node_text() {
    let fixture = fixture();
    let root = TempRoot::new("missing");
    let missing = root.path().join("nope");
    let error = list_game_logs(&missing).unwrap_err();
    let message = list_error(&error, "scandir", &missing).message;
    let expected = fixture["errors"]["listMissingFolder"]["error"].as_str().unwrap().replace("$ROOT", "$MISSING");
    assert_eq!(normalize_root(&message, &missing).replace("$ROOT", "$MISSING"), expected);
    let error = find_latest_script_log(&missing).unwrap_err();
    let message = list_error(&error, "scandir", &missing).message;
    let expected = fixture["errors"]["findLatestMissingFolder"]["error"].as_str().unwrap().replace("$ROOT", "$MISSING");
    assert_eq!(normalize_root(&message, &missing).replace("$ROOT", "$MISSING"), expected);
}

#[test]
fn civil_calendar_round_trips() {
    for days in [-1, 0, 365, 10_957, 20_000, 36_524] {
        let (y, m, d) = civil_from_days(days);
        assert_eq!(days_from_civil(y, m, d), days);
    }
}

/// The OS clock (not an injected zone): UTC fields round-trip for any machine zone because the resolver inverts
/// `local_fields`, so a real date either resolves back to itself or falls in a gap.
#[test]
fn system_clock_resolves_a_winter_date_consistently() {
    let fields = LocalFields { year: 2025, month: 1, day: 15, hour: 12, minute: 30 };
    let secs = resolve_local_epoch_secs(&SystemClock, fields).expect("a January noon exists in every zone");
    assert_eq!(SystemClock.local_fields(secs), Some(fields));
    assert!(parse_script_log_timestamp("script_log_150125_1230.txt").is_some());
    assert!(parse_script_log_timestamp("script_log_320125_1230.txt").is_none());
}

#[cfg(unix)]
#[test]
fn system_clock_follows_the_tz_variable() {
    // The one test that changes TZ: serialised by living alone in this assertion block.
    let previous = std::env::var("TZ").ok();
    std::env::set_var("TZ", "Europe/Berlin");
    let summer = parse_script_log_timestamp("script_log_010725_1200.txt");
    let gap = parse_script_log_timestamp("script_log_300325_0230.txt");
    let ambiguous = parse_script_log_timestamp("script_log_261025_0230.txt");
    match previous {
        Some(value) => std::env::set_var("TZ", value),
        None => std::env::remove_var("TZ"),
    }
    assert_eq!(summer, Some(1_751_364_000_000.0));
    assert_eq!(gap, None);
    assert_eq!(ambiguous, Some(1_761_438_600_000.0));
}

#[test]
fn commands_run_through_the_backend() {
    let root = TempRoot::new("cmd");
    write_file(root.path(), "script_log_150125_1230.txt", &serde_json::json!("script libraries reloaded in battle configuration"), None);
    write_file(root.path(), "lua_mod_log.txt", &serde_json::json!(""), None);
    let backend = crate::Backend::with_commands("t", std::sync::Arc::new(crate::NullSink), commands());
    let units: Vec<u16> = root.path().to_string_lossy().encode_utf16().collect();
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let listed = runtime
        .block_on(backend.call("game_log_list", &serde_json::json!({ "gamePathUnits": units }).to_string(), None))
        .unwrap();
    let listed: Value = serde_json::from_str(&listed).unwrap();
    assert_eq!(listed.as_array().unwrap().len(), 2);
    let script = listed.as_array().unwrap().iter().find(|log| log["isScriptLog"] == true).unwrap();
    assert_eq!(script["environment"], "battle");
    // Absent optional fields are absent keys, as the renderer always saw them.
    let lua = listed.as_array().unwrap().iter().find(|log| log["isScriptLog"] == false).unwrap();
    assert!(lua.get("parsedDate").is_none() && lua.get("environment").is_none(), "{lua}");
    let latest = runtime
        .block_on(backend.call("game_log_find_latest_script", &serde_json::json!({ "gamePathUnits": units }).to_string(), None))
        .unwrap();
    assert!(serde_json::from_str::<Value>(&latest).unwrap()["path"].as_str().unwrap().ends_with("script_log_150125_1230.txt"));
    let names = runtime
        .block_on(backend.call("game_log_is_file_name", r#"{"names":["lua_mod_log.txt","x.txt"]}"#, None))
        .unwrap();
    assert_eq!(serde_json::from_str::<Value>(&names).unwrap()["isGameLogFileName"], serde_json::json!([true, false]));
}
