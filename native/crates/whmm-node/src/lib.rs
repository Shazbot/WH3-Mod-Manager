//! Node addon (cdylib). Thin napi adapter over `whmm-core`; keep logic out of this crate.
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use napi::bindgen_prelude::*;
use napi_derive::napi;
use napi::ScopedTask;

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

/// `removeDataLinkPointingAt` result: `ok`, else `reason` (a refusal) or `code`/`message` (the unlink failed).
#[napi(object)]
pub struct NativeDataLinkOutcome {
    pub ok: bool,
    pub reason: Option<String>,
    pub code: Option<String>,
    pub message: Option<String>,
}

/// Removes `<dataFolder>\<basename(deleted)>` when it is a link to the deleted pack. Synchronous on purpose: the
/// caller's scope check and this unlink must have no await between them (C3).
#[napi]
pub fn remove_data_link_pointing_at(data_folder_units: Vec<u16>, deleted_pack_path_units: Vec<u16>) -> Result<NativeDataLinkOutcome> {
    use whmm_backend::mod_files::DataLinkOutcome;
    guarded(|| {
        let out = |ok, reason: Option<&str>, code, message| NativeDataLinkOutcome { ok, reason: reason.map(str::to_owned), code, message };
        Ok(match whmm_backend::mod_files::remove_data_link_pointing_at(&data_folder_units, &deleted_pack_path_units) {
            DataLinkOutcome::Removed => out(true, None, None, None),
            DataLinkOutcome::Refused(reason) => out(false, Some(reason), None, None),
            DataLinkOutcome::Failed { code, message } => out(false, None, code, Some(message)),
        })
    })
}

#[napi]
pub fn native_version() -> String {
    whmm_core::version().to_string()
}

#[napi(object)]
pub struct NativeGameLogReadTailResult {
    pub text: String,
    pub offset: f64,
}

pub struct GameLogReadTailTask {
    path_units: Vec<u16>,
    offset: u64,
}

impl Task for GameLogReadTailTask {
    type Output = whmm_backend::game_logs::GameLogReadTailResult;
    type JsValue = NativeGameLogReadTailResult;

    fn compute(&mut self) -> Result<Self::Output> {
        guarded(|| {
            whmm_backend::game_logs::read_tail_from_units(&self.path_units, self.offset)
                .map_err(|error| Error::new(Status::GenericFailure, error.to_json()))
        })
    }

    fn resolve(&mut self, _env: Env, output: Self::Output) -> Result<Self::JsValue> {
        Ok(NativeGameLogReadTailResult {
            text: output.text,
            offset: output.offset as f64,
        })
    }
}

