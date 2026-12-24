// Frozen fixtures: the Vitest writers of the recorded TypeScript answers under `test/` were removed with Electron
// (tag `last-electron`). Do not edit a golden to make a test pass.
use serde_json::{Value, json};
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use super::policy::{LARGE_FILE_BYTES, RIGID_MIN_BYTES, SAMPLE_BYTES, threshold};
use crate::events::EventSink;
use crate::{Backend, NullSink};

fn fixture() -> Value {
    serde_json::from_str(include_str!(
        "../../../../../test/fixtures/s21CompressionDecisionGolden.json"
    ))
    .unwrap()
}
fn transaction_fixture() -> Value {
    serde_json::from_str(include_str!(
        "../../../../../test/fixtures/s21CompressTransactionFailureGolden.json"
    ))
    .unwrap()
}
fn temp() -> PathBuf {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let path = std::env::temp_dir().join(format!(
        "whmm-s21-rust-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&path);
    fs::create_dir_all(&path).unwrap();
    path
}
fn pack(path: &std::path::Path) {
    let rows: Vec<(&str, Vec<u8>, bool)> = vec![
        (
            "already.foo",
            vec![0x04, 0x22, 0x4d, 0x18, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            true,
        ),
        ("audio\\song.wem", vec![0; 8192], false),
        ("audio\\song.bnk", vec![0; 8192], false),
        ("video\\clip.ca_vp8", vec![0; 8192], false),
        ("reserved.rpfm_reserved", vec![0; 8192], false),
        ("vanilla.van", vec![0; 8192], false),
        ("small.foo", vec![0; 4095], false),
        (
            "tiny.rigid_model_v2",
            vec![0; (RIGID_MIN_BYTES - 1) as usize],
            false,
        ),
        ("accepted.foo", vec![0; 8192], false),
    ];
    let mut index = Vec::new();
    let mut payload = Vec::new();
    for (name, data, compressed) in &rows {
        index.extend_from_slice(&(data.len() as u32).to_le_bytes());
        index.push(u8::from(*compressed));
        index.extend_from_slice(name.as_bytes());
        index.push(0);
        payload.extend_from_slice(data);
    }
    let mut header = vec![0; 28];
    header[..4].copy_from_slice(b"PFH5");
    header[16..20].copy_from_slice(&(rows.len() as u32).to_le_bytes());
    header[20..24].copy_from_slice(&(index.len() as u32).to_le_bytes());
    header[24..28].copy_from_slice(&0x7fff_ffffu32.to_le_bytes());
    let mut bytes = header;
    bytes.extend(index);
    bytes.extend(payload);
    fs::write(path, bytes).unwrap();
}

#[test]
fn s21_policy_constants_match_frozen_legacy_golden() {
    let f = fixture();
    let bands = f["eligibilityBands"].as_array().unwrap();
    for band in bands {
        let n = band["bytes"].as_u64().unwrap();
        let expected = band["maximumRatioPercent"].as_f64();
        assert_eq!(threshold(n), expected, "size band {n}");
    }
    assert_eq!(f["rigidModelMinimumBytes"], RIGID_MIN_BYTES);
    assert_eq!(f["largeFileSampleThresholdBytes"], LARGE_FILE_BYTES);
    assert_eq!(f["largeFileSampleBytes"], SAMPLE_BYTES);
}

#[tokio::test]
async fn normal_backend_command_api_replays_decision_and_output_goldens() {
    let root = temp();
    let input = root.join("decisions.pack");
    let output = root.join("compressed.pack");
    let csv = root.join("guardrail.csv");
    pack(&input);
    fs::write(&csv,"extension,total_files,NONE_count,LZ4_count,ZSTD_count,UNKNOWN_count,NONE_percent\n.van,1,1,0,0,0,100\n.foo,1,0,1,0,0,0\n").unwrap();
    let backend = Backend::new("test", Arc::new(NullSink));
    let analyze =
        json!({"packs":[input.to_string_lossy()],"csvPath":csv.to_string_lossy()}).to_string();
    let reply: Value = serde_json::from_str(
        &backend
            .call("pack_compression_analyze", &analyze, Some("s21-analyze"))
            .await
            .unwrap(),
    )
    .unwrap();
    let pack = reply["packs"][0].clone();
    let actual=pack["fileResults"].as_array().unwrap().iter().map(|f|{let mut v=json!({"fileName":f["fileName"],"status":f["status"],"skipReason":f.get("skipReason").cloned().unwrap_or(Value::Null)});if let Some(c)=f.get("selectedCodec"){v["selectedCodec"]=c.clone();}v}).collect::<Vec<_>>();
    assert_eq!(Value::Array(actual), fixture()["decisions"]);
    assert_eq!(pack["testedCount"], fixture()["counts"]["testedCount"]);
    assert_eq!(pack["skippedCount"], fixture()["counts"]["skippedCount"]);
    assert_eq!(pack["acceptedCount"], fixture()["counts"]["acceptedCount"]);
    assert_eq!(pack["errorCount"], fixture()["counts"]["errorCount"]);
    let retry: Value = serde_json::from_str(
        &backend
            .call(
                "pack_compression_analyze",
                &analyze,
                Some("s21-analyze-retry"),
            )
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(retry["packs"][0]["success"], true, "{retry}");
    let args=json!({"packPath":input.to_string_lossy(),"includeRigidModelV2":false,"allowNoEligible":false,"backup":null,"outputPath":output.to_string_lossy(),"csvPath":csv.to_string_lossy()}).to_string();
    let compressed: Value = serde_json::from_str(
        &backend
            .call("pack_compression_compress", &args, Some("s21-compress"))
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(compressed["success"], true, "{compressed}");
    assert_eq!(
        whmm_core::sha256::sha256_hex(&fs::read(&output).unwrap()),
        fixture()["compressedPackSha256"]
    );
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn output_parent_failure_leaves_source_and_temp_topology_unchanged() {
    let root = temp();
    let input = root.join("decisions.pack");
    let csv = root.join("guardrail.csv");
    let bad_parent = root.join("not-a-directory");
    pack(&input);
    fs::write(&csv,"extension,total_files,NONE_count,LZ4_count,ZSTD_count,UNKNOWN_count,NONE_percent\n.van,1,1,0,0,0,100\n.foo,1,0,1,0,0,0\n").unwrap();
    fs::write(&bad_parent, b"blocker").unwrap();
    let before = fs::read(&input).unwrap();
    let backend = Backend::new("test", Arc::new(NullSink));
    let args=json!({"packPath":input.to_string_lossy(),"includeRigidModelV2":false,"allowNoEligible":false,"backup":null,"outputPath":bad_parent.join("compressed.pack").to_string_lossy(),"csvPath":csv.to_string_lossy()}).to_string();
    let reply: Value = serde_json::from_str(
        &backend
            .call("pack_compression_compress", &args, Some("s21-temp-failure"))
            .await
            .unwrap(),
    )
    .unwrap();
    let expected = transaction_fixture()["temporaryCreationFailure"].clone();
    assert_eq!(reply["success"], false);
    assert!(reply["error"].as_str().is_some_and(|s| !s.is_empty()));
    assert_eq!(fs::read(&input).unwrap(), before);
    assert_eq!(expected["sourceRestored"], true);
    assert_eq!(expected["temporaryFiles"], json!([]));
    assert_eq!(expected["backupFiles"], json!([]));
    let leftovers = fs::read_dir(&root)
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".tmp"))
        .collect::<Vec<_>>();
    assert!(leftovers.is_empty());
    fs::remove_dir_all(root).unwrap();
}

struct CancelOnFirstEvent {
    backend: Mutex<Option<Backend>>,
    events: Mutex<Vec<Value>>,
}

impl EventSink for CancelOnFirstEvent {
    fn emit(&self, name: &str, payload_json: String) {
        if name != "pack_compression_progress" {
            return;
        }
        let payload = serde_json::from_str(&payload_json).unwrap();
        self.events.lock().unwrap().push(payload);
        if self.events.lock().unwrap().len() == 1 {
            if let Some(backend) = self.backend.lock().unwrap().as_ref() {
                backend.cancel("s21-cancel-before-work");
            }
        }
    }
}

#[tokio::test]
async fn cancellation_before_analysis_leaves_input_unchanged() {
    let root = temp();
    let input = root.join("cancel.pack");
    let csv = root.join("guardrail.csv");
    pack(&input);
    fs::write(
        &csv,
        "extension,total_files,NONE_count,LZ4_count,ZSTD_count,UNKNOWN_count,NONE_percent\n.foo,1,0,1,0,0,0\n",
    )
    .unwrap();
    let original = fs::read(&input).unwrap();
    let sink = Arc::new(CancelOnFirstEvent {
        backend: Mutex::new(None),
        events: Mutex::new(Vec::new()),
    });
    let backend = Backend::new("test", sink.clone());
    *sink.backend.lock().unwrap() = Some(backend.clone());

    let args =
        json!({"packs":[input.to_string_lossy()],"csvPath":csv.to_string_lossy()}).to_string();
    let reply: Value = serde_json::from_str(
        &backend
            .call(
                "pack_compression_analyze",
                &args,
                Some("s21-cancel-before-work"),
            )
            .await
            .unwrap(),
    )
    .unwrap();

    assert_eq!(reply["status"], "canceled");
    assert_eq!(fs::read(&input).unwrap(), original);
    let events = sink.events.lock().unwrap();
    assert_eq!(events.first().unwrap()["phase"], "starting");
    assert_eq!(events.last().unwrap()["phase"], "canceled");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn rollback_rename_failure_falls_back_to_copy_and_restores_source() {
    let root = temp();
    let target = root.join("source.pack");
    let temp_path = root.join("replacement.tmp");
    let original = b"original bytes";
    fs::write(&target, original).unwrap();
    fs::write(&temp_path, b"replacement bytes").unwrap();
    let expected = transaction_fixture()["rollbackRenameFallback"].clone();
    let calls = std::sync::atomic::AtomicUsize::new(0);
    let ctx = crate::backend::CommandContext::for_test();

    let result = super::transaction::replace_with_ops(
        &ctx,
        &temp_path,
        &target,
        "whmm-copy-rollback",
        |from, to| match calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed) {
            1 | 2 => Err(std::io::Error::other("Injected replacement blocked")),
            _ => fs::rename(from, to),
        },
        |from, to| fs::copy(from, to).map(|_| ()),
    );
    let _ = fs::remove_file(&temp_path);

    assert_eq!(result.unwrap_err(), expected["error"].as_str().unwrap());
    assert_eq!(fs::read(&target).unwrap(), original);
    let names = fs::read_dir(&root)
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    assert_eq!(expected["sourceRestored"], true);
    assert_eq!(expected["rollbackFiles"], json!([]));
    assert_eq!(expected["temporaryFiles"], json!([]));
    assert!(!names.iter().any(|name| name.contains("rollback")));
    assert!(!names.iter().any(|name| name.ends_with(".tmp")));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn cancellation_after_target_move_restores_source_before_returning() {
    let root = temp();
    let target = root.join("source.pack");
    let temp_path = root.join("replacement.tmp");
    let original = b"original bytes";
    fs::write(&target, original).unwrap();
    fs::write(&temp_path, b"replacement bytes").unwrap();
    let ctx = crate::backend::CommandContext::for_test();
    let calls = std::sync::atomic::AtomicUsize::new(0);

    let result = super::transaction::replace_with_ops(
        &ctx,
        &temp_path,
        &target,
        "whmm-copy-rollback",
        |from, to| {
            let call = calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let result = fs::rename(from, to);
            if call == 0 && result.is_ok() {
                ctx.cancel_for_test();
            }
            result
        },
        |from, to| fs::copy(from, to).map(|_| ()),
    );

    assert_eq!(result.unwrap_err(), "Compression canceled");
    assert_eq!(fs::read(&target).unwrap(), original);
    assert!(
        temp_path.exists(),
        "caller removes the staging file after rollback"
    );
    let names = fs::read_dir(&root)
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    assert!(!names.iter().any(|name| name.contains("rollback")));
    fs::remove_file(&temp_path).unwrap();
    assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn rollback_restore_failure_preserves_rollback_file_and_reports_missing_target() {
    let root = temp();
    let target = root.join("source.pack");
    let temp_path = root.join("replacement.tmp");
    let original = b"original bytes";
    fs::write(&target, original).unwrap();
    fs::write(&temp_path, b"replacement bytes").unwrap();
    let expected = transaction_fixture()["rollbackPreservedAfterRestoreFailure"].clone();
    let calls = std::sync::atomic::AtomicUsize::new(0);
    let ctx = crate::backend::CommandContext::for_test();

    let result = super::transaction::replace_with_ops(
        &ctx,
        &temp_path,
        &target,
        "whmm-copy-rollback",
        |from, to| match calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed) {
            1 | 2 => Err(std::io::Error::other("Injected replacement blocked")),
            _ => fs::rename(from, to),
        },
        |_, _| Err(std::io::Error::other("Injected restore copy failure")),
    );
    let _ = fs::remove_file(&temp_path);

    let error = result.unwrap_err();
    assert!(error.starts_with(expected["errorPrefix"].as_str().unwrap()));
    assert_eq!(expected["targetAbsent"], true);
    assert!(!target.exists());
    let names = fs::read_dir(&root)
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    let rollback_files = names
        .iter()
        .filter(|name| name.contains("whmm-copy-rollback"))
        .collect::<Vec<_>>();
    assert_eq!(
        rollback_files.len(),
        expected["rollbackCount"].as_u64().unwrap() as usize
    );
    assert_eq!(expected["temporaryFiles"], json!([]));
    assert!(
        !names
            .iter()
            .any(|name| name.ends_with(".tmp") && !name.contains("rollback"))
    );
    assert_eq!(fs::read(root.join(rollback_files[0])).unwrap(), original);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn persistent_publish_failure_restores_source_and_keeps_original_backup() {
    let root = temp();
    let source = root.join("source.pack");
    let temp_path = root.join("replacement.tmp");
    let backup = root.join("source.backup");
    let original = b"original bytes";
    fs::write(&source, original).unwrap();
    fs::write(&temp_path, b"replacement bytes").unwrap();
    let expected = transaction_fixture()["replacementFailure"].clone();

    let result =
        super::transaction::backup_and_publish(&source, &temp_path, &source, &backup, |_, _| {
            Err(std::io::Error::other(expected["error"].as_str().unwrap()))
        });
    let _ = fs::remove_file(&temp_path);

    assert_eq!(result.unwrap_err(), expected["error"].as_str().unwrap());
    assert_eq!(fs::read(&source).unwrap(), original);
    assert_eq!(fs::read(&backup).unwrap(), original);
    let names = fs::read_dir(&root)
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    assert_eq!(expected["sourceRestored"], true);
    assert_eq!(expected["backupContainsOriginal"], true);
    assert_eq!(expected["temporaryFiles"], json!([]));
    assert!(!names.iter().any(|name| name.ends_with(".tmp")));
    fs::remove_dir_all(root).unwrap();
}

/// A plain PFH5 pack of uncompressed entries.
fn plain_pack(path: &std::path::Path, rows: &[(&str, Vec<u8>)]) {
    let mut index = Vec::new();
    for (name, data) in rows {
        index.extend_from_slice(&(data.len() as u32).to_le_bytes());
        index.push(0);
        index.extend_from_slice(name.as_bytes());
        index.push(0);
    }
    let mut bytes = vec![0; 28];
    bytes[..4].copy_from_slice(b"PFH5");
    bytes[16..20].copy_from_slice(&(rows.len() as u32).to_le_bytes());
    bytes[20..24].copy_from_slice(&(index.len() as u32).to_le_bytes());
    bytes[24..28].copy_from_slice(&0x7fff_ffffu32.to_le_bytes());
    bytes.extend(index);
    for (_, data) in rows {
        bytes.extend_from_slice(data);
    }
    fs::write(path, bytes).unwrap();
}

/// `compressionAnalysis`: a pack listed twice is analysed once, a malformed one does not stop the rest, rigid model
/// savings stay out of the totals, only ten wins are listed and a changed pack is measured again.
#[tokio::test]
async fn analysis_reports_each_pack_once_and_keeps_rigid_models_apart() {
    let root = temp();
    let (good, bad, csv) = (root.join("good.pack"), root.join("bad.pack"), root.join("guardrail.csv"));
    let names: Vec<String> = (0..12).map(|i| format!("data\\{i:02}.foo")).collect();
    let mut rows: Vec<(&str, Vec<u8>)> = names.iter().map(|name| (name.as_str(), vec![0; 8192])).collect();
    rows.push(("variantmeshes\\unit.rigid_model_v2", vec![0; RIGID_MIN_BYTES as usize]));
    plain_pack(&good, &rows);
    fs::write(&bad, b"PFH5").unwrap();
    fs::write(&csv, "extension,total_files,NONE_count,LZ4_count,ZSTD_count,UNKNOWN_count,NONE_percent\n.rigid_model_v2,1,0,1,0,0,0\n").unwrap();
    let backend = Backend::new("test", Arc::new(NullSink));
    let analyze = || async {
        let args = json!({"packs":[bad.to_string_lossy(), good.to_string_lossy(), good.to_string_lossy()],"csvPath":csv.to_string_lossy()});
        let reply = backend.call("pack_compression_analyze", &args.to_string(), None).await.unwrap();
        serde_json::from_str::<Value>(&reply).unwrap()
    };
    let first = analyze().await;
    let packs = first["packs"].as_array().unwrap();
    assert_eq!(packs.len(), 2, "{first}");
    assert_eq!((packs[0]["packName"].as_str(), packs[0]["success"].as_bool()), (Some("bad.pack"), Some(false)));
    let pack = &packs[1];
    assert_eq!(pack["success"], true, "{pack}");
    assert_eq!(pack["acceptedCount"], 12);
    assert_eq!(pack["topWins"].as_array().unwrap().len(), 10);
    assert_eq!(pack["rigidModelV2Wins"].as_array().unwrap().len(), 1);
    let number = |key: &str| pack[key].as_u64().unwrap();
    assert!(number("bytesSaved") > 11 * 8000, "all twelve count in the total: {pack}");
    assert_eq!(number("currentSize") - number("projectedSize"), number("bytesSaved"));
    assert!(number("projectedSizeIncludingRigidModelV2") < number("projectedSize"));

    // Same size, other bytes: the earlier measurement is not reused.
    let rows: Vec<(&str, Vec<u8>)> = rows
        .iter()
        .map(|(name, data)| {
            let mut state = 0x9e37_79b9u32;
            let noise = (0..data.len()).map(|_| { state ^= state << 13; state ^= state >> 17; state ^= state << 5; state as u8 });
            (*name, noise.collect())
        })
        .collect();
    std::thread::sleep(std::time::Duration::from_millis(50));
    plain_pack(&good, &rows);
    let changed = analyze().await;
    assert_eq!(changed["packs"][1]["acceptedCount"], 0, "{changed}");
    assert_eq!(changed["packs"][1]["skippedCount"], 13, "{changed}");
    fs::remove_dir_all(root).unwrap();
}

/// `compressionAnalysis` "rejects a large file from three samples without claiming exact savings".
#[tokio::test]
async fn a_large_incompressible_file_is_rejected_from_its_samples() {
    let root = temp();
    let (input, csv) = (root.join("large.pack"), root.join("guardrail.csv"));
    let mut state = 0x9e37_79b9u32;
    let noise: Vec<u8> = (0..LARGE_FILE_BYTES + 1)
        .map(|_| { state ^= state << 13; state ^= state >> 17; state ^= state << 5; state as u8 })
        .collect();
    plain_pack(&input, &[("data\\big.foo", noise)]);
    fs::write(&csv, "extension,total_files,NONE_count,LZ4_count,ZSTD_count,UNKNOWN_count,NONE_percent\n.foo,1,0,1,0,0,0\n").unwrap();
    let backend = Backend::new("test", Arc::new(NullSink));
    let args = json!({"packs":[input.to_string_lossy()],"csvPath":csv.to_string_lossy()});
    let reply: Value = serde_json::from_str(&backend.call("pack_compression_analyze", &args.to_string(), None).await.unwrap()).unwrap();
    let pack = &reply["packs"][0];
    assert_eq!((pack["sampledRejectedCount"].as_u64(), pack["acceptedCount"].as_u64(), pack["bytesSaved"].as_u64()), (Some(1), Some(0), Some(0)), "{pack}");
    fs::remove_dir_all(root).unwrap();
}

// The inputs of test/helpers/compressionPacks.ts `compressEntries`: the pack goldens hash exactly these bytes.
fn det_random(seed: u32, length: usize) -> Vec<u8> {
    let mut seed = seed;
    let mut out = Vec::with_capacity(length + 4);
    while out.len() < length {
        seed = seed.wrapping_add(0x6d2b_79f5);
        let mut t = (seed ^ (seed >> 15)).wrapping_mul(1 | seed);
        t = t.wrapping_add((t ^ (t >> 7)).wrapping_mul(61 | t)) ^ t;
        out.extend_from_slice(&(t ^ (t >> 14)).to_le_bytes());
    }
    out.truncate(length);
    out
}
fn textual(length: usize, salt: u64) -> Vec<u8> {
    const WORDS: [&str; 8] = ["unit", "ability", "effect", "armour", "campaign", "faction", "agent", "ritual"];
    let mut out = Vec::with_capacity(length + 16);
    let mut n = salt;
    while out.len() < length {
        // The product is rounded to a double before the mask, as in the TypeScript.
        n = (n as f64 * 1_103_515_245.0 + 12_345.0) as u64 & 0x7fff_ffff;
        out.extend_from_slice(format!("{}_{} ", WORDS[(n % 8) as usize], n % 97).as_bytes());
    }
    out.truncate(length);
    out
}
const COMPRESS_CSV: &str = "extension,total_files,NONE_count,NONE_percent\n.nonext,5,5,100";
fn compress_entries_pack(path: &std::path::Path) {
    const K: usize = 1024;
    let mut half = textual(64 * K, 0);
    half.extend(det_random(22, 64 * K));
    let mut packed = vec![0x04, 0x22, 0x4d, 0x18];
    packed.extend(det_random(24, 5000));
    let rows: Vec<(&str, Vec<u8>)> = vec![
        ("text/a.txt", textual(50 * K, 1)),
        ("text/b.txt", textual(2048 * K, 2)),
        ("random/c.bin", det_random(21, 300 * K)),
        ("mixed/d.bin", half),
        ("tiny/e.txt", textual(K, 3)),
        ("models/good.rigid_model_v2", textual(300 * K, 4)),
        ("models/bad.rigid_model_v2", det_random(23, 300 * K)),
        ("sound/x.wem", textual(20 * K, 6)),
        ("packed/z.txt", packed),
        ("text/f.txt", textual(80 * K, 8)),
        ("text/g.txt", textual(400 * K, 9)),
        ("models/good2.rigid_model_v2", textual(200 * K, 10)),
        ("text/h.txt", textual(60 * K, 11)),
    ];
    plain_pack(path, &rows);
    // plain_pack writes every entry as uncompressed; mark the one that already is.
    let mut bytes = fs::read(path).unwrap();
    let name = bytes.windows(12).position(|window| window == b"packed/z.txt").unwrap();
    bytes[name - 1] = 1;
    fs::write(path, bytes).unwrap();
}

/// `compressAnalyzedPack` "writes byte-identical packs" and "in place without a backup", against the goldens the
/// npm codecs produced (test/fixtures/nativeCodecGoldens.json).
#[tokio::test]
async fn compressed_packs_and_answers_are_the_golden_ones() {
    let goldens: Value = serde_json::from_str(include_str!(
        "../../../../../test/fixtures/nativeCodecGoldens.json"
    ))
    .unwrap();
    let golden = |label: String| goldens["packs"][label.as_str()].as_str().unwrap().to_owned();
    let backend = Backend::new("test", Arc::new(NullSink));
    for (label, rigid, in_place) in [("rigid=true", true, false), ("rigid=false", false, false), ("in place", true, true)] {
        let root = temp();
        let folder = root.join("pack");
        fs::create_dir_all(&folder).unwrap();
        let input = folder.join("p.pack");
        let output = root.join("out").join("p.pack");
        let csv = root.join("guardrail.csv");
        compress_entries_pack(&input);
        fs::write(&csv, COMPRESS_CSV).unwrap();
        let args = json!({"packPath":input.to_string_lossy(),"includeRigidModelV2":rigid,"allowNoEligible":false,"backup":null,"outputPath":(!in_place).then(|| output.to_string_lossy().into_owned()),"csvPath":csv.to_string_lossy()});
        let reply: super::policy::CompressResult = serde_json::from_str(
            &backend.call("pack_compression_compress", &args.to_string(), None).await.unwrap(),
        )
        .unwrap();
        assert!(reply.success, "{label}: {reply:?}");
        assert_eq!(reply.backup_path, None);
        let written = if in_place { &input } else { &output };
        assert_eq!(whmm_core::sha256::sha256_hex(&fs::read(written).unwrap()), golden(label.to_owned()), "{label}");
        let response = format!(
            "{{\"success\":true,\"originalSize\":{},\"compressedSize\":{},\"compressedFileCount\":{}}}",
            reply.original_size.unwrap(),
            reply.compressed_size.unwrap(),
            reply.compressed_file_count.unwrap()
        );
        assert_eq!(whmm_core::sha256::sha256_hex(response.as_bytes()), golden(format!("{label} response")), "{label}");
        // No temporary, rollback or backup file next to either pack.
        let names = |dir: &std::path::Path| fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name()).collect::<Vec<_>>();
        assert_eq!(names(&folder), ["p.pack"], "{label}");
        if !in_place {
            assert_eq!(names(output.parent().unwrap()), ["p.pack"], "{label}");
        }
        fs::remove_dir_all(root).unwrap();
    }
}

/// `compressAnalyzedPack` "reports the earliest failing entry and leaves nothing behind": the later entry fails first.
#[tokio::test]
async fn the_earliest_failing_entry_is_reported_and_nothing_is_left() {
    let root = temp();
    let folder = root.join("pack");
    fs::create_dir_all(&folder).unwrap();
    let (input, csv) = (folder.join("err.pack"), root.join("guardrail.csv"));
    let names = ["t/a.txt", "t/b.txt", "t/c.txt", "t/d.txt", "t/e.txt"];
    let rows: Vec<(&str, Vec<u8>)> = names
        .iter()
        .enumerate()
        .map(|(i, name)| (*name, textual((50 + i) * 1024, i as u64 + 1)))
        .collect();
    plain_pack(&input, &rows);
    fs::write(&csv, COMPRESS_CSV).unwrap();
    let original = fs::read(&input).unwrap();
    let ctx = crate::backend::CommandContext::for_test();
    let analysis = super::analyze::analyze_paths_with_callback(
        &ctx,
        vec![input.to_string_lossy().into_owned()],
        csv.to_string_lossy().into_owned(),
        false,
        None,
    )
    .await
    .unwrap();
    assert_eq!(analysis.packs[0].accepted_count, 5);
    let codec = |data: &[u8], codec, level| {
        if data.len() == 51 * 1024 {
            std::thread::sleep(std::time::Duration::from_millis(150));
            return Err(whmm_core::codec_bench::ROUND_TRIP_MISMATCH.to_owned());
        }
        if data.len() == 53 * 1024 {
            return Err(whmm_core::codec_bench::ROUND_TRIP_MISMATCH.to_owned());
        }
        whmm_core::codec_bench::compress_frame(data, codec, level)
    };
    for output in [Some(root.join("out").join("err.pack")), None] {
        let target = output.clone().unwrap_or_else(|| input.clone());
        let args = super::policy::CompressArgs {
            pack_path: input.to_string_lossy().into_owned(),
            include_rigid_model_v2: true,
            allow_no_eligible: false,
            backup: output.is_none().then(|| super::policy::BackupOptions {
                dir: root.join("backups").to_string_lossy().into_owned(),
            }),
            output_path: output.as_ref().map(|p| p.to_string_lossy().into_owned()),
            csv_path: csv.to_string_lossy().into_owned(),
        };
        let reply = super::transaction::transaction(
            &ctx,
            &input,
            &target,
            output.is_none(),
            &analysis.packs[0],
            args,
            None,
            &codec,
        );
        assert!(!reply.success);
        assert_eq!(reply.error.as_deref(), Some("t/b.txt: compression round trip was not byte-identical"));
        assert_eq!(reply.backup_path, None);
    }
    assert_eq!(fs::read(&input).unwrap(), original);
    assert_eq!(fs::read_dir(root.join("out")).unwrap().count(), 0);
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
    assert!(!root.join("backups").exists());
    fs::remove_dir_all(root).unwrap();
}
