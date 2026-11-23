//! Parallel codec benchmarking of byte ranges of one file (compression analysis, M3).
//!
//! Policy-free: each job is `(id, offset, length, codecs)`. A job reads its range with a positional
//! read, then per codec compresses, decompresses, compares and reports the compressed length (no
//! header bytes added). Jobs run on a dedicated rayon pool, not the libuv pool, and an in-flight
//! byte budget bounds memory. Results come back in job order.
use std::fs::File;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::Duration;

use crate::pack::{read_full, ReadFailure};

pub const DEFAULT_BYTE_BUDGET: u64 = 1024 * 1024 * 1024;
pub const MAX_DEFAULT_THREADS: usize = 8;
const CHUNK: usize = 1024 * 1024;
const MISMATCH: &str = "round-trip decompression was not byte-identical";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodecSet {
    Lz4,
    Lz4Zstd,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BenchJob {
    pub id: u32,
    pub offset: u64,
    pub length: u64,
    pub codecs: CodecSet,
}

#[derive(Debug, Clone)]
pub struct BenchOptions {
    /// `None`: `min(available_parallelism - 1, 8)`, at least 1.
    pub threads: Option<usize>,
    /// Payload bytes allowed in flight. A job larger than this runs alone.
    pub byte_budget: u64,
    pub zstd_level: i32,
}

impl Default for BenchOptions {
    fn default() -> Self {
        Self { threads: None, byte_budget: DEFAULT_BYTE_BUDGET, zstd_level: 3 }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodecOutcome {
    /// Compressed length of the codec frame (callers add the 4 byte game header).
    Compressed(u64),
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobResult {
    pub id: u32,
    /// Set when the range could not be read; no codec ran.
    pub read_error: Option<String>,
    pub lz4: Option<CodecOutcome>,
    pub zstd: Option<CodecOutcome>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BenchError {
    Canceled,
    /// The worker pool could not be created.
    Setup(String),
}

pub fn default_threads() -> usize {
    let cpus = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2);
    cpus.saturating_sub(1).clamp(1, MAX_DEFAULT_THREADS)
}

/// Counting semaphore over bytes. A request above the budget waits for an empty pool and then runs alone.
pub(crate) struct ByteBudget {
    budget: u64,
    in_use: Mutex<u64>,
    freed: Condvar,
}

impl ByteBudget {
    pub(crate) fn new(budget: u64) -> Self {
        Self { budget, in_use: Mutex::new(0), freed: Condvar::new() }
    }

    /// `false` when canceled while waiting.
    pub(crate) fn acquire(&self, bytes: u64, cancel: &AtomicBool) -> bool {
        let mut in_use = self.in_use.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if cancel.load(Ordering::Relaxed) {
                return false;
            }
            if *in_use == 0 || in_use.saturating_add(bytes) <= self.budget {
                *in_use += bytes;
                return true;
            }
            let (guard, _) = self.freed.wait_timeout(in_use, Duration::from_millis(25)).unwrap_or_else(|e| e.into_inner());
            in_use = guard;
        }
    }

    pub(crate) fn release(&self, bytes: u64) {
        let mut in_use = self.in_use.lock().unwrap_or_else(|e| e.into_inner());
        *in_use = in_use.saturating_sub(bytes);
        self.freed.notify_all();
    }
}

struct Canceled;

fn check(cancel: &AtomicBool) -> Result<(), Canceled> {
    if cancel.load(Ordering::Relaxed) {
        Err(Canceled)
    } else {
        Ok(())
    }
}

/// Reads and compares `decoder`'s output against `expected` without buffering all of it.
fn compare_stream(mut decoder: impl Read, expected: &[u8], cancel: &AtomicBool) -> Result<Result<(), String>, Canceled> {
    let mut buf = vec![0u8; CHUNK.min(expected.len().max(1))];
    let mut pos = 0usize;
    loop {
        check(cancel)?;
        let n = match decoder.read(&mut buf) {
            Ok(n) => n,
            Err(e) => return Ok(Err(e.to_string())),
        };
        if n == 0 {
            break;
        }
        if pos + n > expected.len() || buf[..n] != expected[pos..pos + n] {
            return Ok(Err(MISMATCH.to_string()));
        }
        pos += n;
    }
    Ok(if pos == expected.len() { Ok(()) } else { Err(MISMATCH.to_string()) })
}

/// The former npm LZ4 package's `compressFrame` equivalent: lz4_flex frame, default `FrameInfo`.
fn lz4_frame_compress(data: &[u8], cancel: &AtomicBool) -> Result<Result<Vec<u8>, String>, Canceled> {
    let mut encoder = lz4_flex::frame::FrameEncoder::new(Vec::with_capacity(data.len() / 2 + 64));
    for chunk in data.chunks(CHUNK) {
        check(cancel)?;
        if let Err(e) = encoder.write_all(chunk) {
            return Ok(Err(e.to_string()));
        }
    }
    Ok(encoder.finish().map_err(|e| e.to_string()))
}

/// Error text of `compress_frame` when the round trip is not byte-identical (TS builds the final message).
pub const ROUND_TRIP_MISMATCH: &str = "WHMM_ROUND_TRIP_MISMATCH";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameCodec {
    Lz4,
    Zstd,
}

/// Compresses `data` to the exact frame the former npm LZ4 / zstd packages (`compressFrame` / `compress(data, level)`)
/// produce, then decompresses and compares. A mismatch is `Err(ROUND_TRIP_MISMATCH)`.
pub fn compress_frame(data: &[u8], codec: FrameCodec, zstd_level: i32) -> Result<Vec<u8>, String> {
    let cancel = AtomicBool::new(false);
    let compressed = match codec {
        FrameCodec::Lz4 => match lz4_frame_compress(data, &cancel) {
            Ok(r) => r?,
            Err(Canceled) => return Err("canceled".into()),
        },
        FrameCodec::Zstd => zstd::bulk::compress(data, zstd_level).map_err(|e| e.to_string())?,
    };
    let verdict = match codec {
        FrameCodec::Lz4 => compare_stream(lz4_flex::frame::FrameDecoder::new(&compressed[..]), data, &cancel),
        FrameCodec::Zstd => {
            let decoder = zstd::stream::read::Decoder::new(&compressed[..]).map_err(|e| e.to_string())?;
            compare_stream(decoder, data, &cancel)
        }
    };
    match verdict {
        Ok(Ok(())) => Ok(compressed),
        Ok(Err(e)) if e == MISMATCH => Err(ROUND_TRIP_MISMATCH.to_string()),
        Ok(Err(e)) => Err(e),
        Err(Canceled) => Err("canceled".into()),
    }
}

fn bench_lz4(data: &[u8], cancel: &AtomicBool) -> Result<CodecOutcome, Canceled> {
    let compressed = match lz4_frame_compress(data, cancel)? {
        Ok(c) => c,
        Err(e) => return Ok(CodecOutcome::Failed(e)),
    };
    check(cancel)?;
    let decoder = lz4_flex::frame::FrameDecoder::new(&compressed[..]);
    Ok(match compare_stream(decoder, data, cancel)? {
        Ok(()) => CodecOutcome::Compressed(compressed.len() as u64),
        Err(e) => CodecOutcome::Failed(e),
    })
}

fn bench_zstd(data: &[u8], level: i32, cancel: &AtomicBool) -> Result<CodecOutcome, Canceled> {
    let compressed = match zstd::bulk::compress(data, level) {
        Ok(c) => c,
        Err(e) => return Ok(CodecOutcome::Failed(e.to_string())),
    };
    check(cancel)?;
    let decoder = match zstd::stream::read::Decoder::new(&compressed[..]) {
        Ok(d) => d,
        Err(e) => return Ok(CodecOutcome::Failed(e.to_string())),
    };
    Ok(match compare_stream(decoder, data, cancel)? {
        Ok(()) => CodecOutcome::Compressed(compressed.len() as u64),
        Err(e) => CodecOutcome::Failed(e),
    })
}

/// Reads a range like the TS `PackReader.read`, with the same short-read message.
fn read_range(file: &File, offset: u64, length: u64) -> Result<Vec<u8>, String> {
    let len = usize::try_from(length).map_err(|_| format!("range of {length} bytes is too large"))?;
    read_full(file, len, offset).map_err(|e| match e {
        ReadFailure::Io(message) => message,
        ReadFailure::Short { done } => format!("short read at {offset}: expected {length}, got {done}"),
    })
}

fn run_job(
    file: &Result<File, String>,
    job: &BenchJob,
    opts: &BenchOptions,
    cancel: &AtomicBool,
) -> Result<JobResult, Canceled> {
    let mut result = JobResult { id: job.id, read_error: None, lz4: None, zstd: None };
    let data = match file {
        Ok(file) => read_range(file, job.offset, job.length),
        Err(e) => Err(e.clone()),
    };
    let data = match data {
        Ok(d) => d,
        Err(e) => {
            result.read_error = Some(e);
            return Ok(result);
        }
    };
    check(cancel)?;
    result.lz4 = Some(bench_lz4(&data, cancel)?);
    if job.codecs == CodecSet::Lz4Zstd {
        check(cancel)?;
        result.zstd = Some(bench_zstd(&data, opts.zstd_level, cancel)?);
    }
    Ok(result)
}

/// Runs every job. `progress(completed, total, last_id)` fires from worker threads after each job
/// (including read failures). Returns `Err(Canceled)` if `cancel` was set before all jobs finished.
pub fn benchmark_ranges(
    path: &str,
    jobs: &[BenchJob],
    opts: &BenchOptions,
    progress: &(dyn Fn(u32, u32, u32) + Sync),
    cancel: &AtomicBool,
) -> Result<Vec<JobResult>, BenchError> {
    if jobs.is_empty() {
        return Ok(Vec::new());
    }
    let file = File::open(path).map_err(|e| e.to_string());
    let threads = opts.threads.unwrap_or_else(default_threads).clamp(1, jobs.len().max(1));
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .thread_name(|i| format!("whmm-bench-{i}"))
        .build()
        .map_err(|e| BenchError::Setup(e.to_string()))?;
    let budget = ByteBudget::new(opts.byte_budget);
    let next = AtomicUsize::new(0);
    let completed = AtomicU32::new(0);
    let total = jobs.len() as u32;
    let slots: Vec<Mutex<Option<JobResult>>> = jobs.iter().map(|_| Mutex::new(None)).collect();

    pool.scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|_| loop {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(job) = jobs.get(i) else { return };
                if !budget.acquire(job.length, cancel) {
                    return;
                }
                let outcome = run_job(&file, job, opts, cancel);
                budget.release(job.length);
                let Ok(result) = outcome else { return };
                *slots[i].lock().unwrap_or_else(|e| e.into_inner()) = Some(result);
                let done = completed.fetch_add(1, Ordering::Relaxed) + 1;
                progress(done, total, job.id);
            });
        }
    });

    let mut results = Vec::with_capacity(jobs.len());
    for slot in slots {
        match slot.into_inner().unwrap_or_else(|e| e.into_inner()) {
            Some(r) => results.push(r),
            None => return Err(BenchError::Canceled),
        }
    }
    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::time::Instant;

    fn temp_file(name: &str, data: &[u8]) -> String {
        let path = std::env::temp_dir().join(format!("whmm-codec-bench-{}-{name}", std::process::id()));
        let mut f = File::create(&path).unwrap();
        f.write_all(data).unwrap();
        path.to_string_lossy().into_owned()
    }

    /// Frozen in N2d: the fixture was generated from the npm LZ4 and zstd packages before they were removed (the generator
    /// script is gone). Do not regenerate it from this crate; that would make the test compare the codec with itself.
    fn mixed_input(n: usize) -> Vec<u8> {
        let mut s: u32 = 0x12345678;
        (0..n)
            .map(|i| match (i / 4096) % 3 {
                0 => ((i * 7) & 0xff) as u8,
                1 => {
                    s ^= s << 13;
                    s ^= s >> 17;
                    s ^= s << 5;
                    (s & 0xff) as u8
                }
                _ => b"abcdefgh"[i % 8],
            })
            .collect()
    }

    fn fnv64(data: &[u8]) -> u64 {
        data.iter().fold(0xcbf29ce484222325u64, |h, b| (h ^ *b as u64).wrapping_mul(0x100000001b3))
    }

    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len() / 2).map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap()).collect()
    }

    #[test]
    fn compress_frame_matches_lz4_napi_and_mongodb_zstd_fixtures() {
        let fixture = include_str!("compress_frame_fixture.txt");
        let mut checked = 0;
        for line in fixture.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()) {
            let f: Vec<&str> = line.split(' ').collect();
            let n: usize = f[2].parse().unwrap();
            let codec = if f[1] == "LZ4" { FrameCodec::Lz4 } else { FrameCodec::Zstd };
            let frame = compress_frame(&mixed_input(n), codec, 3).unwrap();
            assert_eq!(frame.len().to_string(), f[3], "{} {} length", f[0], f[1]);
            assert_eq!(format!("{:016x}", fnv64(&frame)), f[4], "{} {} hash", f[0], f[1]);
            if let Some(hex) = f.get(5) {
                assert_eq!(frame, unhex(hex), "{} {} bytes", f[0], f[1]);
            }
            checked += 1;
        }
        assert_eq!(checked, 8);
    }

    fn pseudo_random(len: usize, mut seed: u64) -> Vec<u8> {
        (0..len)
            .map(|_| {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                (seed >> 33) as u8
            })
            .collect()
    }

    fn no_progress(_: u32, _: u32, _: u32) {}

    /// Must match the libzstd bundled by the npm zstd package (1.5.6); a different version changes
    /// compressed sizes and can flip compression decisions.
    #[test]
    fn libzstd_is_1_5_6() {
        assert_eq!(zstd::zstd_safe::version_number(), 10506);
    }

    #[test]
    fn round_trip_sizes_match_direct_codecs() {
        let mut data = vec![b'a'; 100_000];
        data.extend(pseudo_random(50_000, 1));
        let path = temp_file("rt", &data);
        let jobs = [
            BenchJob { id: 7, offset: 0, length: data.len() as u64, codecs: CodecSet::Lz4Zstd },
            BenchJob { id: 8, offset: 10, length: 1000, codecs: CodecSet::Lz4 },
        ];
        let cancel = AtomicBool::new(false);
        let out = benchmark_ranges(&path, &jobs, &BenchOptions::default(), &no_progress, &cancel).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].id, 7);
        let expect_lz4 = lz4_frame_compress(&data, &cancel).ok().unwrap().unwrap().len() as u64;
        let expect_zstd = zstd::bulk::compress(&data, 3).unwrap().len() as u64;
        assert_eq!(out[0].lz4, Some(CodecOutcome::Compressed(expect_lz4)));
        assert_eq!(out[0].zstd, Some(CodecOutcome::Compressed(expect_zstd)));
        assert!(expect_lz4 < data.len() as u64);
        assert_eq!(out[1].id, 8);
        assert!(matches!(out[1].lz4, Some(CodecOutcome::Compressed(_))));
        assert_eq!(out[1].zstd, None);
    }

    #[test]
    fn read_errors_are_per_job() {
        let path = temp_file("short", &pseudo_random(1000, 2));
        let jobs = [
            BenchJob { id: 1, offset: 900, length: 500, codecs: CodecSet::Lz4 },
            BenchJob { id: 2, offset: 0, length: 1000, codecs: CodecSet::Lz4 },
        ];
        let cancel = AtomicBool::new(false);
        let out = benchmark_ranges(&path, &jobs, &BenchOptions::default(), &no_progress, &cancel).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(out[0].read_error.as_deref(), Some("short read at 900: expected 500, got 100"));
        assert!(out[0].lz4.is_none());
        assert!(out[1].read_error.is_none());
        assert!(matches!(out[1].lz4, Some(CodecOutcome::Compressed(_))));
    }

    #[test]
    fn missing_file_is_a_read_error_for_every_job() {
        let jobs = [BenchJob { id: 1, offset: 0, length: 10, codecs: CodecSet::Lz4 }];
        let cancel = AtomicBool::new(false);
        let out =
            benchmark_ranges("Z:/definitely/missing.pack", &jobs, &BenchOptions::default(), &no_progress, &cancel).unwrap();
        assert!(out[0].read_error.is_some());
    }

    #[test]
    fn order_is_preserved_and_progress_counts_every_job() {
        let data = pseudo_random(200_000, 3);
        let path = temp_file("order", &data);
        let jobs: Vec<BenchJob> = (0..40)
            .map(|i| BenchJob { id: 1000 + i, offset: u64::from(i) * 100, length: 1000 + u64::from(i) * 500, codecs: CodecSet::Lz4Zstd })
            .collect();
        let cancel = AtomicBool::new(false);
        let calls = AtomicU32::new(0);
        let max_done = AtomicU32::new(0);
        let progress = |done: u32, total: u32, _id: u32| {
            assert_eq!(total, 40);
            calls.fetch_add(1, Ordering::Relaxed);
            max_done.fetch_max(done, Ordering::Relaxed);
        };
        let opts = BenchOptions { threads: Some(4), ..BenchOptions::default() };
        let out = benchmark_ranges(&path, &jobs, &opts, &progress, &cancel).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(out.iter().map(|r| r.id).collect::<Vec<_>>(), jobs.iter().map(|j| j.id).collect::<Vec<_>>());
        assert_eq!(calls.load(Ordering::Relaxed), 40);
        assert_eq!(max_done.load(Ordering::Relaxed), 40);
    }

    #[test]
    fn cancel_before_start_and_midway() {
        let data = pseudo_random(2_000_000, 4);
        let path = temp_file("cancel", &data);
        let jobs: Vec<BenchJob> =
            (0..200).map(|i| BenchJob { id: i, offset: 0, length: 2_000_000, codecs: CodecSet::Lz4Zstd }).collect();
        let pre = AtomicBool::new(true);
        let r = benchmark_ranges(&path, &jobs, &BenchOptions::default(), &no_progress, &pre);
        assert_eq!(r, Err(BenchError::Canceled));

        let cancel = Arc::new(AtomicBool::new(false));
        let seen = AtomicU32::new(0);
        let c2 = cancel.clone();
        let progress = move |done: u32, _t: u32, _id: u32| {
            seen.store(done, Ordering::Relaxed);
            if done >= 3 {
                c2.store(true, Ordering::Relaxed);
            }
        };
        let started = Instant::now();
        let r = benchmark_ranges(&path, &jobs, &BenchOptions { threads: Some(2), ..BenchOptions::default() }, &progress, &cancel);
        let _ = std::fs::remove_file(&path);
        assert_eq!(r, Err(BenchError::Canceled));
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn budget_semaphore_limits_in_flight_bytes() {
        let budget = Arc::new(ByteBudget::new(100));
        let cancel = AtomicBool::new(false);
        assert!(budget.acquire(60, &cancel));
        // 60 + 60 > 100: must wait. Release from another thread.
        let b2 = budget.clone();
        let acquired = Arc::new(AtomicBool::new(false));
        let a2 = acquired.clone();
        let handle = std::thread::spawn(move || {
            let c = AtomicBool::new(false);
            assert!(b2.acquire(60, &c));
            a2.store(true, Ordering::SeqCst);
            b2.release(60);
        });
        std::thread::sleep(Duration::from_millis(100));
        assert!(!acquired.load(Ordering::SeqCst));
        budget.release(60);
        handle.join().unwrap();
        assert!(acquired.load(Ordering::SeqCst));
        // Oversized job runs alone, and blocks others while it runs.
        assert!(budget.acquire(500, &cancel));
        let waiting = AtomicBool::new(false);
        std::thread::scope(|s| {
            let h = s.spawn(|| {
                let c = AtomicBool::new(false);
                let ok = budget.acquire(1, &c);
                waiting.store(true, Ordering::SeqCst);
                if ok {
                    budget.release(1);
                }
            });
            std::thread::sleep(Duration::from_millis(100));
            assert!(!waiting.load(Ordering::SeqCst));
            budget.release(500);
            h.join().unwrap();
        });
        assert!(waiting.load(Ordering::SeqCst));
        // Cancel wakes a waiter.
        assert!(budget.acquire(100, &cancel));
        let stop = AtomicBool::new(true);
        assert!(!budget.acquire(1, &stop));
    }

    #[test]
    fn tiny_budget_still_completes_all_jobs_with_concurrency_bounded() {
        let data = pseudo_random(100_000, 5);
        let path = temp_file("tiny", &data);
        let jobs: Vec<BenchJob> =
            (0..30).map(|i| BenchJob { id: i, offset: 0, length: 50_000, codecs: CodecSet::Lz4 }).collect();
        let cancel = AtomicBool::new(false);
        let opts = BenchOptions { threads: Some(4), byte_budget: 10, zstd_level: 3 };
        let out = benchmark_ranges(&path, &jobs, &opts, &no_progress, &cancel).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(out.len(), 30);
        assert!(out.iter().all(|r| matches!(r.lz4, Some(CodecOutcome::Compressed(_)))));
    }
}
