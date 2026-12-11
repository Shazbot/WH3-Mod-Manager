//! Visual asset check orchestration (S20-1b). The IPC state machine and its 100 ms throttle remain in TypeScript.
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use whmm_core::json::{Json, JsonObject};

use crate::asset_host_run::HostEvent;
use crate::backend::CommandContext;
use crate::collect_commands;
use crate::error::CommandError;
use crate::events::BackendEvent;
use crate::registry::Command;

use super::host_lines::{
    HostProgressTracker, HostRunCollector, HostRunOutcome, parse_host_version_line,
};
use super::optimizer::{HostRunner, ProcessHostRunner, path_from_units};

const REQUIRED_HOST_CHECK_VERSION: u32 = 2;

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorkshopVisualCheckProgress {
    pub request_id: String,
    pub stage: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
    pub fraction: f64,
}
impl BackendEvent for WorkshopVisualCheckProgress {
    const NAME: &'static str = "workshop_visual_check_progress";
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkshopVisualCheckRunArgs {
    pub host_exe_units: Vec<u16>,
    pub data_folder_units: Vec<u16>,
    pub schema_path_units: Option<Vec<u16>>,
    pub user_data_units: Vec<u16>,
    #[serde(default)]
    pub vanilla_file_index_path_units: Option<Vec<u16>>,
    pub reports_dir_units: Vec<u16>,
    pub temp_dir_units: Vec<u16>,
    pub host_cache_dir_units: Vec<u16>,
    pub game: String,
    pub vanilla_pack_names: Vec<String>,
    #[specta(type = f64)]
    pub wvfc_generation: u64,
    pub mod_name: String,
    pub mod_path_units: Vec<u16>,
    pub dependency_pack_paths_units: Vec<Vec<u16>>,
    pub parent_pid: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VisualCheckFinding {
    severity: String,
    code: String,
    category: String,
    message: String,
    path: String,
    related_paths: Vec<String>,
    related_count: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    details: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    used_by_game: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VisualCheckSummary {
    errors: f64,
    warnings: f64,
    infos: f64,
    by_code: std::collections::BTreeMap<String, f64>,
    by_category: std::collections::BTreeMap<String, f64>,
    findings_used: f64,
    findings_unused: f64,
    findings_unknown: f64,
    usage_known: bool,
    vmds_used: f64,
    vmds_unused: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VisualCheckReport {
    mod_name: String,
    mod_path: String,
    generated_at: f64,
    elapsed_seconds: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    host_version: Option<String>,
    summary: VisualCheckSummary,
    findings: Vec<VisualCheckFinding>,
    report_path: String,
    vmd_count: f64,
    ws_model_count: f64,
    rigid_count: f64,
    material_count: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum WorkshopVisualCheckResult {
    Done { report: Box<VisualCheckReport> },
    Failed { code: String, message: String },
    Canceled,
}

fn path(units: &[u16]) -> Result<PathBuf, CommandError> {
    path_from_units(units)
}
fn normalized_json_path(path: &std::path::Path) -> String {
    path.to_string_lossy().into_owned()
}
fn win32_normalize(path: &str) -> String {
    let replaced = path.replace('/', "\\");
    let (prefix, rest) = if let Some(rest) = replaced.strip_prefix("\\\\") {
        ("\\\\".to_string(), rest)
    } else if replaced.as_bytes().get(1) == Some(&b':') {
        (replaced[..2].to_string(), &replaced[2..])
    } else if let Some(rest) = replaced.strip_prefix('\\') {
        ("\\".to_string(), rest)
    } else {
        (String::new(), replaced.as_str())
    };
    let mut components: Vec<&str> = Vec::new();
    for component in rest.split('\\') {
        match component {
            "" | "." => {}
            ".." if components.last().is_some_and(|last| *last != "..") => {
                components.pop();
            }
            ".." if prefix.is_empty() => components.push(component),
            ".." => {}
            value => components.push(value),
        }
    }
    let joined = components.join("\\");
    if prefix == "\\\\" {
        format!("\\\\{joined}")
    } else if prefix.ends_with(':') && !joined.is_empty() {
        format!("{prefix}\\{joined}")
    } else if prefix.is_empty() {
        joined
    } else {
        format!("{prefix}{joined}")
    }
}
fn report_file_name(name: &str, path: &str) -> String {
    let basename = if name
        .get(name.len().saturating_sub(5)..)
        .is_some_and(|suffix| suffix.eq_ignore_ascii_case(".pack"))
    {
        &name[..name.len() - 5]
    } else {
        name
    };
    let safe: String = basename
        .chars()
        .map(|ch| {
            if ch.is_control() || "<>:\"/\\|?*".contains(ch) {
                '_'
            } else {
                ch
            }
        })
        .collect();
    let normalized = win32_normalize(path).to_lowercase();
    let digest = whmm_core::sha1::sha1_hex(normalized.as_bytes());
    format!("{safe}.{}.check.txt", &digest[..8])
}

fn check_request(
    args: &WorkshopVisualCheckRunArgs,
    report: &std::path::Path,
    host_cache: &std::path::Path,
) -> Result<Json, CommandError> {
    let data = path(&args.data_folder_units)?;
    let mut request = JsonObject::new();
    request.insert("schemaVersion", Json::Num(1.0));
    request.insert("gameDirectory", Json::from(normalized_json_path(&data)));
    let vanilla_index_path = match &args.vanilla_file_index_path_units {
        Some(units) => path(units)?,
        None => path(&args.user_data_units)?.join("vanilla-pack-files-cache.bin"),
    };
    request.insert(
        "vanillaFileIndexPath",
        Json::from(normalized_json_path(&vanilla_index_path)),
    );
    request.insert(
        "sourcePackPath",
        Json::from(normalized_json_path(&path(&args.mod_path_units)?)),
    );
    request.insert("reportPath", Json::from(normalized_json_path(report)));
    request.insert(
        "cacheDirectory",
        Json::from(normalized_json_path(host_cache)),
    );
    if let Some(schema) = &args.schema_path_units {
        request.insert(
            "dbSchemaPath",
            Json::from(normalized_json_path(&path(schema)?)),
        );
    }
    let dependencies: Result<Vec<_>, _> = args
        .dependency_pack_paths_units
        .iter()
        .map(|units| path(units).map(|p| Json::from(normalized_json_path(&p))))
        .collect();
    let dependencies = dependencies?;
    if !dependencies.is_empty() {
        request.insert("dependencyPackPaths", Json::Arr(dependencies));
    }
    Ok(Json::Obj(request))
}

#[specta::specta]
pub async fn workshop_visual_check_run(
    ctx: CommandContext,
    args: WorkshopVisualCheckRunArgs,
) -> Result<WorkshopVisualCheckResult, CommandError> {
    run_visual_check(&ctx, &args, &ProcessHostRunner, None, current_time_ms).await
}

fn current_time_ms() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |elapsed| elapsed.as_millis() as f64)
}

async fn run_visual_check(
    ctx: &CommandContext,
    args: &WorkshopVisualCheckRunArgs,
    runner: &dyn HostRunner,
    index_override: Option<
        Result<crate::vanilla_pack_files_store::VanillaPackFilesCacheEnsureResult, CommandError>,
    >,
    now_ms: fn() -> f64,
) -> Result<WorkshopVisualCheckResult, CommandError> {
    let host = path(&args.host_exe_units)?;
    let data = path(&args.data_folder_units)?;
    let user_data = path(&args.user_data_units)?;
    let reports_dir = path(&args.reports_dir_units)?;
    let temp_dir = path(&args.temp_dir_units)?;
    let host_cache = path(&args.host_cache_dir_units)?;
    if !host.is_file() {
        return Ok(WorkshopVisualCheckResult::Failed {
            code: "HOST_MISSING".into(),
            message: format!(
                "WH3AssetHost.exe was not found at '{}'.",
                host.to_string_lossy()
            ),
        });
    }
    let version_collector = Arc::new(Mutex::new(HostRunCollector::new(None)));
    let version_lines = Arc::clone(&version_collector);
    let version = runner
        .run(
            &host,
            &super::host_lines::version_args(),
            false,
            Box::new(move |event| {
                if let HostEvent::Line(line) = event {
                    if let Ok(mut collector) = version_lines.lock() {
                        collector.handle_line(&line);
                    }
                }
            }),
            Box::pin(ctx.cancelled()),
        )
        .await;
    let version = match version {
        Ok(v) => v,
        Err(error) if error.code == crate::error::CANCELLED => {
            return Ok(WorkshopVisualCheckResult::Canceled);
        }
        Err(error) => {
            return Ok(WorkshopVisualCheckResult::Failed {
                code: "HOST_FAILED".into(),
                message: error.message,
            });
        }
    };
    if let Ok(mut collector) = version_collector.lock() {
        collector.set_version_text(&version.version_text);
    }
    let versions = parse_host_version_line(&version.version_text);
    if versions
        .as_ref()
        .is_none_or(|v| v.check_version.unwrap_or(0.0) < f64::from(REQUIRED_HOST_CHECK_VERSION))
    {
        return Ok(WorkshopVisualCheckResult::Failed {
            code: "HOST_TOO_OLD".into(),
            message: versions.map_or_else(
                || "The installed WH3AssetHost could not be queried for its version.".into(),
                |v| {
                    format!(
                        "The installed WH3AssetHost ({}) does not support the visual asset check.",
                        v.host_version
                    )
                },
            ),
        });
    }
    if ctx.is_cancelled() {
        return Ok(WorkshopVisualCheckResult::Canceled);
    }
    let vanilla_args = crate::vanilla_pack_files_store::VanillaPackFilesCacheEnsureArgs {
        game: args.game.clone(),
        data_folder: data.to_string_lossy().into_owned(),
        pack_names: args.vanilla_pack_names.clone(),
        pack_paths: None,
        user_data_path: user_data.to_string_lossy().into_owned(),
        generation: args.wvfc_generation,
    };
    let index_result = match index_override {
        Some(result) => result,
        None => {
            crate::vanilla_pack_files_store::vanilla_pack_files_cache_ensure(
                ctx.clone(),
                vanilla_args,
            )
            .await
        }
    };
    let index = match index_result {
        Ok(index) => index,
        Err(error) if error.code == crate::error::CANCELLED => {
            return Ok(WorkshopVisualCheckResult::Canceled);
        }
        Err(error) => {
            return Ok(WorkshopVisualCheckResult::Failed {
                code: "INDEX_FAILED".into(),
                message: error.message,
            });
        }
    };
    if index.status == "cancelled" {
        return Ok(WorkshopVisualCheckResult::Canceled);
    }
    if index.status != "hit" && index.status != "written" {
        return Ok(WorkshopVisualCheckResult::Failed {
            code: "INDEX_FAILED".into(),
            message: index
                .detail
                .unwrap_or_else(|| "The vanilla pack index could not be prepared.".into()),
        });
    }
    for directory in [&reports_dir, &temp_dir, &host_cache] {
        if let Err(error) = fs::create_dir_all(directory) {
            return Ok(WorkshopVisualCheckResult::Failed {
                code: "HOST_FAILED".into(),
                message: error.to_string(),
            });
        }
    }
    let mod_path = path(&args.mod_path_units)?;
    let path_text = mod_path.to_string_lossy();
    let mod_basename = path_text
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(&args.mod_name);
    let report_path = reports_dir.join(report_file_name(mod_basename, &path_text));
    let request_path = temp_dir.join(format!(
        "{}-check-request.json",
        whmm_native_patches::helper::host::random_uuid()
    ));
    let request = match check_request(args, &report_path, &host_cache) {
        Ok(request) => request,
        Err(error) => {
            return Ok(WorkshopVisualCheckResult::Failed {
                code: "HOST_FAILED".into(),
                message: error.message,
            });
        }
    };
    if let Err(error) = fs::write(&request_path, request.to_json_string()) {
        let _ = fs::remove_file(&request_path);
        return Ok(WorkshopVisualCheckResult::Failed {
            code: "HOST_FAILED".into(),
            message: error.to_string(),
        });
    }
    let req_text = request_path.to_string_lossy().into_owned();
    let command = super::host_lines::check_args(&req_text, args.parent_pid);
    let progress_context = ctx.clone();
    let tracker = HostProgressTracker::new(Some(super::host_lines::CHECK_STAGE_SECONDS));
    let progress_callback = Box::new({
        let mut tracker = tracker;
        move |progress: &super::host_lines::HostProgressLine| {
            let fraction = tracker.update(&progress.stage, progress.current, progress.total);
            if let Some(request_id) = progress_context.request_id() {
                progress_context.emit(&WorkshopVisualCheckProgress {
                    request_id: request_id.to_string(),
                    stage: progress.stage.clone(),
                    item: progress.item.clone(),
                    fraction,
                });
            }
        }
    });
    let collector = Arc::new(Mutex::new(HostRunCollector::new(Some(progress_callback))));
    let line_collector = Arc::clone(&collector);
    let result = runner
        .run(
            &host,
            &command,
            true,
            Box::new(move |event| {
                if let HostEvent::Line(line) = event {
                    if let Ok(mut collector) = line_collector.lock() {
                        collector.handle_line(&line);
                    }
                }
            }),
            Box::pin(ctx.cancelled()),
        )
        .await;
    let _ = fs::remove_file(&request_path);
    match result {
        Err(error) if error.code == crate::error::CANCELLED => {
            let _ = fs::remove_file(report_path.with_extension("txt.checking"));
            Ok(WorkshopVisualCheckResult::Canceled)
        }
        Err(error) => Ok(WorkshopVisualCheckResult::Failed {
            code: "HOST_FAILED".into(),
            message: error.message,
        }),
        Ok(exit) => {
            let outcome = match collector.lock() {
                Ok(mut collector) => {
                    collector.set_version_text(&exit.version_text);
                    collector.outcome(exit.code, false, &exit.stderr_tail)
                }
                Err(_) => HostRunOutcome::Failed {
                    exit_code: exit.code,
                    message: "The visual check collector was unavailable.".into(),
                    stderr: None,
                },
            };
            let _ = fs::remove_file(report_path.with_extension("txt.checking"));
            match outcome {
                HostRunOutcome::Canceled => Ok(WorkshopVisualCheckResult::Canceled),
                HostRunOutcome::Check(check) => {
                    let findings = check
                        .findings
                        .iter()
                        .map(|finding| VisualCheckFinding {
                            severity: finding.severity.clone(),
                            code: finding.code.clone(),
                            category: finding.category.clone(),
                            message: finding.message.clone(),
                            path: finding.path.clone(),
                            related_paths: finding.related_paths.clone(),
                            related_count: finding.related_count,
                            details: finding.details.clone(),
                            used_by_game: finding.used_by_game,
                        })
                        .collect();
                    let counts = |values: &whmm_core::json::JsonObject| {
                        values
                            .iter()
                            .map(|(key, value)| {
                                (
                                    key.clone(),
                                    match value {
                                        Json::Num(number) => *number,
                                        _ => 0.0,
                                    },
                                )
                            })
                            .collect()
                    };
                    let summary = VisualCheckSummary {
                        errors: check.summary.errors,
                        warnings: check.summary.warnings,
                        infos: check.summary.infos,
                        by_code: counts(&check.summary.by_code),
                        by_category: counts(&check.summary.by_category),
                        findings_used: check.summary.findings_used,
                        findings_unused: check.summary.findings_unused,
                        findings_unknown: check.summary.findings_unknown,
                        usage_known: check.summary.usage_known,
                        vmds_used: check.summary.vmds_used,
                        vmds_unused: check.summary.vmds_unused,
                    };
                    let report = VisualCheckReport {
                        mod_name: args.mod_name.clone(),
                        mod_path: mod_path.to_string_lossy().into_owned(),
                        generated_at: now_ms(),
                        elapsed_seconds: check.elapsed_seconds.unwrap_or(0.0),
                        host_version: check.host_version,
                        summary,
                        findings,
                        report_path: check.report_path,
                        vmd_count: check.vmd_count,
                        ws_model_count: check.ws_model_count,
                        rigid_count: check.rigid_count,
                        material_count: check.material_count,
                    };
                    Ok(WorkshopVisualCheckResult::Done {
                        report: Box::new(report),
                    })
                }
                HostRunOutcome::Failed {
                    exit_code,
                    message,
                    stderr,
                } => Ok(WorkshopVisualCheckResult::Failed {
                    code: super::host_lines::describe_check_failure(
                        exit_code,
                        &message,
                        stderr.as_deref(),
                    )
                    .into(),
                    message,
                }),
                _ => Ok(WorkshopVisualCheckResult::Failed {
                    code: "HOST_FAILED".into(),
                    message: "The host finished without reporting a check result.".into(),
                }),
            }
        }
    }
}

pub(crate) fn commands() -> Vec<Command> {
    collect_commands![workshop_visual_check_run]
}

#[cfg(test)]
mod tests {
    use super::super::optimizer::scripted_fake::{ScriptedHostRunner, ScriptedHostStep};
    use super::*;
    use crate::vanilla_pack_files_store::{
        VanillaPackFilesCacheEnsureResult, VanillaPackFilesCacheSkipped,
    };
    use std::path::Path;

    #[derive(Default)]
    struct CaptureEvents(Mutex<Vec<(String, String)>>);
    impl crate::events::EventSink for CaptureEvents {
        fn emit(&self, name: &str, payload_json: String) {
            self.0
                .lock()
                .unwrap()
                .push((name.to_string(), payload_json));
        }
    }

    fn fixture_time() -> f64 {
        1_700_000_123_456.0
    }

    fn units(value: &str) -> Vec<u16> {
        value.encode_utf16().collect()
    }

    fn scripted_step(value: &serde_json::Value) -> ScriptedHostStep {
        ScriptedHostStep {
            lines: value
                .get("lines")
                .and_then(serde_json::Value::as_array)
                .map(|values| {
                    values
                        .iter()
                        .filter_map(serde_json::Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default(),
            code: value
                .get("exitCode")
                .and_then(serde_json::Value::as_i64)
                .map(|code| code as i32)
                .or_else(|| {
                    if value
                        .get("exitCode")
                        .is_some_and(serde_json::Value::is_null)
                    {
                        None
                    } else {
                        Some(0)
                    }
                }),
            version_text: value
                .get("versionText")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .into(),
            stderr_tail: value
                .get("stderr")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .into(),
            cancel_immediately: value.get("abort").is_some(),
            error: value
                .get("throws")
                .or_else(|| value.get("spawnError"))
                .and_then(serde_json::Value::as_str)
                .map(CommandError::internal),
            ..Default::default()
        }
    }

    fn result_json(result: WorkshopVisualCheckResult) -> serde_json::Value {
        serde_json::to_value(result).unwrap()
    }

    fn remove_null_values(value: &mut serde_json::Value) {
        match value {
            serde_json::Value::Object(object) => {
                object.retain(|_, value| !value.is_null());
                for value in object.values_mut() {
                    remove_null_values(value);
                }
            }
            serde_json::Value::Array(values) => {
                for value in values {
                    remove_null_values(value);
                }
            }
            _ => {}
        }
    }

    fn normalize_numbers(value: &mut serde_json::Value) {
        match value {
            serde_json::Value::Number(number) => {
                if let Some(value) = number.as_f64() {
                    *number = serde_json::Number::from_f64(value).unwrap();
                }
            }
            serde_json::Value::Object(object) => {
                for value in object.values_mut() {
                    normalize_numbers(value);
                }
            }
            serde_json::Value::Array(values) => {
                for value in values {
                    normalize_numbers(value);
                }
            }
            _ => {}
        }
    }

    #[tokio::test]
    async fn visual_check_fixture_rows_match_outcome_status_and_failure_details() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../../test/fixtures/workshopOptimizer/visualCheckCases.json"
        ))
        .unwrap();
        for row in fixture["cases"].as_array().unwrap() {
            let root = std::env::temp_dir().join(format!(
                "whmm-visual-check-{}",
                whmm_native_patches::helper::host::random_uuid()
            ));
            let host_dir = root.join("host");
            let reports = root.join("reports");
            let temp = root.join("temp");
            let cache = root.join("host-cache");
            let data = root.join("game-data");
            let user_data = root.join("user-data");
            for directory in [&host_dir, &reports, &temp, &cache, &data, &user_data] {
                fs::create_dir_all(directory).unwrap();
            }
            let host = host_dir.join("WH3AssetHost.exe");
            if row.get("hostExists").and_then(serde_json::Value::as_bool) != Some(false) {
                fs::write(&host, b"fixture host").unwrap();
            }
            let mod_info = &row["mod"];
            let mod_path = mod_info["path"].as_str().unwrap();
            let args = WorkshopVisualCheckRunArgs {
                host_exe_units: units(&host.to_string_lossy()),
                data_folder_units: units(&data.to_string_lossy()),
                schema_path_units: row
                    .get("dbSchemaPath")
                    .and_then(serde_json::Value::as_str)
                    .map(units),
                user_data_units: units(&user_data.to_string_lossy()),
                vanilla_file_index_path_units: Some(units("K:\\ud\\vanilla.bin")),
                reports_dir_units: units(&reports.to_string_lossy()),
                temp_dir_units: units(&temp.to_string_lossy()),
                host_cache_dir_units: units(&cache.to_string_lossy()),
                game: "warhammer3".into(),
                vanilla_pack_names: Vec::new(),
                wvfc_generation: 1,
                mod_name: mod_info["name"].as_str().unwrap().into(),
                mod_path_units: units(mod_path),
                dependency_pack_paths_units: row
                    .get("dependencyPackPaths")
                    .and_then(serde_json::Value::as_array)
                    .map(|paths| {
                        paths
                            .iter()
                            .filter_map(serde_json::Value::as_str)
                            .map(units)
                            .collect()
                    })
                    .unwrap_or_default(),
                parent_pid: row
                    .get("parentProcessId")
                    .and_then(serde_json::Value::as_u64)
                    .map(|pid| pid as u32),
            };
            let host_spec = &row["host"];
            let version = host_spec.get("version").cloned().unwrap_or_else(
                || serde_json::json!({"versionText":"0.6.0+c output=1 scan=1 check=2"}),
            );
            let check = host_spec.get("check");
            let mut steps = vec![scripted_step(&version)];
            steps.push(
                check
                    .map(scripted_step)
                    .unwrap_or_else(|| scripted_step(&serde_json::json!({"exitCode":0}))),
            );
            let runner = ScriptedHostRunner::new(steps);
            let index_override = if row.get("indexFails").is_some() {
                Some(Err(CommandError::internal("vanilla index failed")))
            } else if row.get("abortDuringIndex").is_some() {
                Some(Err(CommandError::cancelled()))
            } else {
                Some(Ok(VanillaPackFilesCacheEnsureResult {
                    status: "hit".into(),
                    path: "K:\\ud\\vanilla.bin".into(),
                    refreshed: 0,
                    kept: 1,
                    skipped: Vec::<VanillaPackFilesCacheSkipped>::new(),
                    detail: None,
                }))
            };
            let events = Arc::new(CaptureEvents::default());
            let ctx = CommandContext::for_test_with_sink(events.clone());
            let actual = result_json(
                run_visual_check(&ctx, &args, &runner, index_override, fixture_time)
                    .await
                    .unwrap(),
            );
            let expected = &row["expect"]["outcome"];
            assert_eq!(
                actual["status"],
                expected["status"],
                "{}",
                row["name"].as_str().unwrap()
            );
            if expected["status"] == "done" {
                let mut expected_report = expected["report"].clone();
                remove_null_values(&mut expected_report);
                normalize_numbers(&mut expected_report);
                assert_eq!(
                    actual["report"],
                    expected_report,
                    "{} report",
                    row["name"].as_str().unwrap()
                );
            }
            for field in ["code", "message"] {
                if let Some(expected_value) = expected.get(field) {
                    let mut expected_value = expected_value.clone();
                    if field == "message"
                        && expected_value
                            .as_str()
                            .is_some_and(|message| message.contains("$HOST"))
                    {
                        expected_value = serde_json::Value::String(
                            expected_value
                                .as_str()
                                .unwrap()
                                .replace("$HOST/WH3AssetHost.exe", &host.to_string_lossy()),
                        );
                    }
                    assert_eq!(
                        actual.get(field),
                        Some(&expected_value),
                        "{} field {field}",
                        row["name"].as_str().unwrap()
                    );
                }
            }
            let actual_progress: Vec<serde_json::Value> = events
                .0
                .lock()
                .unwrap()
                .iter()
                .filter(|(name, _)| name == "workshop_visual_check_progress")
                .map(|(_, payload)| {
                    let mut event: serde_json::Value = serde_json::from_str(payload).unwrap();
                    event.as_object_mut().unwrap().remove("requestId");
                    if event.get("item").is_none() {
                        event["item"] = serde_json::Value::Null;
                    }
                    event
                })
                .collect();
            let mut expected_progress: Vec<serde_json::Value> =
                row["expect"]["progress"].as_array().unwrap().to_vec();
            for event in &mut expected_progress {
                if let Some(fraction) = event["fraction"]
                    .as_str()
                    .and_then(|value| value.parse::<f64>().ok())
                {
                    event["fraction"] = serde_json::json!(fraction);
                }
            }
            assert_eq!(
                actual_progress,
                expected_progress,
                "{} progress",
                row["name"].as_str().unwrap()
            );
            let _ = fs::remove_dir_all(&root);
        }
    }

    #[test]
    fn visual_check_report_names_match_all_fixture_rows() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../../test/fixtures/workshopOptimizer/visualCheckCases.json"
        ))
        .unwrap();
        for row in fixture["reportNames"].as_array().unwrap() {
            let input = row["input"].as_str().unwrap();
            let expected = row["name"].as_str().unwrap();
            let name = input.rsplit(['\\', '/']).next().unwrap_or(input);
            assert_eq!(report_file_name(name, input), expected, "{input}");
        }
    }

