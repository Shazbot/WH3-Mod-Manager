//! The startup and shutdown cases of the fixture (`startups`), replayed on the real transport: a named pipe on Windows,
//! a Unix socket elsewhere. Cases of the other platform are skipped. Endpoint naming (`endpoints`, runtime dir
//! fallbacks) is tested in `app_control/endpoint.rs`; this test only takes the string.
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;

use super::flows::FIXTURE;
use crate::app_control::core::{Core, Env, Outbound};
use crate::app_control::hub::Hub;
use crate::app_control::transport::{run, InfoFile, ServeConfig};
use crate::app_control::wire::json_string;
use crate::campaign_load::CampaignLoadResult;
use crate::s24_test_support::TempRoot;

type Logs = Arc<Mutex<Vec<(String, Option<String>)>>>;

/// An environment that only collects log lines.
pub struct LogEnv {
    pub logs: Logs,
}

impl Env for LogEnv {
    fn now_ms(&self) -> f64 {
        0.0
    }
    async fn sleep(&self, ms: f64) {
        tokio::time::sleep(Duration::from_millis(ms as u64)).await;
    }
    async fn process_alive(&self, _: &str) -> Result<bool, String> {
        Ok(false)
    }
    async fn terminate(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    async fn campaign_wait(&self, _: PathBuf, _: f64, _: f64) -> Result<CampaignLoadResult, String> {
        Err("unused".to_owned())
    }
    async fn after_game_exit(&self) -> Result<(), String> {
        Ok(())
    }
    fn emit(&self, event: Outbound) {
        if let Outbound::Log { text, detail } = event {
            self.logs.lock().unwrap().push((text, detail));
        }
    }
}

#[cfg(windows)]
mod os {
    use super::*;
    use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};

    pub const PLATFORM: &str = "win32";
    pub struct Occupant(#[expect(dead_code, reason = "held to keep the endpoint occupied")] NamedPipeServer);

    pub fn endpoint(_root: &Path, tag: &str) -> String {
        format!(r"\\.\pipe\whmm-s24-{tag}-{}", std::process::id())
    }
    pub fn occupy(endpoint: &str) -> Occupant {
        Occupant(ServerOptions::new().first_pipe_instance(true).create(endpoint).unwrap())
    }
    pub fn make_stale(_endpoint: &str) {}
    pub fn exists(_endpoint: &str) -> Option<bool> {
        None
    }
}

#[cfg(unix)]
mod os {
    use super::*;