/// Reads complete log lines asynchronously and returns the decoded text without the backend JSON envelope.
#[napi]
pub fn game_log_read_tail(path_units: Vec<u16>, offset: f64) -> Result<AsyncTask<GameLogReadTailTask>> {
    guarded(|| {
        if !(offset >= 0.0 && offset.fract() == 0.0 && offset <= 9007199254740991.0) {
            return Err(Error::new(Status::InvalidArg, "offset must be a non-negative safe integer"));
        }
        Ok(AsyncTask::new(GameLogReadTailTask {
            path_units,
            offset: offset as u64,
        }))
    })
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

pub struct CompressPayloadTask {
    buf: Buffer,
    zstd: bool,
    level: i32,
}

impl Task for CompressPayloadTask {
    type Output = Vec<u8>;
    type JsValue = Buffer;

    fn compute(&mut self) -> Result<Vec<u8>> {
        guarded(|| {
            let codec = if self.zstd {
                whmm_core::codec_bench::FrameCodec::Zstd
            } else {
                whmm_core::codec_bench::FrameCodec::Lz4
            };
            whmm_core::codec_bench::compress_frame(self.buf.as_ref(), codec, self.level)
                .map_err(|e| Error::new(Status::GenericFailure, e))
        })
    }

    fn resolve(&mut self, _env: Env, output: Vec<u8>) -> Result<Buffer> {
        Ok(Buffer::from(output))
    }
}

/// Compresses to the the npm LZ4 / zstd packages frame and verifies the round trip (M8).
/// A mismatch rejects with `WHMM_ROUND_TRIP_MISMATCH`.
#[napi]
pub fn compress_payload(buf: Buffer, codec: String, zstd_level: i32) -> Result<AsyncTask<CompressPayloadTask>> {
    guarded(|| {
        let zstd = match codec.as_str() {
            "LZ4" => false,
            "ZSTD" => true,
            other => return Err(Error::new(Status::InvalidArg, format!("unknown codec {other}"))),
        };
        Ok(AsyncTask::new(CompressPayloadTask { buf, zstd, level: zstd_level }))
    })
}

pub struct ZstdTask {
    buf: Buffer,
    /// `Some(level)` compresses, `None` decompresses.
    level: Option<i32>,
}

impl Task for ZstdTask {
    type Output = Vec<u8>;
    type JsValue = Buffer;

    fn compute(&mut self) -> Result<Vec<u8>> {
        guarded(|| {
            let result = match self.level {
                Some(level) => whmm_core::zstd_codec::compress(self.buf.as_ref(), level),
                None => whmm_core::zstd_codec::decompress(self.buf.as_ref()),
            };
            result.map_err(|e| Error::new(Status::GenericFailure, e))
        })
    }

    fn resolve(&mut self, _env: Env, output: Vec<u8>) -> Result<Buffer> {
        Ok(Buffer::from(output))
    }
}

/// One zstd frame, byte-identical to the npm zstd package 7 `compress(buf, level)` (libzstd 1.5.6).
#[napi]
pub fn zstd_compress(buf: Buffer, level: i32) -> AsyncTask<ZstdTask> {
    AsyncTask::new(ZstdTask { buf, level: Some(level) })
}

/// Decodes every frame of `buf` (frames without a content size and concatenated frames included).
#[napi]
pub fn zstd_decompress(buf: Buffer) -> AsyncTask<ZstdTask> {
    AsyncTask::new(ZstdTask { buf, level: None })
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

    /// Compact binary metadata for async bulk index conversion; avoids one N-API object allocation per entry.
    #[napi]
    pub fn metadata_buffer_async(&self) -> Result<AsyncTask<PackIndexBufferTask>> {
        guarded(|| Ok(AsyncTask::new(PackIndexBufferTask { reader: self.get()? })))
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

    /// Reads one selected entry using its already-known index metadata, without converting the whole index to JS.
    #[napi]
    pub fn read_payload_at(
        &self,
        name: String,
        start_pos: f64,
        file_size: u32,
        is_compressed: bool,
        max_logical_payload_bytes: Option<f64>,
    ) -> Result<AsyncTask<ReadPayloadAtTask>> {
        guarded(|| {
            if !(start_pos >= 0.0 && start_pos.fract() == 0.0 && start_pos <= 9007199254740991.0) {
                return Err(Error::new(Status::InvalidArg, "startPos must be a non-negative safe integer"));
            }
            let reader = self.get()?;
            let max = limit_arg(
                max_logical_payload_bytes,
                DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES,
                "maxLogicalPayloadBytes",
            )?;
            Ok(AsyncTask::new(ReadPayloadAtTask {
                reader,
                name,
                start_pos: start_pos as u64,
                file_size,
                is_compressed,
                max,
            }))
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

pub struct ReadPayloadAtTask {
    reader: Arc<PackReader>,
    name: String,
    start_pos: u64,
    file_size: u32,
    is_compressed: bool,
    max: u64,
}

pub struct PackIndexBufferTask {
    reader: Arc<PackReader>,
}

fn append_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn append_u64(out: &mut Vec<u8>, value: u64) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn append_bytes(out: &mut Vec<u8>, value: &[u8]) -> Result<()> {
    append_u32(
        out,
        u32::try_from(value.len()).map_err(|_| Error::new(Status::GenericFailure, "pack index field too large"))?,
    );
    out.extend_from_slice(value);
    Ok(())
}

fn pack_index_buffer(index: &PackIndex) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    out.extend_from_slice(b"WHMMIDX1");
    append_u64(&mut out, index.file_size);
    out.extend_from_slice(&index.header.signature);
    out.extend_from_slice(&index.header.byte_mask.to_le_bytes());
    out.extend_from_slice(&index.header.ref_file_count.to_le_bytes());
    out.extend_from_slice(&index.header.dependency_index_size.to_le_bytes());
    out.extend_from_slice(&index.header.file_count.to_le_bytes());
    out.extend_from_slice(&index.header.file_index_size.to_le_bytes());
    out.extend_from_slice(&index.header.header_buffer);
    append_u32(
        &mut out,
        u32::try_from(index.dependencies.len()).map_err(|_| Error::new(Status::GenericFailure, "too many dependencies"))?,
    );
    for dependency in &index.dependencies {
        append_bytes(&mut out, dependency.as_bytes())?;
    }
    append_u32(
        &mut out,
        u32::try_from(index.entries.len()).map_err(|_| Error::new(Status::GenericFailure, "too many pack entries"))?,
    );
    for entry in &index.entries {
        append_bytes(&mut out, entry.name.as_bytes())?;
        append_u32(&mut out, entry.file_size);
        append_u64(&mut out, entry.start_pos);
        out.push(u8::from(entry.is_compressed));
        match entry.file_name_hash {
            Some(hash) => {
                out.push(1);
                append_u32(&mut out, hash);
            }
            None => out.push(0),
        }
    }
    Ok(out)
}

impl<'task> ScopedTask<'task> for PackIndexBufferTask {
    type Output = Vec<u8>;
    type JsValue = BufferSlice<'task>;

    fn compute(&mut self) -> Result<Vec<u8>> {
        guarded(|| pack_index_buffer(self.reader.index()))
    }

    fn resolve(&mut self, env: &'task Env, output: Vec<u8>) -> Result<BufferSlice<'task>> {
        BufferSlice::copy_from(env, &output)
    }
}

impl<'task> ScopedTask<'task> for ReadPayloadAtTask {
    type Output = Vec<u8>;
    type JsValue = BufferSlice<'task>;

    fn compute(&mut self) -> Result<Vec<u8>> {
        guarded(|| {
            let entries = &self.reader.index().entries;
            // Index entries retain physical order and payload positions are nondecreasing. Limit the search to this
            // position so selections don't rescan large indexes; equal positions are possible for zero-length files.
            let first_at_position = entries.partition_point(|entry| entry.start_pos < self.start_pos);
            let (relative_index, _) = entries[first_at_position..]
                .iter()
                .enumerate()
                .take_while(|(_, entry)| entry.start_pos == self.start_pos)
                .find(|(_, entry)| {
                    entry.name == self.name
                        && entry.file_size == self.file_size
                        && entry.is_compressed == self.is_compressed
                })
                .ok_or_else(|| Error::new(Status::InvalidArg, format!("Pack entry metadata not found for {}", self.name)))?;
            let index = first_at_position + relative_index;
            self.reader.read_payload(index, self.max).map_err(pack_err)
        })
    }

    fn resolve(&mut self, env: &'task Env, output: Vec<u8>) -> Result<BufferSlice<'task>> {
        BufferSlice::copy_from(env, &output)
    }
}

impl<'task> ScopedTask<'task> for ReadPayloadTask {
    type Output = Vec<u8>;
    type JsValue = BufferSlice<'task>;

    fn compute(&mut self) -> Result<Vec<u8>> {
        guarded(|| self.reader.read_payload(self.index, self.max).map_err(pack_err))
    }

    fn resolve(&mut self, env: &'task Env, output: Vec<u8>) -> Result<BufferSlice<'task>> {
        BufferSlice::copy_from(env, &output)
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

// ---- DB/LOC codec (M4). Test and benchmark surface; not used by production callers. ----

use whmm_core::db::{self, DbError, DbVersion, Schema};

fn db_err(e: DbError) -> Error {
    Error::new(Status::GenericFailure, e.0)
}

/// WH3 (or any game) schema loaded from `schema_<game>.json.zst`, owned by Rust.
#[napi]
pub struct NativeSchema {
    inner: Arc<Schema>,
}

#[napi]
impl NativeSchema {
    #[napi(factory)]
    pub fn load(path: String) -> Result<Self> {
        guarded(|| Schema::load_zst(&path).map(|s| Self { inner: Arc::new(s) }).map_err(db_err))
    }

    /// Schema from raw (uncompressed) JSON. Used by tests with a minimal schema.
    #[napi(factory)]
    pub fn from_json(json: String) -> Result<Self> {
        guarded(|| Schema::from_json_bytes(json.as_bytes()).map(|s| Self { inner: Arc::new(s) }).map_err(db_err))
    }

    #[napi]
    pub fn table_names(&self) -> Result<Vec<String>> {
        guarded(|| Ok(self.inner.table_names().to_vec()))
    }

    /// Version numbers newest first, or null when the table is unknown.
    #[napi]
    pub fn versions(&self, table: String) -> Result<Option<Vec<i32>>> {
        guarded(|| Ok(self.inner.versions(&table).map(|v| v.iter().map(|x| x.version).collect())))
    }

    /// `loadPackedTable` selection: exact `version`, or the version 0 entry when omitted.
    #[napi]
    pub fn select_version(&self, table: String, version: Option<i32>) -> Result<Option<i32>> {
        guarded(|| Ok(self.inner.select_version(&table, version).map(|v| v.version)))
    }
}

fn schema_from_json(json: &str) -> Result<DbVersion> {
    DbVersion::from_json(json).map_err(db_err)
}

/// Parses a DB table under an explicit `DBVersion` JSON. Returns a `ParsedDbTable`-shaped JSON string.
#[napi]
pub fn parse_db_table_json(buf: Buffer, schema_json: String) -> Result<String> {
    guarded(|| db::parse_db_table_to_json(buf.as_ref(), &schema_from_json(&schema_json)?).map_err(db_err))
}

/// Like `parseDbTableJson`, but selects the version from `schema` like `loadPackedTable`.
/// `label` (packed path) adds its `Invalid DB preamble/table <path>: ` message prefixes.
#[napi]
pub fn parse_db_table_with_schema_json(
    buf: Buffer,
    schema: &NativeSchema,
    table: String,
    version: Option<i32>,
    label: Option<String>,
) -> Result<String> {
    guarded(|| {
        let (parsed, chosen) =
            db::parse_with_schema(buf.as_ref(), &schema.inner, &table, version, label.as_deref()).map_err(db_err)?;
        Ok(db::parsed_table_to_json(buf.as_ref(), &parsed, chosen))
    })
}

#[napi]
pub fn parse_db_table_gui_partial_json(
    buf: Buffer,
    schema: &NativeSchema,
    table: String,
    label: Option<String>,
) -> AsyncTask<GuiPartialDbTask> {
    AsyncTask::new(GuiPartialDbTask { buf, schema: schema.inner.clone(), table, label })
}

#[napi]
pub fn parse_loc_table_json(buf: Buffer) -> Result<String> {
    guarded(|| db::parse_loc_table_to_json(buf.as_ref()).map_err(db_err))
}

#[napi]
pub fn parse_loc_table_gui_partial_json(buf: Buffer) -> AsyncTask<GuiPartialLocTask> {
    AsyncTask::new(GuiPartialLocTask { buf })
}

pub struct GuiPartialDbTask {
    buf: Buffer,
    schema: Arc<Schema>,
    table: String,
    label: Option<String>,
}

impl Task for GuiPartialDbTask {
    type Output = String;
    type JsValue = String;

    fn compute(&mut self) -> Result<String> {
        guarded(|| {
            let (partial, chosen) = db::parse_with_schema_gui_partial(
                self.buf.as_ref(),
                &self.schema,
                &self.table,
                self.label.as_deref(),
            )
            .map_err(db_err)?;
            Ok(db::partial_table_to_json(self.buf.as_ref(), &partial, chosen))
        })
    }

    fn resolve(&mut self, _env: Env, output: String) -> Result<String> {
        Ok(output)
    }
}

pub struct GuiPartialLocTask {
    buf: Buffer,
}

impl Task for GuiPartialLocTask {
    type Output = String;
    type JsValue = String;

    fn compute(&mut self) -> Result<String> {
        guarded(|| db::parse_loc_table_gui_partial_to_json(self.buf.as_ref()).map_err(db_err))
    }

    fn resolve(&mut self, _env: Env, output: String) -> Result<String> {
        Ok(output)
    }
}

/// `patchDbTableCells`: `patches_json` is `[{rowIndex, fieldIndex, value}]` using the JSON value encodings.
#[napi]
pub fn rewrite_db_table_native<'env>(
    env: &'env Env,
    buf: Buffer,
    schema_json: String,
    patches_json: String,
) -> Result<BufferSlice<'env>> {
    guarded(|| {
        let out = db::rewrite_db_table_patched(buf.as_ref(), &schema_from_json(&schema_json)?, &patches_json).map_err(db_err)?;
        BufferSlice::copy_from(env, &out)
    })
}

#[napi]
pub fn rewrite_db_table_with_schema<'env>(
    env: &'env Env,
    buf: Buffer,
    schema: &NativeSchema,
    table: String,
    version: Option<i32>,
    patches_json: String,
) -> Result<BufferSlice<'env>> {
    guarded(|| {
        let (parsed, chosen) = db::parse_with_schema(buf.as_ref(), &schema.inner, &table, version, None).map_err(db_err)?;
        let patches = db::patches_from_json(&patches_json, chosen).map_err(db_err)?;
        let out = db::patch_cells(buf.as_ref(), &parsed, chosen, &patches).map_err(db_err)?;
        BufferSlice::copy_from(env, &out)
    })
}

#[napi]
pub fn rewrite_loc_table_native<'env>(env: &'env Env, buf: Buffer, patches_json: String) -> Result<BufferSlice<'env>> {
    guarded(|| {
        let out = db::rewrite_loc_table_patched(buf.as_ref(), &patches_json).map_err(db_err)?;
        BufferSlice::copy_from(env, &out)
    })
}

/// S4a: from-scratch DB table. `table_json` is `{ schema, rows, preamble?, guid?, version?, tableFlag? }` (value
/// encodings as for patches). Parity surface; nothing in production uses it yet.
#[napi]
pub fn encode_db_table_native<'env>(env: &'env Env, table_json: String) -> Result<BufferSlice<'env>> {
    guarded(|| {
        let out = db::encode_db_table_json(&table_json).map_err(db_err)?;
        BufferSlice::copy_from(env, &out)
    })
}

/// S4a: from-scratch LOC table from `{ rows: [[key, text, tooltip]] }`.
#[napi]
pub fn encode_loc_table_native<'env>(env: &'env Env, table_json: String) -> Result<BufferSlice<'env>> {
    guarded(|| {
        let out = db::encode_loc_table_json(&table_json).map_err(db_err)?;
        BufferSlice::copy_from(env, &out)
    })
}

