//! `AppState`: the main-process state that Rust owns (T1). Every change goes through [`AppState::txn`]: the closure
//! mutates the state, and when it changed a mirrored field the version is bumped once and the delta (plus the window
//! events the closure queued) is emitted before the lock is released. Event order therefore equals version order, and a
//! check-then-publish (the newest scan, the game switch) is atomic, which TypeScript got from being single threaded.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::log::{AppLog, DEFAULT_MAX_SIZE, DEV_MAX_SIZE};
use super::platform;
use crate::error::CommandError;
use crate::events::{EventSink, WindowTarget};

/// What the shell knows before Rust can ask: handed to [`AppState::init`] once per process.
#[derive(Debug, Clone, Deserialize, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PlatformFacts {
    pub is_dev: bool,
    pub app_version: String,
    /// `%APPDATA%\wh3mm` (Electron `app.getPath("userData")`, the Tauri `user_data` resolver).
    pub user_data_dir: String,
    /// `process.argv.slice(1)` / `std::env::args().skip(1)`.
    #[serde(default)]
    pub start_args: Vec<String>,
}

/// A versioned set of changed `appData` fields (camelCase keys, whole new values). The snapshot is a delta with every field.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AppStateDelta {
    pub version: u64,
    pub changes: Map<String, Value>,
}

struct Inner {
    version: u64,
    facts: Option<PlatformFacts>,
    is_admin: bool,
    can_create_symbolic_links: bool,
    start_args: Vec<String>,
    is_wh3_running: bool,
    /// Transitional: pushed by TypeScript until 1b moves the game into this state.
    current_game: String,
    /// Set by `sendApiExists`: main-window events before it are dropped (the renderer has no listeners yet).
    main_ready: bool,
}

/// One state transaction: field changes plus queued window events.
pub(crate) struct Txn<'a> {
    inner: &'a mut Inner,
    changes: Map<String, Value>,
    windows: Vec<(WindowTarget, String, String)>,
}

impl Txn<'_> {
    fn change<T: Serialize>(&mut self, key: &str, value: &T) {
        if let Ok(value) = serde_json::to_value(value) {
            self.changes.insert(key.to_owned(), value);
        }
    }

    /// Queues `channel` for the main window; dropped while the renderer has not said hello.
    pub(crate) fn to_main<T: Serialize>(&mut self, channel: &str, payload: &T) {
        if !self.inner.main_ready {
            return;
        }
        if let Ok(json) = serde_json::to_string(payload) {
            self.windows.push((WindowTarget::Main, channel.to_owned(), json));
        }
    }
}

pub(crate) struct AppState {
    sink: Arc<dyn EventSink>,
    inner: Mutex<Inner>,
    log: OnceLock<Arc<AppLog>>,
    poll_started: AtomicBool,
    mounted: Arc<AtomicBool>,
    started: OnceLock<Instant>,
}

impl AppState {
    pub(crate) fn new(sink: Arc<dyn EventSink>) -> Self {
        Self {
            sink,
            inner: Mutex::new(Inner {
                version: 0,
                facts: None,
                is_admin: false,
                can_create_symbolic_links: false,
                start_args: Vec::new(),
                is_wh3_running: false,
                current_game: "wh3".to_owned(),
                main_ready: false,
            }),
            log: OnceLock::new(),
            poll_started: AtomicBool::new(false),
            mounted: Arc::new(AtomicBool::new(false)),
            started: OnceLock::new(),
        }
    }

