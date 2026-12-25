use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

use super::guardrail::{self, Record};
use super::policy::*;
use crate::backend::CommandContext;
use crate::error::CommandError;
use crate::events::PackCompressionProgress;
use whmm_core::codec_bench::{
    BenchJob, BenchOptions, CodecOutcome, CodecSet, JobResult, benchmark_ranges,
};

const HEADER: u64 = 28;
const HASH_MASK: u32 = 0x40;
const DETECTION_BYTES: usize = 64;
const SKIP_EXT: &[&str] = &[".wem", ".bnk", ".ca_vp8", ".rpfm_reserved"];

#[derive(Debug, Clone)]
pub(crate) struct Entry {
    pub(crate) name: String,
    pub(crate) size: u64,
    pub(crate) compressed: bool,
    pub(crate) offset: u64,
    pub(crate) size_index: usize,
    pub(crate) flag_index: usize,
}
#[derive(Debug)]
pub(crate) struct Header {
    pub(crate) count: u32,
}

fn read_range(file: &mut File, offset: u64, size: usize) -> Result<Vec<u8>, String> {
    let mut b = vec![0; size];
    file.seek(SeekFrom::Start(offset))
        .map_err(|e| e.to_string())?;
    let mut got = 0;
    while got < size {
        match file.read(&mut b[got..]) {
            Ok(0) => {
                return Err(format!(
                    "short read at {offset}: expected {size}, got {got}"
                ));
            }
            Ok(n) => got += n,
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(b)
}
fn u32le(b: &[u8], p: usize, label: &str) -> Result<u32, String> {
    let x = b
        .get(p..p + 4)
        .ok_or_else(|| format!("{label} is truncated"))?;
    Ok(u32::from_le_bytes(x.try_into().unwrap()))
}
pub(crate) fn parse(file: &mut File, size: u64) -> Result<(Header, Vec<u8>, Vec<Entry>), String> {
    let h = read_range(file, 0, HEADER as usize)?;
    let format = h[..4]
        .iter()
        .map(|b| (b & 0x7f) as char)
        .collect::<String>();
    if format != "PFH5" {
        return Err(format!(
            "unsupported pack header {}",
            if format.is_empty() {
                "<missing>".into()
            } else {
                format
            }
        ));
    }
    let mask = u32le(&h, 4, "PFH5 byte mask")?;
    let deps = u32le(&h, 12, "PFH5 dependency index size")?;
    let count = u32le(&h, 16, "PFH5 file count")?;
    let index_len = u32le(&h, 20, "PFH5 packed-file index size")?;
    let start = HEADER + u64::from(deps) + u64::from(index_len);
    if start > size {
        return Err(format!(
            "PFH5 dependency/index region extends past the end of the pack ({start} > {size})"
        ));
    }
    let index = read_range(file, HEADER + u64::from(deps), index_len as usize)?;
    let hash = mask & HASH_MASK != 0;
    let mut pos = 0;
    let mut offset = start;
    let mut entries = Vec::new();
    for i in 0..count {
        let szpos = pos;
        let file_size = u64::from(u32le(&index, pos, &format!("PFH5 file {i} size"))?);
        pos += 4;
        if hash {
            if pos + 4 > index.len() {
                return Err(format!("PFH5 file {i} name hash is truncated"));
            }
            pos += 4;
        }
        if pos >= index.len() {
            return Err(format!("PFH5 file {i} compression flag is truncated"));
        }
        let flagpos = pos;
        let compressed = index[pos] == 1;
        pos += 1;
        let end = index[pos..]
            .iter()
            .position(|v| *v == 0)
            .map(|p| p + pos)
            .ok_or_else(|| format!("PFH5 file {i} name is unterminated"))?;
        let name = String::from_utf8_lossy(&index[pos..end]).into_owned();
        pos = end + 1;
        let end = offset
            .checked_add(file_size)
            .ok_or_else(|| format!("PFH5 file {i} payload extends past the end of the pack"))?;
        if end > size {
            return Err(format!(
                "PFH5 file {i} payload extends past the end of the pack"
            ));
        }
        entries.push(Entry {
            name,
            size: file_size,
            compressed,
            offset,
            size_index: szpos,
            flag_index: flagpos,
        });
        offset = end;
    }
    if pos != index.len() {
        return Err(format!(
            "PFH5 packed-file index has {} unparsed byte(s)",
            index.len() - pos
        ));
    }
    Ok((Header { count }, index, entries))
}
fn ext(name: &str) -> String {
    let normalized = name.replace('/', "\\");
    let base = normalized.rsplit('\\').next().unwrap_or(&normalized);
    base.rfind('.')
        .filter(|i| *i > 0)
        .map(|i| base[i..].to_lowercase())
        .unwrap_or_else(|| "<none>".into())
}
fn detect(data: &[u8]) -> &'static str {
    let p = &data[..data.len().min(DETECTION_BYTES)];
    if p.windows(4).any(|w| w == [4, 34, 77, 24]) {
        "LZ4"
    } else if p.windows(4).any(|w| w == [40, 181, 47, 253]) {
        "ZSTD"
    } else {
        "UNKNOWN"
    }
}
fn empty_stats() -> BTreeMap<String, MethodStats> {
    ["NONE", "LZ4", "ZSTD", "UNKNOWN"]
        .into_iter()
        .map(|m| {
            (
                m.into(),
                MethodStats {
                    count: 0,
                    stored_bytes: 0,
                },
            )
        })
        .collect()
}
fn stats_views(
    s: &BTreeMap<String, MethodStats>,
) -> (BTreeMap<String, u64>, BTreeMap<String, u64>) {
    (
        s.iter().map(|(k, v)| (k.clone(), v.count)).collect(),
        s.iter().map(|(k, v)| (k.clone(), v.stored_bytes)).collect(),
    )
}
fn base_file(e: &Entry, ex: &str, method: &str, rigid: bool) -> FileAnalysis {
    FileAnalysis {
        file_name: e.name.clone(),
        extension: ex.into(),
        stored_bytes: e.size,
        original_bytes: None,
        existing_method: method.into(),
        status: "skipped".into(),
        selected_codec: None,
        selected_ratio_percent: None,
        selected_ratio: None,
        lz4: None,
        zstd: None,
        savings_bytes: None,
        no_vanilla_precedent: None,
        is_rigid_model_v2: Some(rigid),
        warning: None,
        skip_reason: None,
        error: None,
    }
}
fn failed_pack(path: &str, size: u64, error: String) -> PackAnalysis {
    let name = Path::new(path)
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let existing = empty_stats();
    let (counts, bytes) = stats_views(&existing);
    PackAnalysis {
        pack_path: path.into(),
        pack_name: name,
        current_size: size,
        projected_size: size,
        bytes_saved: 0,
        whole_pack_percent_saved: 0.0,
        projected_size_including_rigid_model_v2: size,
        whole_pack_percent_saved_including_rigid_model_v2: 0.0,
        file_count: 0,
        tested_count: 0,
        skipped_count: 0,
        error_count: 1,
        accepted_count: 0,
        sampled_rejected_count: 0,
        existing,
        existing_counts: counts,
        existing_stored_bytes: bytes,
        top_wins: vec![],
        rigid_model_v2_wins: vec![],
        file_results: vec![],
        warnings: vec![],
        errors: vec![error],
        success: false,
    }
}

type BenchMap = HashMap<(usize, Option<u64>), JobResult>;

fn native_threads() -> Option<usize> {
    let value = std::env::var("WHMM_NATIVE_THREADS").ok()?;
    let value = value.trim_start();
    let digits = value
        .strip_prefix('+')
        .unwrap_or(value)
        .chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>();
    let n = digits.parse::<usize>().ok()?;
    (n > 0).then_some(n)
}

fn job_codec(result: &JobResult, zstd: bool, codec: &str, original: u64) -> CodecResult {
    if let Some(error) = &result.read_error {
        return codec_result(codec, None, original, Some(error.clone()));
    }
    let outcome = if zstd { &result.zstd } else { &result.lz4 };
    match outcome {
        Some(CodecOutcome::Compressed(n)) => codec_result(codec, Some(n + 4), original, None),
        Some(CodecOutcome::Failed(error)) => {
            codec_result(codec, None, original, Some(error.clone()))
        }
        None => codec_result(
            codec,
            None,
            original,
            Some("native benchmark returned no result".into()),
        ),
    }
}

fn run_round(
    ctx: &CommandContext,
    emit_progress: bool,
    callback: Option<&std::sync::Arc<dyn Fn(AnalysisProgress) + Send + Sync>>,
    pack_path: &str,
    pack_index: usize,
    pack_count: u64,
    entries: &[Entry],
    cancelled: &AtomicBool,
    jobs: Vec<BenchJob>,
    metas: Vec<(usize, Option<u64>)>,
) -> Result<BenchMap, String> {
    if jobs.is_empty() {
        return Ok(HashMap::new());
    }
    let started = Instant::now();
    let last_ms = AtomicU64::new(0);
    let progress = |completed, total, id: u32| {
        // Match the native N-API benchmark callback: at most 20 updates per second,
        // while always allowing the final callback for a round through.
        let now = started.elapsed().as_millis() as u64;
        let previous = last_ms.load(Ordering::Relaxed);
        if completed != total && now.saturating_sub(previous) < 50 && previous != 0 {
            return;
        }
        if last_ms
            .compare_exchange(previous, now.max(1), Ordering::Relaxed, Ordering::Relaxed)
            .is_err()
        {
            return;
        }
        if let Some((position, _)) = metas.get(id as usize) {
            let entry = &entries[*position];
            let progress = AnalysisProgress {
                phase: "file".into(),
                pack_index: pack_index as u64,
                pack_count,
                file_index: Some(*position as u64),
                file_count: Some(entries.len() as u64),
                pack_path: Some(pack_path.into()),
                pack_name: Some(
                    Path::new(pack_path)
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                ),
                file_name: Some(entry.name.clone()),
                tested_count: Some(0),
                skipped_count: Some(0),
                error_count: Some(0),
                accepted_count: Some(0),
                message: None,
            };
            if let Some(callback) = callback {
                callback(progress.clone());
            }
            if emit_progress {
                ctx.emit(&PackCompressionProgress {
                    request_id: ctx.request_id().map(str::to_owned),
                    progress,
                });
            }
        }
    };
    let options = BenchOptions {
        threads: native_threads(),
        byte_budget: whmm_core::codec_bench::DEFAULT_BYTE_BUDGET,
        zstd_level: ZSTD_LEVEL,
    };
    let output =
        benchmark_ranges(pack_path, &jobs, &options, &progress, cancelled).map_err(|error| {
            match error {
                whmm_core::codec_bench::BenchError::Canceled => {
                    "Compression analysis canceled".into()
                }
                whmm_core::codec_bench::BenchError::Setup(e) => e,
            }
        })?;
    Ok(output
        .into_iter()
        .filter_map(|r| metas.get(r.id as usize).map(|key| (*key, r)))
        .collect())
}

fn prefetch_benchmarks(
    ctx: &CommandContext,
    emit_progress: bool,
    callback: Option<&std::sync::Arc<dyn Fn(AnalysisProgress) + Send + Sync>>,
    path: &str,
    pack_index: usize,
    pack_count: u64,
    entries: &[Entry],
    records: &HashMap<String, Record>,
    canceled: &AtomicBool,
) -> Result<BenchMap, String> {
    let mut jobs = Vec::new();
    let mut metas = Vec::new();
    let mut large = Vec::new();
    for (position, entry) in entries.iter().enumerate() {
        let extension = ext(&entry.name);
        let rigid = extension == ".rigid_model_v2";
        let record = records.get(&extension);
        let limit = if rigid { None } else { threshold(entry.size) };
        let skip = entry.compressed
            || SKIP_EXT.contains(&extension.as_str())
            || guardrail::all_none(record)
            || (rigid && entry.size < RIGID_MIN_BYTES)
            || (!rigid && limit.is_none());
        if skip {
            continue;
        }
        let codec_set = if rigid {
            CodecSet::Lz4
        } else {
            CodecSet::Lz4Zstd
        };
        if entry.size > LARGE_FILE_BYTES {
            large.push((position, rigid, limit));
            for offset in [
                0,
                (entry.size - SAMPLE_BYTES) / 2,
                entry.size - SAMPLE_BYTES,
            ] {
                let id = jobs.len() as u32;
                jobs.push(BenchJob {
                    id,
                    offset: entry.offset + offset,
                    length: SAMPLE_BYTES,
                    codecs: codec_set,
                });
                metas.push((position, Some(offset)));
            }
        } else {
            let id = jobs.len() as u32;
            jobs.push(BenchJob {
                id,
                offset: entry.offset,
                length: entry.size,
                codecs: codec_set,
            });
            metas.push((position, None));
        }
    }
    let mut results = run_round(
        ctx,
        emit_progress,
        callback,
        path,
        pack_index,
        pack_count,
        entries,
        canceled,
        jobs,
        metas,
    )?;
    let mut full_jobs = Vec::new();
    let mut full_metas = Vec::new();
    for (position, rigid, limit) in large {
        let mut sample_original = 0u64;
        let mut sums = [0u64; 2];
        let mut failed = [false; 2];
        for offset in [
            0,
            (entries[position].size - SAMPLE_BYTES) / 2,
            entries[position].size - SAMPLE_BYTES,
        ] {
            let Some(result) = results.get(&(position, Some(offset))) else {
                failed = [true, true];
                break;
            };
            for index in 0..if rigid { 1 } else { 2 } {
                let codec = job_codec(
                    result,
                    index == 1,
                    if index == 0 { "LZ4" } else { "ZSTD" },
                    SAMPLE_BYTES,
                );
                if let Some(n) = codec.compressed_bytes {
                    sums[index] += n.saturating_sub(4);
                } else {
                    failed[index] = true;
                }
            }
            if result.read_error.is_none() {
                sample_original += SAMPLE_BYTES;
            }
        }
        let sample_compressed = [
            (!failed[0]).then_some(sums[0] + 4),
            (!failed[1]).then_some(sums[1] + 4),
        ];
        let passes = if rigid {
            sample_compressed[0].is_some_and(|n| rigid_eligible(SAMPLE_BYTES * 3, n))
        } else {
            sample_compressed
                .iter()
                .flatten()
                .any(|n| ratio_percent(*n, sample_original) < limit.unwrap_or(0.0))
        };
        if passes {
            let id = full_jobs.len() as u32;
            full_jobs.push(BenchJob {
                id,
                offset: entries[position].offset,
                length: entries[position].size,
                codecs: if rigid {
                    CodecSet::Lz4
                } else {
                    CodecSet::Lz4Zstd
                },
            });
            full_metas.push((position, None));
        }
    }
    if !full_jobs.is_empty() {
        results.extend(run_round(
            ctx,
            emit_progress,
            callback,
            path,
            pack_index,
            pack_count,
            entries,
            canceled,
            full_jobs,
            full_metas,
        )?);
    }
    Ok(results)
}
fn analyze_pack(
    ctx: &CommandContext,
    emit_progress: bool,
    callback: Option<&std::sync::Arc<dyn Fn(AnalysisProgress) + Send + Sync>>,
    path: &str,
    pack_index: usize,
    pack_count: u64,
    records: &HashMap<String, Record>,
    canceled: &AtomicBool,
    mut progress: impl FnMut(usize, usize, &Entry, u64, u64, u64, u64),
) -> PackAnalysis {
    let mut file = match File::open(path) {
        Ok(f) => f,
        Err(e) => return failed_pack(path, 0, e.to_string()),
    };
    let size = match file.metadata() {
        Ok(m) => m.len(),
        Err(e) => return failed_pack(path, 0, e.to_string()),
    };
    let (header, _index, entries) = match parse(&mut file, size) {
        Ok(v) => v,
        Err(e) => return failed_pack(path, size, e),
    };
    let benchmarks = match prefetch_benchmarks(
        ctx,
        emit_progress,
        callback,
        path,
        pack_index,
        pack_count,
        &entries,
        records,
        canceled,
    ) {
        Ok(v) => v,
        Err(e) => return failed_pack(path, size, e),
    };
    let mut stats = empty_stats();
    let mut results = Vec::with_capacity(entries.len());
    let mut warnings = Vec::new();
    let mut errors = Vec::new();
    let mut tested = 0;
    let mut skipped = 0;
    let mut error_count = 0;
    let mut accepted = 0;
    let mut sampled_rejected = 0;
    for (i, e) in entries.iter().enumerate() {
        if canceled.load(std::sync::atomic::Ordering::Relaxed) {
            break;
        }
        progress(i, entries.len(), e, tested, skipped, error_count, accepted);
        let method = if e.compressed {
            match read_range(
                &mut file,
                e.offset,
                (e.size.min(DETECTION_BYTES as u64)) as usize,
            ) {
                Ok(b) => detect(&b),
                Err(err) => {
                    let msg = format!(
                        "{}: could not inspect existing compressed payload ({err})",
                        e.name
                    );
                    if !errors.contains(&msg) {
                        errors.push(msg);
                    }
                    "UNKNOWN"
                }
            }
        } else {
            "NONE"
        };
        if let Some(s) = stats.get_mut(method) {
            s.count += 1;
            s.stored_bytes += e.size;
        }
        let extension = ext(&e.name);
        let rigid = extension == ".rigid_model_v2";
        let vr = records.get(&extension);
        let threshold = if rigid { None } else { threshold(e.size) };
        let mut f = base_file(e, &extension, method, rigid);
        let skip = if e.compressed {
            Some("alreadyCompressed")
        } else if SKIP_EXT.contains(&extension.as_str()) {
            Some("guardrailNeverCompress")
        } else if guardrail::all_none(vr) {
            Some("vanillaExtensionIs100PercentNone")
        } else if rigid && e.size < RIGID_MIN_BYTES {
            Some("belowRigidModelMinimumSize")
        } else if !rigid && threshold.is_none() {
            Some("belowMinimumSize")
        } else {
            None
        };
        if skip == Some("alreadyCompressed") {
            f.skip_reason = skip.map(str::to_owned);
            skipped += 1;
            results.push(f);
            continue;
        }
        f.original_bytes = Some(e.size);
        f.no_vanilla_precedent = Some(vr.is_none());
        if skip == Some("guardrailNeverCompress") {
            f.skip_reason = skip.map(str::to_owned);
            skipped += 1;
            results.push(f);
            continue;
        }
        if vr.is_none() {
            let w = format!("No vanilla compression precedent for extension {extension}");
            f.warning = Some(w.clone());
            if !warnings.contains(&w) {
                warnings.push(w);
            }
        }
        if let Some(reason) = skip {
            f.skip_reason = Some(reason.into());
            skipped += 1;
            results.push(f);
            continue;
        }
        tested += 1;
        let sample_offsets = [
            0,
            e.size.saturating_sub(SAMPLE_BYTES) / 2,
            e.size.saturating_sub(SAMPLE_BYTES),
        ];
        if e.size > LARGE_FILE_BYTES {
            let sampled = |zstd: bool, codec: &str| -> CodecResult {
                let mut frame_bytes = 0u64;
                for off in sample_offsets {
                    let Some(result) = benchmarks.get(&(i, Some(off))) else {
                        return codec_result(
                            codec,
                            None,
                            SAMPLE_BYTES * 3,
                            Some("native benchmark returned no result".into()),
                        );
                    };
                    let part = job_codec(result, zstd, codec, SAMPLE_BYTES);
                    if let Some(error) = part.error {
                        return codec_result(codec, None, SAMPLE_BYTES * 3, Some(error));
                    }
                    frame_bytes += part.compressed_bytes.unwrap_or(4).saturating_sub(4);
                }
                codec_result(codec, Some(frame_bytes + 4), SAMPLE_BYTES * 3, None)
            };
            let sampled_lz4 = sampled(false, "LZ4");
            let sampled_zstd = if rigid {
                None
            } else {
                Some(sampled(true, "ZSTD"))
            };
            f.lz4 = Some(sampled_lz4.clone());
            f.zstd = sampled_zstd.clone();
            let sampled_results = std::iter::once(&sampled_lz4)
                .chain(sampled_zstd.iter())
                .collect::<Vec<_>>();
            let has_sample_pass = sampled_results.iter().any(|r| {
                r.error.is_none()
                    && r.compressed_bytes.is_some()
                    && if rigid {
                        rigid_eligible(SAMPLE_BYTES * 3, r.compressed_bytes.unwrap())
                    } else {
                        r.ratio_percent
                            .is_some_and(|v| v < threshold.unwrap_or(0.0))
                    }
            });
            let failures = sampled_results
                .iter()
                .filter_map(|r| r.error.as_ref().map(|e| format!("{}: {e}", r.codec)))
                .collect::<Vec<_>>();
            if !failures.is_empty() {
                f.warning = Some(format!("Codec benchmark failure ({})", failures.join("; ")));
                if !warnings.contains(f.warning.as_ref().unwrap()) {
                    warnings.push(f.warning.clone().unwrap());
                }
            }
            if !has_sample_pass {
                if sampled_results
                    .iter()
                    .any(|r| r.error.is_none() && r.compressed_bytes.is_some())
                {
                    f.status = "sampled-rejected".into();
                    f.skip_reason = Some("largeFileSamplesDidNotMeetThreshold".into());
                    f.warning = Some(match f.warning.take() {
                        Some(w) => format!(
                            "{w}; samples did not meet the threshold; exact savings were not measured"
                        ),
                        None => {
                            "Samples did not meet the threshold; exact savings were not measured"
                                .into()
                        }
                    });
                    let w = "One or more large files were rejected from samples; exact savings were not measured";
                    if !warnings.iter().any(|v| v == w) {
                        warnings.push(w.into());
                    }
                    sampled_rejected += 1;
                    skipped += 1;
                } else {
                    f.status = "error".into();
                    f.error = Some("All available codec samples failed".into());
                    error_count += 1;
                }
                results.push(f);
                continue;
            }
        }
        let full = benchmarks.get(&(i, None));
        let Some(full) = full else {
            f.status = "error".into();
            f.error = Some("Could not read payload: native benchmark returned no result".into());
            error_count += 1;
            results.push(f);
            continue;
        };
        if let Some(err) = &full.read_error {
            f.status = "error".into();
            f.error = Some(format!("Could not read payload: {err}"));
            error_count += 1;
            results.push(f);
            continue;
        }
        let lz_result = job_codec(full, false, "LZ4", e.size);
        let zs_result = if rigid {
            None
        } else {
            Some(job_codec(full, true, "ZSTD", e.size))
        };
        f.lz4 = Some(lz_result.clone());
        f.zstd = zs_result.clone();
        let benchmark_results = std::iter::once(&lz_result)
            .chain(zs_result.iter())
            .collect::<Vec<_>>();
        let failures = benchmark_results
            .iter()
            .filter_map(|r| r.error.as_ref().map(|e| format!("{}: {e}", r.codec)))
            .collect::<Vec<_>>();
        if !failures.is_empty() {
            f.warning = Some(format!("Codec benchmark failure ({})", failures.join("; ")));
            if !warnings.contains(f.warning.as_ref().unwrap()) {
                warnings.push(f.warning.clone().unwrap());
            }
        }
        let lzbytes = lz_result.compressed_bytes;
        let zsbytes = zs_result.as_ref().and_then(|r| r.compressed_bytes);
        let codec = if rigid {
            if lzbytes.is_some_and(|n| rigid_eligible(e.size, n)) {
                Some("LZ4")
            } else {
                None
            }
        } else {
            selected_codec(
                e.size,
                lz_result.ratio_percent,
                zs_result.as_ref().and_then(|r| r.ratio_percent),
            )
        };
        if let Some(codec) = codec {
            let n = if codec == "LZ4" {
                lzbytes.unwrap()
            } else {
                zsbytes.unwrap()
            };
            f.status = "accepted".into();
            f.selected_codec = Some(codec.into());
            f.selected_ratio_percent = Some(ratio_percent(n, e.size));
            f.selected_ratio = Some(n as f64 / e.size as f64);
            f.savings_bytes = Some(e.size.saturating_sub(n));
            if !rigid {
                accepted += 1;
            }
        } else {
            if benchmark_results.iter().all(|r| r.error.is_some()) {
                f.status = "error".into();
                f.error = Some("All available codec benchmarks failed".into());
                error_count += 1;
            } else {
                f.status = "skipped".into();
                f.skip_reason = Some("compressionThresholdNotMet".into());
                skipped += 1;
            }
        }
        results.push(f);
    }
    let (counts, stored) = stats_views(&stats);
    let mut wins = results
        .iter()
        .filter(|f| f.status == "accepted" && !f.is_rigid_model_v2.unwrap_or(false))
        .cloned()
        .collect::<Vec<_>>();
    let mut rwins = results
        .iter()
        .filter(|f| f.status == "accepted" && f.is_rigid_model_v2.unwrap_or(false))
        .cloned()
        .collect::<Vec<_>>();
    wins.sort_by(|a, b| {
        b.savings_bytes
            .unwrap_or(0)
            .cmp(&a.savings_bytes.unwrap_or(0))
            .then_with(|| whmm_core::collation::compare(&a.file_name, &b.file_name))
    });
    rwins.sort_by(|a, b| {
        b.savings_bytes
            .unwrap_or(0)
            .cmp(&a.savings_bytes.unwrap_or(0))
            .then_with(|| whmm_core::collation::compare(&a.file_name, &b.file_name))
    });
    wins.truncate(10);
    let primary_saved = results
        .iter()
        .filter(|f| f.status == "accepted" && !f.is_rigid_model_v2.unwrap_or(false))
        .map(|f| f.savings_bytes.unwrap_or(0))
        .sum::<u64>();
    let rigid_saved = results
        .iter()
        .filter(|f| f.status == "accepted" && f.is_rigid_model_v2.unwrap_or(false))
        .map(|f| f.savings_bytes.unwrap_or(0))
        .sum::<u64>();
    let projected = size.saturating_sub(primary_saved);
    let projected_with_rigid = projected.saturating_sub(rigid_saved);
    PackAnalysis {
        pack_path: path.into(),
        pack_name: PathBuf::from(path)
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        current_size: size,
        projected_size: projected,
        bytes_saved: size.saturating_sub(projected),
        whole_pack_percent_saved: if size > 0 {
            size.saturating_sub(projected) as f64 / size as f64 * 100.0
        } else {
            0.0
        },
        projected_size_including_rigid_model_v2: projected_with_rigid,
        whole_pack_percent_saved_including_rigid_model_v2: if size > 0 {
            (size - projected_with_rigid) as f64 / size as f64 * 100.0
        } else {
            0.0
        },
        file_count: header.count.into(),
        tested_count: tested,
        skipped_count: skipped,
        error_count,
        accepted_count: accepted,
        sampled_rejected_count: sampled_rejected,
        existing: stats,
        existing_counts: counts,
        existing_stored_bytes: stored,
        top_wins: wins,
        rigid_model_v2_wins: rwins,
        file_results: results,
        warnings,
        errors,
        success: true,
    }
}
fn codec_result(codec: &str, n: Option<u64>, orig: u64, error: Option<String>) -> CodecResult {
    CodecResult {
        codec: codec.into(),
        ratio_percent: n.map(|v| ratio_percent(v, orig)),
        ratio: n.map(|v| v as f64 / orig as f64),
        compressed_bytes: n,
        error,
    }
}

fn empty_overall(pack_count: u64) -> Overall {
    let e = empty_stats();
    let (c, b) = stats_views(&e);
    Overall {
        current_size: 0,
        projected_size: 0,
        bytes_saved: 0,
        whole_pack_percent_saved: 0.0,
        projected_size_including_rigid_model_v2: 0,
        whole_pack_percent_saved_including_rigid_model_v2: 0.0,
        pack_count,
        analyzed_pack_count: 0,
        tested_count: 0,
        skipped_count: 0,
        error_count: 0,
        accepted_count: 0,
        sampled_rejected_count: 0,
        existing: e,
        existing_counts: c,
        existing_stored_bytes: b,
    }
}
fn overall(packs: &[PackAnalysis], count: u64) -> Overall {
    let mut o = empty_overall(count);
    for p in packs {
        o.tested_count += p.tested_count;
        o.skipped_count += p.skipped_count;
        o.error_count += p.error_count;
        o.accepted_count += p.accepted_count;
        o.sampled_rejected_count += p.sampled_rejected_count;
        for (k, v) in &p.existing {
            let s = o.existing.get_mut(k).unwrap();
            s.count += v.count;
            s.stored_bytes += v.stored_bytes;
            o.existing_counts.insert(k.clone(), s.count);
            o.existing_stored_bytes.insert(k.clone(), s.stored_bytes);
        }
        if p.success {
            o.analyzed_pack_count += 1;
            o.current_size += p.current_size;
            o.projected_size += p.projected_size;
            o.projected_size_including_rigid_model_v2 += p.projected_size_including_rigid_model_v2;
        }
    }
    o.bytes_saved = o.current_size.saturating_sub(o.projected_size);
    o.whole_pack_percent_saved = if o.current_size > 0 {
        o.bytes_saved as f64 / o.current_size as f64 * 100.0
    } else {
        0.
    };
    o.whole_pack_percent_saved_including_rigid_model_v2 = if o.current_size > 0 {
        (o.current_size - o.projected_size_including_rigid_model_v2) as f64 / o.current_size as f64
            * 100.0
    } else {
        0.
    };
    o
}

pub(crate) async fn analyze_paths(
    ctx: &CommandContext,
    paths: Vec<String>,
    csv_path: String,
    emit_progress: bool,
) -> Result<AnalysisResult, CommandError> {
    analyze_paths_with_callback(ctx, paths, csv_path, emit_progress, None).await
}

pub(crate) async fn analyze_paths_with_callback(
    ctx: &CommandContext,
    paths: Vec<String>,
    csv_path: String,
    emit_progress: bool,
    callback: Option<std::sync::Arc<dyn Fn(AnalysisProgress) + Send + Sync>>,
) -> Result<AnalysisResult, CommandError> {
    let emit_event = |event: PackCompressionProgress| {
        if let Some(callback) = &callback {
            callback(event.progress.clone());
        }
        if emit_progress {
            ctx.emit(&event);
        }
    };
    let mut unique = Vec::new();
    let mut seen = HashSet::new();
    for p in &paths {
        if p.trim().is_empty() {
            continue;
        }
        let resolved = crate::file_identity::node_resolve(p);
        let key = if cfg!(windows) {
            resolved.to_lowercase()
        } else {
            resolved
        };
        if seen.insert(key) {
            unique.push(p.clone());
        }
    }
    let count = unique.len() as u64;
    let records = guardrail::load(&csv_path);
    let generation = format!(
        "request:{}:{}",
        ctx.request_id().unwrap_or("none"),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    );
    let backend = ctx.backend().clone();
    let mut packs = Vec::new();
    emit_event(PackCompressionProgress {
        request_id: ctx.request_id().map(str::to_owned),
        progress: AnalysisProgress {
            phase: "starting".into(),
            pack_index: 0,
            pack_count: count,
            file_index: None,
            file_count: None,
            pack_path: None,
            pack_name: None,
            file_name: None,
            tested_count: None,
            skipped_count: None,
            error_count: None,
            accepted_count: None,
            message: None,
        },
    });
    for (pi, path) in unique.iter().enumerate() {
        let pname = Path::new(path)
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        if ctx.is_cancelled() {
            emit_event(PackCompressionProgress {
                request_id: ctx.request_id().map(str::to_owned),
                progress: AnalysisProgress {
                    phase: "canceled".into(),
                    pack_index: pi as u64,
                    pack_count: count,
                    file_index: None,
                    file_count: None,
                    pack_path: Some(path.clone()),
                    pack_name: Some(pname),
                    file_name: None,
                    tested_count: None,
                    skipped_count: None,
                    error_count: None,
                    accepted_count: None,
                    message: Some("Compression analysis canceled".into()),
                },
            });
            return Ok(AnalysisResult {
                status: "canceled".into(),
                overall: overall(&packs, count),
                packs,
                requested_pack_count: Some(paths.len() as u64),
                error: None,
            });
        }
        emit_event(PackCompressionProgress {
            request_id: ctx.request_id().map(str::to_owned),
            progress: AnalysisProgress {
                phase: "pack".into(),
                pack_index: pi as u64,
                pack_count: count,
                file_index: None,
                file_count: None,
                pack_path: Some(path.clone()),
                pack_name: Some(pname.clone()),
                file_name: None,
                tested_count: None,
                skipped_count: None,
                error_count: None,
                accepted_count: None,
                message: Some(format!("Reading {pname}")),
            },
        });
        let cache_path = crate::file_identity::node_resolve(path);
        let signature = crate::file_identity::canonical_file_identity(path).map(|id| {
            format!(
                "{}:{}:{}:{}:{}",
                id.stat.dev, id.stat.ino, id.stat.size, id.stat.mtime_ns, id.stat.ctime_ns
            )
        });
        let cache = signature.as_deref().and_then(|signature| {
            backend
                .shared
                .pack_compression
                .get(&cache_path, &generation, signature)
        });
        if let Some(mut p) = cache {
            p.pack_path = path.clone();
            emit_event(PackCompressionProgress {
                request_id: ctx.request_id().map(str::to_owned),
                progress: AnalysisProgress {
                    phase: "pack".into(),
                    pack_index: pi as u64,
                    pack_count: count,
                    file_index: Some(p.file_count),
                    file_count: Some(p.file_count),
                    pack_path: Some(path.clone()),
                    pack_name: Some(p.pack_name.clone()),
                    file_name: None,
                    tested_count: Some(p.tested_count),
                    skipped_count: Some(p.skipped_count),
                    error_count: Some(p.error_count),
                    accepted_count: Some(p.accepted_count),
                    message: Some(format!("Using cached analysis for {}", p.pack_name)),
                },
            });
            packs.push(p);
            continue;
        }
        let ctx2 = ctx.clone();
        let cancel = std::sync::Arc::new(AtomicBool::new(ctx.is_cancelled()));
        let cancel_monitor = cancel.clone();
        let monitor_ctx = ctx.clone();
        let (monitor_done, monitor_done_rx) = tokio::sync::oneshot::channel::<()>();
        tokio::spawn(async move {
            tokio::select! {
                _ = monitor_ctx.cancelled() => cancel_monitor.store(true, std::sync::atomic::Ordering::Relaxed),
                _ = monitor_done_rx => {},
            }
        });
        let cancel_for_work = cancel.clone();
        let cancel_pack_name = pname.clone();
        let event_pack_name = pname.clone();
        let worker_emit_progress = emit_progress;
        let records = records.clone();
        let callback_for_work = callback.clone();
        let path2 = path.clone();
        let result = ctx
            .backend()
            .spawn_heavy(move || {
                let size = std::fs::metadata(&path2).map(|m| m.len()).unwrap_or(0);
                let result = analyze_pack(
                    &ctx2,
                    worker_emit_progress,
                    callback_for_work.as_ref(),
                    &path2,
                    pi,
                    count,
                    &records,
                    &cancel_for_work,
                    |i, total, e, t, s, er, a| {
                        if let Some(callback) = &callback_for_work {
                            callback(AnalysisProgress {
                                phase: "file".into(),
                                pack_index: pi as u64,
                                pack_count: count,
                                file_index: Some(i as u64),
                                file_count: Some(total as u64),
                                pack_path: Some(path2.clone()),
                                pack_name: Some(event_pack_name.clone()),
                                file_name: Some(e.name.clone()),
                                tested_count: Some(t),
                                skipped_count: Some(s),
                                error_count: Some(er),
                                accepted_count: Some(a),
                                message: None,
                            });
                        }
                        if worker_emit_progress {
                            ctx2.emit(&PackCompressionProgress {
                                request_id: ctx2.request_id().map(str::to_owned),
                                progress: AnalysisProgress {
                                    phase: "file".into(),
                                    pack_index: pi as u64,
                                    pack_count: count,
                                    file_index: Some(i as u64),
                                    file_count: Some(total as u64),
                                    pack_path: Some(path2.clone()),
                                    pack_name: Some(event_pack_name.clone()),
                                    file_name: Some(e.name.clone()),
                                    tested_count: Some(t),
                                    skipped_count: Some(s),
                                    error_count: Some(er),
                                    accepted_count: Some(a),
                                    message: None,
                                },
                            });
                        }
                    },
                );
                (size, result)
            })
            .await?;
        let _ = monitor_done.send(());
        let (size, mut pack) = result;
        if ctx.is_cancelled() {
            emit_event(PackCompressionProgress {
                request_id: ctx.request_id().map(str::to_owned),
                progress: AnalysisProgress {
                    phase: "canceled".into(),
                    pack_index: pi as u64,
                    pack_count: count,
                    file_index: None,
                    file_count: None,
                    pack_path: Some(path.clone()),
                    pack_name: Some(cancel_pack_name),
                    file_name: None,
                    tested_count: None,
                    skipped_count: None,
                    error_count: None,
                    accepted_count: None,
                    message: Some("Compression analysis canceled".into()),
                },
            });
            let ov = overall(&packs, count);
            return Ok(AnalysisResult {
                status: "canceled".into(),
                packs,
                overall: ov,
                requested_pack_count: Some(paths.len() as u64),
                error: None,
            });
        }
        if !pack.success && pack.current_size == 0 && size > 0 {
            pack.current_size = size;
        }
        if !pack.success {
            emit_event(PackCompressionProgress {
                request_id: ctx.request_id().map(str::to_owned),
                progress: AnalysisProgress {
                    phase: "error".into(),
                    pack_index: pi as u64,
                    pack_count: count,
                    file_index: None,
                    file_count: None,
                    pack_path: Some(path.clone()),
                    pack_name: Some(pname),
                    file_name: None,
                    tested_count: None,
                    skipped_count: None,
                    error_count: Some(pack.error_count),
                    accepted_count: None,
                    message: pack.errors.first().cloned(),
                },
            })
        }
        if pack.success {
            emit_event(PackCompressionProgress {
                request_id: ctx.request_id().map(str::to_owned),
                progress: AnalysisProgress {
                    phase: "pack".into(),
                    pack_index: pi as u64,
                    pack_count: count,
                    file_index: Some(pack.file_count),
                    file_count: Some(pack.file_count),
                    pack_path: Some(path.clone()),
                    pack_name: Some(pack.pack_name.clone()),
                    file_name: None,
                    tested_count: Some(pack.tested_count),
                    skipped_count: Some(pack.skipped_count),
                    error_count: Some(pack.error_count),
                    accepted_count: Some(pack.accepted_count),
                    message: None,
                },
            });
        }
        if let Some(signature) = signature {
            backend.shared.pack_compression.put(
                cache_path,
                generation.clone(),
                signature,
                pack.clone(),
            );
        }
        packs.push(pack);
    }
    let ov = overall(&packs, count);
    emit_event(PackCompressionProgress {
        request_id: ctx.request_id().map(str::to_owned),
        progress: AnalysisProgress {
            phase: "complete".into(),
            pack_index: count,
            pack_count: count,
            file_index: None,
            file_count: None,
            pack_path: None,
            pack_name: None,
            file_name: None,
            tested_count: Some(ov.tested_count),
            skipped_count: Some(ov.skipped_count),
            error_count: Some(ov.error_count),
            accepted_count: Some(ov.accepted_count),
            message: None,
        },
    });
    Ok(AnalysisResult {
        status: "completed".into(),
        packs,
        overall: ov,
        requested_pack_count: Some(paths.len() as u64),
        error: None,
    })
}

#[specta::specta]
pub async fn pack_compression_analyze(
    ctx: CommandContext,
    args: AnalysisArgs,
) -> Result<AnalysisResult, CommandError> {
    analyze_paths(&ctx, args.packs, args.csv_path, true).await
}
