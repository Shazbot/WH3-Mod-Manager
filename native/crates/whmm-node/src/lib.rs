//! Node addon (cdylib). Thin napi adapter over `whmm-core`; keep logic out of this crate.
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use napi::bindgen_prelude::*;
use napi_derive::napi;

/// Run `f`, turning a panic into a JS-visible error instead of unwinding across the FFI boundary.
fn guarded<T>(f: impl FnOnce() -> Result<T>) -> Result<T> {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(result) => result,
        Err(payload) => {
            let message = payload
                .downcast_ref::<&str>()
                .map(|s| (*s).to_string())
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "unknown panic".to_string());
            Err(Error::new(Status::GenericFailure, format!("native panic: {message}")))
        }
    }
}

#[napi]
pub fn native_version() -> String {
    whmm_core::version().to_string()
}

/// Copies `buf` into a new Buffer. Uses `napi_create_buffer_copy` (V8-allocated memory) because
/// Electron's V8 memory cage forbids external buffers (`napi_create_external_buffer`).
#[napi]
pub fn echo_buffer<'env>(env: &'env Env, buf: Buffer) -> Result<BufferSlice<'env>> {
    guarded(|| BufferSlice::copy_from(env, buf.as_ref()))
}

/// Test hook: panics on purpose to prove panics surface as JS errors.
#[napi]
pub fn panic_for_test() -> Result<String> {
    guarded(|| -> Result<String> { panic!("intentional test panic") })
}

#[napi]
#[derive(Clone)]
pub struct CancelToken {
    flag: Arc<AtomicBool>,
}

#[napi]
impl CancelToken {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self { flag: Arc::new(AtomicBool::new(false)) }
    }

    #[napi]
    pub fn cancel(&self) {
        self.flag.store(true, Ordering::SeqCst);
    }

    #[napi(getter)]
    pub fn cancelled(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }
}

pub struct SleepTask {
    ms: u32,
    flag: Arc<AtomicBool>,
}

impl Task for SleepTask {
    type Output = bool;
    type JsValue = bool;

    fn compute(&mut self) -> Result<bool> {
        guarded(|| {
            let deadline = Instant::now() + Duration::from_millis(u64::from(self.ms));
            loop {
                if self.flag.load(Ordering::SeqCst) {
                    return Ok(false);
                }
                let now = Instant::now();
                if now >= deadline {
                    return Ok(true);
                }
                std::thread::sleep((deadline - now).min(Duration::from_millis(5)));
            }
        })
    }

    fn resolve(&mut self, _env: Env, output: bool) -> Result<bool> {
        Ok(output)
    }
}

/// Sleeps on the libuv pool; resolves `true` when finished, `false` if `token` was cancelled.
#[napi]
pub fn sleep_task(ms: u32, token: &CancelToken) -> AsyncTask<SleepTask> {
    AsyncTask::new(SleepTask { ms, flag: token.flag.clone() })
}

fn decompress_impl(buf: &[u8], max: f64) -> Result<Buffer> {
    guarded(|| {
        if !(max >= 0.0 && max.fract() == 0.0 && max <= 9007199254740991.0) {
            return Err(Error::new(Status::InvalidArg, "maxOutputBytes must be a non-negative safe integer"));
        }
        let max = usize::try_from(max as u64).unwrap_or(usize::MAX);
        whmm_core::compression::decompress_packed_payload(buf, max)
            .map(Buffer::from)
            .map_err(|e| Error::new(Status::GenericFailure, e.0))
    })
}

#[napi]
pub fn decompress_packed_payload_sync(buf: Buffer, max_output_bytes: f64) -> Result<Buffer> {
    decompress_impl(buf.as_ref(), max_output_bytes)
}

pub struct DecompressTask {
    buf: Buffer,
    max: f64,
}

impl Task for DecompressTask {
    type Output = Buffer;
    type JsValue = Buffer;

    fn compute(&mut self) -> Result<Buffer> {
        decompress_impl(self.buf.as_ref(), self.max)
    }

    fn resolve(&mut self, _env: Env, output: Buffer) -> Result<Buffer> {
        Ok(output)
    }
}

#[napi]
pub fn decompress_packed_payload_async(buf: Buffer, max_output_bytes: f64) -> AsyncTask<DecompressTask> {
    AsyncTask::new(DecompressTask { buf, max: max_output_bytes })
}