    /// Runs `f` under the lock; emits the delta and the queued window events before unlocking.
    pub(crate) fn txn<R>(&self, f: impl FnOnce(&mut Txn<'_>) -> R) -> R {
        let mut guard = self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut txn = Txn { inner: &mut guard, changes: Map::new(), windows: Vec::new() };
        let result = f(&mut txn);
        let Txn { changes, windows, .. } = txn;
        if !changes.is_empty() {
            guard.version += 1;
            let delta = AppStateDelta { version: guard.version, changes };
            if let Ok(json) = serde_json::to_string(&delta) {
                self.sink.emit_state_delta(json);
            }
        }
        for (target, channel, json) in windows {
            self.sink.emit_window(target, &channel, json);
        }
        result
    }

    fn snapshot_of(inner: &Inner) -> AppStateDelta {
        let mut changes = Map::new();
        changes.insert("startArgs".into(), serde_json::to_value(&inner.start_args).unwrap_or(Value::Null));
        changes.insert("isAdmin".into(), Value::Bool(inner.is_admin));
        changes.insert("canCreateSymbolicLinks".into(), Value::Bool(inner.can_create_symbolic_links));
        changes.insert("isWH3Running".into(), Value::Bool(inner.is_wh3_running));
        AppStateDelta { version: inner.version, changes }
    }

    #[cfg(test)]
    pub(crate) fn snapshot(&self) -> AppStateDelta {
        Self::snapshot_of(&self.inner.lock().unwrap_or_else(|p| p.into_inner()))
    }

    pub(crate) fn log(&self) -> Option<&Arc<AppLog>> {
        self.log.get()
    }

    /// Records `facts`, detects admin and symlink rights, opens the log file and returns the full snapshot. Once per process.
    pub(crate) fn init(&self, facts: PlatformFacts) -> Result<AppStateDelta, CommandError> {
        let is_admin = platform::is_admin();
        let can_symlink = platform::can_create_symbolic_links(is_admin, platform::developer_mode_enabled);
        self.init_with(facts, is_admin, can_symlink)
    }

    fn init_with(&self, facts: PlatformFacts, is_admin: bool, can_symlink: bool) -> Result<AppStateDelta, CommandError> {
        let mut guard = self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard.facts.is_some() {
            return Err(CommandError::invalid_args("The app state is already initialised"));
        }
        let max_size = if facts.is_dev { DEV_MAX_SIZE } else { DEFAULT_MAX_SIZE };
        match AppLog::open(std::path::Path::new(&facts.user_data_dir), max_size) {
            Ok(log) => {
                let _ = self.log.set(Arc::new(log));
            }
            Err(error) => eprintln!("whmm: the log file could not be opened under {}: {error}", facts.user_data_dir),
        }
        guard.start_args = facts.start_args.clone();
        guard.is_admin = is_admin;
        guard.can_create_symbolic_links = can_symlink;
        guard.facts = Some(facts);
        guard.version = 1;
        let snapshot = Self::snapshot_of(&guard);
        drop(guard);
        let _ = self.started.set(Instant::now());
        if let Some(log) = self.log() {
            log.write_now("info", &format!("isAdmin: {is_admin}"));
            log.write_now("info", &format!("canCreateSymbolicLinks: {can_symlink}"));
        }
        self.start_mount_watchdog();
        Ok(snapshot)
    }

    /// Logs once when the main renderer has not reported its React mount within ten seconds.
    fn start_mount_watchdog(&self) {
        let mounted = self.mounted.clone();
        let log = self.log().cloned();
        let spawned = std::thread::Builder::new().name("whmm-mount-watchdog".into()).spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(10));
            if !mounted.load(Ordering::SeqCst) {
                if let Some(log) = log {
                    log.write_now("info", "[startup] Main renderer did not report a React mount within 10 seconds");
                }
            }
        });
        if let Err(error) = spawned {
            eprintln!("whmm: could not start the mount watchdog: {error}");
        }
    }

    pub(crate) fn renderer_main_mounted(&self) {
        if self.mounted.swap(true, Ordering::SeqCst) {
            return;
        }
        let elapsed = self.started.get().map(|at| at.elapsed().as_millis()).unwrap_or(0);
        if let Some(log) = self.log() {
            log.write_now("info", &format!("[startup] Main renderer React mounted after {elapsed}ms"));
        }
    }

    /// `sendApiExists`: the renderer's listeners exist. Sends the start-up facts. The first call also starts the game poll.
    pub(crate) fn send_api_exists(&self) -> Result<(), CommandError> {
        let facts = {
            let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            guard.facts.clone()
        };
        let Some(facts) = facts else {
            return Err(CommandError::internal("The app state was not initialised before sendApiExists"));
        };
        self.txn(|tx| {
            tx.inner.main_ready = true;
            let (is_admin, can_symlink) = (tx.inner.is_admin, tx.inner.can_create_symbolic_links);
            let start_args = tx.inner.start_args.clone();
            tx.to_main("handleLog", &"API now exists");
            tx.to_main("setIsDev", &facts.is_dev);
            tx.to_main("setStartArgs", &start_args);
            tx.to_main("setIsAdmin", &is_admin);
            tx.to_main("setCanCreateSymbolicLinks", &can_symlink);
        });
        Ok(())
    }

    /// True once: the caller starts the game poll.
    pub(crate) fn claim_poll(&self) -> bool {
        !self.poll_started.swap(true, Ordering::SeqCst)
    }

    pub(crate) fn current_game(&self) -> String {
        self.inner.lock().unwrap_or_else(|p| p.into_inner()).current_game.clone()
    }

    pub(crate) fn set_current_game(&self, game: &str) {
        self.txn(|tx| tx.inner.current_game = game.to_owned());
    }

    /// Records whether the game runs. A change is mirrored and sent to the main window; returns whether it changed.
    pub(crate) fn set_game_running(&self, running: bool) -> bool {
        self.txn(|tx| {
            if tx.inner.is_wh3_running == running {
                return false;
            }
            tx.inner.is_wh3_running = running;
            tx.change("isWH3Running", &running);
            tx.to_main("setIsWH3Running", &running);
            true
        })
    }
}

