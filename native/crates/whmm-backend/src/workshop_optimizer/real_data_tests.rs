//! Real-data parity against the TypeScript oracle (`s20/ts-oracle-8c182c1a.tar.zst`, S20-0), Windows only and
//! `#[ignore]`: it reads the user's own game and Workshop packs (read only). Unpack the archive to a temp folder, then
//!
//! ```text
//! $env:WHMM_S20_ORACLE = "<folder>\oracle.json"   # inputs.json sits next to it
//! cargo test -p whmm-backend real_data -- --ignored --nocapture
//! ```
//!
//! For every pack it recomputes the optimizable flag, `mtimeMs` (via `node_mtime_ms`), the four keys over the oracle's
//! fixed and neighbour consumers, and the game identity and schema digest once. A pack whose size or mtime changed
//! since the oracle was made is counted as drift (its keys are expected to differ); anything else that differs is an
//! unexpected difference and fails the test. The whole computation runs twice and the two runs must be equal.
#![cfg(windows)]

use std::fs;
use std::path::{Path, PathBuf};

use whmm_core::js::{cmp_utf16, node_mtime_ms};
use whmm_core::json::Json;

use super::inspect::{compute_game_identity, hash_file_sha256, pack_has_optimizable_visuals};
use super::key::{build_exact_key, build_narrow_key, KeyBase, KeyedConsumer, OptionValue};

fn load(path: &Path) -> Json {
    Json::parse(&fs::read_to_string(path).unwrap()).unwrap()
}

fn text<'a>(value: &'a Json, key: &str) -> &'a str {
    value.get(key).and_then(Json::as_str).unwrap_or_else(|| panic!("missing string {key}"))
}

fn number(value: &Json, key: &str) -> f64 {
    match value.get(key) {
        Some(Json::Num(number)) => *number,
        other => panic!("missing number {key}: {other:?}"),
    }
}

struct Stat {
    size: f64,
    mtime_ms: f64,
}

