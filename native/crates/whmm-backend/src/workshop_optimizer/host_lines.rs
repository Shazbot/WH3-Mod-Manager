//! The WH3AssetHost stdout protocol of the Workshop optimizer (S20-1a), ported from `hostRunner.ts`: the version
//! line, the JSON lines (`progress`, `result`, `probe`, `check`, `error`), the progress tracker, the collector that
//! turns lines plus the exit into an outcome, and the host options and argv.
//!
//! `regex` is not a dependency of whmm-backend, so the one regular expression that matters (the `HOST_TOO_OLD`
//! classification, `/unknown|usage|invalid ?arguments|--pack/i`) is hand-coded as an ASCII case-insensitive
//! alternation; a JS `i` regex without the `u` flag folds only ASCII letters for these literals, so it is equal.
//!
//! The parsing is as tolerant as the TypeScript: `result`, `probe` and `error` lines are kept as raw [`Json`] with no
//! validation, `check` lines are normalized (missing arrays and counts become empty, unknown severities become
//! `info`), and every JS coercion (`String(x)`, `Number(x) || 0`) is reproduced.
//!
//! D-FAILMARK (the only deliberate change): [`failure_marker_message`] writes a failure marker only when the host
//! itself reported an error line. A killed host, a signal, or an exit with neither a result nor an error line leaves
//! no marker, so the next run retries.

use std::collections::HashMap;
use std::panic::{catch_unwind, AssertUnwindSafe};

use serde::Deserialize;
use whmm_core::js::number_to_string;
use whmm_core::json::{Json, JsonObject};

use super::js_trim;
use super::key::OptionValue;

/// Bumped when the option set or the meaning of an optimized result changes.
pub(crate) const WORKSHOP_OPTIMIZER_PROFILE_ID: &str = "wh3-visual-v1";
/// The tail of the host's stderr that is kept (characters).
pub(crate) const MAX_STDERR_CHARS: usize = 16 * 1024;

// ---------------------------------------------------------------------------------------------------------------
// Options and argv

/// The optimizer options a Workshop launch uses: the measured set, atlasing off, in the host's order.
pub(crate) const WORKSHOP_OPTIMIZER_HOST_OPTIONS: [(&str, bool); 14] = [
    ("mergeCompatibleMeshes", true),
    ("shareAtlasesAcrossVmds", true),
    ("optimizeGeometry", true),
    ("lodAwareAtlasPlanning", true),
    ("crossRigidMerges", true),
    ("buildAtlases", false),
    ("downscaleTextures", true),
    ("sharedTextureRepack", true),
    ("compactTextures", true),
    ("dropUnreadAlpha", true),
    ("remakeEditorLods", true),
    ("pruneDeadFiles", true),
    ("switchOpaqueAlphaShaders", true),
    ("compressRigidModels", true),
];

/// `WorkshopOptimizerOptions` (the saved optimizer options, `options.ts`).
#[derive(Clone, Debug, PartialEq, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorkshopOptimizerOptions {
    pub merge_compatible_meshes: bool,
    pub share_atlases_across_vmds: bool,
    pub optimize_geometry: bool,
    pub atlas_all_vmds: bool,
    pub score_all_game_units: bool,
    pub lod_aware_atlas_planning: bool,
    pub cross_rigid_only: bool,
    pub cross_rigid_merges: bool,
    pub build_atlases: bool,
    pub downscale_textures: bool,
    pub shared_texture_repack: bool,
    pub compact_textures: bool,
    pub drop_unread_alpha: bool,
    pub remake_editor_lods: bool,
    pub prune_dead_files: bool,
    pub switch_opaque_alpha_shaders: bool,
    pub report_diagnostics: bool,
    /// `subculture` or `culture`.
    pub army_scope: String,
    /// `model` or `pack`.
    pub sibling_scope: String,
}

impl Default for WorkshopOptimizerOptions {
    fn default() -> Self {
        Self {
            merge_compatible_meshes: true,
            share_atlases_across_vmds: true,
            optimize_geometry: true,
            atlas_all_vmds: false,
            score_all_game_units: false,
            lod_aware_atlas_planning: true,
            cross_rigid_only: false,
            cross_rigid_merges: true,
            build_atlases: false,
            downscale_textures: true,
            shared_texture_repack: true,
            compact_textures: true,
            drop_unread_alpha: true,
            remake_editor_lods: true,
            prune_dead_files: true,
            switch_opaque_alpha_shaders: true,
            report_diagnostics: false,
            army_scope: "subculture".into(),
            sibling_scope: "model".into(),
        }
    }
}