/// S4a parity hook: GUI parse (Latin-1 fallback, loose Boolean) then the GUI serialize of a DB table.
#[napi]
pub fn reencode_db_table_gui_native<'env>(env: &'env Env, buf: Buffer, schema_json: String) -> Result<BufferSlice<'env>> {
    guarded(|| {
        let out = db::reencode_db_table_gui(buf.as_ref(), &schema_from_json(&schema_json)?).map_err(db_err)?;
        BufferSlice::copy_from(env, &out)
    })
}

/// S4a parity hook: GUI parse then serialize of a LOC table.
#[napi]
pub fn reencode_loc_table_gui_native<'env>(env: &'env Env, buf: Buffer) -> Result<BufferSlice<'env>> {
    guarded(|| {
        let out = db::reencode_loc_table_gui(buf.as_ref()).map_err(db_err)?;
        BufferSlice::copy_from(env, &out)
    })
}

/// Benchmark hook: parses with version selection and returns only the cell count (nothing is marshalled).
#[napi]
pub fn count_db_table_cells_with_schema(buf: Buffer, schema: &NativeSchema, table: String) -> Result<f64> {
    guarded(|| {
        let (parsed, _) = db::parse_with_schema(buf.as_ref(), &schema.inner, &table, None, None).map_err(db_err)?;
        Ok(parsed.rows.iter().map(Vec::len).sum::<usize>() as f64)
    })
}

