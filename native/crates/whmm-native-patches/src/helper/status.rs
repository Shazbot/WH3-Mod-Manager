//! `readStatus`, `writeSignal` and `writeDecision` of `launch.ts`: the files the manager and the helper exchange.
use std::path::Path;

use whmm_core::json::Json;

use super::files::create_new_file;

/// A `status.json` of this run (`protocol === 1` and the run id match). The parsed object is kept as read.
#[derive(Debug, Clone, PartialEq)]
pub struct HelperStatus {
    pub raw: Json,
}

impl HelperStatus {
    pub fn state(&self) -> Option<&str> {
        self.raw.get("state").and_then(Json::as_str)
    }

    /// The `message`, when it is a non-empty string (`current.message || fallback`).
    pub fn message(&self) -> Option<&str> {
        self.raw.get("message").and_then(Json::as_str).filter(|message| !message.is_empty())
    }

    /// `terminationConfirmed !== false`.
    pub fn termination_confirmed(&self) -> bool {
        !matches!(self.raw.get("terminationConfirmed"), Some(Json::Bool(false)))
    }

    /// `retryable`, when it is a boolean.
    pub fn retryable(&self) -> Option<bool> {
        match self.raw.get("retryable") {
            Some(Json::Bool(value)) => Some(*value),
            _ => None,
        }
    }

    /// The log line of the optional `timings` object; `None` when the helper sent none (an older helper). A stage the
    /// attempt did not finish is left out.
    pub fn timings_line(&self) -> Option<String> {
        let timings = self.raw.get("timings")?;
        let stages: Vec<String> = [("startupMs", "startup"), ("scanMs", "signature scan"), ("patchMs", "patching")]
            .into_iter()
            .filter_map(|(key, name)| match timings.get(key) {
                Some(Json::Num(ms)) if ms.is_finite() && *ms >= 0.0 => Some(format!("{name} {ms:.0} ms")),
                _ => None,
            })
            .collect();
        (!stages.is_empty()).then(|| format!("Native patch timings: {}.", stages.join(", ")))
    }

    /// `failedPackageMessages`: each failed package's own message, as (id, message).
    pub fn failed_package_messages(&self) -> Vec<(String, String)> {
        let Some(Json::Obj(messages)) = self.raw.get("failedPackageMessages") else { return Vec::new() };
        messages.iter().filter_map(|(id, message)| Some((id.to_string(), message.as_str()?.to_string()))).collect()
    }

    /// `failedPackageIds` when it is an array; an entry that is not a string can match no package id.
    pub fn failed_package_ids(&self) -> Option<Vec<String>> {
        let items = self.raw.get("failedPackageIds")?.as_arr()?;
        Some(items.iter().map(|item| item.as_str().map_or_else(|| "\u{0}not-a-string".to_string(), str::to_string)).collect())
    }
}

/// `readStatus`: undefined for a missing or unreadable file, a status of another run or another protocol.
pub fn read_status(path: &Path, run_id: &str) -> Option<HelperStatus> {
    let text = std::fs::read(path).ok()?;
    let text = String::from_utf8_lossy(&text);
    let raw = Json::parse(&text).ok()?;
    if !matches!(raw.get("protocol"), Some(Json::Num(one)) if *one == 1.0) || raw.get("runId").and_then(Json::as_str) != Some(run_id) {
        return None;
    }
    Some(HelperStatus { raw })
}

/// `writeSignal`: `<runId>\n`, create-new; a signal that already exists is accepted.
pub fn write_signal(path: &Path, run_id: &str) -> Result<(), String> {
    match create_new_file(path, format!("{run_id}\n").as_bytes()) {
        Ok(()) => Ok(()),
        Err(_) if path.exists() => Ok(()),
        Err(error) => Err(error),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Release,
    Cancel,
}

impl Decision {
    fn name(self) -> &'static str {
        match self {
            Decision::Release => "release",
            Decision::Cancel => "cancel",
        }
    }
}

/// `writeDecision`: create-new, so the first writer wins. Returns the decision that stands: this one, or the existing
/// file's (`None` when the existing file is not a decision of this run).
pub fn write_decision(path: &Path, run_id: &str, decision: Decision) -> Result<Option<Decision>, String> {
    let body = format!("{{\"protocol\":1,\"runId\":{},\"decision\":\"{}\"}}", Json::Str(run_id.to_string()).to_json_string(), decision.name());
    match create_new_file(path, body.as_bytes()) {
        Ok(()) => return Ok(Some(decision)),
        Err(_) if path.exists() => {}
        Err(error) => return Err(error),
    }
    let Ok(bytes) = std::fs::read(path) else { return Ok(None) };
    let Ok(existing) = Json::parse(&String::from_utf8_lossy(&bytes)) else { return Ok(None) };
    if !matches!(existing.get("protocol"), Some(Json::Num(one)) if *one == 1.0) || existing.get("runId").and_then(Json::as_str) != Some(run_id) {
        return Ok(None);
    }
    Ok(match existing.get("decision").and_then(Json::as_str) {
        Some("release") => Some(Decision::Release),
        Some("cancel") => Some(Decision::Cancel),
        _ => None,
    })
}