// ---- Pack reader (M2). Read-only; not used by production callers yet. ----

use std::sync::Mutex;

use whmm_core::pack::{
    PackGame, PackIndex, PackReader, DEFAULT_MAX_INDEX_BYTES, DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES,
};

fn js_number(value: f64) -> String {
    if value.is_infinite() {
        return if value > 0.0 { "Infinity" } else { "-Infinity" }.to_string();
    }
    format!("{value}")
}

/// Mirrors the TS `Number.isSafeInteger(x) && x >= 0` option checks.
fn limit_arg(value: Option<f64>, default: u64, label: &str) -> Result<u64> {
    let Some(v) = value else { return Ok(default) };
    if !(v >= 0.0 && v.fract() == 0.0 && v <= 9007199254740991.0) {
        return Err(Error::new(
            Status::InvalidArg,
            format!("{label} must be a non-negative safe integer, got {}", js_number(v)),
        ));
    }
    Ok(v as u64)
}

fn pack_err(e: whmm_core::pack::PackError) -> Error {
    Error::new(Status::GenericFailure, e.0)
}

fn open_reader(path: &str, game: &str, max_index_bytes: Option<f64>) -> Result<PackReader> {
    let max = limit_arg(max_index_bytes, DEFAULT_MAX_INDEX_BYTES, "maxIndexBytes")?;
    let game = PackGame::from_id(game)
        .ok_or_else(|| Error::new(Status::InvalidArg, format!("Unsupported pack game: {game}")))?;
    PackReader::open(path, game, max).map_err(pack_err)
}

/// Read-only pack handle owned by Rust. Reads are positional, so they can overlap freely.
#[napi]
pub struct NativePackReader {
    inner: Mutex<Option<Arc<PackReader>>>,
    path: String,
}

impl NativePackReader {
    fn wrap(reader: PackReader) -> Self {
        Self { path: reader.index().path.clone(), inner: Mutex::new(Some(Arc::new(reader))) }
    }

    fn get(&self) -> Result<Arc<PackReader>> {
        self.inner
            .lock()
            .map_err(|_| Error::new(Status::GenericFailure, "pack reader lock poisoned"))?
            .clone()
            .ok_or_else(|| Error::new(Status::GenericFailure, format!("Pack reader is closed for {}", self.path)))
    }
}

#[napi]
impl NativePackReader {
    #[napi(factory)]
    pub fn open(path: String, game: String, max_index_bytes: Option<f64>) -> Result<Self> {
        guarded(|| open_reader(&path, &game, max_index_bytes).map(Self::wrap))
    }

    #[napi]
    pub fn open_async(path: String, game: String, max_index_bytes: Option<f64>) -> AsyncTask<OpenPackTask> {
        AsyncTask::new(OpenPackTask { path, game, max_index_bytes })
    }

    #[napi(getter)]
    pub fn entry_count(&self) -> Result<u32> {
        guarded(|| Ok(self.get()?.index().entries.len() as u32))
    }

    #[napi(getter)]
    pub fn file_size(&self) -> Result<f64> {
        guarded(|| Ok(self.get()?.index().file_size as f64))
    }

    /// Plain object shaped like TS `CorePack`.
    #[napi]
    pub fn to_core_pack<'env>(&self, env: &'env Env) -> Result<Object<'env>> {
        guarded(|| core_pack_object(env, self.get()?.index()))
    }

    #[napi]
    pub fn read_raw(&self, index: u32) -> Result<Buffer> {
        guarded(|| {
            let reader = self.get()?;
            reader.read_raw(index as usize).map(Buffer::from).map_err(pack_err)
        })
    }

    /// Resolves with the logical (decompressed when needed) payload.
    #[napi]
    pub fn read_payload(
        &self,
        index: u32,
        max_logical_payload_bytes: Option<f64>,
    ) -> Result<AsyncTask<ReadPayloadTask>> {
        guarded(|| {
            let reader = self.get()?;
            let max = limit_arg(
                max_logical_payload_bytes,
                DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES,
                "maxLogicalPayloadBytes",
            )?;
            Ok(AsyncTask::new(ReadPayloadTask { reader, index: index as usize, max }))
        })
    }

    /// Idempotent. In-flight reads keep their own reference; the file closes when the last one ends.
    #[napi]
    pub fn close(&self) -> Result<()> {
        guarded(|| {
            if let Ok(mut guard) = self.inner.lock() {
                guard.take();
            }
            Ok(())
        })
    }
}