fn stat(path: &str) -> Option<Stat> {
    let metadata = fs::metadata(path).ok()?;
    Some(Stat { size: metadata.len() as f64, mtime_ms: node_mtime_ms(metadata.modified().ok()?)? })
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

#[derive(Default, PartialEq, Debug)]
struct Report {
    packs: usize,
    optimizable: usize,
    drift: Vec<String>,
    unexpected: Vec<String>,
    identity: String,
    schema_digest: String,
    /// One line per pack: the full recomputed result, to compare two runs.
    lines: Vec<String>,
}

fn compute(oracle: &Json, inputs: &Json) -> Report {
    let mut report = Report::default();

    let identity_packs: Vec<PathBuf> = oracle.get("gameIdentity").and_then(|identity| identity.get("packs")).and_then(Json::as_arr).unwrap().iter().map(|pack| PathBuf::from(text(pack, "path"))).collect();
    report.identity = compute_game_identity(&identity_packs);
    let oracle_identity = text(oracle.get("gameIdentity").unwrap(), "digest");
    if report.identity != oracle_identity {
        report.unexpected.push(format!("game identity {} != oracle {}", report.identity, oracle_identity));
    }
    let schema_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../schema/schema_wh3.json.zst");
    report.schema_digest = hash_file_sha256(&schema_path).unwrap_or_else(|_| "none".to_string());
    if report.schema_digest != text(oracle, "schemaDigest") {
        report.unexpected.push(format!("schema digest {} != oracle {}", report.schema_digest, text(oracle, "schemaDigest")));
    }

    let options: Vec<(String, OptionValue)> = inputs
        .get("options")
        .and_then(Json::as_obj)
        .unwrap()
        .iter()
        .map(|(name, value)| match value {
            Json::Bool(flag) => (name.clone(), OptionValue::Bool(*flag)),
            Json::Str(text) => (name.clone(), OptionValue::Text(text.clone())),
            other => panic!("bad option {other:?}"),
        })
        .collect();
    let fixed: Vec<KeyedConsumer> = inputs
        .get("fixedConsumers")
        .and_then(Json::as_arr)
        .unwrap()
        .iter()
        .map(|consumer| KeyedConsumer {
            path: units(text(consumer, "path")),
            size: number(consumer, "size"),
            mtime_ms: number(consumer, "mtimeMs"),
            before_source: matches!(consumer.get("beforeSource"), Some(Json::Bool(true))),
        })
        .collect();

    let packs = oracle.get("packs").and_then(Json::as_arr).unwrap();
    // The neighbours come from the oracle's list order, with their stats read now.
    let current: Vec<Option<Stat>> = packs.iter().map(|pack| stat(text(pack, "path"))).collect();
    let consumer_of = |index: usize, before_source: bool| -> Option<KeyedConsumer> {
        let stat = current.get(index)?.as_ref()?;
        Some(KeyedConsumer { path: units(text(&packs[index], "path")), size: stat.size, mtime_ms: stat.mtime_ms, before_source })
    };

    for (index, pack) in packs.iter().enumerate() {
        report.packs += 1;
        let path = text(pack, "path");
        let Some(now) = &current[index] else {
            report.drift.push(format!("{path}: gone"));
            continue;
        };
        let optimizable = pack_has_optimizable_visuals(Path::new(path));
        if optimizable {
            report.optimizable += 1;
        }
        let mut line = format!("{path}|{}|{}|{optimizable}", now.size, now.mtime_ms.to_bits());

        let changed = now.size != number(pack, "size") || now.mtime_ms != number(pack, "mtimeMs");
        if changed {
            report.drift.push(format!("{path}: size/mtime changed since the oracle"));
        } else if optimizable != matches!(pack.get("optimizable"), Some(Json::Bool(true))) {
            report.unexpected.push(format!("{path}: optimizable {optimizable}"));
        }

        let name = Path::new(path).file_name().unwrap().to_string_lossy().into_owned();
        let base = KeyBase {
            profile: text(inputs, "profile").to_string(),
            options: options.clone(),
            source_name: units(&name),
            source_size: now.size,
            source_mtime_ms: now.mtime_ms,
            output_version: number(inputs, "outputVersion"),
            scan_version: number(inputs, "scanVersion"),
            game_identity: text(inputs, "gameIdentity").to_string(),
            schema_digest: text(inputs, "schemaDigest").to_string(),
        };
        let previous: Vec<KeyedConsumer> = index.checked_sub(1).and_then(|previous| consumer_of(previous, true)).into_iter().collect();
        let next: Vec<KeyedConsumer> = consumer_of(index + 1, false).into_iter().collect();
        let neighbours: Vec<KeyedConsumer> = previous.iter().chain(next.iter()).cloned().collect();
        let keys = [
            ("fixedExactKey", build_exact_key(&base, &fixed)),
            ("fixedNarrowKey", build_narrow_key(&base, &fixed[..2])),
            ("neighbourExactKey", build_exact_key(&base, &neighbours)),
            ("neighbourNarrowKey", build_narrow_key(&base, &previous)),
        ];
        // The neighbour keys also depend on the neighbours' own stats: only compare when none of the three drifted.
        let neighbour_drift = [index.checked_sub(1), Some(index), Some(index + 1)].into_iter().flatten().any(|at| match (current.get(at), packs.get(at)) {
            (Some(Some(now)), Some(pack)) => now.size != number(pack, "size") || now.mtime_ms != number(pack, "mtimeMs"),
            (Some(None), _) => true,
            _ => false,
        });
        for (label, key) in keys {
            let key = key.unwrap_or_default();
            line.push_str(&format!("|{key}"));
            let own = label.starts_with("fixed");
            if (own && !changed || !own && !neighbour_drift) && key != text(pack, label) {
                report.unexpected.push(format!("{path}: {label} {key} != {}", text(pack, label)));
            }
        }
        report.lines.push(line);
    }
    report.drift.sort_by(|first, second| cmp_utf16(first, second));
    report
}

#[test]
#[ignore = "reads the real game and Workshop packs; set WHMM_S20_ORACLE to the unpacked oracle.json"]
fn real_data_parity_with_the_typescript_oracle() {
    let Ok(oracle_path) = std::env::var("WHMM_S20_ORACLE") else {
        panic!("set WHMM_S20_ORACLE to the unpacked oracle.json");
    };
    let oracle_path = PathBuf::from(oracle_path);
    let oracle = load(&oracle_path);
    let inputs = load(&oracle_path.with_file_name("inputs.json"));

    let first = compute(&oracle, &inputs);
    let second = compute(&oracle, &inputs);
    eprintln!(
        "run 1: {} packs, {} optimizable (oracle {}), identity {}, schema {}, drift {}, unexpected differences {}",
        first.packs,
        first.optimizable,
        number(&oracle, "optimizableCount"),
        first.identity,
        first.schema_digest,
        first.drift.len(),
        first.unexpected.len()
    );
    for line in first.drift.iter().take(20) {
        eprintln!("  drift: {line}");
    }
    for line in first.unexpected.iter().take(20) {
        eprintln!("  UNEXPECTED: {line}");
    }
    eprintln!("run 2: {} packs, {} optimizable, unexpected differences {}; runs equal: {}", second.packs, second.optimizable, second.unexpected.len(), first == second);
    assert!(first.unexpected.is_empty(), "unexpected differences: {:#?}", first.unexpected);
    assert_eq!(first, second, "two runs differ");
}