impl WorkshopOptimizerOptions {
    /// The options as `Object.entries` lists them (the order of `DEFAULT_WORKSHOP_OPTIMIZER_OPTIONS`).
    pub(crate) fn entries(&self) -> Vec<(&'static str, OptionValue)> {
        use OptionValue::{Bool, Text};
        vec![
            ("mergeCompatibleMeshes", Bool(self.merge_compatible_meshes)),
            ("shareAtlasesAcrossVmds", Bool(self.share_atlases_across_vmds)),
            ("optimizeGeometry", Bool(self.optimize_geometry)),
            ("atlasAllVmds", Bool(self.atlas_all_vmds)),
            ("scoreAllGameUnits", Bool(self.score_all_game_units)),
            ("lodAwareAtlasPlanning", Bool(self.lod_aware_atlas_planning)),
            ("crossRigidOnly", Bool(self.cross_rigid_only)),
            ("crossRigidMerges", Bool(self.cross_rigid_merges)),
            ("buildAtlases", Bool(self.build_atlases)),
            ("downscaleTextures", Bool(self.downscale_textures)),
            ("sharedTextureRepack", Bool(self.shared_texture_repack)),
            ("compactTextures", Bool(self.compact_textures)),
            ("dropUnreadAlpha", Bool(self.drop_unread_alpha)),
            ("remakeEditorLods", Bool(self.remake_editor_lods)),
            ("pruneDeadFiles", Bool(self.prune_dead_files)),
            ("switchOpaqueAlphaShaders", Bool(self.switch_opaque_alpha_shaders)),
            ("reportDiagnostics", Bool(self.report_diagnostics)),
            ("armyScope", Text(self.army_scope.clone())),
            ("siblingScope", Text(self.sibling_scope.clone())),
        ]
    }
}

type OptionList = Vec<(String, OptionValue)>;

/// `object[key] = value`: replaces in place (the key keeps its position) or appends.
fn set_option(list: &mut OptionList, key: &str, value: OptionValue) {
    match list.iter_mut().find(|(name, _)| name == key) {
        Some(slot) => slot.1 = value,
        None => list.push((key.to_string(), value)),
    }
}

fn host_option_list() -> OptionList {
    WORKSHOP_OPTIMIZER_HOST_OPTIONS.iter().map(|(name, value)| (name.to_string(), OptionValue::Bool(*value))).collect()
}

/// The host option set for a launch (`{...HOST_OPTIONS, ...options, compressRigidModels}`); `compressRigidModels`
/// follows the user's rigid-model compression setting.
pub(crate) fn build_host_options(compress_rigid_models: bool, options: &WorkshopOptimizerOptions) -> OptionList {
    let mut list = host_option_list();
    for (key, value) in options.entries() {
        set_option(&mut list, key, value);
    }
    set_option(&mut list, "compressRigidModels", OptionValue::Bool(compress_rigid_models));
    list
}

/// Preserves the keys of the original defaults; a key in the host set always carries the current value, any other
/// option only when it differs from its default.
pub(crate) fn build_cache_options(compress_rigid_models: bool, options: Option<&WorkshopOptimizerOptions>) -> OptionList {
    let defaults = WorkshopOptimizerOptions::default().entries();
    let effective = options.cloned().unwrap_or_default().entries();
    let mut result = host_option_list();
    set_option(&mut result, "compressRigidModels", OptionValue::Bool(compress_rigid_models));
    for (key, value) in effective {
        let in_host_set = WORKSHOP_OPTIMIZER_HOST_OPTIONS.iter().any(|(name, _)| *name == key);
        let is_default = defaults.iter().any(|(name, default)| *name == key && *default == value);
        if in_host_set || !is_default {
            set_option(&mut result, key, value);
        }
    }
    result
}

/// `--version`.
pub(crate) fn version_args() -> Vec<String> {
    vec!["--version".into()]
}

/// `optimize --check-dds`: the host's capability probe.
pub(crate) fn check_dds_args() -> Vec<String> {
    vec!["optimize".into(), "--check-dds".into()]
}

fn with_parent(mut args: Vec<String>, parent_process_id: Option<u32>) -> Vec<String> {
    if let Some(pid) = parent_process_id.filter(|pid| *pid != 0) {
        args.push("--parent-pid".into());
        args.push(pid.to_string());
    }
    args
}

/// `optimize --request <file> [--parent-pid <pid>]`, also for the batch probe.
pub(crate) fn optimize_args(request_path: &str, parent_process_id: Option<u32>) -> Vec<String> {
    with_parent(vec!["optimize".into(), "--request".into(), request_path.into()], parent_process_id)
}

/// `check --request <file> [--parent-pid <pid>]`.
pub(crate) fn check_args(request_path: &str, parent_process_id: Option<u32>) -> Vec<String> {
    with_parent(vec!["check".into(), "--request".into(), request_path.into()], parent_process_id)
}

// ---------------------------------------------------------------------------------------------------------------
// JS coercions

