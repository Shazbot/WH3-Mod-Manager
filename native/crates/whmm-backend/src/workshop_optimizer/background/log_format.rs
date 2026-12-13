use serde::Serialize;
use whmm_core::js::{number_to_string, to_fixed};

use super::report::{ReportInput, ReportOutcome, ReportOutcomeStatus};
use crate::events::BackendEvent;
use crate::workshop_optimizer::optimizer::OptimizerModRecord;

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OptimizerLog {
    pub level: &'static str,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl BackendEvent for OptimizerLog {
    const NAME: &'static str = "workshop_optimizer_log";
}

impl OptimizerLog {
    pub fn info(message: impl Into<String>) -> Self {
        Self {
            level: "info",
            message: message.into(),
            detail: None,
        }
    }

    pub fn warning(message: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            level: "warn",
            message: message.into(),
            detail: Some(detail.into()),
        }
    }
}

pub struct LogInput<'a> {
    pub pack: &'a str,
    pub source: &'a str,
    pub outcome: Option<&'a ReportOutcome>,
    pub record: Option<&'a OptimizerModRecord>,
    pub skip_reason: Option<&'a str>,
    pub staged_with_folder: bool,
}

pub fn source_label(source_kind: &str) -> &'static str {
    match source_kind {
        "custom" => "custom folder",
        "data" => "data",
        _ => "workshop",
    }
}