// ---- Vanilla DB / LOC cache builders (M6) ----

use whmm_core::vanilla_db_cache::{build_vanilla_db_cache, BuildError, BuildOutput, EntrySpec};
use whmm_core::vanilla_loc_cache::{build_vanilla_loc_cache, LocBuildError, LocBuildOutput, LocPackSpec};

#[napi(object)]
pub struct VanillaDbEntryInput {
    /// Index into the pack's entries.
    pub index: u32,
    pub name: String,
    pub db_name: String,
}

#[napi(object)]
pub struct VanillaDbSkipped {
    pub packed_file_path: String,
    pub reason: String,
}

#[napi(object)]
pub struct VanillaDbBuildOutput {
    /// `{ payloadBytes, pool, tables }`: `VanillaDbCacheMeta` without the identity fields.
    pub meta_json: String,
    /// Everything after the metadata block.
    pub payload: Buffer,
    pub skipped: Vec<VanillaDbSkipped>,
    pub table_count: u32,
}

pub struct VanillaDbBuildTask {
    path: String,
    game: PackGame,
    entries: Vec<EntrySpec>,
    schema: Arc<Schema>,
    threads: Option<usize>,
    cancel: Arc<AtomicBool>,
}

impl Task for VanillaDbBuildTask {
    type Output = BuildOutput;
    type JsValue = VanillaDbBuildOutput;

    fn compute(&mut self) -> Result<BuildOutput> {
        guarded(|| {
            build_vanilla_db_cache(&self.path, self.game, &self.entries, &self.schema, self.threads, &self.cancel).map_err(|e| match e {
                BuildError::Canceled => Error::new(Status::Cancelled, "Vanilla DB cache build canceled"),
                BuildError::Failed(m) => Error::new(Status::GenericFailure, m),
            })
        })
    }

    fn resolve(&mut self, _env: Env, output: BuildOutput) -> Result<VanillaDbBuildOutput> {
        Ok(VanillaDbBuildOutput {
            meta_json: output.meta_json,
            payload: Buffer::from(output.payload),
            skipped: output.skipped.into_iter().map(|(p, r)| VanillaDbSkipped { packed_file_path: p, reason: r }).collect(),
            table_count: output.table_count as u32,
        })
    }
}

/// Parses the given db.pack entries (already ordered by TypeScript) and encodes the `WDBC` content.
/// Rejects with `Vanilla DB cache build canceled` when `token` is cancelled.
#[napi]
pub fn build_vanilla_db_cache_native(
    db_pack_path: String,
    game: String,
    ordered_entries: Vec<VanillaDbEntryInput>,
    schema: &NativeSchema,
    threads: Option<u32>,
    token: Option<&CancelToken>,
) -> Result<AsyncTask<VanillaDbBuildTask>> {
    guarded(|| {
        let game = PackGame::from_id(&game)
            .ok_or_else(|| Error::new(Status::InvalidArg, format!("Unsupported pack game: {game}")))?;
        let entries = ordered_entries
            .into_iter()
            .map(|e| EntrySpec { index: e.index as usize, name: e.name, db_name: e.db_name })
            .collect();
        let cancel = token.map(|t| t.flag.clone()).unwrap_or_else(|| Arc::new(AtomicBool::new(false)));
        Ok(AsyncTask::new(VanillaDbBuildTask {
            path: db_pack_path,
            game,
            entries,
            schema: schema.inner.clone(),
            threads: threads.map(|t| (t as usize).max(1)),
            cancel,
        }))
    })
}

#[napi(object)]
pub struct VanillaLocPackInput {
    pub path: String,
    /// Loc entry names in read order.
    pub entries: Vec<String>,
}

#[napi(object)]
pub struct VanillaLocBuildOutput {
    pub bytes: Buffer,
    pub count: u32,
}

pub struct VanillaLocBuildTask {
    game: PackGame,
    packs: Vec<LocPackSpec>,
    threads: Option<usize>,
    cancel: Arc<AtomicBool>,
}

impl Task for VanillaLocBuildTask {
    type Output = LocBuildOutput;
    type JsValue = VanillaLocBuildOutput;

    fn compute(&mut self) -> Result<LocBuildOutput> {
        guarded(|| {
            build_vanilla_loc_cache(self.game, &self.packs, self.threads, &self.cancel).map_err(|e| match e {
                LocBuildError::Canceled => Error::new(Status::Cancelled, "Vanilla loc cache build canceled"),
                LocBuildError::Failed(m) => Error::new(Status::GenericFailure, m),
            })
        })
    }