    pub const PLATFORM: &str = "linux";
    pub struct Occupant(#[expect(dead_code, reason = "held to keep the endpoint occupied")] tokio::net::UnixListener);

    pub fn endpoint(root: &Path, _tag: &str) -> String {
        root.join("run").join("wh3mm-control-test.sock").to_string_lossy().into_owned()
    }
    pub fn occupy(endpoint: &str) -> Occupant {
        Occupant(tokio::net::UnixListener::bind(endpoint).unwrap())
    }
    /// A socket file nobody listens on, as a crashed run leaves behind.
    pub fn make_stale(endpoint: &str) {
        drop(std::os::unix::net::UnixListener::bind(endpoint).unwrap());
    }
    pub fn exists(endpoint: &str) -> Option<bool> {
        Some(Path::new(endpoint).exists())
    }
}

const SETTLE_LIMIT: Duration = Duration::from_secs(60);

fn normalize(text: &str, endpoint: &str, info: &Path) -> String {
    let flat = |value: &str| value.replace('\\', "/");
    flat(text).replace(&flat(endpoint), "<EP>").replace(&flat(&info.to_string_lossy()), "<INFO>")
}

fn expected_text(text: &str) -> String {
    text.replace("//./pipe/wh3mm-control-<user>", "<EP>")
        .replace("$ROOT/run/wh3mm-control-<user>.sock", "<EP>")
        .replace("$TMPDIR/wh3mm-control-<user>.sock", "<EP>")
        .replace("$ROOT/missing-user-data/app-control.json", "<INFO>")
}

async fn run_case(case: &Value) {
    let id = case["id"].as_str().unwrap();
    let root = TempRoot::new("startup");
    let run_dir = root.join("run");
    std::fs::create_dir_all(&run_dir).unwrap();
    let user_data = if case["missingUserData"] == true { root.join("missing-user-data") } else { root.join("userData") };
    std::fs::create_dir_all(root.join("userData")).unwrap();
    let endpoint = os::endpoint(root.path(), id);
    let plan = case["plan"]["mode"].as_str().unwrap();
    // The fixture's fake listen error has no real equivalent; a missing socket directory is the nearest one.
    let endpoint = if plan == "error" { root.join("missing-dir").join("x.sock").to_string_lossy().into_owned() } else { endpoint };
    let mut _occupant = None;
    match plan {
        "eaddrinuse-live" => _occupant = Some(os::occupy(&endpoint)),
        "eaddrinuse-stale" => os::make_stale(&endpoint),
        _ => {}
    }
    let existed_before = os::exists(&endpoint);

    let logs = Arc::new(Mutex::new(Vec::new()));
    let core = Arc::new(Core::new(LogEnv { logs: logs.clone() }, Arc::new(Hub::default())));
    let info_path = user_data.join("app-control.json");
    let exe = std::env::current_exe().unwrap().to_string_lossy().into_owned();
    let info_file = (case["packaged"] == true).then(|| InfoFile { path: info_path.clone(), exe_path: exe.clone() });
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(run(core, ServeConfig { endpoint: endpoint.clone(), info_file }, async {
        let _ = stopped.await;
    }));

    // The loop ends as soon as the start has settled. Creating the socket can stall for seconds behind the `fsync`s of
    // other tests.
    let deadline = Instant::now() + SETTLE_LIMIT;
    let settled = |logs: &Mutex<Vec<(String, Option<String>)>>| {
        let logs = logs.lock().unwrap();
        let listened = logs.iter().any(|(text, _)| text.contains("Listening"));
        let failed = logs.iter().any(|(text, _)| text.contains("unavailable"));
        let wrote = !(case["packaged"] == true) || info_path.exists() || logs.iter().any(|(text, _)| text.contains("Could not record"));
        (listened && wrote) || failed
    };
    while !settled(&logs) && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    let expect = &case["expect"];
    let after_listen = os::exists(&endpoint);
    let info_text = std::fs::read_to_string(&info_path).ok();
    let listening = logs.lock().unwrap().iter().any(|(text, _)| text.contains("Listening"));
    let _ = stop.send(());
    let reported = server.await.unwrap();
    assert_eq!(reported, listening, "{id}: run() result");
    let after_quit = os::exists(&endpoint);

    // Logs (D-LOG-TEXT: only a taken address keeps Node's wording; other listen errors carry the OS text).
    let got: Vec<Vec<String>> = logs
        .lock()
        .unwrap()
        .iter()
        .map(|(text, detail)| {
            std::iter::once(normalize(text, &endpoint, &info_path))
                .chain(detail.iter().map(|d| normalize(d, &endpoint, &info_path)))
                .collect()
        })
        .collect();
    let want: Vec<Vec<String>> = match id {
        "windows-pipe-in-use-logs-unavailable-with-error-text" => vec![vec![
            "[appControl] Control pipe unavailable:".to_owned(),
            "listen EADDRINUSE: address already in use <EP>".to_owned(),
        ]],
        "unix-other-listen-error-logs-unavailable" => vec![vec![
            "[appControl] Control pipe unavailable:".to_owned(),
            "No such file or directory (os error 2)".to_owned(),
        ]],
        _ => expect["logs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| {
                entry
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|part| match part {
                        Value::String(text) => expected_text(text),
                        other => expected_text(other["error"].as_str().unwrap()),
                    })
                    .collect()
            })
            .collect(),
    };
    assert_eq!(got, want, "{id}: logs");

    // The info file (packaged builds, after listening).
    let want_info = expect["infoFile"].as_str().map(|_| format!("{{\"exePath\":{},\"protocolVersion\":1}}", json_string(&exe)));
    assert_eq!(info_text, want_info, "{id}: info file");

    // Socket file: present while listening, removed on quit only when this run created it (D-AC-QUIT-UNLINK).
    if os::exists(&endpoint).is_some() {
        assert_eq!(after_listen, Some(expect["socketFileExists"].as_bool().unwrap()), "{id}: socket after listen");
        let want_after_quit = match id {
            // TypeScript removed another instance's live socket here; a socket we did not create stays.
            "unix-live-socket-owner-leaves-control-unavailable" => Some(true),
            _ => Some(expect["afterQuit"]["socketFileExists"].as_bool().unwrap()),
        };
        assert_eq!(after_quit, want_after_quit, "{id}: socket after quit");
        let _ = existed_before;
    }
}

#[test]
fn startup_and_shutdown_cases_match_the_fixture() {
    let fixture: Value = serde_json::from_str(FIXTURE).unwrap();
    let cases = fixture["startups"].as_array().unwrap();
    assert_eq!(cases.len(), 11);
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let mut ran = 0;
    runtime.block_on(async {
        for case in cases {
            if case["platform"] != os::PLATFORM {
                continue;
            }
            ran += 1;
            run_case(case).await;
        }
    });
    assert!(ran >= 4, "ran {ran} cases");
}

#[cfg(unix)]
#[test]
fn the_socket_is_created_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let root = TempRoot::new("socket-mode");
    let endpoint = root.join("s.sock").to_string_lossy().into_owned();
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    runtime.block_on(async {
        let logs = Arc::new(Mutex::new(Vec::new()));
        let core = Arc::new(Core::new(LogEnv { logs: logs.clone() }, Arc::new(Hub::default())));
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(run(core, ServeConfig { endpoint: endpoint.clone(), info_file: None }, async {
            let _ = stopped.await;
        }));
        let deadline = Instant::now() + SETTLE_LIMIT;
        while !Path::new(&endpoint).exists() && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let mode = std::fs::metadata(&endpoint).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "D-SOCKET-UMASK: owner-only from the start");
        let _ = stop.send(());
        assert!(server.await.unwrap());
    });
}
