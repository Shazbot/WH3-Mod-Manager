use std::fs::{self, File, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use super::analyze::{analyze_paths_with_callback, parse};
use super::policy::*;
use crate::backend::CommandContext;
use crate::error::CommandError;

const MAX_PIPELINE: usize = 4;
const BYTE_BUDGET: u64 = 512 * 1024 * 1024;
const CHUNK: usize = 8 * 1024 * 1024;
fn ioerr(e: std::io::Error) -> String {
    e.to_string()
}
fn readat(f: &mut File, off: u64, len: usize) -> std::io::Result<Vec<u8>> {
    let mut b = vec![0; len];
    let mut done = 0usize;
    while done < len {
        #[cfg(windows)]
        let n = {
            use std::os::windows::fs::FileExt;
            f.seek_read(&mut b[done..], off + done as u64)?
        };
        #[cfg(unix)]
        let n = {
            use std::os::unix::fs::FileExt;
            f.read_at(&mut b[done..], off + done as u64)?
        };
        #[cfg(not(any(windows, unix)))]
        let n = {
            f.seek(SeekFrom::Start(off + done as u64))?;
            f.read(&mut b[done..])?
        };
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "failed to fill whole buffer",
            ));
        }
        done += n;
    }
    Ok(b)
}
fn writeat(f: &mut File, off: u64, b: &[u8]) -> std::io::Result<()> {
    f.seek(SeekFrom::Start(off))?;
    f.write_all(b)
}
fn copyat(
    src: &mut File,
    dst: &mut File,
    src_off: u64,
    dst_off: u64,
    len: u64,
    cancel: &CommandContext,
) -> Result<(), String> {
    let mut pos = 0;
    while pos < len {
        cancel
            .check_cancelled()
            .map_err(|_| "Compression canceled".to_string())?;
        let n = (len - pos).min(CHUNK as u64) as usize;
        let b = readat(src, src_off + pos, n).map_err(ioerr)?;
        writeat(dst, dst_off + pos, &b).map_err(ioerr)?;
        pos += n as u64;
    }
    Ok(())
}
fn temp_name(parent: &Path, base: &str, tag: &str) -> PathBuf {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    parent.join(format!(
        ".{base}.{tag}-{}-{}.tmp",
        std::process::id(),
        N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ))
}
fn replace(ctx: &CommandContext, temp: &Path, target: &Path, label: &str) -> Result<(), String> {
    replace_with_ops(
        ctx,
        temp,
        target,
        label,
        |from, to| fs::rename(from, to),
        |from, to| fs::copy(from, to).map(|_| ()),
    )
}

pub(super) fn replace_with_ops<R, C>(
    ctx: &CommandContext,
    temp: &Path,
    target: &Path,
    label: &str,
    mut rename: R,
    mut copy: C,
) -> Result<(), String>
where
    R: FnMut(&Path, &Path) -> std::io::Result<()>,
    C: FnMut(&Path, &Path) -> std::io::Result<()>,
{
    let rollback = temp_name(
        target.parent().unwrap_or(Path::new(".")),
        target
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .as_ref(),
        label,
    );
    ctx.check_cancelled()
        .map_err(|_| "Compression canceled".to_string())?;
    let moved = match rename(target, &rollback) {
        Ok(()) => true,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => return Err(e.to_string()),
    };
    let publish = ctx
        .check_cancelled()
        .map_err(|_| "Compression canceled".to_string())
        .and_then(|_| rename(temp, target).map_err(|e| e.to_string()));
    match publish {
        Ok(()) => {
            if moved {
                let _ = fs::remove_file(rollback);
            }
            Ok(())
        }
        Err(e) => {
            if moved {
                if let Err(r) = rename(&rollback, target) {
                    if let Err(c) = copy(&rollback, target) {
                        return Err(format!(
                            "Failed to replace {} and restore the original: {}; rename restoration error: {}; replacement error: {}",
                            target.display(),
                            c,
                            r,
                            e
                        ));
                    }
                    let _ = fs::remove_file(rollback);
                }
            }
            Err(e)
        }
    }
}