    fn resolve(&mut self, _env: Env, output: LocBuildOutput) -> Result<VanillaLocBuildOutput> {
        Ok(VanillaLocBuildOutput { bytes: Buffer::from(output.bytes), count: output.count as u32 })
    }
}

/// Reads the given loc entries of each pack (in pack order) and builds the whole `WLCC` file.
#[napi]
pub fn build_vanilla_loc_cache_native(
    game: String,
    packs: Vec<VanillaLocPackInput>,
    threads: Option<u32>,
    token: Option<&CancelToken>,
) -> Result<AsyncTask<VanillaLocBuildTask>> {
    guarded(|| {
        let game = PackGame::from_id(&game)
            .ok_or_else(|| Error::new(Status::InvalidArg, format!("Unsupported pack game: {game}")))?;
        let packs = packs.into_iter().map(|p| LocPackSpec { path: p.path, entries: p.entries }).collect();
        let cancel = token.map(|t| t.flag.clone()).unwrap_or_else(|| Arc::new(AtomicBool::new(false)));
        Ok(AsyncTask::new(VanillaLocBuildTask { game, packs, threads: threads.map(|t| (t as usize).max(1)), cancel }))
    })
}

// ---- XML checks for the mod compat check (M7) ----

use whmm_core::xml_check::{check_files, FileCheck, Kind as XmlKind};

#[napi(object)]
pub struct XmlFileInput {
    pub kind: String,
    pub text: Utf16String,
}

#[napi(object)]
pub struct XmlCheckErrorOutput {
    pub code: String,
    pub msg: Utf16String,
    pub line: u32,
    pub col: Option<u32>,
}

#[napi(object)]
pub struct XmlCheckOutput {
    pub values: Option<Vec<Utf16String>>,
    pub error: Option<XmlCheckErrorOutput>,
}

fn xml_output(r: FileCheck) -> XmlCheckOutput {
    XmlCheckOutput {
        values: r.values.map(|v| v.into_iter().map(Utf16String::from).collect()),
        error: r.error.map(|e| XmlCheckErrorOutput { code: e.code.to_string(), msg: e.msg.into(), line: e.line, col: e.col }),
    }
}

/// Port of `appendToFileChecksRegistry`'s parsing and validation (the TypeScript function was removed in S1b-3b). Files run in parallel on rayon's pool.
#[napi]
pub fn check_xml_files(files: Vec<XmlFileInput>) -> Result<Vec<XmlCheckOutput>> {
    guarded(|| {
        let mut kinds = Vec::with_capacity(files.len());
        for f in &files {
            kinds.push(
                XmlKind::from_name(&f.kind)
                    .ok_or_else(|| Error::new(Status::InvalidArg, format!("Unknown XML check kind: {}", f.kind)))?,
            );
        }
        let inputs: Vec<(XmlKind, &[u16])> = kinds.iter().zip(&files).map(|(k, f)| (*k, &f.text[..])).collect();
        Ok(check_files(&inputs).into_iter().map(xml_output).collect())
    })
}

// ---- Lua syntax check for the mod compat check (S1a). ----

#[napi(object)]
pub struct LuaCheckOutput {
    pub ok: bool,
    pub line: Option<u32>,
    pub col: Option<u32>,
    pub message: Option<String>,
}

/// Lua 5.2 syntax check of each text (first error only), in parallel on a big-stack pool. Sync like `checkXmlFiles`.
#[napi]
pub fn check_lua_files(texts: Vec<String>) -> Result<Vec<LuaCheckOutput>> {
    guarded(|| {
        Ok(whmm_core::lua_check::check_lua_many(&texts)
            .into_iter()
            .map(|r| match r {
                Ok(()) => LuaCheckOutput { ok: true, line: None, col: None, message: None },
                Err(e) => LuaCheckOutput {
                    ok: false,
                    line: Some(e.line),
                    col: Some(e.col),
                    message: Some(e.message),
                },
            })
            .collect())
    })
}

// ---- ESF startpos faction removal (M9). ----

#[napi(object)]
pub struct MobileDependentsReport {
    pub beliefs_removed: u32,
    pub maps_removed: u32,
}

#[napi(object)]
pub struct FactionKeyedRowsReport {
    pub removed: u32,
    pub remapped: u32,
}

#[napi(object)]
pub struct CaiSettlementReferencesReport {
    pub owners_remapped: u32,
    pub garrison_references_cleared: u32,
    pub region_group_arrays_remapped: u32,
}

/// `RemoveFactionsFromStartposReport`: everything `removeFactions` returns plus `keptRegionOwners`.
#[napi(object)]
pub struct RemoveFactionsFromStartposReport {
    pub requested: Vec<String>,
    pub removed_keys: Vec<String>,
    pub absent_keys: Vec<String>,
    pub factions_before: u32,
    pub factions_after: u32,
    pub characters_removed: u32,
    pub mobiles_removed: u32,
    pub units_removed: u32,
    pub posts_removed: u32,
    pub mobile_dependents: MobileDependentsReport,
    pub relationships_removed: u32,
    pub pairs_removed: u32,
    pub indexed_lists: std::collections::HashMap<String, u32>,
    pub faction_id_fields_remapped: u32,
    pub stances_removed: u32,
    pub managers_removed: u32,
    pub inactive_targets_without_manager: Vec<i64>,
    pub historical_maps_removed: u32,
    pub beliefs_removed: u32,
    pub family_removed: u32,
    pub names_removed: u32,
    pub components_removed: u32,
    pub mobile_references_removed: u32,
    pub dependent_references_removed: u32,
    pub ownership_rows_removed: u32,
    pub region_references_transferred: u32,
    pub region_owner_ids_remapped: u32,
    pub province_owner_ids_remapped: u32,
    pub faction_keyed_rows: FactionKeyedRowsReport,
    pub cai_settlement_references: CaiSettlementReferencesReport,
    pub cai_military_force_building_slots_removed: u32,
    pub cai_technologies_removed: u32,
    pub transfers: std::collections::HashMap<String, String>,
    pub kept_region_owners: Vec<String>,
}

fn count(n: usize) -> u32 {
    n.min(u32::MAX as usize) as u32
}

