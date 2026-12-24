// Frozen fixtures: the Vitest writers of the recorded TypeScript answers under `test/` were removed with Electron
// (tag `last-electron`). Do not edit a golden to make a test pass.
//! S20-1a fixture tests: every row of the S20-0 goldens in `test/fixtures/workshopOptimizer/` (`keyCases`, `cacheOps`,
//! `housekeepCases`, `hostLines` with the 412-line replay, `inspectionCases`) plus Rust-only edge tests. The fixtures
//! were produced by the TypeScript originals (`test/helpers/legacyOptimizer/`) and are the contract.
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, UNIX_EPOCH};

use whmm_core::js::number_to_string;
use whmm_core::json::{Json, JsonObject};

use super::cache::{
    default_source_exists, format_housekeeping_line, remove_legacy_user_data_cache, CacheOptions, CommitMeta, HousekeepingReason, HousekeepingResult,
    RemovedCount, WorkshopOptimizerCache,
};
use super::host_lines::{
    build_cache_options, build_host_options, check_args, check_dds_args, describe_check_failure, failure_marker_message, optimize_args, parse_host_check_line,
    parse_host_line, parse_host_version_line, version_args, HostLine, HostProgressTracker, HostRunCollector, HostRunOutcome, WorkshopOptimizerOptions,
    CHECK_STAGE_SECONDS, STAGE_SECONDS,
};
use super::inspect::{compute_game_identity, hash_file_sha256, pack_has_optimizable_visuals};
use super::key::{build_exact_key, build_narrow_key, exact_key_text, js_round, narrow_key_text, KeyBase, KeyedConsumer, OptionValue};

const KEY_CASES: &str = include_str!("../../../../../test/fixtures/workshopOptimizer/keyCases.json");
const CACHE_OPS: &str = include_str!("../../../../../test/fixtures/workshopOptimizer/cacheOps.json");
const HOUSEKEEP_CASES: &str = include_str!("../../../../../test/fixtures/workshopOptimizer/housekeepCases.json");
const HOST_LINES: &str = include_str!("../../../../../test/fixtures/workshopOptimizer/hostLines.json");
const INSPECTION_CASES: &str = include_str!("../../../../../test/fixtures/workshopOptimizer/inspectionCases.json");
const HOST_STDOUT: &str = include_str!("../../../../../test/fixtures/optimizerHostStdout.jsonl");

// ---------------------------------------------------------------------------------------------------------------
// Helpers

fn fixture(text: &str) -> Json {
    Json::parse(text).expect("fixture parses")
}

fn field<'a>(value: &'a Json, key: &str) -> &'a Json {
    value.get(key).unwrap_or_else(|| panic!("missing field {key}"))
}

fn text<'a>(value: &'a Json, key: &str) -> &'a str {
    field(value, key).as_str().unwrap_or_else(|| panic!("field {key} is not a string"))
}

fn num(value: &Json, key: &str) -> f64 {
    match field(value, key) {
        Json::Num(number) => *number,
        other => panic!("field {key} is not a number: {other:?}"),
    }
}

fn items<'a>(value: &'a Json, key: &str) -> &'a Vec<Json> {
    field(value, key).as_arr().unwrap_or_else(|| panic!("field {key} is not an array"))
}

fn flag(value: &Json, key: &str) -> bool {
    matches!(value.get(key), Some(Json::Bool(true)))
}

