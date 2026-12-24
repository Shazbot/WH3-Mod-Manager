// Frozen fixtures: the Vitest writers of the recorded TypeScript answers under `test/` were removed with Electron
// (tag `last-electron`). Do not edit a golden to make a test pass.
//! Replays test/fixtures/s24CampaignLoadGolden.json (S24-0, produced by the TypeScript `campaignLoadTiming.ts` on a
//! virtual clock).
//!
//! Intentional differences from the frozen TypeScript, each asserted explicitly below:
//! - D-CAMPAIGN-NAN: parse cases `7.5 then 1.2.3` and `7.5 then ..` give 7.5 (the TS gave undefined).
//! - D-CAMPAIGN-INCREMENTAL: scenario `growing-file-first-result-then-later-line` reads only the new bytes.
//! - D-CAMPAIGN-UNREADABLE: scenario `read-error-aborts-the-whole-poll` finishes at the first poll from the older log.
//! - D-NUMERIC-EDGE: a non-finite timeout is the 10 minute default (`non_finite_timeout_falls_back_to_the_default`).
use std::io;
use std::path::PathBuf;

use serde_json::Value;

use super::*;
use crate::s24_test_support::*;

const FIXTURE: &str = include_str!("../../../../test/fixtures/s24CampaignLoadGolden.json");

fn fixture() -> Value {
    let value: Value = serde_json::from_str(FIXTURE).unwrap();
    assert_eq!(value["schema"], "s24-campaign-load/1");
    value
}

#[test]
fn parse_cases_match_the_fixture() {
    let fixture = fixture();
    for case in fixture["parseCases"].as_array().unwrap() {
        let input = case["input"].as_str().unwrap();
        let mut expected = match &case["result"] {
            Value::Null => None,
            Value::String(text) if text == "missing-start" => Some(CampaignLoadParse::MissingStart),
            Value::String(text) if text == "continue-not-found" => Some(CampaignLoadParse::ContinueNotFound),
            number => Some(CampaignLoadParse::Seconds(number.as_f64().unwrap())),
        };
        // D-CAMPAIGN-NAN: a later non-finite match no longer discards the earlier valid one.
        if input == "WHMM: campaign load took 7.5 seconds\nWHMM: campaign load took 1.2.3 seconds"
            || input == "WHMM: campaign load took 7.5 seconds\nWHMM: campaign load took .. seconds"
        {
            assert_eq!(expected, None, "the fixture still freezes the TypeScript result");
            expected = Some(CampaignLoadParse::Seconds(7.5));
        }
        assert_eq!(parse_campaign_load_time(input), expected, "{input:?}");
    }
}

struct VirtualEnv<'a> {
    scenario: &'a Value,
    start_ms: f64,
    since_ms: f64,
    t: f64,
    polls: Vec<f64>,
    reads: Vec<(f64, String, usize)>,
}

fn between(range: &Value, t: f64) -> bool {
    range.as_array().is_some_and(|range| t >= range[0].as_f64().unwrap() && t < range[1].as_f64().unwrap())
}

impl VirtualEnv<'_> {
    /// Content and mtime of a file now: the latest event at or before `t`.
    fn state_of(&self, file: &Value) -> Option<(Vec<u8>, f64)> {
        let event = file["events"].as_array().unwrap().iter().rfind(|event| event["atMs"].as_f64().unwrap() <= self.t)?;
        let mtime = event["mtimeMs"].as_f64().unwrap_or(self.start_ms + event["atMs"].as_f64().unwrap());
        Some((materialize(&event["content"]), mtime))
    }

    fn running(&self) -> bool {
        let mut running = true;
        for change in self.scenario["running"].as_array().into_iter().flatten() {
            if change["fromMs"].as_f64().unwrap() <= self.t {
                running = change["running"].as_bool().unwrap();
            }
        }
        running
    }
}

impl CampaignEnv for VirtualEnv<'_> {
    fn now_ms(&mut self) -> f64 {
        self.start_ms + self.t
    }

    fn list_script_logs(&mut self) -> io::Result<Vec<LogRef>> {
        self.polls.push(self.t);
        if between(&self.scenario["listFailsBetweenMs"], self.t) {
            return Err(io::Error::other("EBUSY: simulated listing failure"));
        }
        let mut logs = Vec::new();
        for file in self.scenario["files"].as_array().unwrap() {
            let name = file["name"].as_str().unwrap();
            let Some((_, mtime_ms)) = self.state_of(file) else { continue };
            if name != "lua_mod_log.txt" && mtime_ms >= self.since_ms {
                logs.push(LogRef { name: name.to_owned(), path: PathBuf::from(name), mtime_ms });
            }
        }
        logs.sort_by(|a, b| b.mtime_ms.partial_cmp(&a.mtime_ms).unwrap());
        Ok(logs)
    }

    fn read_from(&mut self, log: &LogRef, offset: u64) -> io::Result<LogChunk> {
        let file = self.scenario["files"].as_array().unwrap().iter().find(|file| file["name"] == log.name.as_str()).unwrap();
        let (content, _) = self.state_of(file).ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        if between(&file["readFailsBetweenMs"], self.t) {
            return Err(io::Error::other("EBUSY: simulated read failure"));
        }
        let size = content.len() as u64;
        let bytes = content.get(offset as usize..).unwrap_or_default().to_vec();
        if offset == 0 || !bytes.is_empty() {
            self.reads.push((self.t, log.name.clone(), bytes.len()));
        }
        Ok(LogChunk { bytes, size })
    }

    fn is_game_running(&mut self) -> bool {
        self.running()
    }
}

