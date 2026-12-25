//! Runs the tool calls one after another on a thread of its own, outside the async runtime (the app client makes its
//! own). One memory cache serves them all.
use std::io::Write as _;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::oneshot;
use whmm_automation::app_client::AppHost;
use whmm_automation::cache::MemoryCache;
use whmm_automation::context::ProgressSink;
use whmm_automation::references::disk::DiskReferences;
use whmm_automation::registry::{execute, success};
use whmm_automation::{
    AutomationError, CancelToken, Code, Context, Json, JsonObject, Progress, Value,
};

use super::limit::tool_result;
use super::options::Options;
use super::session::Session;

pub struct Job {
    pub name: &'static str,
    /// The checked arguments with the operation name.
    pub request: JsonObject,
    pub progress_token: Option<Json>,
    pub cancel: CancelToken,
    pub reply: oneshot::Sender<Value>,
}

pub struct Worker {
    pub queue: mpsc::Sender<Job>,
    /// Gets a value when the thread has ended.
    pub done: mpsc::Receiver<()>,
}

struct Runner {
    options: Arc<Options>,
    session: Arc<Session>,
    cache: Option<Arc<MemoryCache>>,
    warned: bool,
}

pub fn start(options: Arc<Options>, session: Arc<Session>) -> Worker {
    let (queue, jobs) = mpsc::channel::<Job>();
    let (ended, done) = mpsc::channel();
    let cache = options
        .cache_memory_mib
        .map(|mib| Arc::new(MemoryCache::new(mib, true)));
    std::thread::spawn(move || {
        let mut runner = Runner {
            options,
            session,
            cache,
            warned: false,
        };
        // Ends when the reader drops the queue, or at the first job after the shutdown.
        loop {
            match jobs.recv_timeout(Duration::from_millis(100)) {
                Ok(job) => {
                    runner.run(job);
                    // The server lives on: give back what the job freed (mimalloc keeps it otherwise).
                    rayon::broadcast(|_| mimalloc::collect(true));
                    mimalloc::collect(true);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
            // A signal leaves the reader waiting on stdin, with the queue still open.
            if runner.session.closing() {
                break;
            }
        }
        let _ = ended.send(());
    });
    Worker { queue, done }
}

/// An operation that panics gives an error result, and the server lives on.
fn guarded(run: impl FnOnce() -> Value) -> Value {
    catch_unwind(AssertUnwindSafe(run)).unwrap_or_else(|panic| {
        let message = panic
            .downcast_ref::<&str>()
            .map(|text| text.to_string())
            .or_else(|| panic.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "Internal error".to_string());
        AutomationError::new(Code::Internal, message).to_response()
    })
}

/// The app is started from a path the request gives: over MCP it must lie under a read root, or the roots could be
/// left by running any program.
fn confine_app_path(context: &Context, request: &mut JsonObject) -> Result<(), AutomationError> {
    let Some(path) = request.get("appPath").and_then(Json::as_str) else {
        return Ok(());
    };
    let path = context.policy.assert_read_path(path)?;
    request.insert("appPath", Json::Str(path));
    Ok(())
}

impl Runner {
    fn run(&mut self, job: Job) {
        let Job {
            name,
            request,
            progress_token,
            cancel,
            reply,
        } = job;
        let response = match cancel.is_cancelled() {
            true => {
                AutomationError::new(Code::Cancelled, "Operation was cancelled before it started")
                    .to_response()
            }
            false => {
                let progress = progress_token.map(|token| self.progress(token, cancel.clone()));
                let request = request.clone();
                guarded(|| {
                    self.execute(request, cancel, progress)
                        .unwrap_or_else(|error| error.to_response())
                })
            }
        };
        self.print_cache_stats();
        let result = tool_result(response, name, &request, self.options.max_response_bytes);
        let _ = reply.send(result);
    }

    fn execute(
        &mut self,
        mut request: JsonObject,
        cancel: CancelToken,
        progress: Option<ProgressSink>,
    ) -> Result<Value, AutomationError> {
        let mut context = Context::new(self.options.policy(cancel));
        context.app = Some(AppHost::current(&context));
        context.progress = progress;
        if let Some(cache) = &self.cache {
            context.set_cache(cache.clone());
            context.disk = DiskReferences::new(
                self.options.cache_dir.as_deref(),
                self.options.whmm_cache_dir.as_deref(),
            );
        }
        confine_app_path(&context, &mut request)?;
        let outcome = execute(&context, &Json::Obj(request));
        if context.disk.take_unavailable() && !std::mem::replace(&mut self.warned, true) {
            let _ = writeln!(
                std::io::stderr(),
                "[info] Headless cache persistence is unavailable under the configured write roots; using readable cache, memory, or source data."
            );
        }
        outcome.map(success)
    }

    fn print_cache_stats(&self) {
        if !self.options.cache_stats {
            return;
        }
        let snapshot = match &self.cache {
            Some(cache) => cache.stats(),
            None => MemoryCache::disabled_stats(),
        };
        let _ = writeln!(std::io::stderr(), "[cache-stats] {}", snapshot.to_json());
    }

    fn progress(&self, token: Json, cancel: CancelToken) -> ProgressSink {
        let session = self.session.clone();
        let state = Mutex::new(Throttle::default());
        Box::new(move |update| {
            if cancel.is_cancelled() {
                return;
            }
            let Ok(mut state) = state.lock() else { return };
            if let Some((progress, message)) = state.take(update, Instant::now()) {
                let params = whmm_automation::object!(
                    "progressToken" => &token,
                    "progress" => progress,
                    "total" => (PHASES.len() * 1000) as u64,
                    "message" => message,
                );
                session.write(format!(
                    "{{\"method\":\"notifications/progress\",\"params\":{},\"jsonrpc\":\"2.0\"}}",
                    params.to_json()
                ));
            }
        })
    }
}

const PHASES: [&str; 11] = [
    "reading",
    "hashing",
    "semantic",
    "roots:before",
    "roots",
    "roots:after",
    "indexing:before",
    "indexing",
    "indexing:after",
    "traversal",
    "hydration",
];

/// At most one notification each half second for a phase, and numbers that never go back.
#[derive(Default)]
struct Throttle {
    phase: String,
    signature: String,
    time: Option<Instant>,
    last: u64,
}

impl Throttle {
    fn take(&mut self, update: &Progress, now: Instant) -> Option<(u64, String)> {
        let phase = format!("{}:{}", update.state.unwrap_or(""), update.stage);
        let signature = format!("{update:?}");
        if signature == self.signature {
            return None;
        }
        let finished =
            matches!((update.completed, update.total), (Some(done), Some(total)) if done >= total);
        let recent = self
            .time
            .is_some_and(|time| now.duration_since(time) < Duration::from_millis(500));
        if phase == self.phase && recent && !finished {
            return None;
        }
        let state_phase = format!("{}:{}", update.stage, update.state.unwrap_or(""));
        let position = |name: &str| PHASES.iter().position(|phase| *phase == name);
        let index = position(&state_phase)
            .or_else(|| position(&update.stage))
            .unwrap_or(PHASES.len() - 1);
        let fraction = match (update.completed, update.total) {
            (Some(done), Some(total)) if total > 0 => (done as f64 / total as f64).min(0.999),
            _ => 0.0,
        };
        self.last = self.last.max(((index as f64 + fraction) * 1000.0) as u64);
        let mut message = phase.clone();
        if let Some(text) = update.message.as_deref().filter(|text| !text.is_empty()) {
            message.push_str(": ");
            message.push_str(text);
        }
        // Runs of line breaks and tabs become one space.
        let mut line = String::with_capacity(message.len());
        let mut breaking = false;
        for c in message.chars() {
            let breaks = matches!(c, '\r' | '\n' | '\t');
            match breaks {
                true if !breaking => line.push(' '),
                true => {}
                false => line.push(c),
            }
            breaking = breaks;
        }
        self.phase = phase;
        self.signature = signature;
        self.time = Some(now);
        Some((self.last, line))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panic_becomes_an_internal_error() {
        let response = guarded(|| panic!("broken {}", 1));
        assert_eq!(
            response.to_json(),
            r#"{"ok":false,"error":{"code":"INTERNAL","message":"broken 1"}}"#
        );
    }

    #[test]
    fn progress_is_throttled_and_never_goes_back() {
        let mut throttle = Throttle::default();
        let start = Instant::now();
        let update = |stage: &str, completed| Progress {
            stage: stage.into(),
            completed: Some(completed),
            total: Some(4),
            ..Default::default()
        };
        let first = throttle.take(&update("hashing", 1), start);
        assert_eq!(first, Some((1250, ":hashing".to_string())));
        assert_eq!(throttle.take(&update("hashing", 2), start), None);
        assert!(throttle.take(&update("hashing", 4), start).is_some());
        let back = throttle.take(&update("reading", 1), start).unwrap();
        assert_eq!(back.0, 1999);
    }
}