/// `Number(string)` (`StringToNumber`).
fn string_to_number(text: &str) -> f64 {
    let text = js_trim(text);
    if text.is_empty() {
        return 0.0;
    }
    let lowered = text.to_ascii_lowercase();
    for (prefix, radix) in [("0x", 16), ("0o", 8), ("0b", 2)] {
        if let Some(digits) = lowered.strip_prefix(prefix) {
            if digits.is_empty() {
                return f64::NAN;
            }
            let mut value = 0.0f64;
            for digit in digits.chars() {
                match digit.to_digit(radix) {
                    Some(digit) => value = value * f64::from(radix) + f64::from(digit),
                    None => return f64::NAN,
                }
            }
            return value;
        }
    }
    let (negative, body) = match text.as_bytes()[0] {
        b'+' => (false, &text[1..]),
        b'-' => (true, &text[1..]),
        _ => (false, text),
    };
    if body == "Infinity" {
        return if negative { f64::NEG_INFINITY } else { f64::INFINITY };
    }
    // StrDecimalLiteral: digits [. digits] [e [+-] digits], at least one digit in the mantissa.
    let bytes = body.as_bytes();
    let mut position = 0;
    let digits = |from: usize| bytes[from..].iter().take_while(|byte| byte.is_ascii_digit()).count();
    let integer = digits(position);
    position += integer;
    let mut fraction = 0;
    if bytes.get(position) == Some(&b'.') {
        fraction = digits(position + 1);
        position += 1 + fraction;
    }
    if integer + fraction == 0 {
        return f64::NAN;
    }
    if matches!(bytes.get(position), Some(b'e' | b'E')) {
        let mut exponent = position + 1;
        if matches!(bytes.get(exponent), Some(b'+' | b'-')) {
            exponent += 1;
        }
        let exponent_digits = digits(exponent);
        if exponent_digits == 0 {
            return f64::NAN;
        }
        position = exponent + exponent_digits;
    }
    if position != bytes.len() {
        return f64::NAN;
    }
    let magnitude: f64 = body.parse().unwrap_or(f64::NAN);
    if negative {
        -magnitude
    } else {
        magnitude
    }
}

/// `Number(value)`.
fn js_number(value: Option<&Json>) -> f64 {
    match value {
        None | Some(Json::Null) => 0.0,
        Some(Json::Bool(flag)) => f64::from(u8::from(*flag)),
        Some(Json::Num(number)) => *number,
        Some(Json::Str(text)) => string_to_number(text),
        Some(array @ Json::Arr(_)) => string_to_number(&array.to_js_string()),
        Some(Json::Obj(_)) => f64::NAN,
    }
}

/// `Number(value) || 0`.
fn number_or_zero(value: Option<&Json>) -> f64 {
    let number = js_number(value);
    if number == 0.0 || number.is_nan() {
        0.0
    } else {
        number
    }
}

/// `String(value ?? "")`.
fn string_or_empty(value: Option<&Json>) -> String {
    match value {
        None | Some(Json::Null) => String::new(),
        Some(other) => other.to_js_string(),
    }
}

fn string_of(value: Option<&Json>) -> Option<String> {
    value.and_then(Json::as_str).map(str::to_string)
}

/// `asCount`: a finite number, else 0.
fn as_count(value: Option<&Json>) -> f64 {
    match value {
        Some(Json::Num(number)) if number.is_finite() => *number,
        _ => 0.0,
    }
}

/// An array index key as JS orders object keys (`"0"`, `"17"`; not `"01"`, not `4294967295`).
fn array_index(key: &str) -> Option<u32> {
    let index: u32 = key.parse().ok()?;
    (index != u32::MAX && index.to_string() == key).then_some(index)
}

/// `Object.fromEntries(Object.entries(value).map(([k, v]) => [k, asCount(v)]))` for an object or array value; the
/// result lists integer-like keys first in ascending order, like a JS object.
fn as_counts(value: Option<&Json>) -> JsonObject {
    let entries: Vec<(String, Option<&Json>)> = match value {
        Some(Json::Obj(object)) => object.iter().map(|(key, item)| (key.clone(), Some(item))).collect(),
        Some(Json::Arr(items)) => items.iter().enumerate().map(|(index, item)| (index.to_string(), Some(item))).collect(),
        _ => Vec::new(),
    };
    let mut indexed: Vec<(u32, &(String, Option<&Json>))> =
        entries.iter().filter_map(|entry| array_index(&entry.0).map(|index| (index, entry))).collect();
    indexed.sort_by_key(|(index, _)| *index);
    let mut result = JsonObject::new();
    for (_, (key, item)) in indexed {
        result.insert(key.clone(), Json::Num(as_count(*item)));
    }
    for (key, item) in entries.iter().filter(|entry| array_index(&entry.0).is_none()) {
        result.insert(key.clone(), Json::Num(as_count(*item)));
    }
    result
}

// ---------------------------------------------------------------------------------------------------------------
// The version line