    #[test]
    fn visual_check_request_text_matches_all_fixture_rows() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../../test/fixtures/workshopOptimizer/visualCheckCases.json"
        ))
        .unwrap();
        for row in fixture["requests"].as_array().unwrap() {
            let input = &row["input"];
            let str_units = |value: &str| value.encode_utf16().collect::<Vec<_>>();
            let args = WorkshopVisualCheckRunArgs {
                host_exe_units: str_units("C:\\host\\WH3AssetHost.exe"),
                data_folder_units: str_units("K:\\game\\data"),
                schema_path_units: input
                    .get("schema")
                    .and_then(serde_json::Value::as_str)
                    .map(str_units),
                user_data_units: str_units("K:\\ud"),
                reports_dir_units: str_units("K:\\ud\\reports"),
                vanilla_file_index_path_units: Some(str_units("K:\\ud\\vanilla.bin")),
                temp_dir_units: str_units("K:\\ud\\tmp"),
                host_cache_dir_units: str_units("K:\\ud\\host-cache"),
                game: "warhammer3".into(),
                vanilla_pack_names: Vec::new(),
                wvfc_generation: 1,
                mod_name: "x.pack".into(),
                mod_path_units: str_units("C:\\ws\\x.pack"),
                dependency_pack_paths_units: input
                    .get("deps")
                    .and_then(serde_json::Value::as_array)
                    .map(|paths| {
                        paths
                            .iter()
                            .filter_map(serde_json::Value::as_str)
                            .map(str_units)
                            .collect()
                    })
                    .unwrap_or_default(),
                parent_pid: None,
            };
            let request = check_request(
                &args,
                Path::new("K:\\ud\\reports\\x.check.txt"),
                Path::new("K:\\ud\\host-cache"),
            )
            .unwrap();
            assert_eq!(
                request.to_json_string(),
                row["requestText"].as_str().unwrap()
            );
        }
    }

    #[test]
    fn request_cases_check_text_matches_all_rows() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../../test/fixtures/workshopOptimizer/requestCases.json"
        ))
        .unwrap();
        for row in fixture["check"].as_array().unwrap() {
            let input = &row["input"];
            let args = WorkshopVisualCheckRunArgs {
                host_exe_units: units("C:\\host\\WH3AssetHost.exe"),
                data_folder_units: units("K:\\game\\data"),
                schema_path_units: input
                    .get("schema")
                    .and_then(serde_json::Value::as_str)
                    .map(units),
                user_data_units: units("K:\\ud"),
                vanilla_file_index_path_units: Some(units("K:\\ud\\vanilla.bin")),
                reports_dir_units: units("K:\\ud\\reports"),
                temp_dir_units: units("K:\\ud\\tmp"),
                host_cache_dir_units: units("K:\\ud\\host-cache"),
                game: "warhammer3".into(),
                vanilla_pack_names: Vec::new(),
                wvfc_generation: 1,
                mod_name: "x.pack".into(),
                mod_path_units: units("C:\\ws\\x.pack"),
                dependency_pack_paths_units: input
                    .get("deps")
                    .and_then(serde_json::Value::as_array)
                    .map(|paths| {
                        paths
                            .iter()
                            .filter_map(serde_json::Value::as_str)
                            .map(units)
                            .collect()
                    })
                    .unwrap_or_default(),
                parent_pid: None,
            };
            let request = check_request(
                &args,
                Path::new("K:\\ud\\reports\\x.check.txt"),
                Path::new("K:\\ud\\host-cache"),
            )
            .unwrap();
            assert_eq!(
                request.to_json_string(),
                row["requestText"].as_str().unwrap()
            );
        }
    }
}