/// `gameToProcessName` of `supportedGames.ts`.
pub(crate) fn game_process_name(game: &str) -> Option<&'static str> {
    Some(match game {
        "wh2" => "Warhammer2.exe",
        "wh3" => "Warhammer3.exe",
        "threeKingdoms" => "Three_Kingdoms.exe",
        "attila" => "Attila.exe",
        "troy" => "Troy.exe",
        "pharaoh" | "dynasties" => "Pharaoh.exe",
        "rome2" => "Rome2.exe",
        "shogun2" => "shogun2.exe",
        "thrones" => "Thrones.exe",
        _ => return None,
    })
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use std::sync::Mutex as StdMutex;

    /// Records every sink call in order: `("delta", json)`, `("window:main", "channel", json)`, `("event", name, json)`.
    #[derive(Default)]
    pub struct Recorder(pub StdMutex<Vec<(String, String, String)>>);

    impl EventSink for Recorder {
        fn emit(&self, name: &str, json: String) {
            self.0.lock().unwrap().push(("event".into(), name.into(), json));
        }
        fn emit_window(&self, target: WindowTarget, channel: &str, json: String) {
            self.0.lock().unwrap().push((format!("window:{}", target.as_str()), channel.into(), json));
        }
        fn emit_state_delta(&self, json: String) {
            self.0.lock().unwrap().push(("delta".into(), String::new(), json));
        }
    }

    pub fn state() -> (AppState, Arc<Recorder>) {
        let recorder = Arc::new(Recorder::default());
        (AppState::new(recorder.clone()), recorder)
    }

    pub fn facts(dir: &std::path::Path) -> PlatformFacts {
        PlatformFacts {
            is_dev: false,
            app_version: "9.9.9".into(),
            user_data_dir: dir.to_string_lossy().into_owned(),
            start_args: vec!["-nogpu".into(), "x".into()],
        }
    }

    pub fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "whmm-appstate-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    impl AppState {
        pub fn init_for_test(&self, dir: &std::path::Path, is_admin: bool, can_symlink: bool) -> AppStateDelta {
            self.init_with(facts(dir), is_admin, can_symlink).unwrap()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::*;

    fn recorded(recorder: &Recorder) -> Vec<(String, String, String)> {
        recorder.0.lock().unwrap().clone()
    }

    #[test]
    fn init_returns_a_versioned_snapshot_and_refuses_a_second_init() {
        let dir = temp_dir("init");
        let (state, _) = state();
        let snapshot = state.init_for_test(&dir, true, true);
        assert_eq!(snapshot.version, 1);
        assert_eq!(snapshot.changes["isAdmin"], Value::Bool(true));
        assert_eq!(snapshot.changes["canCreateSymbolicLinks"], Value::Bool(true));
        assert_eq!(snapshot.changes["isWH3Running"], Value::Bool(false));
        assert_eq!(snapshot.changes["startArgs"], serde_json::json!(["-nogpu", "x"]));
        assert!(state.init_with(facts(&dir), false, false).is_err());
        assert!(dir.join("logs").join("main.log").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn send_api_exists_sends_the_start_up_facts_in_order_after_init() {
        let dir = temp_dir("hello");
        let (state, recorder) = state();
        assert!(state.send_api_exists().is_err(), "needs init first");
        state.init_for_test(&dir, false, true);
        state.send_api_exists().unwrap();
        let channels: Vec<_> = recorded(&recorder).into_iter().map(|(kind, channel, json)| (kind, channel, json)).collect();
        assert_eq!(
            channels,
            vec![
                ("window:main".to_owned(), "handleLog".to_owned(), "\"API now exists\"".to_owned()),
                ("window:main".to_owned(), "setIsDev".to_owned(), "false".to_owned()),
                ("window:main".to_owned(), "setStartArgs".to_owned(), "[\"-nogpu\",\"x\"]".to_owned()),
                ("window:main".to_owned(), "setIsAdmin".to_owned(), "false".to_owned()),
                ("window:main".to_owned(), "setCanCreateSymbolicLinks".to_owned(), "true".to_owned()),
            ]
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn main_window_events_are_dropped_until_the_renderer_said_hello() {
        let dir = temp_dir("gate");
        let (state, recorder) = state();
        state.init_for_test(&dir, true, true);
        assert!(state.set_game_running(true));
        let events = recorded(&recorder);
        assert_eq!(events.len(), 1, "only the delta, no window event: {events:?}");
        assert_eq!(events[0].0, "delta");
        state.send_api_exists().unwrap();
        recorder.0.lock().unwrap().clear();
        assert!(state.set_game_running(false));
        let events = recorded(&recorder);
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].0, "delta");
        assert_eq!(events[1], ("window:main".into(), "setIsWH3Running".into(), "false".into()));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_unchanged_value_emits_nothing_and_keeps_the_version() {
        let dir = temp_dir("same");
        let (state, recorder) = state();
        state.init_for_test(&dir, true, true);
        assert!(!state.set_game_running(false));
        assert!(recorded(&recorder).is_empty());
        assert_eq!(state.snapshot().version, 1);
        assert!(state.set_game_running(true));
        assert_eq!(state.snapshot().version, 2);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn delta_emission_order_equals_version_order_under_contention() {
        let dir = temp_dir("order");
        let (state, recorder) = state();
        let state = Arc::new(state);
        state.init_for_test(&dir, true, true);
        let threads: Vec<_> = (0..8)
            .map(|seed| {
                let state = state.clone();
                std::thread::spawn(move || {
                    for step in 0..200 {
                        state.set_game_running((seed + step) % 2 == 0);
                    }
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
        let versions: Vec<u64> = recorded(&recorder)
            .iter()
            .filter(|event| event.0 == "delta")
            .map(|event| serde_json::from_str::<AppStateDelta>(&event.2).unwrap().version)
            .collect();
        assert!(versions.len() > 100, "contention produced {} deltas", versions.len());
        assert!(versions.windows(2).all(|pair| pair[1] == pair[0] + 1), "versions must be consecutive in emit order");
        assert_eq!(*versions.last().unwrap(), state.snapshot().version);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn claim_poll_is_true_once() {
        let (state, _) = state();
        assert!(state.claim_poll());
        assert!(!state.claim_poll());
    }

    #[test]
    fn process_names_match_the_typescript_table() {
        assert_eq!(game_process_name("wh3"), Some("Warhammer3.exe"));
        assert_eq!(game_process_name("dynasties"), Some("Pharaoh.exe"));
        assert_eq!(game_process_name("shogun2"), Some("shogun2.exe"));
        assert_eq!(game_process_name("nope"), None);
        for game in ["wh2", "wh3", "threeKingdoms", "attila", "troy", "pharaoh", "dynasties", "rome2", "shogun2", "thrones"] {
            assert!(game_process_name(game).is_some(), "{game}");
        }
    }

    #[test]
    fn renderer_mounted_logs_once() {
        let dir = temp_dir("mounted");
        let (state, _) = state();
        state.init_for_test(&dir, true, true);
        state.renderer_main_mounted();
        state.renderer_main_mounted();
        let text = std::fs::read_to_string(dir.join("logs").join("main.log")).unwrap();
        assert_eq!(text.matches("Main renderer React mounted").count(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
