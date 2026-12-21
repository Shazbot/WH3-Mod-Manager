//! Inert, status-only stand-in for `WH3NativePatchHelper.exe` (T6-0 fixtures).
//!
//! It never creates, suspends or patches a process. It only follows the status-file protocol the
//! launcher drives (`--plan --status --release --cancel --decision`) and records what it saw.
//!
//! Required environment (it refuses to run without them, and refuses paths outside the root):
//! - `WHMM_INERT_PATCH_ROOT`: absolute disposable fixture root; every protocol path must be inside it.
//! - `WHMM_INERT_PATCH_RECORD`: JSONL file (inside the root) that receives one record per event.
//!
//! Behaviour comes from `<root>/patch-mode.json`: `{"attempts":[{"mode":"release"}, ...]}`; the
//! attempt index is the number of earlier `start` records, and the last entry repeats. Modes:
//! `release` (activate, wait for release, accept the decision, report released), `fail`
//! (report `failed` before activation with optional `message`, `failedPackageIds`, `retryable`,
//! `terminationConfirmed`), `exit` (exit with `exitCode` without writing any status), `hold` (activate, then keep the
//! game "held": it answers the release signal with nothing, and only a decision ends it: `cancel` reports `failed` with
//! `terminationConfirmed` (or false when the attempt says `terminationConfirmed: false`), `release` reports `released`).

use serde_json::{json, Value};
use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process;
use std::thread;
use std::time::{Duration, Instant};

fn arg(args: &[String], name: &str) -> Option<PathBuf> {
    args.iter()
        .position(|item| item == name)
        .and_then(|index| args.get(index + 1))
        .map(PathBuf::from)
}

fn inside(root: &Path, path: &Path) -> bool {
    path.is_absolute() && path.starts_with(root)
}

fn record(path: &Path, value: Value) {
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "{value}");
    }
}

fn write_status(path: &Path, run_id: &str, state: &str, extra: Value) {
    let mut status =
        json!({ "protocol": 1, "runId": run_id, "state": state, "pid": process::id() });
    if let (Some(target), Some(source)) = (status.as_object_mut(), extra.as_object()) {
        for (key, value) in source {
            target.insert(key.clone(), value.clone());
        }
    }
    let temporary = path.with_extension("json.tmp");
    if fs::write(&temporary, status.to_string()).is_ok() {
        let _ = fs::rename(&temporary, path);
    }
}