fn to_js_report(r: whmm_esf::edit::startpos::StartposReport) -> RemoveFactionsFromStartposReport {
    let report = r.report;
    RemoveFactionsFromStartposReport {
        requested: report.requested,
        removed_keys: report.removed_keys,
        absent_keys: report.absent_keys,
        factions_before: count(report.factions_before),
        factions_after: count(report.factions_after),
        characters_removed: count(report.characters_removed),
        mobiles_removed: count(report.mobiles_removed),
        units_removed: count(report.units_removed),
        posts_removed: count(report.posts_removed),
        mobile_dependents: MobileDependentsReport {
            beliefs_removed: count(report.mobile_dependents.beliefs_removed),
            maps_removed: count(report.mobile_dependents.maps_removed),
        },
        relationships_removed: count(report.relationships_removed),
        pairs_removed: count(report.pairs_removed),
        indexed_lists: report.indexed_lists.into_iter().map(|(k, v)| (k, count(v))).collect(),
        faction_id_fields_remapped: count(report.faction_id_fields_remapped),
        stances_removed: count(report.stances_removed),
        managers_removed: count(report.managers_removed),
        inactive_targets_without_manager: report.inactive_targets_without_manager,
        historical_maps_removed: count(report.historical_maps_removed),
        beliefs_removed: count(report.beliefs_removed),
        family_removed: count(report.family_removed),
        names_removed: count(report.names_removed),
        components_removed: count(report.components_removed),
        mobile_references_removed: count(report.mobile_references_removed),
        dependent_references_removed: count(report.dependent_references_removed),
        ownership_rows_removed: count(report.ownership_rows_removed),
        region_references_transferred: count(report.region_references_transferred),
        region_owner_ids_remapped: count(report.region_owner_ids_remapped),
        province_owner_ids_remapped: count(report.province_owner_ids_remapped),
        faction_keyed_rows: FactionKeyedRowsReport {
            removed: count(report.faction_keyed_rows.removed),
            remapped: count(report.faction_keyed_rows.remapped),
        },
        cai_settlement_references: CaiSettlementReferencesReport {
            owners_remapped: count(report.cai_settlement_references.owners_remapped),
            garrison_references_cleared: count(report.cai_settlement_references.garrison_references_cleared),
            region_group_arrays_remapped: count(report.cai_settlement_references.region_group_arrays_remapped),
        },
        cai_military_force_building_slots_removed: count(report.cai_military_force_building_slots_removed),
        cai_technologies_removed: count(report.cai_technologies_removed),
        transfers: report.transfers.into_iter().collect(),
        kept_region_owners: r.kept_region_owners,
    }
}

pub struct RemoveFactionsTask {
    input_path: String,
    output_path: String,
    keys: Vec<String>,
    keep_region_owners: bool,
    transfers: Vec<(String, String)>,
}

fn io_error(what: &str, path: &str, e: std::io::Error) -> Error {
    Error::new(Status::GenericFailure, format!("{what} {path}: {e}"))
}

impl Task for RemoveFactionsTask {
    type Output = whmm_esf::edit::startpos::StartposReport;
    type JsValue = RemoveFactionsFromStartposReport;

    fn compute(&mut self) -> Result<Self::Output> {
        guarded(|| {
            let outer = std::fs::read(&self.input_path).map_err(|e| io_error("Failed to read", &self.input_path, e))?;
            let options = whmm_esf::edit::startpos::StartposOptions {
                keep_region_owners: self.keep_region_owners,
                transfers: self.transfers.clone(),
            };
            let (buffer, report) =
                whmm_esf::edit::startpos::remove_factions_from_startpos(&outer, &self.keys, &options, &mut |_| {})
                    .map_err(|e| Error::new(Status::GenericFailure, e.0))?;
            drop(outer);
            std::fs::write(&self.output_path, &buffer).map_err(|e| io_error("Failed to write", &self.output_path, e))?;
            Ok(report)
        })
    }

    fn resolve(&mut self, _env: Env, output: Self::Output) -> Result<Self::JsValue> {
        Ok(to_js_report(output))
    }
}

/// Port of `removeFactionsFromStartpos` that reads `inputPath` and writes `outputPath` itself, so the large
/// buffers never cross into JS. `options.transfers` is read in JavaScript key order.
#[napi]
pub fn remove_factions_from_startpos_file(
    input_path: String,
    output_path: String,
    keys: Vec<String>,
    options: Object,
) -> Result<AsyncTask<RemoveFactionsTask>> {
    guarded(|| {
        let keep_region_owners = options.get::<bool>("keepRegionOwners")?.unwrap_or(false);
        let mut transfers = Vec::new();
        if let Some(object) = options.get::<Object>("transfers")? {
            for key in Object::keys(&object)? {
                let value = object.get::<String>(&key)?.unwrap_or_default();
                transfers.push((key, value));
            }
        }
        Ok(AsyncTask::new(RemoveFactionsTask { input_path, output_path, keys, keep_region_owners, transfers }))
    })
}

#[napi(object)]
pub struct EsfRoundTripResult {
    pub was_compressed: bool,
    pub record_count: u32,
    pub inner_bytes: f64,
    pub outer_bytes: f64,
}

pub struct RoundTripTask {
    input_path: String,
    inner_output_path: String,
    outer_output_path: String,
}

impl Task for RoundTripTask {
    type Output = EsfRoundTripResult;
    type JsValue = EsfRoundTripResult;

    fn compute(&mut self) -> Result<Self::Output> {
        guarded(|| {
            let outer = std::fs::read(&self.input_path).map_err(|e| io_error("Failed to read", &self.input_path, e))?;
            let trip = whmm_esf::roundtrip::round_trip(&outer).map_err(|e| Error::new(Status::GenericFailure, e.0))?;
            std::fs::write(&self.inner_output_path, &trip.inner)
                .map_err(|e| io_error("Failed to write", &self.inner_output_path, e))?;
            std::fs::write(&self.outer_output_path, &trip.outer)
                .map_err(|e| io_error("Failed to write", &self.outer_output_path, e))?;
            Ok(EsfRoundTripResult {
                was_compressed: trip.was_compressed,
                record_count: count(trip.record_count),
                inner_bytes: trip.inner.len() as f64,
                outer_bytes: trip.outer.len() as f64,
            })
        })
    }

