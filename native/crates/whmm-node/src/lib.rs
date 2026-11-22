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