/// `WH3AssetHost --version`: `0.6.0+abc123 output=1 scan=1 check=1`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct HostVersions {
    pub host_version: String,
    pub output_version: f64,
    pub scan_version: f64,
    /// The version of the host's `check` action; absent on a host that predates it.
    pub check_version: Option<f64>,
}

fn is_word_char(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// The first `\b<key>=(\d+)` match in `text`, as `Number(digits)`.
fn version_field(text: &str, key: &str) -> Option<f64> {
    let bytes = text.as_bytes();
    let needle = format!("{key}=").into_bytes();
    let mut from = 0;
    while from + needle.len() <= bytes.len() {
        let at = from + bytes[from..].windows(needle.len()).position(|window| window == needle.as_slice())?;
        let boundary = at == 0 || !is_word_char(bytes[at - 1]);
        let digits_start = at + needle.len();
        let digit_count = bytes[digits_start..].iter().take_while(|byte| byte.is_ascii_digit()).count();
        if boundary && digit_count > 0 {
            return text[digits_start..digits_start + digit_count].parse().ok();
        }
        from = at + 1;
    }
    None
}

/// Parses the line `WH3AssetHost --version` prints; `None` unless both `output=` and `scan=` are present.
pub(crate) fn parse_host_version_line(text: &str) -> Option<HostVersions> {
    let output = version_field(text, "output")?;
    let scan = version_field(text, "scan")?;
    let host_version = js_trim(text)
        .split(|c: char| (c as u32) <= 0xFFFF && whmm_core::js::is_js_whitespace(c as u16))
        .next()
        .unwrap_or("")
        .to_string();
    Some(HostVersions { host_version, output_version: output, scan_version: scan, check_version: version_field(text, "check") })
}

impl HostVersions {
    /// The fixture shape: numbers as `String(n)` texts.
    pub(crate) fn to_json_texts(&self) -> Json {
        let mut object = JsonObject::new();
        object.insert("hostVersion", Json::Str(self.host_version.clone()));
        object.insert("outputVersion", Json::Str(number_to_string(self.output_version)));
        object.insert("scanVersion", Json::Str(number_to_string(self.scan_version)));
        if let Some(check) = self.check_version {
            object.insert("checkVersion", Json::Str(number_to_string(check)));
        }
        Json::Obj(object)
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Lines

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct HostProgressLine {
    pub stage: String,
    pub item: Option<String>,
    pub current: f64,
    pub total: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct HostCheckFinding {
    /// `error`, `warning` or `info`.
    pub severity: String,
    pub code: String,
    pub category: String,
    pub message: String,
    pub path: String,
    pub related_paths: Vec<String>,
    pub related_count: f64,
    pub details: Option<String>,
    pub used_by_game: Option<bool>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct HostCheckSummary {
    pub errors: f64,
    pub warnings: f64,
    pub infos: f64,
    pub by_code: JsonObject,
    pub by_category: JsonObject,
    pub findings_used: f64,
    pub findings_unused: f64,
    pub findings_unknown: f64,
    pub usage_known: bool,
    pub vmds_used: f64,
    pub vmds_unused: f64,
}

/// A normalized `check` line.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct HostCheckLine {
    pub status: String,
    pub host_version: Option<String>,
    pub findings: Vec<HostCheckFinding>,
    pub summary: HostCheckSummary,
    pub report_path: String,
    pub elapsed_seconds: Option<f64>,
    pub vmd_count: f64,
    pub ws_model_count: f64,
    pub rigid_count: f64,
    pub material_count: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum HostLine {
    Progress(HostProgressLine),
    Check(HostCheckLine),
    /// The raw parsed object: any field may be missing or mistyped.
    Result(Json),
    Probe(Json),
    Error(Json),
}

fn text_array(strings: &[String]) -> Json {
    Json::Arr(strings.iter().cloned().map(Json::Str).collect())
}

impl HostCheckLine {
    /// The object `JSON.stringify` prints for the TypeScript value (absent optional fields are dropped).
    pub(crate) fn to_json(&self) -> Json {
        let mut object = JsonObject::new();
        object.insert("type", Json::from("check"));
        object.insert("status", Json::Str(self.status.clone()));
        if let Some(version) = &self.host_version {
            object.insert("hostVersion", Json::Str(version.clone()));
        }
        let findings = self
            .findings
            .iter()
            .map(|finding| {
                let mut item = JsonObject::new();
                item.insert("severity", Json::Str(finding.severity.clone()));
                item.insert("code", Json::Str(finding.code.clone()));
                item.insert("category", Json::Str(finding.category.clone()));
                item.insert("message", Json::Str(finding.message.clone()));
                item.insert("path", Json::Str(finding.path.clone()));
                item.insert("relatedPaths", text_array(&finding.related_paths));
                item.insert("relatedCount", Json::Num(finding.related_count));
                item.insert("details", finding.details.clone().map_or(Json::Null, Json::Str));
                item.insert("usedByGame", finding.used_by_game.map_or(Json::Null, Json::Bool));
                Json::Obj(item)
            })
            .collect();
        object.insert("findings", Json::Arr(findings));
        let summary = &self.summary;
        let mut counts = JsonObject::new();
        counts.insert("errors", Json::Num(summary.errors));
        counts.insert("warnings", Json::Num(summary.warnings));
        counts.insert("infos", Json::Num(summary.infos));
        counts.insert("byCode", Json::Obj(summary.by_code.clone()));
        counts.insert("byCategory", Json::Obj(summary.by_category.clone()));
        counts.insert("findingsUsed", Json::Num(summary.findings_used));
        counts.insert("findingsUnused", Json::Num(summary.findings_unused));
        counts.insert("findingsUnknown", Json::Num(summary.findings_unknown));
        counts.insert("usageKnown", Json::Bool(summary.usage_known));
        counts.insert("vmdsUsed", Json::Num(summary.vmds_used));
        counts.insert("vmdsUnused", Json::Num(summary.vmds_unused));
        object.insert("summary", Json::Obj(counts));
        object.insert("reportPath", Json::Str(self.report_path.clone()));
        if let Some(seconds) = self.elapsed_seconds {
            object.insert("elapsedSeconds", Json::Num(seconds));
        }
        object.insert("vmdCount", Json::Num(self.vmd_count));
        object.insert("wsModelCount", Json::Num(self.ws_model_count));
        object.insert("rigidCount", Json::Num(self.rigid_count));
        object.insert("materialCount", Json::Num(self.material_count));
        Json::Obj(object)
    }
}

impl HostLine {
    pub(crate) fn to_json(&self) -> Json {
        match self {
            HostLine::Progress(line) => {
                let mut object = JsonObject::new();
                object.insert("type", Json::from("progress"));
                object.insert("stage", Json::Str(line.stage.clone()));
                object.insert("item", line.item.clone().map_or(Json::Null, Json::Str));
                object.insert("current", Json::Num(line.current));
                object.insert("total", Json::Num(line.total));
                Json::Obj(object)
            }
            HostLine::Check(check) => check.to_json(),
            HostLine::Result(raw) | HostLine::Probe(raw) | HostLine::Error(raw) => raw.clone(),
        }
    }
}

/// `value[key]` of a parsed value (`undefined` for anything that is not an object).
fn member<'a>(value: &'a Json, key: &str) -> Option<&'a Json> {
    value.get(key)
}

/// Normalizes the host's `check` line. `None` where the TypeScript throws (a `null` entry in `findings`), which makes
/// `parseHostLine` drop the line.
pub(crate) fn parse_host_check_line(value: &Json) -> Option<HostCheckLine> {
    let empty = Json::Obj(JsonObject::new());
    let summary_value = match member(value, "summary") {
        None | Some(Json::Null) => &empty,
        Some(other) => other,
    };
    let mut findings = Vec::new();
    if let Some(Json::Arr(items)) = member(value, "findings") {
        for finding in items {
            if matches!(finding, Json::Null) {
                return None;
            }
            let related_paths: Vec<String> = match member(finding, "relatedPaths") {
                Some(Json::Arr(paths)) => paths.iter().map(Json::to_js_string).collect(),
                _ => Vec::new(),
            };
            let severity = member(finding, "severity").map(Json::to_js_string).unwrap_or_else(|| "undefined".into());
            findings.push(HostCheckFinding {
                severity: if matches!(severity.as_str(), "error" | "warning" | "info") { severity } else { "info".into() },
                code: string_or_empty(member(finding, "code")),
                category: string_or_empty(member(finding, "category")),
                message: string_or_empty(member(finding, "message")),
                path: string_or_empty(member(finding, "path")),
                related_count: match member(finding, "relatedCount") {
                    Some(Json::Num(count)) => *count,
                    _ => related_paths.len() as f64,
                },
                related_paths,
                details: string_of(member(finding, "details")),
                used_by_game: match member(finding, "usedByGame") {
                    Some(Json::Bool(flag)) => Some(*flag),
                    _ => None,
                },
            });
        }
    }
    let count = |key: &str| as_count(member(summary_value, key));
    Some(HostCheckLine {
        status: string_or_empty(member(value, "status")),
        host_version: string_of(member(value, "hostVersion")),
        findings,
        summary: HostCheckSummary {
            errors: count("errors"),
            warnings: count("warnings"),
            infos: count("infos"),
            by_code: as_counts(member(summary_value, "byCode")),
            by_category: as_counts(member(summary_value, "byCategory")),
            findings_used: count("findingsUsed"),
            findings_unused: count("findingsUnused"),
            findings_unknown: count("findingsUnknown"),
            usage_known: matches!(member(summary_value, "usageKnown"), Some(Json::Bool(true))),
            vmds_used: count("vmdsUsed"),
            vmds_unused: count("vmdsUnused"),
        },
        report_path: string_or_empty(member(value, "reportPath")),
        elapsed_seconds: match member(value, "elapsedSeconds") {
            Some(Json::Num(seconds)) => Some(*seconds),
            _ => None,
        },
        vmd_count: as_count(member(value, "vmdCount")),
        ws_model_count: as_count(member(value, "wsModelCount")),
        rigid_count: as_count(member(value, "rigidCount")),
        material_count: as_count(member(value, "materialCount")),
    })
}

/// Classifies one stdout line; `None` for anything that is not a host message.
pub(crate) fn parse_host_line(line: &str) -> Option<HostLine> {
    let text = js_trim(line);
    if !text.starts_with('{') {
        return None;
    }
    let value = Json::parse(text).ok()?;
    match member(&value, "type").and_then(Json::as_str)? {
        "progress" => Some(HostLine::Progress(HostProgressLine {
            stage: string_or_empty(member(&value, "stage")),
            item: string_of(member(&value, "item")),
            current: number_or_zero(member(&value, "current")),
            total: number_or_zero(member(&value, "total")),
        })),
        "check" => parse_host_check_line(&value).map(HostLine::Check),
        "result" => Some(HostLine::Result(value)),
        "probe" => Some(HostLine::Probe(value)),
        "error" => Some(HostLine::Error(value)),
        _ => None,
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Progress

type StageTable = &'static [(&'static str, f64)];

/// Seconds each host stage took in a measured run on a large mod (`!ak_teb3`, 112 s, from the arrival timestamps of
/// the host's stdout). They only set the shape of the bar. A stage name the host repeats after later stages has its
/// own `#2` entry for the second run.
pub(crate) const STAGE_SECONDS: StageTable = &[
    ("Loading source pack", 0.6),
    ("Validating VMD roots", 0.3),
    ("Resolving unit categories", 8.9),
    ("Selecting atlas VMD population", 0.3),
    ("Scanning source dependencies", 1.2),
    ("Copying source pack", 0.3),
    ("Auditing LODs", 3.9),
    ("Asset checks: reading materials", 0.3),
    ("Asset checks: comparing textures", 0.3),
    ("Asset checks: decoding alpha", 2.9),
    ("Asset checks: comparing rigid parts", 0.3),
    ("Auditing bone weights", 0.6),
    ("Indexing WSModels", 3.4),
    ("Analyzing structural mesh merges", 0.5),
    ("Texture downscale early estimate", 0.3),
    ("Texture downscale analysis", 1.1),
    ("Vanilla texture coverage", 4.6),
    ("Per-unit texture repack estimate", 0.3),
    ("Analyzing cross-rigid merges", 43.8),
    ("Emitting cross-rigid merges", 2.3),
    ("Shared texture repack", 8.3),
    ("Merging compatible mesh parts", 1.6),
    ("Optimizing geometry", 4.4),
    ("Serializing modified rigids", 10.1),
    ("Serializing modified WSModels", 0.3),
    ("Serializing modified VMDs", 0.3),
    ("Replacing modified assets", 0.3),
    ("Scanning rewritten dependencies", 1.4),
    ("Pruning unused assets", 0.3),
    ("Finding unused assets", 0.3),
    ("Checking retained references", 1.6),
    ("Pruning unused assets#2", 0.3),
    ("Texture downscale analysis#2", 1.3),
    ("Downscaling textures", 0.3),
    ("Exact texture compaction", 1.5),
    ("Compacting textures", 1.1),
    ("Validating output", 0.3),
    ("Validating modified VMDs", 0.3),
    ("Validating modified rigids", 0.4),
    ("Validating WSModels", 0.4),
    ("Validating generated materials", 1.2),
    ("Saving output pack", 3.7),
];

/// Seconds each stage of `WH3AssetHost check` took on the same mod (about 14 s warm), measured the same way.
pub(crate) const CHECK_STAGE_SECONDS: StageTable = &[
    ("Loading source pack", 0.6),
    ("Validating VMD roots", 0.1),
    ("Indexing WSModels", 0.1),
    ("Resolving unit categories", 8.5),
    ("Indexing mesh dependencies", 0.2),
    ("Auditing LODs", 7.8),
    ("Asset checks: reading materials", 0.3),
    ("Asset checks: comparing textures", 0.6),
    ("Asset checks: decoding alpha", 3.3),
    ("Auditing bone weights", 1.7),
    ("Collecting findings", 0.1),
];

/// `Math.max` (NaN wins).
fn js_max(first: f64, second: f64) -> f64 {
    if first.is_nan() || second.is_nan() {
        f64::NAN
    } else {
        first.max(second)
    }
}

/// `Math.min` (NaN wins).
fn js_min(first: f64, second: f64) -> f64 {
    if first.is_nan() || second.is_nan() {
        f64::NAN
    } else {
        first.min(second)
    }
}

/// Turns the host's progress lines into a share (0..1) of one host run that never goes backwards.
/// - A stage inside its band only moves with current/total of that stage.
/// - A stage the table does not know holds the last value instead of jumping.
/// - A stage name that comes again after other stages uses its `#2` entry, or holds when it has none.
pub(crate) struct HostProgressTracker {
    /// stage key -> (band start, band end, table order)
    bands: HashMap<&'static str, (f64, f64, usize)>,
    last: f64,
    last_stage: Option<String>,
    last_order: i64,
    occurrences: HashMap<String, u32>,
}

impl HostProgressTracker {
    /// `stages` defaults to the optimizer's table; the check passes [`CHECK_STAGE_SECONDS`].
    pub(crate) fn new(stages: Option<StageTable>) -> Self {
        let stages = stages.unwrap_or(STAGE_SECONDS);
        // The running sum is sequential, in table order, like the TypeScript reduce.
        let total = stages.iter().fold(0.0f64, |sum, (_, seconds)| sum + seconds);
        let mut start = 0.0f64;
        let mut bands = HashMap::new();
        for (order, (name, seconds)) in stages.iter().enumerate() {
            bands.insert(*name, (start / total, (start + seconds) / total, order));
            start += seconds;
        }
        Self { bands, last: 0.0, last_stage: None, last_order: -1, occurrences: HashMap::new() }
    }

    pub(crate) fn fraction(&self) -> f64 {
        self.last
    }

    pub(crate) fn update(&mut self, stage: &str, current: f64, total: f64) -> f64 {
        if self.last_stage.as_deref() != Some(stage) {
            *self.occurrences.entry(stage.to_string()).or_insert(0) += 1;
            self.last_stage = Some(stage.to_string());
        }
        let occurrence = self.occurrences.get(stage).copied().unwrap_or(1);
        let key = if occurrence > 1 { format!("{stage}#{occurrence}") } else { stage.to_string() };
        let Some(&(start, end, order)) = self.bands.get(key.as_str()) else {
            return self.last;
        };
        if (order as i64) < self.last_order {
            return self.last;
        }
        self.last_order = order as i64;
        let within = if total > 0.0 { js_min(1.0, js_max(0.0, current / total)) } else { 0.0 };
        self.last = js_max(self.last, start + (end - start) * within);
        self.last
    }

    /// The host reported its result.
    pub(crate) fn finish(&mut self) -> f64 {
        self.last = 1.0;
        1.0
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Collector

/// How a host run ended.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum HostRunOutcome {
    Result(Json),
    Probe(Json),
    Check(Box<HostCheckLine>),
    Version(String),
    Ok,
    Failed { exit_code: Option<i32>, message: String, stderr: Option<String> },
    Canceled,
}

impl HostRunOutcome {
    /// `result`, `probe`, `check`, `version`, `ok`, `failed` or `canceled`.
    pub(crate) fn kind(&self) -> &'static str {
        match self {
            HostRunOutcome::Result(_) => "result",
            HostRunOutcome::Probe(_) => "probe",
            HostRunOutcome::Check(_) => "check",
            HostRunOutcome::Version(_) => "version",
            HostRunOutcome::Ok => "ok",
            HostRunOutcome::Failed { .. } => "failed",
            HostRunOutcome::Canceled => "canceled",
        }
    }

    /// The object `JSON.stringify` prints for the TypeScript outcome.
    pub(crate) fn to_json(&self) -> Json {
        let mut object = JsonObject::new();
        object.insert("kind", Json::from(self.kind()));
        match self {
            HostRunOutcome::Result(result) => {
                object.insert("result", result.clone());
            }
            HostRunOutcome::Probe(probe) => {
                object.insert("probe", probe.clone());
            }
            HostRunOutcome::Check(check) => {
                object.insert("check", check.to_json());
            }
            HostRunOutcome::Version(text) => {
                object.insert("text", Json::Str(text.clone()));
            }
            HostRunOutcome::Failed { exit_code, message, stderr } => {
                object.insert("exitCode", exit_code.map_or(Json::Null, |code| Json::Num(f64::from(code))));
                object.insert("message", Json::Str(message.clone()));
                if let Some(stderr) = stderr {
                    object.insert("stderr", Json::Str(stderr.clone()));
                }
            }
            HostRunOutcome::Ok | HostRunOutcome::Canceled => {}
        }
        Json::Obj(object)
    }
}

pub(crate) type ProgressCallback = Box<dyn FnMut(&HostProgressLine) + Send>;

/// What a run's stdout lines and its exit mean: `handle_line` per line (without its line ending), then `outcome`
/// once the process ended.
pub(crate) struct HostRunCollector {
    result: Option<Json>,
    probe: Option<Json>,
    check: Option<HostCheckLine>,
    error_line: Option<Json>,
    version_text: String,
    on_progress: Option<ProgressCallback>,
}

impl HostRunCollector {
    pub(crate) fn new(on_progress: Option<ProgressCallback>) -> Self {
        Self { result: None, probe: None, check: None, error_line: None, version_text: String::new(), on_progress }
    }

    /// The text a line that is not a host message leaves behind (`--version` prints it).
    pub(crate) fn set_version_text(&mut self, text: &str) {
        let trimmed = js_trim(text);
        if !trimmed.is_empty() {
            self.version_text = trimmed.to_string();
        }
    }

    pub(crate) fn handle_line(&mut self, raw_line: &str) {
        let Some(line) = parse_host_line(raw_line) else {
            let trimmed = js_trim(raw_line);
            if !trimmed.is_empty() {
                self.version_text = trimmed.to_string();
            }
            return;
        };
        match line {
            HostLine::Progress(progress) => {
                if let Some(callback) = self.on_progress.as_mut() {
                    // A progress consumer must never stop the run.
                    let _ = catch_unwind(AssertUnwindSafe(|| callback(&progress)));
                }
            }
            HostLine::Result(result) => self.result = Some(result),
            HostLine::Probe(probe) => self.probe = Some(probe),
            HostLine::Check(check) => self.check = Some(check),
            HostLine::Error(error) => self.error_line = Some(error),
        }
    }

    /// Whether the host sent an `error` line: the only thing that makes a failed run worth remembering (D-FAILMARK).
    pub(crate) fn reported_error(&self) -> bool {
        self.error_line.is_some()
    }

    /// `code` is `None` when the process was killed by a signal (or never reported one).
    pub(crate) fn outcome(&self, code: Option<i32>, aborted: bool, stderr_tail: &str) -> HostRunOutcome {
        if aborted {
            return HostRunOutcome::Canceled;
        }
        let status_is = |value: Option<&Json>| matches!(value.and_then(|value| member(value, "status")), Some(Json::Str(status)) if status == "cancelled");
        let check_cancelled = self.check.as_ref().is_some_and(|check| check.status == "cancelled");
        if code == Some(3) || status_is(self.result.as_ref()) || check_cancelled {
            return HostRunOutcome::Canceled;
        }
        if code == Some(0) {
            if let Some(check) = &self.check {
                return HostRunOutcome::Check(Box::new(check.clone()));
            }
            if let Some(probe) = &self.probe {
                return HostRunOutcome::Probe(probe.clone());
            }
            if let Some(result) = &self.result {
                return HostRunOutcome::Result(result.clone());
            }
            return if self.version_text.is_empty() { HostRunOutcome::Ok } else { HostRunOutcome::Version(self.version_text.clone()) };
        }
        let reported = self
            .error_line
            .as_ref()
            .and_then(|error| member(error, "message"))
            .filter(|message| message.is_truthy())
            .map(Json::to_js_string);
        let message = reported
            .or_else(|| {
                let lines: Vec<&str> = js_trim(stderr_tail).split('\n').collect();
                let joined = lines[lines.len().saturating_sub(3)..].join(" ");
                (!joined.is_empty()).then_some(joined)
            })
            .unwrap_or_else(|| match code {
                Some(code) => format!("exit code {code}"),
                None => "exit code null".to_string(),
            });
        HostRunOutcome::Failed { exit_code: code, message, stderr: Some(stderr_tail.to_string()) }
    }
}

/// The failure marker text for a host run, or `None` when none may be written (D-FAILMARK): a cancel and a result
/// never leave a marker, and neither does a run where the host did not report an error (`reported_error`), such as a
/// killed host, a signal or an exit with neither a result nor an error line. Where a marker is written its text is
/// the one the TypeScript wrote.
pub(crate) fn failure_marker_message(outcome: &HostRunOutcome, reported_error: bool) -> Option<String> {
    match outcome {
        HostRunOutcome::Canceled | HostRunOutcome::Result(_) => None,
        _ if !reported_error => None,
        HostRunOutcome::Failed { message, .. } => Some(message.clone()),
        other => Some(format!("unexpected host answer ({})", other.kind())),
    }
}

/// `/unknown|usage|invalid ?arguments|--pack/i` on `message + " " + stderr`.
fn matches_host_too_old(text: &str) -> bool {
    let lowered = text.to_ascii_lowercase();
    lowered.contains("unknown")
        || lowered.contains("usage")
        || lowered.contains("invalid arguments")
        || lowered.contains("invalidarguments")
        || lowered.contains("--pack")
}

/// `HOST_TOO_OLD` or `HOST_FAILED`, as `describeFailure` of the visual check classifies a failed run: an older host
/// does not know the subcommand and exits 2 with a usage-style message.
pub(crate) fn describe_check_failure(exit_code: Option<i32>, message: &str, stderr: Option<&str>) -> &'static str {
    if exit_code == Some(2) && matches_host_too_old(&format!("{message} {}", stderr.unwrap_or(""))) {
        "HOST_TOO_OLD"
    } else {
        "HOST_FAILED"
    }
}