pub struct OpenPackTask {
    path: String,
    game: String,
    max_index_bytes: Option<f64>,
}

impl Task for OpenPackTask {
    type Output = PackReader;
    type JsValue = NativePackReader;

    fn compute(&mut self) -> Result<PackReader> {
        guarded(|| open_reader(&self.path, &self.game, self.max_index_bytes))
    }

    fn resolve(&mut self, _env: Env, output: PackReader) -> Result<NativePackReader> {
        Ok(NativePackReader::wrap(output))
    }
}

pub struct ReadPayloadTask {
    reader: Arc<PackReader>,
    index: usize,
    max: u64,
}

impl Task for ReadPayloadTask {
    type Output = Vec<u8>;
    type JsValue = Buffer;

    fn compute(&mut self) -> Result<Vec<u8>> {
        guarded(|| self.reader.read_payload(self.index, self.max).map_err(pack_err))
    }

    fn resolve(&mut self, _env: Env, output: Vec<u8>) -> Result<Buffer> {
        Ok(Buffer::from(output))
    }
}

fn core_pack_object<'env>(env: &'env Env, index: &PackIndex) -> Result<Object<'env>> {
    let h = &index.header;
    let mut header = Object::new(env)?;
    header.set("signature", Buffer::from(h.signature.to_vec()))?;
    header.set("byteMask", h.byte_mask)?;
    header.set("refFileCount", h.ref_file_count)?;
    header.set("dependencyIndexSize", h.dependency_index_size)?;
    header.set("fileCount", h.file_count)?;
    header.set("fileIndexSize", h.file_index_size)?;
    header.set("headerBuffer", Buffer::from(h.header_buffer.to_vec()))?;
    header.set("rawHeader", Buffer::from(h.raw_header.to_vec()))?;

    let mut entries = env.create_array(index.entries.len() as u32)?;
    for (i, e) in index.entries.iter().enumerate() {
        let mut obj = Object::new(env)?;
        obj.set("name", e.name.as_str())?;
        obj.set("file_size", e.file_size)?;
        obj.set("start_pos", e.start_pos as f64)?;
        obj.set("is_compressed", e.is_compressed)?;
        if let Some(hash) = e.file_name_hash {
            obj.set("file_name_hash", hash)?;
        }
        entries.set(i as u32, obj)?;
    }

    let mut out = Object::new(env)?;
    out.set("path", index.path.as_str())?;
    out.set("game", index.game.id())?;
    out.set("fileSize", index.file_size as f64)?;
    out.set("dataStart", index.data_start as f64)?;
    out.set("header", header)?;
    out.set("dependencyBytes", Buffer::from(index.dependency_bytes.clone()))?;
    out.set("dependencies", index.dependencies.clone())?;
    out.set("entries", entries)?;
    out.set("trailingBytes", Buffer::from(index.trailing_bytes.clone()))?;
    Ok(out)
}

// ---- Codec benchmarking (M3) ----

use napi::threadsafe_function::{ThreadsafeFunction, ThreadsafeFunctionCallMode};
use whmm_core::codec_bench::{
    benchmark_ranges, BenchError, BenchJob, BenchOptions, CodecOutcome, CodecSet, JobResult, DEFAULT_BYTE_BUDGET,
};

type ProgressArgs = FnArgs<(u32, u32, u32)>;
type ProgressFn = ThreadsafeFunction<ProgressArgs, (), ProgressArgs, Status, false, true>;

#[napi(object)]
pub struct BenchJobInput {
    pub id: u32,
    pub offset: f64,
    pub length: f64,
    /// `"LZ4"` or `"LZ4+ZSTD"`.
    pub codecs: String,
}

#[napi(object)]
pub struct BenchOptionsInput {
    pub threads: Option<u32>,
    pub byte_budget: Option<f64>,
    pub zstd_level: i32,
}

#[napi(object)]
pub struct CodecBenchOutcome {
    /// Codec frame length, without the 4 byte pack header.
    pub compressed_len: Option<f64>,
    pub error: Option<String>,
}