fn wait_for(path: &Path, seconds: u64) -> bool {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    while Instant::now() < deadline {
        if path.exists() {
            return true;
        }
        thread::sleep(Duration::from_millis(50));
    }
    path.exists()
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let root = env::var_os("WHMM_INERT_PATCH_ROOT").map(PathBuf::from);
    let log = env::var_os("WHMM_INERT_PATCH_RECORD").map(PathBuf::from);
    let (Some(root), Some(log)) = (root, log) else {
        eprintln!("fake_native_patch_helper: WHMM_INERT_PATCH_ROOT and WHMM_INERT_PATCH_RECORD are required");
        process::exit(2);
    };
    let paths: Vec<Option<PathBuf>> = ["--plan", "--status", "--release", "--cancel", "--decision"]
        .iter()
        .map(|name| arg(&args, name))
        .collect();
    let (Some(plan), Some(status), Some(release), Some(cancel), Some(decision)) = (
        paths[0].clone(),
        paths[1].clone(),
        paths[2].clone(),
        paths[3].clone(),
        paths[4].clone(),
    ) else {
        eprintln!("fake_native_patch_helper: missing protocol argument");
        process::exit(2);
    };
    if !root.is_absolute()
        || !inside(&root, &log)
        || ![&plan, &status, &release, &cancel, &decision]
            .iter()
            .all(|path| inside(&root, path))
    {
        eprintln!("fake_native_patch_helper: a path is outside the disposable fixture root");
        process::exit(2);
    }

    let earlier = fs::read_to_string(&log)
        .map(|text| {
            text.lines()
                .filter(|line| line.contains("\"event\":\"start\""))
                .count()
        })
        .unwrap_or(0);
    let mode_file: Value = fs::read(root.join("patch-mode.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_else(|| json!({ "attempts": [{ "mode": "release" }] }));
    let attempts = mode_file["attempts"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let attempt = attempts
        .get(earlier)
        .or_else(|| attempts.last())
        .cloned()
        .unwrap_or_else(|| json!({ "mode": "release" }));
    let mode = attempt["mode"].as_str().unwrap_or("release").to_string();

    let plan_value: Value = fs::read(&plan)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or(Value::Null);
    let run_id = plan_value["runId"].as_str().unwrap_or("").to_string();
    let relative = |path: &Path| {
        path.strip_prefix(&root)
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default()
    };
    let packages: Vec<Value> = plan_value["packages"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .map(|package| {
                    let blocks: Vec<Value> = package["blocks"]
                        .as_array()
                        .map(|blocks| {
                            blocks
                                .iter()
                                .map(|block| {
                                    let payload = block["payload_path"].as_str().map(PathBuf::from);
                                    json!({
                                        "id": block["id"],
                                        "size": block["size"],
                                        "protection": block["protection"],
                                        "payloadFile": payload.as_ref().and_then(|path| path.file_name()).map(|name| name.to_string_lossy().into_owned()),
                                        "payloadBytes": payload.as_ref().and_then(|path| fs::metadata(path).ok()).map(|meta| meta.len()),
                                    })
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    json!({ "id": package["id"], "version": package["version"], "targetSha256": package["targetSha256"], "blocks": blocks })
                })
                .collect()
        })
        .unwrap_or_default();
    let arg_summary: Vec<String> = ["--plan", "--status", "--release", "--cancel", "--decision"]
        .iter()
        .zip([&plan, &status, &release, &cancel, &decision])
        .map(|(name, path)| {
            format!(
                "{name} <run>/{}",
                relative(path).rsplit('/').next().unwrap_or("")
            )
        })
        .collect();
    record(
        &log,
        json!({
            "event": "start",
            "attempt": earlier,
            "mode": mode,
            "args": arg_summary,
            "runFolderRelative": relative(plan.parent().unwrap_or(&root)),
            "cwd": env::current_dir().ok().map(|path| path.to_string_lossy().into_owned()),
            "plan": {
                "protocol": plan_value["protocol"],
                "runId": run_id,
                "targetPath": plan_value["targetPath"],
                "targetWorkingDirectory": plan_value["targetWorkingDirectory"],
                "targetSha256": plan_value["targetSha256"],
                "targetArguments": plan_value["targetArguments"],
                "sessionTimeoutMs": plan_value["sessionTimeoutMs"],
                "packages": packages,
            },
            "runFolderEntries": plan.parent().and_then(|dir| fs::read_dir(dir).ok()).map(|entries| {
                let mut names: Vec<String> = entries.flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
                names.sort();
                names
            }),
        }),
    );

    match mode.as_str() {
        "exit" => {
            record(
                &log,
                json!({ "event": "exit", "code": attempt["exitCode"].as_i64().unwrap_or(3) }),
            );
            process::exit(attempt["exitCode"].as_i64().unwrap_or(3) as i32);
        }
        "fail" => {
            let mut extra = json!({
                "message": attempt["message"].as_str().unwrap_or("Inert helper failed before activation."),
                "terminationConfirmed": attempt["terminationConfirmed"].as_bool().unwrap_or(true),
            });
            if let Some(ids) = attempt.get("failedPackageIds") {
                extra["failedPackageIds"] = ids.clone();
            }
            if let Some(retryable) = attempt.get("retryable") {
                extra["retryable"] = retryable.clone();
            }
            write_status(&status, &run_id, "failed", extra);
            record(&log, json!({ "event": "status", "state": "failed" }));
        }
        "hold" => {
            write_status(&status, &run_id, "prepared", json!({}));
            write_status(&status, &run_id, "activated", json!({}));
            record(&log, json!({ "event": "status", "state": "activated" }));
            record(&log, json!({ "event": "hold" }));
            if !wait_for(&decision, 30) {
                record(&log, json!({ "event": "no-decision" }));
                return;
            }
            let decision_value: Value = fs::read(&decision)
                .ok()
                .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                .unwrap_or(Value::Null);
            record(
                &log,
                json!({ "event": "decision", "decision": decision_value["decision"], "cancelSignal": cancel.exists() }),
            );
            if decision_value["decision"] == "release" {
                write_status(&status, &run_id, "released", json!({}));
                record(&log, json!({ "event": "status", "state": "released" }));
            } else {
                // The held game would be terminated here; this helper never held one.
                write_status(
                    &status,
                    &run_id,
                    "failed",
                    json!({ "message": "Inert helper cancelled the held game.", "terminationConfirmed": attempt["terminationConfirmed"].as_bool().unwrap_or(true) }),
                );
                record(&log, json!({ "event": "status", "state": "failed" }));
            }
        }
        _ => {
            write_status(&status, &run_id, "prepared", json!({}));
            write_status(&status, &run_id, "activated", json!({}));
            record(&log, json!({ "event": "status", "state": "activated" }));
            if !wait_for(&release, 15) {
                if cancel.exists() {
                    write_status(
                        &status,
                        &run_id,
                        "failed",
                        json!({ "message": "Inert helper cancelled.", "terminationConfirmed": true }),
                    );
                }
                record(
                    &log,
                    json!({ "event": "no-release-signal", "cancelSignal": cancel.exists() }),
                );
                return;
            }
            record(
                &log,
                json!({ "event": "release-signal", "text": fs::read_to_string(&release).ok() }),
            );
            write_status(&status, &run_id, "release_ready", json!({}));
            if !wait_for(&decision, 15) {
                record(&log, json!({ "event": "no-decision" }));
                return;
            }
            let decision_value: Value = fs::read(&decision)
                .ok()
                .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                .unwrap_or(Value::Null);
            record(
                &log,
                json!({ "event": "decision", "decision": decision_value["decision"] }),
            );
            if decision_value["decision"] == "release" {
                // Status only: nothing is released because no game process was ever held.
                write_status(&status, &run_id, "released", json!({}));
                record(&log, json!({ "event": "status", "state": "released" }));
            } else {
                write_status(
                    &status,
                    &run_id,
                    "failed",
                    json!({ "message": "Inert helper cancelled.", "terminationConfirmed": true }),
                );
                record(&log, json!({ "event": "status", "state": "failed" }));
            }
        }
    }
}
