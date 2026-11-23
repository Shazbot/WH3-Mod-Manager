//! Forwards the `log` crate's records to a sink (the Node side routes them to electron-log or the console).
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

pub trait LogSink: Send + Sync {
    /// `level` is one of `error`, `warn`, `info`, `debug`, `trace`.
    fn log(&self, level: &str, target: &str, message: &str);
}

static SINK: Mutex<Option<Arc<dyn LogSink>>> = Mutex::new(None);

static OWNS_LOGGER: AtomicBool = AtomicBool::new(false);

struct Bridge;
static BRIDGE: Bridge = Bridge;

impl log::Log for Bridge {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= log::max_level()
    }

    fn log(&self, record: &log::Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let sink = SINK.lock().ok().and_then(|g| g.clone());
        if let Some(sink) = sink {
            let level = match record.level() {
                log::Level::Error => "error",
                log::Level::Warn => "warn",
                log::Level::Info => "info",
                log::Level::Debug => "debug",
                log::Level::Trace => "trace",
            };
            sink.log(level, record.target(), &record.args().to_string());
        }
    }

    fn flush(&self) {}
}

/// Routes `log` records to `sink`. The logger is installed once per process; later calls only replace the sink, so a
/// second `Backend` (tests) works. Returns false when another logger already owns the process (records then do not
/// reach the sink); that is not an error.
pub fn install(sink: Arc<dyn LogSink>, max_level: log::LevelFilter) -> bool {
    if let Ok(mut guard) = SINK.lock() {
        *guard = Some(sink);
    }
    if log::set_logger(&BRIDGE).is_ok() {
        log::set_max_level(max_level);
        OWNS_LOGGER.store(true, Ordering::SeqCst);
    }
    OWNS_LOGGER.load(Ordering::SeqCst)
}