struct Outcome {
    result: CampaignLoadResult,
    elapsed_ms: f64,
    polls: Vec<f64>,
    reads: Vec<(f64, String, usize)>,
}

fn run(scenario: &Value, start_ms: f64) -> Outcome {
    let timeout_ms = match &scenario["timeoutMs"] {
        Value::String(text) if text == "Infinity" => f64::INFINITY,
        number => number.as_f64().unwrap(),
    };
    let options = WaitOptions {
        timeout_ms,
        poll_interval_ms: scenario["pollIntervalMs"].as_f64().unwrap_or(DEFAULT_POLL_INTERVAL_MS),
        exit_grace_ms: scenario["exitGraceMs"].as_f64().unwrap_or(DEFAULT_EXIT_GRACE_MS),
    };
    let mut env = VirtualEnv {
        scenario,
        start_ms,
        since_ms: start_ms + scenario["sinceOffsetMs"].as_f64().unwrap(),
        t: 0.0,
        polls: Vec::new(),
        reads: Vec::new(),
    };
    let mut waiter = CampaignWaiter::new(start_ms, options);
    for _ in 0..1_000_000 {
        match waiter.step(&mut env) {
            Step::Done(result) => return Outcome { result, elapsed_ms: env.t, polls: env.polls, reads: env.reads },
            Step::Sleep(ms) => env.t += ms,
        }
    }
    panic!("scenario {} did not finish", scenario["id"]);
}

fn expected_result(value: &Value) -> CampaignLoadResult {
    if value["measured"] == true {
        CampaignLoadResult::Measured(CampaignLoadMeasured {
            measured: true,
            seconds: value["seconds"].as_f64().unwrap(),
            script_log: value["scriptLog"].as_str().unwrap().to_owned(),
        })
    } else {
        failed(value["reason"].as_str().unwrap())
    }
}

fn expected_reads(value: &Value) -> Vec<(f64, String, usize)> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|read| (read["atMs"].as_f64().unwrap(), read["name"].as_str().unwrap().to_owned(), read["bytes"].as_u64().unwrap() as usize))
        .collect()
}

#[test]
fn scenarios_match_the_fixture() {
    let fixture = fixture();
    let start_ms = fixture["startMs"].as_f64().unwrap();
    let scenarios = fixture["scenarios"].as_array().unwrap();
    assert_eq!(scenarios.len(), 29);
    for scenario in scenarios {
        let id = scenario["id"].as_str().unwrap();
        let expect = &scenario["expect"];
        let mut want_result = expected_result(&expect["result"]);
        let mut want_elapsed = expect["elapsedMs"].as_f64().unwrap();
        let mut want_polls: Vec<f64> = expect["polls"].as_array().unwrap().iter().map(|poll| poll.as_f64().unwrap()).collect();
        let mut want_reads = expected_reads(&expect["reads"]);
        let log = "script_log_181126_1128.txt".to_owned();
        match id {
            // D-CAMPAIGN-INCREMENTAL: the poll at 1000 finds nothing new and later polls read only the added bytes
            // (the fixture lists full-file reads of 12, 12, 600 and 652 bytes).
            "growing-file-first-result-then-later-line" => {
                assert_eq!(want_reads.len(), 4);
                want_reads = vec![(0.0, log.clone(), 12), (2000.0, log.clone(), 588), (3000.0, log.clone(), 52)];
            }
            // D-CAMPAIGN-UNREADABLE: the unreadable newest log is skipped, so the older log answers at the first poll
            // (the fixture waits until 3000 for the newest log to become readable).
            "read-error-aborts-the-whole-poll" => {
                assert_eq!(want_elapsed, 3000.0);
                want_result = CampaignLoadResult::Measured(CampaignLoadMeasured {
                    measured: true,
                    seconds: 20.0,
                    script_log: "script_log_181126_1000.txt".to_owned(),
                });
                want_elapsed = 0.0;
                want_polls = vec![0.0];
                want_reads = vec![(0.0, "script_log_181126_1000.txt".to_owned(), 53)];
            }
            _ => {}
        }
        let got = run(scenario, start_ms);
        assert_eq!(got.result, want_result, "{id} result");
        assert_eq!(got.elapsed_ms, want_elapsed, "{id} elapsed");
        assert_eq!(got.polls, want_polls, "{id} polls");
        assert_eq!(got.reads, want_reads, "{id} reads");
    }
}

