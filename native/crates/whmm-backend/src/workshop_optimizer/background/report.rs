use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use whmm_core::json::{Json, JsonObject};

use super::selection::SelectionMod;
#[cfg(any(test, feature = "test-harness"))]
use crate::collect_commands;
#[cfg(any(test, feature = "test-harness"))]
use crate::registry::Command;
use crate::workshop_optimizer::optimizer::{OptimizerModRecord, OptimizerSummary};

#[cfg(any(test, feature = "test-harness"))]
pub(crate) fn commands() -> Vec<Command> {
    collect_commands![workshop_optimizer_launch_report]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum ReportOutcomeStatus {
    Optimized,
    Restored,
    Skipped,
    Failed,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ReportOutcome {
    pub name: String,
    pub status: ReportOutcomeStatus,
    pub message: Option<String>,
    pub summary: Option<OptimizerSummary>,
    pub placement: Option<String>,
    pub placement_reason: Option<String>,
}

pub struct ReportInput<'a> {
    pub game: &'a str,
    pub mods: &'a [SelectionMod],
    pub data_pack_names: &'a HashSet<String>,
    pub staged_directories: &'a HashSet<String>,
    pub records: &'a [OptimizerModRecord],
    pub outcomes: &'a [ReportOutcome],
    pub user_skipped: bool,
}

impl ReportInput<'_> {
    pub(super) fn is_in_data(&self, item: &SelectionMod) -> bool {
        item.source_kind == "data"
            || item.is_in_modding
            || self.data_pack_names.contains(&item.name.to_lowercase())
    }

    pub(super) fn is_staged(&self, item: &SelectionMod) -> bool {
        item.source_kind == "workshop"
            || self
                .staged_directories
                .contains(&crate::file_identity::node_resolve(&item.mod_directory).to_lowercase())
    }

    pub(super) fn record_for(&self, item: &SelectionMod) -> Option<&OptimizerModRecord> {
        let path = item.path.replace('/', "\\").to_lowercase();
        self.records
            .iter()
            .rev()
            .find(|record| record.path.replace('/', "\\").to_lowercase() == path)
    }

    pub(super) fn outcome_for(&self, item: &SelectionMod) -> Option<&ReportOutcome> {
        let name = item.name.to_lowercase();
        self.outcomes
            .iter()
            .find(|outcome| outcome.name.to_lowercase() == name)
    }
}

fn string(object: &mut JsonObject, key: &str, value: &str) {
    object.insert(key, Json::Str(value.to_owned()));
}

fn skip(object: &mut JsonObject, reason: &str) {
    string(object, "status", "skipped");
    string(object, "skipReason", reason);
}

fn write_mod(input: &ReportInput<'_>, item: &SelectionMod) -> Json {
    let mut entry = JsonObject::new();
    let name = item
        .human_name
        .as_deref()
        .filter(|name| !name.is_empty())
        .unwrap_or(&item.name);
    string(&mut entry, "name", name);
    string(&mut entry, "packName", &item.name);
    if input.is_in_data(item) {
        skip(&mut entry, "dataFolder");
    } else if !input.is_staged(item) {
        skip(&mut entry, "notStaged");
    } else {
        match input.outcome_for(item) {
            Some(outcome) if outcome.status == ReportOutcomeStatus::Failed => {
                string(&mut entry, "status", "failed");
                if let Some(message) = &outcome.message {
                    string(&mut entry, "failureMessage", message);
                }
            }
            Some(outcome)
                if matches!(
                    outcome.status,
                    ReportOutcomeStatus::Optimized | ReportOutcomeStatus::Restored
                ) =>
            {
                let already_optimal = outcome.summary.as_ref().is_some_and(|summary| {
                    !(summary.output_bytes < summary.source_bytes
                        || summary.draw_calls_eliminated > 0.0
                        || summary.merged_models_generated > 0.0
                        || summary.texture_bytes_saved > 0.0)
                });
                string(
                    &mut entry,
                    "status",
                    if already_optimal {
                        "alreadyOptimal"
                    } else {
                        "optimized"
                    },
                );
                entry.insert(
                    "reused",
                    Json::Bool(outcome.status == ReportOutcomeStatus::Restored),
                );
                if let Some(summary) = &outcome.summary {
                    entry.insert("sourceBytes", Json::Num(summary.source_bytes));
                    entry.insert("outputBytes", Json::Num(summary.output_bytes));
                    entry.insert("textureBytesSaved", Json::Num(summary.texture_bytes_saved));
                    entry.insert(
                        "drawCallsEliminated",
                        Json::Num(summary.draw_calls_eliminated),
                    );
                    entry.insert(
                        "mergedModelsGenerated",
                        Json::Num(summary.merged_models_generated),
                    );
                }
            }
            outcome => {
                let record = input.record_for(item);
                let reason = match record.and_then(|record| record.skip_reason.as_deref()) {
                    Some("host-unavailable") => "hostUnavailable",
                    Some("cached-failure") => "previouslyFailed",
                    Some("user-skipped") => "userSkipped",
                    Some("no-visual-assets") => "noVisualAssets",
                    _ if outcome.is_some() || input.user_skipped => "userSkipped",
                    _ => "noVisualAssets",
                };
                skip(&mut entry, reason);
                if let Some(marker) = record
                    .and_then(|record| record.failure_marker.as_ref())
                    .filter(|_| reason == "previouslyFailed")
                {
                    string(&mut entry, "failureMessage", &marker.message);
                }
            }
        }
    }
    Json::Obj(entry)
}