fn utc_date(milliseconds: f64) -> String {
    // Convert days relative to the Unix epoch to the proleptic Gregorian date.
    let days = (milliseconds.trunc() / 86_400_000.0).floor() as i64;
    let shifted = days + 719468;
    let era = shifted.div_euclid(146097);
    let day_of_era = shifted.rem_euclid(146097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36524 - day_of_era / 146096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = month_index + if month_index < 10 { 3 } else { -9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    let iso_year = if (0..=9999).contains(&year) {
        format!("{year:04}")
    } else {
        format!("{year:+07}")
    };
    format!("{iso_year}-{month:02}-{day:02}")[..10].to_owned()
}

fn rounded_seconds(value: f64) -> String {
    let floor = value.floor();
    // Math.round chooses the higher integer on a tie, even for negative numbers.
    number_to_string(if value - floor >= 0.5 {
        floor + 1.0
    } else {
        floor
    })
}

pub fn format_log_line(input: LogInput<'_>) -> String {
    let record = input.record;
    let skip_reason = input
        .skip_reason
        .or_else(|| record.and_then(|record| record.skip_reason.as_deref()));
    let exit_code = record.and_then(|record| record.exit_code.flatten());
    let placement = match input
        .outcome
        .and_then(|outcome| outcome.placement.as_deref())
    {
        Some("copy") => match input
            .outcome
            .and_then(|outcome| outcome.placement_reason.as_deref())
            .filter(|reason| !reason.is_empty())
        {
            Some(reason) => format!(" (copied, linking failed: {reason})"),
            None => " (copied)".to_owned(),
        },
        Some("hard link") => " (hard link)".to_owned(),
        _ => String::new(),
    };
    let outcome = match input.outcome.map(|outcome| outcome.status) {
        Some(ReportOutcomeStatus::Optimized) => format!(
            "optimized in {} s{placement}",
            rounded_seconds(record.and_then(|record| record.seconds).unwrap_or_default()),
        ),
        Some(ReportOutcomeStatus::Restored) => {
            let joined = if record.and_then(|record| record.joined_background) == Some(true) {
                " (made by the background job)"
            } else {
                ""
            };
            format!("restored from cache{joined}{placement}")
        }
        Some(ReportOutcomeStatus::Failed) => {
            let message = input
                .outcome
                .and_then(|outcome| outcome.message.as_deref())
                .unwrap_or("unknown error");
            let mut line = format!("failed: {message}");
            if let Some(code) = exit_code {
                line.push_str(&format!(" (exit code {code})"));
            }
            if let Some(path) = record
                .and_then(|record| record.host_log_path.as_deref())
                .filter(|path| !path.is_empty())
            {
                line.push_str(&format!(" (host log: {path})"));
            }
            line.push_str(" -> fell back to plain copy");
            line
        }
        Some(ReportOutcomeStatus::Skipped) if skip_reason.is_none_or(str::is_empty) => {
            "skipped: user chose Launch without optimizing -> plain copy".to_owned()
        }
        _ => match skip_reason {
            Some("data-folder") => "skipped: data folder".to_owned(),
            Some("host-unavailable") => "skipped: host unavailable -> plain copy".to_owned(),
            Some("user-skipped") => {
                "skipped: user chose Launch without optimizing -> plain copy".to_owned()
            }
            Some("cached-failure") => {
                let previous = record
                    .and_then(|record| record.failure_marker.as_ref())
                    .map(|marker| format!(" ({}: {})", utc_date(marker.created_at), marker.message))
                    .unwrap_or_default();
                format!("skipped: failed before for this input{previous} -> plain copy")
            }
            Some("not-staged") => "skipped: not staged -> loaded from its own folder".to_owned(),
            _ => format!(
                "skipped: no .variantmeshdefinition/.wsmodel{}",
                if input.staged_with_folder {
                    " (copied with its folder)"
                } else {
                    ""
                },
            ),
        },
    };

    let mut line = format!("Optimizer: {} ({}) -> {outcome}", input.pack, input.source);
    if let Some(record) = record {
        if let Some(key) = record.key_kind.as_deref().filter(|key| !key.is_empty()) {
            line.push_str(&format!(" | key: {key}"));
        }
        if let Some(seconds) = record.probe_seconds {
            line.push_str(&format!(" | probe {} s", to_fixed(seconds, 1)));
            if let Some(size) = record.probe_batch_size.filter(|size| *size > 1) {
                line.push_str(&format!(" (batch of {size})"));
            }
            line.push_str(", relevant consumers: ");
            if record.relevant_consumers.is_empty() {
                line.push_str("none");
            } else {
                line.push_str(&record.relevant_consumers.join(", "));
            }
        }
        if let Some(error) = record
            .probe_error
            .as_deref()
            .filter(|error| !error.is_empty())
        {
            line.push_str(&format!(" | probe failed: {error}"));
        }
        if let Some(code) = exit_code.filter(|_| {
            input
                .outcome
                .is_some_and(|outcome| outcome.status == ReportOutcomeStatus::Optimized)
        }) {
            line.push_str(&format!(" | host exit code {code}"));
        }
    }
    line
}

pub fn build_launch_log(input: &ReportInput<'_>) -> Vec<String> {
    input
        .mods
        .iter()
        .map(|item| {
            let record = input.record_for(item);
            let mut outcome = None;
            let mut staged_with_folder = false;
            let skip_reason = if input.is_in_data(item) {
                Some("data-folder")
            } else if !input.is_staged(item) {
                Some("not-staged")
            } else {
                outcome = input.outcome_for(item);
                staged_with_folder = item.source_kind == "custom";
                (outcome.is_none()
                    && record
                        .and_then(|r| r.skip_reason.as_deref())
                        .is_none_or(str::is_empty)
                    && input.user_skipped)
                    .then_some("user-skipped")
            };
            format_log_line(LogInput {
                pack: &item.name,
                source: source_label(&item.source_kind),
                outcome,
                record,
                skip_reason,
                staged_with_folder,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use super::*;
    use crate::workshop_optimizer::cache::{
        format_housekeeping_line, HousekeepingReason, HousekeepingResult, RemovedCount,
    };

    fn golden() -> Value {
        serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../test/fixtures/s23OptimizerReportGolden.json"
        )))
        .unwrap()
    }

    fn line(outcome: Value, mut record: Value, source: &str, staged: bool) -> String {
        let outcome = serde_json::from_value::<Option<ReportOutcome>>(outcome).unwrap();
        record["path"] = json!("a.pack");
        if record.get("relevantConsumers").is_none() {
            record["relevantConsumers"] = json!([]);
        }
        let record = serde_json::from_value::<OptimizerModRecord>(record).unwrap();
        format_log_line(LogInput {
            pack: "a.pack",
            source,
            outcome: outcome.as_ref(),
            record: Some(&record),
            skip_reason: None,
            staged_with_folder: staged,
        })
    }

    #[test]
    fn log_lines_match_the_typescript_fixture() {
        let fixture = golden();
        let logs = &fixture["logLines"];
        for (case, outcome, record, source, staged) in [
            (
                "optimized",
                json!({"status":"optimized"}),
                json!({"seconds":12.5,"keyKind":"narrow (probed)","probeSeconds":1.25,"probeBatchSize":3,"relevantConsumers":["x.pack","y.pack"],"exitCode":0}),
                "workshop",
                false,
            ),
            (
                "optimizedPlaced",
                json!({"status":"optimized","placement":"copy","placementReason":"EXDEV"}),
                json!({"seconds":3}),
                "custom folder",
                false,
            ),
            (
                "optimizedHardLink",
                json!({"status":"optimized","placement":"hard link"}),
                json!({"seconds":3}),
                "workshop",
                false,
            ),
            (
                "restoredJoined",
                json!({"status":"restored"}),
                json!({"joinedBackground":true,"keyKind":"narrow (alias hit)"}),
                "workshop",
                false,
            ),
            (
                "restoredPlain",
                json!({"status":"restored"}),
                json!({}),
                "workshop",
                false,
            ),
            (
                "failed",
                json!({"status":"failed","message":"boom"}),
                json!({"exitCode":1,"hostLogPath":r"C:\l.log"}),
                "workshop",
                false,
            ),
            (
                "failedNoMsg",
                json!({"status":"failed"}),
                json!({}),
                "workshop",
                false,
            ),
            (
                "failedExitNull",
                json!({"status":"failed","message":"m"}),
                json!({"exitCode":null}),
                "workshop",
                false,
            ),
            (
                "skippedNoReason",
                json!({"status":"skipped"}),
                json!({}),
                "workshop",
                false,
            ),
            (
                "skipFolder",
                Value::Null,
                json!({"skipReason":"no-visual-assets"}),
                "custom folder",
                true,
            ),
            (
                "cachedFailureNoMarker",
                Value::Null,
                json!({"skipReason":"cached-failure"}),
                "workshop",
                false,
            ),
            (
                "probeBatch1",
                json!({"status":"restored"}),
                json!({"probeSeconds":1,"probeBatchSize":1}),
                "workshop",
                false,
            ),
            (
                "probeErr",
                json!({"status":"restored"}),
                json!({"probeError":"timeout"}),
                "workshop",
                false,
            ),
            (
                "hostExitOnOptimized",
                json!({"status":"optimized"}),
                json!({"seconds":1,"exitCode":0}),
                "workshop",
                false,
            ),
            (
                "hostExitNonZeroOptimized",
                json!({"status":"optimized"}),
                json!({"seconds":1,"exitCode":3}),
                "workshop",
                false,
            ),
            (
                "dateEdge",
                Value::Null,
                json!({"skipReason":"cached-failure","failureMarker":{"message":"m","createdAt":0}}),
                "workshop",
                false,
            ),
        ] {
            let outcome = outcome.as_object().map_or(Value::Null, |fields| {
                let mut fields = fields.clone();
                fields.insert("name".into(), json!("a.pack"));
                Value::Object(fields)
            });
            assert_eq!(
                line(outcome, record, source, staged),
                logs[case].as_str().unwrap(),
                "{case}"
            );
        }

        for (index, seconds) in [Some(0.5), Some(1.5), Some(2.5), Some(12.4999), None]
            .into_iter()
            .enumerate()
        {
            assert_eq!(
                line(
                    json!({"name":"a.pack","status":"optimized"}),
                    json!({"seconds":seconds}),
                    "workshop",
                    false
                ),
                logs["optimizedRounding"][index].as_str().unwrap(),
            );
        }
        for (index, seconds) in [0.0, 0.04, 0.05, 1.005, 2.5, 123.456]
            .into_iter()
            .enumerate()
        {
            assert_eq!(
                line(
                    json!({"name":"a.pack","status":"restored"}),
                    json!({"probeSeconds":seconds,"probeBatchSize":1}),
                    "workshop",
                    false
                ),
                logs["probeLine"][index].as_str().unwrap(),
            );
        }
        for (reason, expected) in logs["skipReasons"].as_object().unwrap() {
            let record = json!({
                "skipReason": reason,
                "failureMarker": (reason == "cached-failure").then(|| json!({"message":"bad","createdAt":1700000000000u64})),
            });
            assert_eq!(
                line(Value::Null, record, "workshop", false),
                expected.as_str().unwrap()
            );
        }
    }

    #[test]
    fn housekeeping_lines_match_the_typescript_fixture_for_native_reasons() {
        use HousekeepingReason::{Expired, MissingSource, OrphanFiles, OverBudget};

        let mib = 1024.0_f64.powi(2);
        let gib = 1024.0_f64.powi(3);
        let cases: &[(&[(HousekeepingReason, f64, f64)], f64)] = &[
            (
                &[
                    (MissingSource, 2.0, 1536.0),
                    (OverBudget, 1.0, 3.0 * gib),
                    (OrphanFiles, 4.0, 2.0 * mib),
                ],
                2.0,
            ),
            (&[], 5.0),
            (&[(Expired, 1.0, 100.0)], 0.0),
            (
                &[(Expired, 1.0, 1536.0), (OrphanFiles, 1.0, 1.5 * mib)],
                0.0,
            ),
            (&[(Expired, 1.0, 1.25 * gib)], 0.0),
            (&[(Expired, 1.0, 2.5 * mib)], 0.0),
            (&[(Expired, 1.0, 1.05 * gib)], 0.0),
            (&[(Expired, 1.0, 0.0)], 0.0),
        ];
        let fixture = golden();
        for (index, (removed, skipped)) in cases.iter().enumerate() {
            let mut result = HousekeepingResult {
                skipped: *skipped,
                ..Default::default()
            };
            for &(reason, count, bytes) in *removed {
                result.removed[reason as usize] = RemovedCount { count, bytes };
            }
            assert_eq!(
                format_housekeeping_line(&result)
                    .as_deref()
                    .unwrap_or("undefined"),
                fixture["housekeepingLines"][index].as_str().unwrap(),
            );
        }
    }
}