pub(super) fn backup_and_publish<P>(
    source: &Path,
    temp: &Path,
    target: &Path,
    backup: &Path,
    mut publish_copy: P,
) -> Result<(), String>
where
    P: FnMut(&Path, &Path) -> std::io::Result<u64>,
{
    let mut backup_file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(backup)
        .map_err(ioerr)?;
    let mut original = File::open(source).map_err(ioerr)?;
    std::io::copy(&mut original, &mut backup_file).map_err(ioerr)?;
    backup_file.sync_all().map_err(ioerr)?;
    if let Err(publish) = publish_copy(temp, target) {
        if let Err(restore) = fs::copy(backup, target) {
            return Err(format!(
                "Failed to replace {} and restore the original: {}; replacement error: {}",
                target.display(),
                restore,
                publish
            ));
        }
        return Err(publish.to_string());
    }
    Ok(())
}
fn backup_name(dir: &Path, name: &str) -> Result<PathBuf, String> {
    let p = Path::new(name);
    let stem = p.file_stem().unwrap_or_default().to_string_lossy();
    let ext = p
        .extension()
        .map(|s| format!(".{}", s.to_string_lossy()))
        .unwrap_or_default();
    let now = chrono_time();
    for n in 0..1000 {
        let suffix = if n == 0 {
            String::new()
        } else {
            format!("-{n}")
        };
        let candidate = dir.join(format!("{stem}.{now}{suffix}{ext}"));
        if !candidate.exists() {
            return Ok(candidate);
        }
    }
    Err("Could not allocate a unique backup file name".into())
}
fn chrono_time() -> String {
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = t.as_secs() as i64;
    let days = secs.div_euclid(86400);
    let sod = secs.rem_euclid(86400);
    let (z, m, d) = civil_from_days(days);
    format!(
        "{z:04}-{m:02}-{d:02}T{:02}-{:02}-{:02}-{:03}Z",
        sod / 3600,
        (sod % 3600) / 60,
        sod % 60,
        t.subsec_millis()
    )
}
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    (y + if m <= 2 { 1 } else { 0 }, m, d)
}

pub(crate) async fn compress(
    ctx: &CommandContext,
    args: CompressArgs,
) -> Result<CompressResult, CommandError> {
    compress_with_progress(ctx, args, None).await
}

pub(crate) async fn compress_with_progress(
    ctx: &CommandContext,
    args: CompressArgs,
    callback: Option<std::sync::Arc<dyn Fn(super::policy::AnalysisProgress) + Send + Sync>>,
) -> Result<CompressResult, CommandError> {
    compress_with_progress_mode(ctx, args, callback, false).await
}

pub(crate) async fn compress_for_staging_with_progress(
    ctx: &CommandContext,
    args: CompressArgs,
    callback: Option<std::sync::Arc<dyn Fn(super::policy::AnalysisProgress) + Send + Sync>>,
) -> Result<CompressResult, CommandError> {
    compress_with_progress_mode(ctx, args, callback, true).await
}