    fn resolve(&mut self, _env: Env, output: Self::Output) -> Result<Self::JsValue> {
        Ok(output)
    }
}

/// Stage A of the ESF port: open `inputPath`, rebuild the tree unchanged and write the inner file and the
/// repacked outer file. Test hook for the byte-identity checks against the TypeScript codec.
#[napi]
pub fn round_trip_esf_file(
    input_path: String,
    inner_output_path: String,
    outer_output_path: String,
) -> AsyncTask<RoundTripTask> {
    AsyncTask::new(RoundTripTask { input_path, inner_output_path, outer_output_path })
}

/// The message Node's `fs.readFileSync` throws for a missing or unreadable file.
fn node_read_error(path: &str, e: std::io::Error) -> Error {
    let message = match e.kind() {
        std::io::ErrorKind::NotFound => format!("ENOENT: no such file or directory, open '{path}'"),
        std::io::ErrorKind::PermissionDenied => format!("EACCES: permission denied, open '{path}'"),
        _ => format!("Failed to read {path}: {e}"),
    };
    Error::new(Status::GenericFailure, message)
}

pub struct ReadCampaignStateTask {
    path: String,
    resources_json: Option<String>,
}

impl Task for ReadCampaignStateTask {
    type Output = String;
    type JsValue = String;

    fn compute(&mut self) -> Result<Self::Output> {
        guarded(|| {
            let outer = std::fs::read(&self.path).map_err(|e| node_read_error(&self.path, e))?;
            let resources = match &self.resources_json {
                Some(text) => Some(
                    whmm_esf::campaign_save::parse_resource_map(text)
                        .map_err(|e| Error::new(Status::GenericFailure, e.0))?,
                ),
                None => None,
            };
            whmm_esf::campaign_save::read_campaign_state(outer, resources.as_ref())
                .map_err(|e| Error::new(Status::GenericFailure, e.0))
        })
    }

    fn resolve(&mut self, _env: Env, output: Self::Output) -> Result<Self::JsValue> {
        Ok(output)
    }
}

/// Port of `extractCampaignState`: reads a campaign save or startpos and returns the state
/// (`campaignKey`, `regions`, `faction_to_chars`, `warnings`) as one JSON string. `resourceBySlotTemplateJson` is the
/// JSON of the worker's `resourceBySlotTemplate` map (omit it when the table is unavailable).
#[napi]
pub fn read_campaign_state_file(
    path: String,
    resource_by_slot_template_json: Option<String>,
) -> AsyncTask<ReadCampaignStateTask> {
    AsyncTask::new(ReadCampaignStateTask { path, resources_json: resource_by_slot_template_json })
}

pub struct ApplyCampaignEditsTask {
    input_path: String,
    output_path: String,
    edits_json: String,
}

impl Task for ApplyCampaignEditsTask {
    type Output = String;
    type JsValue = String;

    fn compute(&mut self) -> Result<Self::Output> {
        guarded(|| {
            let outer = std::fs::read(&self.input_path).map_err(|e| node_read_error(&self.input_path, e))?;
            let (buffer, result) = whmm_esf::campaign_save::apply_campaign_edits_json(&outer, &self.edits_json)
                .map_err(|e| Error::new(Status::GenericFailure, e.0))?;
            let bytes: &[u8] = buffer.as_deref().unwrap_or(&outer);
            std::fs::write(&self.output_path, bytes).map_err(|e| io_error("Failed to write", &self.output_path, e))?;
            Ok(result)
        })
    }

    fn resolve(&mut self, _env: Env, output: Self::Output) -> Result<Self::JsValue> {
        Ok(output)
    }
}

/// Port of `applyCampaignEdits`: reads `inputPath`, applies the `CampaignEdits` JSON, verifies and repacks, and writes
/// `outputPath` itself. Resolves with `{"applied": [...], "skipped": [...]}` as JSON text.
#[napi]
pub fn apply_campaign_edits_file(
    input_path: String,
    output_path: String,
    edits_json: String,
) -> AsyncTask<ApplyCampaignEditsTask> {
    AsyncTask::new(ApplyCampaignEditsTask { input_path, output_path, edits_json })
}

// ---- Backend commands (F1) ----

use whmm_backend::{Backend, EventSink, LogSink};

type EventArgs = FnArgs<(String, String)>;
type EventFn = ThreadsafeFunction<EventArgs, (), EventArgs, Status, false, true>;
type LogArgs = FnArgs<(String, String, String)>;
type LogFn = ThreadsafeFunction<LogArgs, (), LogArgs, Status, false, true>;

/// Weak, non-blocking callbacks: they never keep Node alive and never stall a Rust worker. After shutdown the call
/// fails and the event is dropped.
struct JsSink {
    on_event: EventFn,
    on_log: LogFn,
}

impl EventSink for JsSink {
    fn emit(&self, name: &str, payload_json: String) {
        self.on_event.call(FnArgs::from((name.to_string(), payload_json)), ThreadsafeFunctionCallMode::NonBlocking);
    }
}

impl LogSink for JsSink {
    fn log(&self, level: &str, target: &str, message: &str) {
        self.on_log.call(
            FnArgs::from((level.to_string(), target.to_string(), message.to_string())),
            ThreadsafeFunctionCallMode::NonBlocking,
        );
    }
}

/// The long-lived Rust backend (`whmm-backend`). Errors reject with an `Error` whose message is the JSON of
/// `CommandError` (`{ code, message }`).
#[napi]
pub struct NativeBackend {
    backend: Backend,
}

#[napi]
impl NativeBackend {
    #[napi(constructor)]
    pub fn new(
        on_event: Function<EventArgs, ()>,
        on_log: Function<LogArgs, ()>,
    ) -> Result<Self> {
        guarded(|| {
            let on_event: EventFn =
                on_event.build_threadsafe_function::<EventArgs>().callee_handled::<false>().weak::<true>().build()?;
            let on_log: LogFn =
                on_log.build_threadsafe_function::<LogArgs>().callee_handled::<false>().weak::<true>().build()?;
            let sink = Arc::new(JsSink { on_event, on_log });
            whmm_backend::log_bridge::install(sink.clone(), log::LevelFilter::Info);
            Ok(Self { backend: Backend::new(whmm_core::version(), sink) })
        })
    }