fn counter() -> usize {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    NEXT.fetch_add(1, Ordering::SeqCst)
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("whmm-s20-1a-{}-{}-{tag}", std::process::id(), counter()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Sets a file's or folder's modification time (whole milliseconds since the epoch).
pub(super) fn set_mtime_ms(path: &Path, mtime_ms: f64) {
    let time = UNIX_EPOCH + Duration::from_nanos((mtime_ms * 1_000_000.0) as u64);
    #[cfg(windows)]
    let file = {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_WRITE_ATTRIBUTES works on read-only files; FILE_FLAG_BACKUP_SEMANTICS opens folders.
        fs::OpenOptions::new().access_mode(0x100).custom_flags(0x0200_0000).open(path).unwrap()
    };
    #[cfg(not(windows))]
    let file = fs::File::open(path).unwrap();
    file.set_modified(time).unwrap();
}

fn mtime_ms(path: &Path) -> f64 {
    whmm_core::js::node_mtime_ms(fs::metadata(path).unwrap().modified().unwrap()).unwrap()
}

// ---------------------------------------------------------------------------------------------------------------
// Keys

fn key_base(case: &Json) -> KeyBase {
    let base = field(case, "base");
    let options = field(base, "options")
        .as_obj()
        .unwrap()
        .iter()
        .map(|(name, value)| {
            let value = match value {
                Json::Bool(flag) => OptionValue::Bool(*flag),
                Json::Str(text) => OptionValue::Text(text.clone()),
                other => panic!("unexpected option value {other:?}"),
            };
            (name.clone(), value)
        })
        .collect();
    let source = field(base, "source");
    KeyBase {
        profile: text(base, "profile").to_string(),
        options,
        source_name: text(source, "name").encode_utf16().collect(),
        source_size: num(source, "size"),
        source_mtime_ms: num(source, "mtimeMs"),
        output_version: num(base, "outputVersion"),
        scan_version: num(base, "scanVersion"),
        game_identity: text(base, "gameIdentity").to_string(),
        schema_digest: text(base, "schemaDigest").to_string(),
    }
}

fn key_consumers(case: &Json) -> Vec<KeyedConsumer> {
    items(case, "consumers")
        .iter()
        .map(|consumer| KeyedConsumer {
            path: text(consumer, "path").encode_utf16().collect(),
            size: num(consumer, "size"),
            mtime_ms: num(consumer, "mtimeMs"),
            before_source: flag(consumer, "beforeSource"),
        })
        .collect()
}

#[test]
fn key_cases_match_the_typescript_text_and_hash() {
    let cases = fixture(KEY_CASES);
    let rows = items(&cases, "cases");
    assert_eq!(rows.len(), 20);
    for case in rows {
        let name = text(case, "name");
        let base = key_base(case);
        let consumers = key_consumers(case);
        let narrow: Vec<KeyedConsumer> = items(case, "narrowSubset")
            .iter()
            .map(|index| match index {
                Json::Num(index) => consumers[*index as usize].clone(),
                other => panic!("bad index {other:?}"),
            })
            .collect();
        assert_eq!(exact_key_text(&base, &consumers).unwrap(), text(case, "exactJson"), "{name}: exact text");
        assert_eq!(build_exact_key(&base, &consumers).unwrap(), text(case, "exactKey"), "{name}: exact key");
        assert_eq!(narrow_key_text(&base, &narrow).unwrap(), text(case, "narrowJson"), "{name}: narrow text");
        assert_eq!(build_narrow_key(&base, &narrow).unwrap(), text(case, "narrowKey"), "{name}: narrow key");
    }
}

#[test]
fn cache_options_builders_reproduce_the_option_rows_of_the_key_cases() {
    let cases = fixture(KEY_CASES);
    let rows = items(&cases, "cases");
    let options_of = |name: &str| -> Vec<(String, OptionValue)> {
        key_base(rows.iter().find(|case| text(case, "name") == name).unwrap()).options
    };
    let flipped = WorkshopOptimizerOptions {
        merge_compatible_meshes: false,
        share_atlases_across_vmds: false,
        optimize_geometry: false,
        atlas_all_vmds: true,
        score_all_game_units: true,
        lod_aware_atlas_planning: false,
        cross_rigid_only: true,
        cross_rigid_merges: false,
        build_atlases: true,
        downscale_textures: false,
        shared_texture_repack: false,
        compact_textures: false,
        drop_unread_alpha: false,
        remake_editor_lods: false,
        prune_dead_files: false,
        switch_opaque_alpha_shaders: false,
        report_diagnostics: true,
        army_scope: "culture".into(),
        sibling_scope: "pack".into(),
    };
    assert_eq!(build_cache_options(true, None), options_of("audit example"));
    assert_eq!(build_cache_options(false, None), options_of("rigid compression off, defaults"));
    assert_eq!(build_cache_options(false, Some(&flipped)), options_of("every option off its default"));
    let culture = WorkshopOptimizerOptions { army_scope: "culture".into(), ..WorkshopOptimizerOptions::default() };
    assert_eq!(build_cache_options(true, Some(&culture)), options_of("one non-default string option"));
    // The reverse-order row holds the flipped options with the entries reversed; the key sorts them back.
    let mut reversed = build_cache_options(true, Some(&flipped));
    reversed.reverse();
    assert_eq!(reversed, options_of("all 20 option names inserted in reverse order sort back"));
    // The host option list keeps the host's order and carries the compression setting.
    let host = build_host_options(false, &WorkshopOptimizerOptions::default());
    assert_eq!(host[0].0, "mergeCompatibleMeshes");
    assert_eq!(host.iter().find(|(name, _)| name == "compressRigidModels").unwrap().1, OptionValue::Bool(false));
    assert_eq!(host.len(), 14 + 6);
}

#[test]
fn option_names_sort_in_byte_order_like_locale_compare_for_the_real_names() {
    // S20-0 pinned that localeCompare gives this order for all 20 names; the rows above prove the hash.
    let names = [
        "armyScope", "atlasAllVmds", "buildAtlases", "compactTextures", "compressRigidModels", "crossRigidMerges", "crossRigidOnly", "downscaleTextures",
        "dropUnreadAlpha", "lodAwareAtlasPlanning", "mergeCompatibleMeshes", "optimizeGeometry", "pruneDeadFiles", "remakeEditorLods", "reportDiagnostics",
        "scoreAllGameUnits", "shareAtlasesAcrossVmds", "sharedTextureRepack", "siblingScope", "switchOpaqueAlphaShaders",
    ];
    let mut sorted = names.to_vec();
    sorted.sort_by(|first, second| first.as_bytes().cmp(second.as_bytes()));
    assert_eq!(sorted, names);
}

#[test]
fn lone_surrogates_in_names_or_paths_give_no_key() {
    let cases = fixture(KEY_CASES);
    let case = &items(&cases, "cases")[0];
    let base = key_base(case);
    let consumers = key_consumers(case);
    assert!(build_exact_key(&base, &consumers).is_some());

    let mut lone_name = base.clone();
    lone_name.source_name = vec![0x61, 0xD800, 0x62];
    assert_eq!(build_exact_key(&lone_name, &consumers), None);
    assert_eq!(build_narrow_key(&lone_name, &consumers), None);

    let mut lone_path = consumers.clone();
    lone_path[1].path = vec![0x43, 0x3A, 0xDC00];
    assert_eq!(build_exact_key(&base, &lone_path), None);
    assert_eq!(build_narrow_key(&base, &lone_path[1..]), None);

    // A valid pair is a normal astral character.
    let mut astral = base.clone();
    astral.source_name = "a\u{1F600}.pack".encode_utf16().collect();
    assert!(build_exact_key(&astral, &consumers).is_some());
}

#[test]
fn js_round_matches_math_round_and_differs_from_f64_round_only_at_negative_halves() {
    assert_eq!(js_round(2.5), 3.0);
    assert_eq!(js_round(0.5), 1.0);
    assert_eq!(js_round(0.49999999999999994), 0.0);
    assert_eq!(js_round(1700000000000.4998), 1700000000000.0);
    assert_eq!(js_round(1700000000000.5002), 1700000000001.0);
    assert_eq!(js_round(9007199254740991.0), 9007199254740991.0);
    // Math.round(-2.5) is -2 and Math.round(-0.5) is -0; f64::round gives -3 and -1.
    assert_eq!(js_round(-2.5), -2.0);
    assert_eq!(js_round(-0.5), 0.0);
    assert_eq!((-2.5f64).round(), -3.0);
    assert_eq!(js_round(-2.6), -3.0);
    assert!(js_round(f64::NAN).is_nan());
    let mut value = 0.0f64;
    for step in 0..20_000 {
        value += 123.4567 + f64::from(step % 7) * 0.5;
        assert_eq!(js_round(value), value.round(), "{value}");
    }
    for half in [0.5, 1.5, 2.5, 1700000000000.5, 4503599627370495.5] {
        assert_eq!(js_round(half), half.round(), "{half}");
    }
}

#[test]
fn to_lowercase_agrees_with_the_fixture_rows_for_sigma_sharp_s_and_dotted_i() {
    // The fixture rows run through `lower` inside the key text; this pins the three cases the spec names.
    assert_eq!(whmm_core::js::lower("ΟΔΥΣΣΕΥΣ"), "οδυσσευς");
    assert_eq!(whmm_core::js::lower("ΑΣ"), "ας");
    assert_eq!(whmm_core::js::lower("\u{00DF}"), "\u{00DF}");
    assert_eq!(whmm_core::js::lower("\u{0130}"), "i\u{0307}");
}

// ---------------------------------------------------------------------------------------------------------------
// Host lines

#[test]
fn version_line_rows() {
    let fixture = fixture(HOST_LINES);
    let rows = items(&fixture, "versions");
    assert_eq!(rows.len(), 19);
    for row in rows {
        let raw = text(row, "raw");
        let got = parse_host_version_line(raw).map(|versions| versions.to_json_texts());
        let expect = match field(row, "expect") {
            Json::Null => None,
            other => Some(other.clone()),
        };
        assert_eq!(got, expect, "{raw:?}");
    }
}

#[test]
fn host_line_rows() {
    let fixture = fixture(HOST_LINES);
    let rows = items(&fixture, "lines");
    assert_eq!(rows.len(), 38);
    for row in rows {
        let raw = text(row, "raw");
        let got = parse_host_line(raw).map(|line| line.to_json());
        let expect = match field(row, "expect") {
            Json::Null => None,
            other => Some(other.clone()),
        };
        assert_eq!(got, expect, "{raw:?}");
    }
}

#[test]
fn check_line_with_a_null_finding_is_dropped_like_the_throwing_typescript() {
    // `finding.relatedPaths` on null throws inside parseHostLine's try block: the whole line is dropped.
    let line = r#"{"type":"check","findings":[{"severity":"error"},null]}"#;
    assert_eq!(parse_host_line(line), None);
    let value = Json::parse(line).unwrap();
    assert_eq!(parse_host_check_line(&value), None);
    // An array in byCategory contributes its indices, integer keys first.
    let value = Json::parse(r#"{"type":"check","summary":{"byCode":{"b":1,"2":2,"a":"x","1":3}}}"#).unwrap();
    let check = parse_host_check_line(&value).unwrap();
    let keys: Vec<&String> = check.summary.by_code.keys().collect();
    assert_eq!(keys, ["1", "2", "b", "a"]);
}

struct CollectorRow {
    outcome: HostRunOutcome,
    reported_error: bool,
    progress: Vec<Json>,
}

fn run_collector(row: &Json) -> CollectorRow {
    let seen: Arc<Mutex<Vec<Json>>> = Arc::new(Mutex::new(Vec::new()));
    let throws = flag(row, "progressThrows");
    let sink = seen.clone();
    let mut collector = HostRunCollector::new(Some(Box::new(move |line| {
        let mut object = JsonObject::new();
        object.insert("stage", Json::Str(line.stage.clone()));
        object.insert("item", line.item.clone().map_or(Json::Null, Json::Str));
        object.insert("current", Json::Str(number_to_string(line.current)));
        object.insert("total", Json::Str(number_to_string(line.total)));
        sink.lock().unwrap().push(Json::Obj(object));
        if throws {
            std::panic::resume_unwind(Box::new("consumer failed"));
        }
    })));
    if let Some(Json::Str(version)) = row.get("versionText") {
        collector.set_version_text(version);
    }
    for line in items(row, "lines") {
        collector.handle_line(line.as_str().unwrap());
    }
    let code = match field(row, "code") {
        Json::Num(code) => Some(*code as i32),
        _ => None,
    };
    let stderr = row.get("stderrTail").and_then(Json::as_str).unwrap_or("");
    let outcome = collector.outcome(code, flag(row, "aborted"), stderr);
    let progress = seen.lock().unwrap().clone();
    CollectorRow { outcome, reported_error: collector.reported_error(), progress }
}

#[test]
fn collector_rows_with_the_d_failmark_change() {
    let fixture = fixture(HOST_LINES);
    let rows = items(&fixture, "collector");
    assert_eq!(rows.len(), 35);
    let mut changed = Vec::new();
    for row in rows {
        let name = text(row, "name");
        let got = run_collector(row);
        let expect = field(row, "expect");
        assert_eq!(got.outcome.to_json(), *field(expect, "outcome"), "{name}: outcome");
        assert_eq!(Json::Arr(got.progress.clone()), *field(expect, "progress"), "{name}: progress");
        let marker = failure_marker_message(&got.outcome, got.reported_error);
        match field(row, "optimizerMarkerToday") {
            Json::Null => assert_eq!(marker, None, "{name}: marker"),
            Json::Str(today) if text_of(row, "changesIn") == Some("D-FAILMARK") => {
                // D-FAILMARK: no marker for a killed host, a signal, or an exit with neither a result nor an error line.
                assert!(!got.reported_error, "{name}: a changed row has no error line");
                assert_eq!(marker, None, "{name}: marker (was {today:?})");
                changed.push(name.to_string());
            }
            Json::Str(today) => {
                assert!(got.reported_error, "{name}: an unchanged marker row reported an error");
                assert_eq!(marker.as_deref(), Some(today.as_str()), "{name}: marker");
            }
            other => panic!("bad marker {other:?}"),
        }
    }
    assert_eq!(changed.len(), 21, "{changed:#?}");
    eprintln!("D-FAILMARK rows changed ({}):\n{}", changed.len(), changed.join("\n"));
}

fn text_of<'a>(value: &'a Json, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Json::as_str)
}

#[test]
fn collector_edge_cases_beyond_the_fixture() {
    // A signal (no exit code) and a plain exit code leave no marker without an error line, and the failed text is kept.
    let mut collector = HostRunCollector::new(None);
    collector.handle_line(r#"{"type":"progress","stage":"A"}"#);
    let killed = collector.outcome(None, false, "");
    assert_eq!(killed, HostRunOutcome::Failed { exit_code: None, message: "exit code null".into(), stderr: Some(String::new()) });
    assert_eq!(failure_marker_message(&killed, collector.reported_error()), None);
    // With an error line the marker text is the host's message.
    collector.handle_line(r#"{"type":"error","message":"boom"}"#);
    let failed = collector.outcome(Some(1), false, "stderr");
    assert_eq!(failure_marker_message(&failed, collector.reported_error()), Some("boom".into()));
    // Cancel and result never leave a marker.
    assert_eq!(failure_marker_message(&HostRunOutcome::Canceled, true), None);
    assert_eq!(failure_marker_message(&HostRunOutcome::Result(Json::Null), true), None);
    assert_eq!(failure_marker_message(&HostRunOutcome::Ok, true), Some("unexpected host answer (ok)".into()));
}

#[test]
fn host_too_old_regex_is_ported_as_written() {
    assert_eq!(describe_check_failure(Some(2), "Unknown action 'check'", None), "HOST_TOO_OLD");
    assert_eq!(describe_check_failure(Some(2), "x", Some("Usage: WH3AssetHost")), "HOST_TOO_OLD");
    assert_eq!(describe_check_failure(Some(2), "bad", Some("Invalid arguments")), "HOST_TOO_OLD");
    assert_eq!(describe_check_failure(Some(2), "INVALIDARGUMENTS", None), "HOST_TOO_OLD");
    assert_eq!(describe_check_failure(Some(2), "missing --pack option", None), "HOST_TOO_OLD");
    // Any exit-2 message mentioning "unknown" counts (audit 14 #13).
    assert_eq!(describe_check_failure(Some(2), "the pack has an unknown table", None), "HOST_TOO_OLD");
    assert_eq!(describe_check_failure(Some(2), "invalid  arguments", None), "HOST_FAILED");
    assert_eq!(describe_check_failure(Some(1), "unknown", None), "HOST_FAILED");
    assert_eq!(describe_check_failure(None, "unknown", None), "HOST_FAILED");
    assert_eq!(describe_check_failure(Some(2), "boom", Some("crashed")), "HOST_FAILED");
}

#[test]
fn host_argv() {
    assert_eq!(version_args(), ["--version"]);
    assert_eq!(check_dds_args(), ["optimize", "--check-dds"]);
    assert_eq!(optimize_args("req.json", None), ["optimize", "--request", "req.json"]);
    assert_eq!(optimize_args("req.json", Some(0)), ["optimize", "--request", "req.json"]);
    assert_eq!(optimize_args("req.json", Some(4242)), ["optimize", "--request", "req.json", "--parent-pid", "4242"]);
    assert_eq!(check_args("c.json", Some(7)), ["check", "--request", "c.json", "--parent-pid", "7"]);
}

#[test]
fn progress_rows_and_stage_bands() {
    let fixture = fixture(HOST_LINES);
    let rows = items(&fixture, "progress");
    assert_eq!(rows.len(), 8);
    for row in rows {
        let name = text(row, "name");
        let table = if flag(row, "check") { Some(CHECK_STAGE_SECONDS) } else { None };
        let mut tracker = HostProgressTracker::new(table);
        let mut got = Vec::new();
        for stage in items(row, "stages") {
            let stage = stage.as_arr().unwrap();
            let number = |index: usize| match &stage[index] {
                Json::Num(number) => *number,
                other => panic!("bad number {other:?}"),
            };
            got.push(Json::Str(number_to_string(tracker.update(stage[0].as_str().unwrap(), number(1), number(2)))));
        }
        assert_eq!(Json::Arr(got), *field(row, "expectFractions"), "{name}");
        assert_eq!(number_to_string(tracker.finish()), text(row, "expectFinish"), "{name}");
        assert_eq!(number_to_string(tracker.fraction()), text(row, "expectAfterFinish"), "{name}");
    }

    let tables = field(&fixture, "stageTables");
    for (key, table) in [("optimize", STAGE_SECONDS), ("check", CHECK_STAGE_SECONDS)] {
        let expect = items(tables, key);
        assert_eq!(expect.len(), table.len(), "{key} table length");
        for (row, (name, seconds)) in expect.iter().zip(table.iter()) {
            assert_eq!(text(row, "name"), *name);
            assert_eq!(text(row, "seconds"), number_to_string(*seconds), "{name}");
        }
    }

    let bands = items(field(&fixture, "stageBands"), "optimize");
    let mut walker = HostProgressTracker::new(None);
    let mut previous: Option<String> = None;
    for band in bands {
        let name = text(band, "name");
        let base = name.rsplit_once('#').filter(|(_, digits)| !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())).map_or(name, |(base, _)| base);
        if name.ends_with("#2") && previous.as_deref() == Some(base) {
            walker.update("Loading source pack", 0.0, 0.0);
        }
        previous = Some(base.to_string());
        let start = number_to_string(walker.update(base, 0.0, 4.0));
        let end = number_to_string(walker.update(base, 4.0, 4.0));
        assert_eq!((start.as_str(), end.as_str()), (text(band, "start"), text(band, "end")), "{name}");
    }
}

#[test]
fn recorded_run_replay_of_412_lines() {
    let fixture = fixture(HOST_LINES);
    let replay = field(&fixture, "replay");
    let lines: Vec<String> = HOST_STDOUT
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| text(&Json::parse(line).unwrap(), "line").to_string())
        .collect();
    assert_eq!(lines.len() as f64, num(replay, "lineCount"));
    assert_eq!(lines.len(), 412);

    let mut tracker = HostProgressTracker::new(None);
    let mut collector = HostRunCollector::new(None);
    let mut kinds: std::collections::BTreeMap<&str, f64> = std::collections::BTreeMap::new();
    let mut fractions = Vec::new();
    for raw in &lines {
        let parsed = parse_host_line(raw);
        let kind = match &parsed {
            Some(HostLine::Progress(_)) => "progress",
            Some(HostLine::Result(_)) => "result",
            Some(HostLine::Probe(_)) => "probe",
            Some(HostLine::Check(_)) => "check",
            Some(HostLine::Error(_)) => "error",
            None => "unparsed",
        };
        *kinds.entry(kind).or_insert(0.0) += 1.0;
        if let Some(HostLine::Progress(progress)) = &parsed {
            fractions.push(Json::Str(number_to_string(tracker.update(&progress.stage, progress.current, progress.total))));
        }
        collector.handle_line(raw);
    }
    let expected_kinds = field(replay, "kinds").as_obj().unwrap();
    assert_eq!(kinds.len(), expected_kinds.len());
    for (kind, count) in expected_kinds.iter() {
        assert_eq!(Json::Num(kinds[kind.as_str()]), *count, "kind {kind}");
    }
    assert_eq!(Json::Arr(fractions), *field(replay, "progressFractions"));
    assert_eq!(number_to_string(tracker.fraction()), text(replay, "beforeFinish"));
    assert_eq!(number_to_string(tracker.finish()), text(replay, "finish"));
    assert_eq!(collector.outcome(Some(0), false, "").kind(), text(replay, "outcomeKind"));
}

// ---------------------------------------------------------------------------------------------------------------
// Inspection

fn hex_bytes(hex: &str) -> Vec<u8> {
    (0..hex.len() / 2).map(|index| u8::from_str_radix(&hex[index * 2..index * 2 + 2], 16).unwrap()).collect()
}

#[test]
fn inspection_pack_rows() {
    let fixture = fixture(INSPECTION_CASES);
    let rows = items(&fixture, "packs");
    assert_eq!(rows.len(), 34);
    let directory = temp_dir("inspect");
    for (index, row) in rows.iter().enumerate() {
        let name = text(row, "name");
        let path = directory.join(format!("pack-{index}.pack"));
        if let Some(hex) = row.get("hex").and_then(Json::as_str) {
            fs::write(&path, hex_bytes(hex)).unwrap();
        }
        assert_eq!(pack_has_optimizable_visuals(&path), flag(row, "expectOptimizable"), "{name}");
    }
    let _ = fs::remove_dir_all(&directory);
}

#[test]
fn inspection_of_a_directory_or_unreadable_path_is_false() {
    let directory = temp_dir("inspect-dir");
    assert!(!pack_has_optimizable_visuals(&directory));
    assert!(!pack_has_optimizable_visuals(&directory.join("none.pack")));
    let _ = fs::remove_dir_all(&directory);
}

#[test]
fn game_identity_rows() {
    let fixture = fixture(INSPECTION_CASES);
    let rows = items(&fixture, "identities");
    assert_eq!(rows.len(), 7);
    let directory = temp_dir("identity");
    for (index, row) in rows.iter().enumerate() {
        let name = text(row, "name");
        let mut paths = Vec::new();
        for file in items(row, "files") {
            let folder = directory.join(format!("identity-{index}")).join(file.get("dir").and_then(Json::as_str).unwrap_or(""));
            fs::create_dir_all(&folder).unwrap();
            let path = folder.join(text(file, "name"));
            fs::write(&path, vec![1u8; num(file, "size") as usize]).unwrap();
            set_mtime_ms(&path, num(file, "mtimeMs"));
            paths.push(path);
        }
        for missing in items(row, "missing") {
            paths.push(PathBuf::from(missing.as_str().unwrap()));
        }
        assert_eq!(compute_game_identity(&paths), text(row, "expect"), "{name}");
        // The order of the paths does not matter.
        paths.reverse();
        assert_eq!(compute_game_identity(&paths), text(row, "expect"), "{name} reversed");
    }
    let _ = fs::remove_dir_all(&directory);
}

#[test]
fn file_hash_rows() {
    let fixture = fixture(INSPECTION_CASES);
    let rows = items(&fixture, "hashes");
    assert_eq!(rows.len(), 5);
    let directory = temp_dir("hash");
    for (index, row) in rows.iter().enumerate() {
        let bytes: Vec<u8> = match (row.get("text"), row.get("bytes")) {
            (Some(Json::Str(text)), _) => text.as_bytes().to_vec(),
            (_, Some(spec)) => vec![num(spec, "repeat") as u8; num(spec, "size") as usize],
            _ => panic!("bad hash row"),
        };
        let path = directory.join(format!("hash-{index}.bin"));
        fs::write(&path, &bytes).unwrap();
        assert_eq!(hash_file_sha256(&path).unwrap(), text(row, "expect"), "{}", text(row, "name"));
    }
    assert!(hash_file_sha256(&directory.join("missing.bin")).is_err());
    let _ = fs::remove_dir_all(&directory);
}

// ---------------------------------------------------------------------------------------------------------------
// Cache scenarios

const MTIME_FLOOR: f64 = 1_750_000_000_000.0;

/// The escaped length of the TypeScript run's `$SRC` folder, found from the first cache scenario: the entry's meta
/// file holds one real `sourcePath`, `<folder>\Unit_One.pack`, shown as `$SRC/Unit_One.pack` in the fixture text.
fn typescript_source_folder_length() -> usize {
    let scenarios = fixture(CACHE_OPS);
    let files = items(field(&items(&scenarios, "scenarios")[0], "expect"), "files");
    let meta = files.iter().find(|file| text(file, "path").ends_with(".json")).unwrap();
    let size = num(meta, "size") as usize;
    // folder + 2 (`\\`) + name  versus  `$SRC` + 1 (`/`) + name
    size - text(meta, "text").len() + 3
}

fn json_len(text: &str) -> usize {
    Json::Str(text.to_string()).to_json_string().len() - 2
}

/// A fresh `$SRC` folder whose escaped path text (with its separator) is exactly as long as the TypeScript run's, so the
/// byte sizes of the files that embed it (entry meta, failure markers) equal the fixture's.
fn make_source_dir() -> PathBuf {
    let target = typescript_source_folder_length() + 2;
    let base = std::env::temp_dir().join(format!("whmm-s20-src-{}", counter()));
    let separator = std::path::MAIN_SEPARATOR_STR;
    let have = json_len(&format!("{}{separator}", base.display()));
    assert!(have <= target, "the temp folder path is {have} characters, longer than the {target} the fixture sizes need");
    let padded = PathBuf::from(format!("{}{}", base.display(), "_".repeat(target - have)));
    let _ = fs::remove_dir_all(&padded);
    fs::create_dir_all(&padded).unwrap();
    padded
}

fn normalize_text(value: &str, replacements: &[(String, &str)]) -> String {
    let mut result = value.to_string();
    for (real, placeholder) in replacements {
        result = result.replace(real.as_str(), placeholder);
    }
    // `$NAME` followed by a path: every `\` after the placeholder becomes `/`.
    let chars: Vec<char> = result.chars().collect();
    let mut output = String::with_capacity(result.len());
    let mut position = 0;
    while position < chars.len() {
        output.push(chars[position]);
        if chars[position] == '$' {
            let mut end = position + 1;
            while end < chars.len() && chars[end].is_ascii_uppercase() {
                output.push(chars[end]);
                end += 1;
            }
            if end > position + 1 && end < chars.len() && (chars[end] == '\\' || chars[end] == '/') {
                while end < chars.len() && !chars[end].is_whitespace() && chars[end] != '"' {
                    output.push(if chars[end] == '\\' { '/' } else { chars[end] });
                    end += 1;
                }
            }
            position = end;
        } else {
            position += 1;
        }
    }
    output
}

fn map_strings(value: &Json, map: &dyn Fn(&str) -> String) -> Json {
    match value {
        Json::Str(text) => Json::Str(map(text)),
        Json::Arr(items) => Json::Arr(items.iter().map(|item| map_strings(item, map)).collect()),
        Json::Obj(object) => Json::Obj(object.iter().map(|(key, item)| (key.clone(), map_strings(item, map))).collect()),
        other => other.clone(),
    }
}

fn walk(directory: &Path, out: &mut Vec<PathBuf>) {
    let Ok(children) = fs::read_dir(directory) else { return };
    for child in children.flatten() {
        let path = child.path();
        if path.is_dir() {
            walk(&path, out);
        } else {
            out.push(path);
        }
    }
}

struct Harness {
    root: PathBuf,
    src: PathBuf,
    clock: Arc<AtomicI64>,
    cache: WorkshopOptimizerCache,
    replacements: Vec<(String, &'static str)>,
}

fn cache_key(number: i64) -> String {
    format!("{number:032x}")
}

impl Harness {
    fn new(scenario: &Json) -> Self {
        let root = temp_dir("root");
        let src = make_source_dir();
        let clock = Arc::new(AtomicI64::new(1_700_000_000_000));
        let mut replacements = vec![(root.display().to_string(), "$ROOT"), (src.display().to_string(), "$SRC")];
        replacements.sort_by_key(|(real, _)| std::cmp::Reverse(real.len()));
        let harness = Self { cache: Self::make_cache(&root, &clock, scenario), root, src, clock, replacements };
        harness.cache.unpin_all();
        harness
    }

    fn make_cache(root: &Path, clock: &Arc<AtomicI64>, options: &Json) -> WorkshopOptimizerCache {
        let clock = clock.clone();
        let mut cache_options = CacheOptions::new(root);
        cache_options.now = Some(Arc::new(move || clock.load(Ordering::SeqCst) as f64));
        if let Some(Json::Num(budget)) = options.get("budgetBytes") {
            cache_options.budget_bytes = Some(*budget);
        }
        if let Some(Json::Num(maximum)) = options.get("maxEntriesPerSource") {
            cache_options.max_entries_per_source = Some(*maximum);
        }
        WorkshopOptimizerCache::new(cache_options)
    }

    fn resolve(&self, area: &str, relative: &str) -> PathBuf {
        let mut path = if area == "root" { self.root.clone() } else { self.src.clone() };
        for part in relative.split('/') {
            path.push(part);
        }
        path
    }

    /// `$SRC/x` and `$ROOT/x` placeholders to real paths.
    fn to_real(&self, value: &str) -> String {
        for (prefix, area) in [("$SRC/", "src"), ("$ROOT/", "root")] {
            if let Some(rest) = value.strip_prefix(prefix) {
                return self.resolve(area, rest).display().to_string();
            }
        }
        value.to_string()
    }

    fn normalize(&self, value: &str) -> String {
        normalize_text(value, &self.replacements)
    }

    fn normalize_value(&self, value: &Json) -> Json {
        map_strings(value, &|text| self.normalize(text))
    }

    fn apply_clock_mtimes(&self) {
        let clock = self.clock.load(Ordering::SeqCst) as f64;
        for area in [&self.root, &self.src] {
            let mut files = Vec::new();
            walk(area, &mut files);
            for file in files {
                if mtime_ms(&file) > MTIME_FLOOR {
                    set_mtime_ms(&file, clock);
                }
            }
        }
    }

    /// Every file under the cache root: path, size, read-only flag, first byte of packs, text and parsed json of the rest.
    fn dump_root(&self) -> Json {
        let mut files = Vec::new();
        walk(&self.root, &mut files);
        let alias_count = files.iter().filter(|file| file.strip_prefix(&self.root).unwrap().starts_with("aliases")).count();
        let mut relatives: Vec<(String, PathBuf)> = files
            .into_iter()
            .map(|file| (file.strip_prefix(&self.root).unwrap().components().map(|part| part.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/"), file))
            .collect();
        relatives.sort_by(|first, second| whmm_core::js::cmp_utf16(&first.0, &second.0));
        let mut dump = Vec::new();
        for (relative, full) in relatives {
            let stats = fs::metadata(&full).unwrap();
            let mut entry = JsonObject::new();
            entry.insert("path", Json::from(relative.as_str()));
            entry.insert("size", Json::Num(stats.len() as f64));
            entry.insert("readOnly", Json::Bool(stats.permissions().readonly()));
            let bytes = fs::read(&full).unwrap();
            if relative.ends_with(".pack") {
                entry.insert("firstByte", bytes.first().map_or(Json::Null, |byte| Json::Num(f64::from(*byte))));
            } else if !relative.starts_with("aliases/") || alias_count <= 40 {
                let raw = String::from_utf8_lossy(&bytes).into_owned();
                let parsed = if relative.ends_with(".json") { Json::parse(&raw).ok() } else { None };
                match parsed {
                    Some(parsed) => {
                        // The writer's text must be the canonical JSON text of what it holds.
                        assert_eq!(raw, parsed.to_json_string(), "{relative} is not canonical JSON text");
                        let normalized = self.normalize_value(&parsed);
                        entry.insert("json", normalized.clone());
                        entry.insert("text", Json::Str(self.normalize(&normalized.to_json_string())));
                    }
                    None => {
                        entry.insert("text", Json::Str(self.normalize(&raw)));
                    }
                }
            }
            dump.push(Json::Obj(entry));
        }
        Json::Arr(dump)
    }

    fn key_of(step: &Json, name: &str) -> String {
        text(step, name).to_string()
    }

    fn run_step(&mut self, step: &Json) -> Json {
        if let Some(Json::Num(at)) = step.get("at") {
            self.clock.store(*at as i64, Ordering::SeqCst);
        }
        let op = text(step, "op");
        let mut result = Json::Null;
        match op {
            "newCache" => {
                self.cache = Self::make_cache(&self.root, &self.clock, step);
                // A new TypeScript instance starts without pins; handles on one root share them here.
                self.cache.unpin_all();
            }
            "add" => {
                self.cache.ensure_directories().unwrap();
                let id = num(step, "id") as i64;
                let name = text(step, "name");
                let source_path = self.resolve("src", name);
                if !flag(step, "missing") {
                    fs::write(&source_path, "source").unwrap();
                }
                let temporary = self.cache.new_temp_path(&format!("{id}.pack"));
                let bytes = step.get("bytes").map_or(10, |_| num(step, "bytes") as usize);
                fs::write(&temporary, vec![id as u8; bytes]).unwrap();
                let meta = CommitMeta {
                    source_name: name.to_string(),
                    source_path: source_path.display().to_string(),
                    profile: step.get("profile").and_then(Json::as_str).unwrap_or("p").to_string(),
                    ..CommitMeta::default()
                };
                self.cache.commit(&cache_key(id), &temporary, &meta, None).unwrap();
                fs::write(self.cache.report_path_for(name), "report").unwrap();
                self.cache.unpin_all();
            }
            "commit" => {
                self.cache.ensure_directories().unwrap();
                let key = Self::key_of(step, "key");
                let temporary = self.cache.new_temp_path(&format!("{key}.pack"));
                let fill = step.get("fill").map_or(7, |_| num(step, "fill") as u8);
                fs::write(&temporary, vec![fill; num(step, "bytes") as usize]).unwrap();
                let meta = CommitMeta {
                    source_name: text(step, "sourceName").to_string(),
                    source_path: self.to_real(text(step, "sourcePath")),
                    profile: text(step, "profile").to_string(),
                    host_version: step.get("hostVersion").and_then(Json::as_str).map(str::to_string),
                    output_version: step.get("outputVersion").map(|_| num(step, "outputVersion")),
                    relevant_consumers: step.get("relevantConsumers").map(|_| items(step, "relevantConsumers").iter().map(|path| path.as_str().unwrap().to_string()).collect()),
                    summary: step.get("summary").cloned(),
                };
                let report = step.get("report").and_then(Json::as_str).map(|report| PathBuf::from(self.to_real(report)));
                let pack = self.cache.commit(&key, &temporary, &meta, report.as_deref()).unwrap();
                if flag(step, "unpinAfter") {
                    self.cache.unpin_all();
                }
                let mut object = JsonObject::new();
                object.insert("packPath", Json::Str(pack.display().to_string()));
                result = Json::Obj(object);
            }
            "writeFile" => {
                let file = self.resolve(text(step, "area"), text(step, "path"));
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                if file.exists() {
                    #[allow(clippy::permissions_set_readonly_false)]
                    {
                        let mut permissions = fs::metadata(&file).unwrap().permissions();
                        permissions.set_readonly(false);
                        fs::set_permissions(&file, permissions).unwrap();
                    }
                }
                let bytes = match step.get("fill") {
                    Some(fill) => vec![num(fill, "byte") as u8; num(fill, "size") as usize],
                    None => step.get("text").and_then(Json::as_str).unwrap_or("").as_bytes().to_vec(),
                };
                fs::write(&file, bytes).unwrap();
            }
            "removeFile" => {
                let file = self.resolve(text(step, "area"), text(step, "path"));
                let _ = fs::remove_file(&file).or_else(|_| fs::remove_dir_all(&file));
            }
            "setMtime" => set_mtime_ms(&self.resolve(text(step, "area"), text(step, "path")), num(step, "mtimeMs")),
            "lookup" => {
                if let Some(hit) = self.cache.lookup(text(step, "key")) {
                    let mut object = JsonObject::new();
                    object.insert("packPath", Json::Str(hit.pack_path.display().to_string()));
                    object.insert("meta", hit.meta.to_json());
                    result = Json::Obj(object);
                }
            }
            "lookupFailure" => result = self.cache.lookup_failure(text(step, "key")).unwrap_or(Json::Null),
            "recordFailure" => {
                let source = step.get("source").map(|source| (text(source, "name").to_string(), self.to_real(text(source, "path"))));
                self.cache.record_failure(text(step, "key"), text(step, "message"), source.as_ref().map(|(name, path)| (name.as_str(), path.as_str()))).unwrap();
            }
            "resolveAlias" => result = self.cache.resolve_alias(text(step, "key")).map_or(Json::Null, Json::Str),
            "writeAlias" => self.cache.write_alias(text(step, "exact"), text(step, "narrow")).unwrap(),
            "pin" => self.cache.pin(text(step, "key")),
            "unpinAll" => self.cache.unpin_all(),
            "evict" => result = Json::Arr(self.cache.evict().into_iter().map(Json::Str).collect()),
            "housekeep" => {
                let missing: Option<Vec<String>> = step.get("missing").map(|_| items(step, "missing").iter().map(|path| self.to_real(path.as_str().unwrap())).collect());
                let outcome = match &missing {
                    Some(missing) => self.cache.housekeep(&|path| !missing.iter().any(|gone| gone == path)),
                    None => self.cache.housekeep_default(),
                };
                result = outcome.to_json();
            }
            "cleanTemp" => self.cache.clean_temp(step.get("olderThanMs").map_or(15.0 * 60.0 * 1000.0, |_| num(step, "olderThanMs"))),
            "getInfo" => {
                let info = self.cache.get_info();
                let mut object = JsonObject::new();
                object.insert("size", Json::Num(info.size));
                object.insert("entryCount", Json::Num(info.entry_count as f64));
                object.insert("hasContents", Json::Bool(info.has_contents));
                result = Json::Obj(object);
            }
            "clear" => self.cache.clear().unwrap(),
            "listEntries" => {
                let mut entries = self.cache.list_entries();
                entries.sort_by(|first, second| first.key().cmp(second.key()));
                result = Json::Arr(entries.iter().map(|entry| entry.to_json()).collect());
            }
            "listReportNames" => {
                let mut names = self.cache.list_report_names();
                names.sort();
                result = Json::Arr(names.into_iter().map(Json::Str).collect());
            }
            "files" => result = self.dump_root(),
            "reportPathFor" => result = Json::Str(self.cache.report_path_for(text(step, "name")).display().to_string()),
            "removeLegacy" => result = Json::Bool(remove_legacy_user_data_cache(&self.resolve("src", "userdata")).unwrap()),
            "failRmOnce" => self.cache.fail_next_pack_removal(text(step, "suffix")),
            other => panic!("unknown step {other}"),
        }
        self.apply_clock_mtimes();
        self.normalize_value(&result)
    }
}

fn run_scenarios(fixture_text: &str, expected_count: usize) {
    let scenarios = fixture(fixture_text);
    let rows = items(&scenarios, "scenarios");
    assert_eq!(rows.len(), expected_count);
    for scenario in rows {
        let name = text(scenario, "name");
        let mut harness = Harness::new(scenario);
        let expect = field(scenario, "expect");
        let expected_results = items(expect, "results");
        let steps = items(scenario, "steps");
        assert_eq!(steps.len(), expected_results.len(), "{name}");
        for (index, step) in steps.iter().enumerate() {
            let got = harness.run_step(step);
            let want = &expected_results[index];
            assert_eq!(text(want, "op"), text(step, "op"), "{name} step {index}");
            assert_eq!(got, *field(want, "result"), "{name} step {index} ({})", text(step, "op"));
        }
        assert_eq!(harness.dump_root(), *field(expect, "files"), "{name}: files");
        let _ = fs::remove_dir_all(&harness.root);
        let _ = fs::remove_dir_all(&harness.src);
    }
}

#[test]
fn cache_ops_scenarios() {
    run_scenarios(CACHE_OPS, 15);
}

#[test]
fn housekeep_scenarios() {
    run_scenarios(HOUSEKEEP_CASES, 12);
}

fn housekeeping_result(value: &Json) -> HousekeepingResult {
    let removed = field(value, "removed");
    let mut result = HousekeepingResult::default();
    for (index, reason) in HousekeepingReason::ALL.iter().enumerate() {
        let item = field(removed, reason.label());
        result.removed[index] = RemovedCount { count: num(item, "count"), bytes: num(item, "bytes") };
    }
    result.skipped = num(value, "skipped");
    result
}

#[test]
fn housekeeping_line_format_rows() {
    let fixture = fixture(HOUSEKEEP_CASES);
    let rows = items(&fixture, "format");
    assert_eq!(rows.len(), 20);
    for row in rows {
        let result = housekeeping_result(field(row, "result"));
        let expect = match field(row, "expect") {
            Json::Null => None,
            Json::Str(line) => Some(line.clone()),
            other => panic!("bad expectation {other:?}"),
        };
        assert_eq!(format_housekeeping_line(&result), expect, "{:?}", field(row, "result"));
        assert_eq!(result.to_json(), *field(row, "result"));
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Cache: Rust-only edges

fn simple_cache(tag: &str) -> (WorkshopOptimizerCache, PathBuf) {
    let root = temp_dir(tag);
    (WorkshopOptimizerCache::new(CacheOptions::new(&root)), root)
}

fn add_entry(cache: &WorkshopOptimizerCache, key: &str, source: &Path) {
    let temporary = cache.new_temp_path("x.pack");
    cache.ensure_directories().unwrap();
    fs::write(&temporary, b"packbytes").unwrap();
    let meta = CommitMeta { source_name: "x.pack".into(), source_path: source.display().to_string(), profile: "p".into(), ..CommitMeta::default() };
    cache.commit(key, &temporary, &meta, None).unwrap();
}

#[test]
fn handles_on_one_root_share_one_mutex_and_pins() {
    let root = temp_dir("shared");
    let first = WorkshopOptimizerCache::new(CacheOptions::new(&root));
    // The same root spelled differently (case, separators, trailing separator) is the same cache.
    let spelled = PathBuf::from(format!("{}{}", root.display().to_string().to_uppercase(), std::path::MAIN_SEPARATOR));
    let second = WorkshopOptimizerCache::new(CacheOptions::new(&spelled));
    let other_root = temp_dir("shared-other");
    let third = WorkshopOptimizerCache::new(CacheOptions::new(&other_root));
    assert!(first.shares_state_with(&second));
    assert!(!first.shares_state_with(&third));

    // A pin through one handle protects the entry from the other handle's eviction.
    let source = root.join("src.pack");
    fs::write(&source, "s").unwrap();
    let mut options = CacheOptions::new(&root);
    options.max_entries_per_source = Some(1.0);
    let evicting = WorkshopOptimizerCache::new(options);
    add_entry(&first, &cache_key(1), &source);
    add_entry(&first, &cache_key(2), &source);
    assert!(evicting.evict().is_empty(), "both entries are pinned through the shared state");
    assert_eq!(evicting.list_entries().len(), 2);
    first.unpin_all();
    assert_eq!(evicting.evict().len(), 1);
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&other_root);
}

#[test]
fn registry_state_is_dropped_with_the_last_handle() {
    let root = temp_dir("registry");
    let before = super::cache::live_state_count();
    let cache = WorkshopOptimizerCache::new(CacheOptions::new(&root));
    assert!(super::cache::live_state_count() > before);
    drop(cache);
    let again = WorkshopOptimizerCache::new(CacheOptions::new(&root));
    again.pin(&cache_key(1));
    drop(again);
    // A new handle starts without the pins of the dropped one.
    let fresh = WorkshopOptimizerCache::new(CacheOptions::new(&root));
    let source = root.join("s.pack");
    fs::write(&source, "s").unwrap();
    add_entry(&fresh, &cache_key(1), &source);
    fresh.unpin_all();
    assert_eq!(fresh.evict().len(), 0);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn write_alias_is_atomic_and_leaves_no_temporary_file() {
    let (cache, root) = simple_cache("alias");
    cache.write_alias(&cache_key(10), &cache_key(11)).unwrap();
    cache.write_alias(&cache_key(10), &cache_key(12)).unwrap();
    assert_eq!(cache.resolve_alias(&cache_key(10)), Some(cache_key(12)));
    let names: Vec<String> = fs::read_dir(cache.aliases_directory()).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(names, [format!("{}.txt", cache_key(10))]);
    assert_eq!(fs::read_to_string(cache.aliases_directory().join(&names[0])).unwrap(), cache_key(12));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn committed_pack_is_read_only_and_a_lookup_puts_the_flag_back() {
    let (cache, root) = simple_cache("readonly");
    let source = root.join("s.pack");
    fs::write(&source, "s").unwrap();
    add_entry(&cache, &cache_key(1), &source);
    let pack = root.join("entries").join(format!("{}.pack", cache_key(1)));
    assert!(fs::metadata(&pack).unwrap().permissions().readonly());
    #[allow(clippy::permissions_set_readonly_false)]
    {
        let mut permissions = fs::metadata(&pack).unwrap().permissions();
        permissions.set_readonly(false);
        fs::set_permissions(&pack, permissions).unwrap();
    }
    assert!(cache.lookup(&cache_key(1)).is_some());
    assert!(fs::metadata(&pack).unwrap().permissions().readonly());
    // Committing over a read-only entry and clearing the whole cache both work.
    add_entry(&cache, &cache_key(1), &source);
    cache.clear().unwrap();
    assert!(!root.exists());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn lookup_keeps_unknown_meta_fields_and_their_order() {
    let (cache, root) = simple_cache("meta-passthrough");
    cache.ensure_directories().unwrap();
    let key = cache_key(3);
    fs::write(root.join("entries").join(format!("{key}.pack")), b"abc").unwrap();
    let meta = format!(r#"{{"zzz":[1,2],"key":"{key}","size":3,"createdAt":1,"sourceName":"a","sourcePath":"b","profile":"p","aaa":{{"x":1.5}}}}"#);
    fs::write(root.join("entries").join(format!("{key}.json")), &meta).unwrap();
    assert!(cache.lookup(&key).is_some());
    let written = fs::read_to_string(root.join("entries").join(format!("{key}.json"))).unwrap();
    // `lastUsed` was missing, so JS appends it at the end; everything else keeps its place.
    assert!(written.starts_with(r#"{"zzz":[1,2],"key":""#), "{written}");
    assert!(written.contains(r#""aaa":{"x":1.5},"lastUsed":"#), "{written}");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn default_source_check_treats_a_missing_file_on_an_existing_drive_as_gone() {
    let directory = temp_dir("source-exists");
    let file = directory.join("a.pack");
    fs::write(&file, "x").unwrap();
    assert!(default_source_exists(&file.display().to_string()));
    assert!(!default_source_exists(&directory.join("gone.pack").display().to_string()));
    // A root that does not exist at all (an unplugged drive or share) counts as present.
    assert!(default_source_exists(r"\\whmm-s20-no-such-server\share\x.pack"));
    let _ = fs::remove_dir_all(&directory);
}

#[test]
fn cache_constants_and_report_names() {
    let (cache, root) = simple_cache("report-names");
    assert_eq!(cache.report_path_for("dir/sub\\Mod.pack"), root.join("reports").join("Mod.pack.report.txt"));
    assert_eq!(super::cache::OPTIMIZER_CACHE_EXPIRY_MS, 2_592_000_000.0);
    assert_eq!(super::cache::DEFAULT_OPTIMIZER_CACHE_BUDGET_BYTES, 12_884_901_888.0);
    assert!(super::cache::safe_key(&"a".repeat(16)));
    assert!(super::cache::safe_key(&"0".repeat(64)));
    assert!(!super::cache::safe_key(&"a".repeat(15)));
    assert!(!super::cache::safe_key(&"a".repeat(65)));
    assert!(!super::cache::safe_key(&format!("{}A", "a".repeat(16))));
    let _ = fs::remove_dir_all(&root);
}