async fn compress_with_progress_mode(
    ctx: &CommandContext,
    args: CompressArgs,
    callback: Option<std::sync::Arc<dyn Fn(super::policy::AnalysisProgress) + Send + Sync>>,
    staging_semantics: bool,
) -> Result<CompressResult, CommandError> {
    let analysis = analyze_paths_with_callback(
        ctx,
        std::slice::from_ref(&args.pack_path).to_vec(),
        args.csv_path.clone(),
        false,
        callback.clone(),
    )
    .await?;
    let Some(pack) = analysis.packs.first().cloned() else {
        return Ok(fail("The pack did not pass compression analysis."));
    };
    let canonical = crate::file_identity::node_resolve(&args.pack_path);
    if !pack.success {
        return Ok(fail(if staging_semantics {
            pack.errors
                .first()
                .map(String::as_str)
                .unwrap_or("The pack did not pass compression analysis.")
        } else {
            "The pack did not pass compression analysis."
        }));
    }
    if canonical != crate::file_identity::node_resolve(&pack.pack_path) {
        return Ok(fail("The analysis does not belong to the requested pack."));
    }
    let source = PathBuf::from(&args.pack_path);
    let target = PathBuf::from(
        args.output_path
            .clone()
            .unwrap_or_else(|| args.pack_path.clone()),
    );
    let mut source_key = crate::file_identity::node_resolve(&source.to_string_lossy());
    let mut target_key = crate::file_identity::node_resolve(&target.to_string_lossy());
    if cfg!(windows) {
        source_key = source_key.to_lowercase();
        target_key = target_key.to_lowercase();
    }
    let same = source_key == target_key;
    if !pack.file_results.iter().any(|f| {
        f.status == "accepted"
            && f.selected_codec.is_some()
            && (args.include_rigid_model_v2 || !f.is_rigid_model_v2.unwrap_or(false))
    }) {
        if staging_semantics && pack.error_count > 0 {
            let first_error = pack
                .errors
                .first()
                .or_else(|| pack.file_results.iter().find_map(|file| file.error.as_ref()))
                .map(String::as_str)
                .unwrap_or("All eligible file compression checks failed.");
            return Ok(fail(first_error));
        }
        return Ok(if args.allow_no_eligible {
            CompressResult {
                success: true,
                pack_path: Some(target.to_string_lossy().into()),
                backup_path: None,
                original_size: Some(pack.current_size),
                compressed_size: Some(pack.current_size),
                compressed_file_count: Some(0),
                error: None,
            }
        } else {
            fail("This pack has no eligible files to compress with the selected options.")
        });
    }
    let ctx2 = ctx.clone();
    let result = ctx
        .backend()
        .spawn_heavy(move || {
            let codec = whmm_core::codec_bench::compress_frame;
            transaction(&ctx2, &source, &target, same, &pack, args, callback, &codec)
        })
        .await?;
    Ok(result)
}
fn fail(error: &str) -> CompressResult {
    CompressResult {
        success: false,
        pack_path: None,
        backup_path: None,
        original_size: None,
        compressed_size: None,
        compressed_file_count: None,
        error: Some(error.into()),
    }
}
/// `compress_frame` as `transaction` calls it; a test passes one that fails for chosen entries.
pub(super) type CompressFrame =
    dyn Fn(&[u8], whmm_core::codec_bench::FrameCodec, i32) -> Result<Vec<u8>, String> + Sync;