    /// Runs a command. Resolves with the result JSON; rejects with the `CommandError` JSON as the message.
    #[napi]
    pub fn command<'env>(
        &self,
        env: &'env Env,
        name: String,
        args_json: String,
        request_id: Option<String>,
    ) -> Result<PromiseRaw<'env, String>> {
        guarded(|| {
            let backend = self.backend.clone();
            env.spawn_future(async move {
                backend
                    .call(&name, &args_json, request_id.as_deref())
                    .await
                    .map_err(|e| Error::new(Status::GenericFailure, e.to_json()))
            })
        })
    }

    /// Runs one command with byte attachments. Inputs are copied while still on the JavaScript thread; returned
    /// attachments are copied into V8-owned Buffers in the promise resolver (Electron does not allow external buffers).
    #[napi]
    pub fn command_with_buffers<'env>(
        &self,
        env: &'env Env,
        name: String,
        args_json: String,
        buffers: Vec<Uint8Array>,
        request_id: Option<String>,
    ) -> Result<PromiseRaw<'env, Object<'env>>> {
        guarded(|| {
            // This executes synchronously in the napi callback, before the backend future is spawned.
            let buffers: Vec<Vec<u8>> = buffers.into_iter().map(|buffer| buffer.as_ref().to_vec()).collect();
            let backend = self.backend.clone();
            env.spawn_future_with_callback(
                async move {
                    backend
                        .call_with_buffers(&name, &args_json, buffers, request_id.as_deref())
                        .await
                        .map_err(|error| Error::new(Status::GenericFailure, error.to_json()))
                },
                |env, (json, buffers)| {
                    let mut result = Object::new(env)?;
                    result.set_named_property("json", json)?;
                    let returned = buffers
                        .iter()
                        .map(|bytes| BufferSlice::copy_from(env, bytes))
                        .collect::<Result<Vec<_>>>()?;
                    result.set_named_property("buffers", returned)?;
                    Ok(result)
                },
            )
        })
    }

    /// Cancels an in-flight request; unknown ids are ignored.
    #[napi]
    pub fn cancel(&self, request_id: String) -> Result<()> {
        guarded(|| {
            self.backend.cancel(&request_id);
            Ok(())
        })
    }

    /// Drops the models and open readers (see `Backend::release_memory`). For tests and benchmarks.
    #[napi]
    pub fn release_memory(&self) -> Result<()> {
        guarded(|| {
            self.backend.release_memory();
            Ok(())
        })
    }

    #[napi]
    pub fn command_names(&self) -> Result<Vec<String>> {
        guarded(|| Ok(self.backend.command_names()))
    }
}

// ---- Pack writer (S4a) ----

use whmm_core::pack_write::{self, PackType, PackWriteEntry, RewriteOptions};

#[napi(object)]
pub struct PackAdditionInput {
    pub name: String,
    pub bytes: Buffer,
    pub is_compressed: bool,
    pub file_name_hash: Option<u32>,
}

#[napi(object)]
pub struct PackWriteOptionsInput {
    pub replace_duplicates: Option<bool>,
    pub removed_file_names: Option<Vec<String>>,
    pub dependency_packs: Option<Vec<String>>,
    /// `"mod"` or `"movie"`.
    pub pack_type: Option<String>,
    pub max_index_bytes: Option<f64>,
}

fn write_options(o: Option<PackWriteOptionsInput>) -> Result<(RewriteOptions, Option<f64>)> {
    let Some(o) = o else { return Ok((RewriteOptions::default(), None)) };
    let pack_type = match o.pack_type.as_deref() {
        None => None,
        Some("mod") => Some(PackType::Mod),
        Some("movie") => Some(PackType::Movie),
        Some(other) => return Err(Error::new(Status::InvalidArg, format!("Unsupported pack type: {other}"))),
    };
    Ok((
        RewriteOptions {
            replace_duplicates: o.replace_duplicates.unwrap_or(false),
            removed_file_names: o.removed_file_names.unwrap_or_default(),
            dependency_packs: o.dependency_packs.unwrap_or_default(),
            pack_type,
        },
        o.max_index_bytes,
    ))
}

fn additions_from(inputs: Vec<PackAdditionInput>) -> Vec<PackWriteEntry> {
    inputs
        .into_iter()
        .map(|a| {
            let mut e = PackWriteEntry::buffer(a.name, a.bytes.to_vec(), a.is_compressed);
            e.file_name_hash = a.file_name_hash;
            e
        })
        .collect()
}

/// `rewritePackFromIndex`: reads the index of `source_pack_path`, writes `output_path` directly (no temp file),
/// retained entries copied raw, `additions` appended. Parity surface; sync.
#[napi]
pub fn rewrite_pack_native(
    output_path: String,
    source_pack_path: String,
    game: String,
    additions: Vec<PackAdditionInput>,
    options: Option<PackWriteOptionsInput>,
) -> Result<()> {
    guarded(|| {
        let (opts, max_index) = write_options(options)?;
        let reader = open_reader(&source_pack_path, &game, max_index)?;
        pack_write::rewrite_pack_from_index(&output_path, reader.index(), additions_from(additions), &opts).map_err(pack_err)
    })
}

/// `writePack` (GUI save): a new sorted pack when `source_pack_path` is null, otherwise an append rewrite through
/// a temp file next to `path` renamed over it. No-op when there are no additions and nothing removed.
#[napi]
pub fn write_pack_native(
    path: String,
    game: String,
    source_pack_path: Option<String>,
    additions: Vec<PackAdditionInput>,
    options: Option<PackWriteOptionsInput>,
) -> Result<()> {
    guarded(|| {
        let (opts, max_index) = write_options(options)?;
        let pack_game = PackGame::from_id(&game)
            .ok_or_else(|| Error::new(Status::InvalidArg, format!("Unsupported pack game: {game}")))?;
        let reader = match &source_pack_path {
            Some(p) => Some(open_reader(p, &game, max_index)?),
            None => None,
        };
        pack_write::write_pack_gui(&path, pack_game, additions_from(additions), reader.as_ref(), &opts).map_err(pack_err)
    })
}