#[napi(object)]
pub struct BenchJobOutput {
    pub id: u32,
    pub read_error: Option<String>,
    pub lz4: Option<CodecBenchOutcome>,
    pub zstd: Option<CodecBenchOutcome>,
}

fn outcome_out(o: Option<CodecOutcome>) -> Option<CodecBenchOutcome> {
    o.map(|o| match o {
        CodecOutcome::Compressed(n) => CodecBenchOutcome { compressed_len: Some(n as f64), error: None },
        CodecOutcome::Failed(e) => CodecBenchOutcome { compressed_len: None, error: Some(e) },
    })
}

fn job_out(r: JobResult) -> BenchJobOutput {
    BenchJobOutput { id: r.id, read_error: r.read_error, lz4: outcome_out(r.lz4), zstd: outcome_out(r.zstd) }
}

pub struct BenchTask {
    path: String,
    jobs: Vec<BenchJob>,
    opts: BenchOptions,
    cancel: Arc<AtomicBool>,
    progress: Option<ProgressFn>,
}

impl Task for BenchTask {
    type Output = Vec<JobResult>;
    type JsValue = Vec<BenchJobOutput>;

    fn compute(&mut self) -> Result<Vec<JobResult>> {
        guarded(|| {
            // Throttle to ~20 calls/s; a non-blocking call never stalls a worker.
            let started = Instant::now();
            let last_ms = std::sync::atomic::AtomicU64::new(0);
            let progress = self.progress.as_ref();
            let callback = |completed: u32, total: u32, id: u32| {
                let Some(tsfn) = progress else { return };
                let now = started.elapsed().as_millis() as u64;
                let previous = last_ms.load(Ordering::Relaxed);
                if completed != total && now.saturating_sub(previous) < 50 && previous != 0 {
                    return;
                }
                if last_ms.compare_exchange(previous, now.max(1), Ordering::Relaxed, Ordering::Relaxed).is_ok() {
                    tsfn.call(FnArgs::from((completed, total, id)), ThreadsafeFunctionCallMode::NonBlocking);
                }
            };
            benchmark_ranges(&self.path, &self.jobs, &self.opts, &callback, &self.cancel).map_err(|e| match e {
                BenchError::Canceled => Error::new(Status::Cancelled, "Compression benchmark canceled"),
                BenchError::Setup(m) => Error::new(Status::GenericFailure, m),
            })
        })
    }

    fn resolve(&mut self, _env: Env, output: Vec<JobResult>) -> Result<Vec<BenchJobOutput>> {
        Ok(output.into_iter().map(job_out).collect())
    }
}

/// Benchmarks byte ranges of one file in parallel on a dedicated pool. Rejects with a
/// `Compression benchmark canceled` error when `token` is cancelled.
#[napi]
pub fn benchmark_compression_ranges(
    pack_path: String,
    jobs: Vec<BenchJobInput>,
    options: BenchOptionsInput,
    on_progress: Option<Function<ProgressArgs, ()>>,
    token: Option<&CancelToken>,
) -> Result<AsyncTask<BenchTask>> {
    guarded(|| {
        let mut parsed = Vec::with_capacity(jobs.len());
        for job in jobs {
            let offset = limit_arg(Some(job.offset), 0, "offset")?;
            let length = limit_arg(Some(job.length), 0, "length")?;
            let codecs = match job.codecs.as_str() {
                "LZ4" => CodecSet::Lz4,
                "LZ4+ZSTD" => CodecSet::Lz4Zstd,
                other => return Err(Error::new(Status::InvalidArg, format!("Unknown codec set: {other}"))),
            };
            parsed.push(BenchJob { id: job.id, offset, length, codecs });
        }
        let opts = BenchOptions {
            threads: options.threads.map(|t| (t as usize).max(1)),
            byte_budget: limit_arg(options.byte_budget, DEFAULT_BYTE_BUDGET, "byteBudget")?,
            zstd_level: options.zstd_level,
        };
        let progress: Option<ProgressFn> = match on_progress {
            Some(f) => Some(f.build_threadsafe_function::<ProgressArgs>().callee_handled::<false>().weak::<true>().build()?),
            None => None,
        };
        let cancel = token.map(|t| t.flag.clone()).unwrap_or_else(|| Arc::new(AtomicBool::new(false)));
        Ok(AsyncTask::new(BenchTask { path: pack_path, jobs: parsed, opts, cancel, progress }))
    })
}