#[test]
fn non_finite_timeout_falls_back_to_the_default() {
    // The fixture scenario `non-finite-timeout-never-expires` ends by the game exiting at 25 s either way. With no
    // exit, the TypeScript waited forever; now the default 10 minute deadline ends it (D-NUMERIC-EDGE).
    let scenario = serde_json::json!({ "id": "x", "sinceOffsetMs": 0, "timeoutMs": "Infinity", "files": [] });
    let got = run(&scenario, 1_800_000_000_000.0);
    assert_eq!(got.result, failed(REASON_TIMED_OUT));
    assert_eq!(got.elapsed_ms, DEFAULT_TIMEOUT_MS);
    assert_eq!(normalize_timeout_ms(f64::NAN), DEFAULT_TIMEOUT_MS);
    assert_eq!(normalize_timeout_ms(1e300), MAX_TIMEOUT_MS);
    assert_eq!(normalize_timeout_ms(-5.0), -5.0);
}

#[test]
fn a_shrunk_log_is_rescanned_from_the_start() {
    let root = TempRoot::new("campaign-shrink");
    let path = root.join("script_log_010125_0000.txt");
    std::fs::write(&path, format!("{}\n", "x".repeat(200))).unwrap();
    let mut env = FsEnv { game_path: root.path().to_path_buf(), since_ms: 0.0 };
    let mut waiter = CampaignWaiter::new(env.now_ms(), WaitOptions { timeout_ms: 60_000.0, poll_interval_ms: 10.0, exit_grace_ms: 50.0 });
    assert!(matches!(waiter.step(&mut env), Step::Sleep(_)));
    std::fs::write(&path, "WHMM: campaign load took 1 seconds\n").unwrap();
    assert!(matches!(waiter.step(&mut env), Step::Done(CampaignLoadResult::Measured(_))));
}

#[test]
fn the_real_poll_reads_a_log_incrementally_and_follows_the_running_flag() {
    use std::io::Write;
    let root = TempRoot::new("campaign");
    let path = root.join("script_log_010125_0000.txt");
    std::fs::write(&path, "starting\nWHMM: campaign load took 2").unwrap();
    let mut env = FsEnv { game_path: root.path().to_path_buf(), since_ms: 0.0 };
    let mut waiter = CampaignWaiter::new(env.now_ms(), WaitOptions { timeout_ms: 60_000.0, poll_interval_ms: 10.0, exit_grace_ms: 50.0 });
    assert!(matches!(waiter.step(&mut env), Step::Sleep(_)));
    std::fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(b".5 seconds\n").unwrap();
    match waiter.step(&mut env) {
        Step::Done(CampaignLoadResult::Measured(measured)) => {
            assert_eq!(measured.seconds, 2.5);
            assert_eq!(measured.script_log, "script_log_010125_0000.txt");
        }
        _ => panic!("expected a measurement"),
    }
    set_game_running(false);
    let mut quiet = FsEnv { game_path: TempRoot::new("campaign-empty").path().to_path_buf(), since_ms: 0.0 };
    assert!(!quiet.is_game_running());
    set_game_running(true);
    assert!(quiet.is_game_running());
}

#[test]
fn wait_command_returns_the_measurement_and_can_be_cancelled() {
    let root = TempRoot::new("campaign-cmd");
    write_file(root.path(), "script_log_010125_0000.txt", &serde_json::json!("WHMM: campaign load took 9.25 seconds\n"), None);
    let backend = crate::Backend::with_commands("t", std::sync::Arc::new(crate::NullSink), commands());
    let units: Vec<u16> = root.path().to_string_lossy().encode_utf16().collect();
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    runtime.block_on(async {
        let args = serde_json::json!({ "gamePathUnits": units, "sinceMs": 0 }).to_string();
        let got: Value = serde_json::from_str(&backend.call("campaign_load_wait", &args, None).await.unwrap()).unwrap();
        assert_eq!(got, serde_json::json!({ "measured": true, "seconds": 9.25, "scriptLog": "script_log_010125_0000.txt" }));

        let empty = TempRoot::new("campaign-cancel");
        let units: Vec<u16> = empty.path().to_string_lossy().encode_utf16().collect();
        let args = serde_json::json!({ "gamePathUnits": units, "sinceMs": 0, "pollIntervalMs": 20 }).to_string();
        let waiting = {
            let backend = backend.clone();
            tokio::spawn(async move { backend.call("campaign_load_wait", &args, Some("wait-1")).await })
        };
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        backend.cancel("wait-1");
        assert_eq!(waiting.await.unwrap().unwrap_err().code, "CANCELLED");
    });
}