pub fn now_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as f64
}

pub fn build_report_json(input: &ReportInput<'_>, now_ms: f64) -> String {
    let mut report = JsonObject::new();
    report.insert("version", Json::Num(1.0));
    report.insert("createdAt", Json::Num(now_ms));
    string(&mut report, "game", input.game);
    report.insert(
        "mods",
        Json::Arr(
            input
                .mods
                .iter()
                .map(|item| write_mod(input, item))
                .collect(),
        ),
    );
    Json::Obj(report).to_json_string()
}

#[derive(Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LaunchReportArgs {
    pub game: String,
    pub user_data_dir: String,
    pub mods: Vec<SelectionMod>,
    pub data_pack_names: HashSet<String>,
    pub staged_directories: HashSet<String>,
    pub records: Vec<OptimizerModRecord>,
    pub outcomes: Vec<ReportOutcome>,
    pub user_skipped: bool,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RunReportEvent {
    pub report_json: String,
}

impl crate::events::BackendEvent for RunReportEvent {
    const NAME: &'static str = "workshop_optimizer_run_report";
}

#[derive(Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LaunchReportResult {
    pub log_lines: Vec<String>,
    pub report_json: String,
}

#[specta::specta]
pub async fn workshop_optimizer_launch_report(
    ctx: crate::backend::CommandContext,
    args: LaunchReportArgs,
) -> Result<LaunchReportResult, crate::error::CommandError> {
    let input = ReportInput {
        game: &args.game,
        mods: &args.mods,
        data_pack_names: &args.data_pack_names,
        staged_directories: &args.staged_directories,
        records: &args.records,
        outcomes: &args.outcomes,
        user_skipped: args.user_skipped,
    };
    let log_lines = super::log_format::build_launch_log(&input);
    let report_json = build_report_json(&input, now_ms());
    for line in &log_lines {
        ctx.emit(&super::log_format::OptimizerLog::info(line));
    }
    ctx.emit(&RunReportEvent {
        report_json: report_json.clone(),
    });
    if let Err(error) =
        super::store::save(std::path::Path::new(&args.user_data_dir), &report_json).await
    {
        ctx.emit(&super::log_format::OptimizerLog::warning(
            "Could not save the optimizer results report:",
            error.to_string(),
        ));
    }
    Ok(LaunchReportResult {
        log_lines,
        report_json,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use super::*;
    use crate::workshop_optimizer::optimizer::OptimizerFailureMarker;

    const GOLDEN: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../test/fixtures/s23OptimizerReportGolden.json"
    ));

    #[test]
    fn report_bytes_and_launch_logs_match_typescript() {
        let workshop = |name: &str, place: usize| SelectionMod {
            name: name.into(),
            path: format!("K:\\ws\\{place}\\{name}"),
            mod_directory: format!("K:\\ws\\{place}"),
            source_kind: "workshop".into(),
            human_name: None,
            is_in_modding: false,
            is_in_data: false,
            workshop_id: None,
            req_mod_id_to_name: None,
            dependency_packs: None,
        };
        let custom = |name: &str, directory: &str| SelectionMod {
            path: format!("{directory}\\{name}"),
            mod_directory: directory.into(),
            source_kind: "custom".into(),
            ..workshop(name, 0)
        };
        let mods = [
            SelectionMod {
                source_kind: "data".into(),
                ..custom("data.pack", r"K:\g\data")
            },
            SelectionMod {
                is_in_modding: true,
                ..custom("modding.pack", r"K:\g\data\modding")
            },
            workshop("Shadowed.pack", 1),
            SelectionMod {
                human_name: Some("Optimized é \"Mod\"".into()),
                ..workshop("Opt.pack", 2)
            },
            SelectionMod {
                human_name: Some(String::new()),
                ..workshop("Restored.pack", 3)
            },
            workshop("Optimal.pack", 4),
            workshop("NoSummary.pack", 5),
            workshop("Failed.pack", 6),
            workshop("FailedNoMsg.pack", 7),
            custom("Custom.pack", r"K:\custom\a"),
            custom("NotStaged.pack", r"K:\custom\b"),
            workshop("HostUnavail.pack", 8),
            workshop("PrevFailed.pack", 9),
            workshop("PrevFailedNoMarker.pack", 10),
            workshop("UserSkip.pack", 11),
            workshop("NoVisual.pack", 12),
            workshop("SkippedOutcome.pack", 13),
            workshop("NoRecord.pack", 14),
        ];
        let records = [
            ("HostUnavail.pack", 8, "host-unavailable", None),
            (
                "PrevFailed.pack",
                9,
                "cached-failure",
                Some(OptimizerFailureMarker {
                    message: "bad vmd".into(),
                    created_at: 1700000000000.0,
                }),
            ),
            ("PrevFailedNoMarker.pack", 10, "cached-failure", None),
            ("UserSkip.pack", 11, "user-skipped", None),
            ("NoVisual.pack", 12, "no-visual-assets", None),
        ]
        .into_iter()
        .map(|(name, place, reason, failure_marker)| {
            serde_json::from_value::<OptimizerModRecord>(json!({
                "path": workshop(name, place).path, "skipReason": reason,
                "failureMarker": failure_marker, "relevantConsumers": [],
            }))
            .unwrap()
        })
        .collect::<Vec<_>>();
        let mut outcomes: Vec<ReportOutcome> = serde_json::from_value(json!([
            {"name":"opt.pack","status":"optimized","summary":{
                "sourceBytes":5000000000u64,"outputBytes":1234567,"textureBytesSaved":100.5,
                "drawCallsEliminated":12.4,"mergedModelsGenerated":3
            }},
            {"name":"Restored.pack","status":"restored","summary":{
                "sourceBytes":1000,"outputBytes":400,"textureBytesSaved":0,
                "drawCallsEliminated":1e-7,"mergedModelsGenerated":0
            }},
            {"name":"Optimal.pack","status":"restored","summary":{
                "sourceBytes":1000,"outputBytes":1000,"textureBytesSaved":0,
                "drawCallsEliminated":0,"mergedModelsGenerated":0
            }},
            {"name":"NoSummary.pack","status":"optimized"},
            {"name":"Failed.pack","status":"failed","message":"host exited with \"code\" 1\n\tstack \u{2028} 😀 \u{0001}"},
            {"name":"FailedNoMsg.pack","status":"failed"},
            {"name":"SkippedOutcome.pack","status":"skipped"}
        ])).unwrap();
        for outcome in &mut outcomes {
            outcome.placement = Some("hard link".into());
        }
        let input = ReportInput {
            game: "wh3",
            mods: &mods,
            data_pack_names: &HashSet::from(["shadowed.pack".to_owned()]),
            staged_directories: &HashSet::from([crate::file_identity::node_resolve(
                r"K:\custom\a",
            )
            .to_lowercase()]),
            records: &records,
            outcomes: &outcomes,
            user_skipped: false,
        };
        let golden: Value = serde_json::from_str(GOLDEN).unwrap();
        assert_eq!(
            build_report_json(&input, 1765000000123.0),
            golden["reportBytes"].as_str().unwrap(),
        );
        assert_eq!(
            json!(super::super::log_format::build_launch_log(&input)),
            golden["launchLog"]
        );
    }
}