#[allow(clippy::too_many_arguments)]
pub(super) fn transaction(
    ctx: &CommandContext,
    source: &Path,
    target: &Path,
    same: bool,
    analysis: &PackAnalysis,
    args: CompressArgs,
    callback: Option<std::sync::Arc<dyn Fn(super::policy::AnalysisProgress) + Send + Sync>>,
    compress_frame: &CompressFrame,
) -> CompressResult {
    let stat = match fs::metadata(source) {
        Ok(s) => s,
        Err(e) => return fail(&e.to_string()),
    };
    if !stat.is_file() || stat.len() != analysis.current_size {
        return fail("The pack changed after it was analyzed. Run the analysis again.");
    }
    if !same {
        if let Some(p) = target.parent() {
            if let Err(e) = fs::create_dir_all(p) {
                return fail(&e.to_string());
            }
        }
    }
    let parent = target.parent().unwrap_or(Path::new("."));
    let temp = temp_name(
        parent,
        target
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .as_ref(),
        "whmm-compress",
    );
    let mut backup_path: Option<String> = None;
    let result = (|| -> Result<u64, String> {
        let mut src = File::open(source).map_err(ioerr)?;
        let mut dst = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
            .map_err(ioerr)?;
        let (_h, mut index, entries) = parse(&mut src, stat.len())?;
        if entries.len() != analysis.file_results.len()
            || entries
                .iter()
                .zip(&analysis.file_results)
                .any(|(e, a)| e.name != a.file_name)
        {
            return Err(
                "The pack index changed after it was analyzed. Run the analysis again.".into(),
            );
        }
        let header = readat(&mut src, 0, 28).map_err(ioerr)?;
        let dep = u32::from_le_bytes(header[12..16].try_into().unwrap()) as u64;
        let index_start = 28 + dep;
        let data_start = 28 + dep + u32::from_le_bytes(header[20..24].try_into().unwrap()) as u64;
        let mut out = data_start;
        let mut count = 0;
        let mut i = 0;
        let max_in_flight = std::thread::available_parallelism()
            .map(|n| n.get().saturating_sub(1).clamp(1, MAX_PIPELINE))
            .unwrap_or(1);
        while i < entries.len() {
            ctx.check_cancelled()
                .map_err(|_| "Compression canceled".to_string())?;
            let eligible = |j: usize| {
                let e = &entries[j];
                let f = &analysis.file_results[j];
                !e.compressed
                    && f.status == "accepted"
                    && f.selected_codec.is_some()
                    && (args.include_rigid_model_v2 || !f.is_rigid_model_v2.unwrap_or(false))
            };
            let mut batch = Vec::new();
            let mut bytes = 0u64;
            let mut j = i;
            while j < entries.len() && batch.len() < max_in_flight {
                if eligible(j) {
                    let n = entries[j].size;
                    if !batch.is_empty() && bytes.saturating_add(n) > BYTE_BUDGET {
                        break;
                    }
                    bytes = bytes.saturating_add(n);
                    batch.push(j);
                }
                j += 1;
            }
            if batch.is_empty() {
                if let Some(callback) = &callback {
                    callback(super::policy::AnalysisProgress {
                        phase: "file".into(),
                        pack_index: 0,
                        pack_count: 1,
                        file_index: Some(i as u64),
                        file_count: Some(entries.len() as u64),
                        pack_path: Some(args.pack_path.clone()),
                        pack_name: Path::new(&args.pack_path)
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned()
                            .into(),
                        file_name: Some(entries[i].name.clone()),
                        tested_count: None,
                        skipped_count: None,
                        error_count: None,
                        accepted_count: None,
                        message: None,
                    });
                }
                copyat(
                    &mut src,
                    &mut dst,
                    entries[i].offset,
                    out,
                    entries[i].size,
                    ctx,
                )?;
                out += entries[i].size;
                i += 1;
                continue;
            }
            let last = *batch.last().unwrap();
            let produced = std::thread::scope(|scope| {
                let mut handles = Vec::new();
                for &ix in &batch {
                    let e = &entries[ix];
                    let codec = analysis.file_results[ix]
                        .selected_codec
                        .as_deref()
                        .unwrap_or("LZ4")
                        .to_owned();
                    let mut sf = src.try_clone().map_err(ioerr)?;
                    handles.push((
                        ix,
                        scope.spawn(move || {
                            let data = readat(&mut sf, e.offset, e.size as usize).map_err(ioerr)?;
                            let c = compress_frame(
                                &data,
                                if codec == "ZSTD" {
                                    whmm_core::codec_bench::FrameCodec::Zstd
                                } else {
                                    whmm_core::codec_bench::FrameCodec::Lz4
                                },
                                ZSTD_LEVEL,
                            )
                            .map_err(|err| {
                                if err == whmm_core::codec_bench::ROUND_TRIP_MISMATCH {
                                    format!(
                                        "{}: compression round trip was not byte-identical",
                                        e.name
                                    )
                                } else {
                                    err
                                }
                            })?;
                            Ok::<_, String>((data, c))
                        }),
                    ));
                }
                let mut out = Vec::new();
                for (ix, h) in handles {
                    out.push((
                        ix,
                        h.join()
                            .map_err(|_| "compression worker panicked".to_string())??,
                    ));
                }
                Ok::<_, String>(out)
            })?;
            let mut produced: std::collections::HashMap<usize, (Vec<u8>, Vec<u8>)> =
                produced.into_iter().collect();
            for ix in i..=last {
                if let Some(callback) = &callback {
                    callback(super::policy::AnalysisProgress {
                        phase: "file".into(),
                        pack_index: 0,
                        pack_count: 1,
                        file_index: Some(ix as u64),
                        file_count: Some(entries.len() as u64),
                        pack_path: Some(args.pack_path.clone()),
                        pack_name: Path::new(&args.pack_path)
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned()
                            .into(),
                        file_name: Some(entries[ix].name.clone()),
                        tested_count: None,
                        skipped_count: None,
                        error_count: None,
                        accepted_count: None,
                        message: None,
                    });
                }
                ctx.check_cancelled()
                    .map_err(|_| "Compression canceled".to_string())?;
                let Some((original, frame)) = produced.remove(&ix) else {
                    copyat(
                        &mut src,
                        &mut dst,
                        entries[ix].offset,
                        out,
                        entries[ix].size,
                        ctx,
                    )?;
                    out += entries[ix].size;
                    continue;
                };
                let e = &entries[ix];
                let f = &analysis.file_results[ix];
                let mut payload = Vec::with_capacity(frame.len() + 4);
                payload.extend_from_slice(&(original.len() as u32).to_le_bytes());
                payload.extend_from_slice(&frame);
                let still = if f.is_rigid_model_v2.unwrap_or(false) {
                    f.selected_codec.as_deref() == Some("LZ4")
                        && rigid_eligible(original.len() as u64, payload.len() as u64)
                } else {
                    threshold(original.len() as u64).is_some_and(|t| {
                        ratio_percent(payload.len() as u64, original.len() as u64) < t
                    })
                };
                if !still {
                    return Err(format!(
                        "{}: compression no longer meets the safety threshold",
                        e.name
                    ));
                }
                index[e.size_index..e.size_index + 4]
                    .copy_from_slice(&(payload.len() as u32).to_le_bytes());
                index[e.flag_index] = 1;
                writeat(&mut dst, out, &payload).map_err(ioerr)?;
                out += payload.len() as u64;
                count += 1;
            }
            i = last + 1;
        }
        if count == 0 {
            return Err(
                "This pack has no eligible files to compress with the selected options.".into(),
            );
        }
        if let Some(callback) = &callback {
            callback(super::policy::AnalysisProgress {
                phase: "file".into(),
                pack_index: 0,
                pack_count: 1,
                file_index: Some(entries.len() as u64),
                file_count: Some(entries.len() as u64),
                pack_path: Some(args.pack_path.clone()),
                pack_name: Path::new(&args.pack_path)
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
                    .into(),
                file_name: None,
                tested_count: None,
                skipped_count: None,
                error_count: None,
                accepted_count: None,
                message: None,
            });
        }
        let mut prefix = readat(&mut src, 0, data_start as usize).map_err(ioerr)?;
        let ix = index_start as usize;
        prefix[ix..ix + index.len()].copy_from_slice(&index);
        writeat(&mut dst, 0, &prefix).map_err(ioerr)?;
        dst.set_len(out).map_err(ioerr)?;
        dst.sync_all().map_err(ioerr)?;
        drop(dst);
        drop(src);
        ctx.check_cancelled()
            .map_err(|_| "Compression canceled".to_string())?;
        if same {
            if let Some(b) = args.backup.as_ref() {
                fs::create_dir_all(&b.dir).map_err(ioerr)?;
                let bp = backup_name(
                    Path::new(&b.dir),
                    source
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .as_ref(),
                )?;
                backup_path = Some(bp.to_string_lossy().into_owned());
                backup_and_publish(source, &temp, target, &bp, |from, to| fs::copy(from, to))?;
            } else {
                replace(ctx, &temp, target, "whmm-staging-rollback")?;
            }
        } else {
            replace(ctx, &temp, target, "whmm-copy-rollback")?;
        }
        Ok(count)
    })();
    let _ = fs::remove_file(&temp);
    match result {
        Ok(count) => {
            let size = fs::metadata(target).map(|s| s.len()).unwrap_or(0);
            CompressResult {
                success: true,
                pack_path: Some(target.to_string_lossy().into_owned()),
                backup_path,
                original_size: Some(stat.len()),
                compressed_size: Some(size),
                compressed_file_count: Some(count),
                error: None,
            }
        }
        Err(e) => CompressResult {
            success: false,
            pack_path: None,
            backup_path,
            original_size: None,
            compressed_size: None,
            compressed_file_count: None,
            error: Some(e),
        },
    }
}

#[specta::specta]
pub async fn pack_compression_compress(
    ctx: CommandContext,
    args: CompressArgs,
) -> Result<CompressResult, CommandError> {
    compress(&ctx, args).await
}
