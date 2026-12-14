//! Replays the 117 protocol/flow cases of `test/fixtures/s24AppControlGolden.json` against [`Core`] and the real
//! connection code (`serve_connection` over in-memory pipes) with a virtual clock. Cases that a user decision changes
//! (D-AC-*, D-NUMERIC-EDGE) assert the NEW behaviour in `patch`, never the fixture's.
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::clock::VClock;
use crate::app_control::core::{timer_ms, Core, Env, Outbound};
use crate::app_control::hub::{AppState, Hub, LaunchOutcome};
use crate::app_control::transport::serve_connection;
use crate::app_control::wire::Ordered;
use crate::campaign_load::{CampaignLoadFailed, CampaignLoadMeasured, CampaignLoadResult};
use crate::s24_test_support::materialize;

pub const FIXTURE: &str = include_str!("../../../../../../test/fixtures/s24AppControlGolden.json");
const START_MS: f64 = 1_800_000_000_000.0;
const OK_LIST: &str = r#"{"response":{"v":1,"ok":true,"result":{"game":"wh3","enabledMods":["a.pack","b.pack"],"mods":[]}}}"#;

/// `JSON.stringify` output of already ordered JSON: drops the whitespace outside strings.
fn minify(raw: &str) -> String {
    let mut out = String::new();
    let (mut in_string, mut escaped) = (false, false);
    for c in raw.chars() {
        if in_string {
            out.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
            }
        } else if c == '"' {
            in_string = true;
            out.push(c);
        } else if !c.is_whitespace() {
            out.push(c);
        }
    }
    out
}

/// The raw JSON text of the member at `path`.
fn dig(raw: &str, path: &[&str]) -> Option<String> {
    let mut current = raw.to_owned();
    for key in path {
        let mut map: HashMap<String, Box<serde_json::value::RawValue>> = serde_json::from_str(&current).ok()?;
        current = map.remove(*key)?.get().to_owned();
    }
    Some(current)
}

fn process_name(game: &str) -> &'static str {
    match game {
        "wh2" => "Warhammer2.exe",
        _ => "Warhammer3.exe",
    }
}

#[derive(Default)]
struct Calls {
    find: Vec<(f64, String)>,
    terminate: Vec<(f64, String)>,
    after_exit: Vec<f64>,
    renderer: Vec<(f64, String, bool, Value)>,
    campaign: Vec<(f64, String, f64, f64, bool)>,
}

struct World {
    /// The case's raw JSON text, so renderer replies keep their key order.
    case_raw: String,
    clock: VClock,
    hub: Arc<Hub>,
    case: Value,
    gone_at: Mutex<f64>,
    calls: Mutex<Calls>,
    logs: Mutex<Vec<(String, Option<String>)>>,
    launch_ids: AtomicU32,
}

struct FakeEnv(Arc<World>);

fn uuid_like(text: &str) -> bool {
    let parts: Vec<_> = text.split('-').map(str::len).collect();
    parts == [8, 4, 4, 4, 12] && text.chars().all(|c| c == '-' || c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

impl World {
    fn at(&self) -> f64 {
        self.clock.now()
    }

    /// The reply spec's `response` as written in the fixture (member order intact).
    fn raw_response(&self, method: &str, validate_only: bool) -> String {
        let renderer = dig(&self.case_raw, &["renderer"]).unwrap();
        let spec = (if validate_only { dig(&renderer, &["validateOnly"]) } else { None })
            .or_else(|| dig(&renderer, &["byMethod", method]))
            .or_else(|| dig(&renderer, &["default"]))
            .or_else(|| Some(OK_LIST.to_owned()))
            .unwrap();
        minify(&dig(&spec, &["response"]).unwrap())
    }

    fn handle_forward(self: &Arc<Self>, request: Value) {
        let id = request["id"].as_str().unwrap_or("").to_owned();
        let method = request["method"].as_str().unwrap_or("").to_owned();
        let params = request.get("params").cloned().unwrap_or(Value::Null);
        self.calls.lock().unwrap().renderer.push((self.at(), method.clone(), uuid_like(&id), params.clone()));
        let validate_only = params.get("validateOnly").is_some_and(|v| v.as_bool() == Some(true));
        let renderer = &self.case["renderer"];
        if method == "launch" && !validate_only {
            let outcome = renderer.get("launchOutcome").cloned().unwrap_or(serde_json::json!({"delayMs": 10, "started": true}));
            if outcome != "no-begin" {
                let launch_id = self.launch_ids.fetch_add(1, Ordering::SeqCst) + 1;
                self.hub.launch_begin(launch_id);
                if outcome != "never" {
                    let delay = outcome["delayMs"].as_f64().unwrap_or(0.0);
                    let started = outcome["started"].as_bool().unwrap_or(false);
                    let message = outcome.get("message").and_then(Value::as_str).map(str::to_owned);
                    let world = self.clone();
                    tokio::spawn(async move {
                        world.clock.sleep(delay).await;
                        world.hub.launch_outcome(launch_id, LaunchOutcome { started, message });
                    });
                }
            }
        }
        let default_spec: Value = serde_json::from_str(OK_LIST).unwrap();
        let spec = if validate_only { renderer.get("validateOnly") } else { None }
            .or_else(|| renderer.get("byMethod").and_then(|m| m.get(&method)))
            .or_else(|| renderer.get("default"))
            .cloned()
            .unwrap_or(default_spec);
        if spec["never"].as_bool() == Some(true) {
            return;
        }
        let id_mode = spec["idMode"].as_str().unwrap_or("echo").to_owned();
        let duplicates = spec["duplicates"].as_u64().unwrap_or(0);
        let body = if spec["response"].is_null() {
            "null".to_owned()
        } else {
            let mut ordered = Ordered::parse(&self.raw_response(&method, validate_only)).unwrap();
            match id_mode.as_str() {
                "unknown" => ordered.set("id", "\"not-the-forwarded-id\""),
                "none" => {}
                _ => ordered.set("id", serde_json::to_string(&id).unwrap()),
            }
            ordered.to_json()
        };
        let delay = spec["delayMs"].as_f64().unwrap_or(0.0);
        let world = self.clone();
        tokio::spawn(async move {
            if delay > 0.0 {
                world.clock.sleep(delay).await;
            }
            for _ in 0..=duplicates {
                world.hub.forward_reply(&body);
            }
        });
    }
}

impl Env for FakeEnv {
    fn now_ms(&self) -> f64 {
        START_MS + self.0.clock.now()
    }

    fn sleep(&self, ms: f64) -> impl std::future::Future<Output = ()> + Send {
        self.0.clock.sleep(timer_ms(ms))
    }

    async fn process_alive(&self, process_name: &str) -> Result<bool, String> {
        let world = &self.0;
        world.calls.lock().unwrap().find.push((world.at(), process_name.to_owned()));
        if let Some(message) = world.case["process"]["findFails"].as_str() {
            return Err(message.to_owned());
        }
        Ok(world.at() < *world.gone_at.lock().unwrap())
    }

    async fn terminate(&self, process_name: &str) -> Result<(), String> {
        let world = self.0.clone();
        world.calls.lock().unwrap().terminate.push((world.at(), process_name.to_owned()));
        match world.case["process"]["terminate"].as_str() {
            Some("throws") => Err("taskkill failed".to_owned()),
            Some("throws-sync") => Err("taskkill exploded".to_owned()),
            Some("exits") => {
                let process = &world.case["process"];
                *world.gone_at.lock().unwrap() = world.at() + process["exitDelayMs"].as_f64().unwrap_or(0.0);
                let notice = match process.get("noticeDelayMs") {
                    None => Some(0.0),
                    Some(Value::Null) => None,
                    Some(value) => value.as_f64(),
                };
                if let Some(notice) = notice {
                    let world = world.clone();
                    tokio::spawn(async move {
                        world.clock.sleep(notice).await;
                        let mut state = world.hub.state();
                        state.is_game_running = false;
                        world.hub.set_state(state);
                    });
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    async fn campaign_wait(&self, game_path: PathBuf, since_ms: f64, timeout_ms: f64) -> Result<CampaignLoadResult, String> {
        let world = &self.0;
        world.calls.lock().unwrap().campaign.push((
            world.at(),
            game_path.to_string_lossy().into_owned(),
            since_ms - START_MS,
            timeout_ms,
            world.hub.state().is_game_running,
        ));
        let campaign = &world.case["campaign"];
        if let Some(delay) = campaign["delayMs"].as_f64() {
            world.clock.sleep(delay).await;
        }
        if let Some(message) = campaign["throws"].as_str() {
            return Err(message.to_owned());
        }
        Ok(match campaign.get("result") {
            Some(result) if result["measured"] == true => CampaignLoadResult::Measured(CampaignLoadMeasured {
                measured: true,
                seconds: result["seconds"].as_f64().unwrap(),
                script_log: result["scriptLog"].as_str().unwrap().to_owned(),
            }),
            Some(result) => CampaignLoadResult::Failed(CampaignLoadFailed {
                measured: false,
                reason: result["reason"].as_str().unwrap().to_owned(),
            }),
            None => CampaignLoadResult::Failed(CampaignLoadFailed { measured: false, reason: "unset".to_owned() }),
        })
    }

    fn emit(&self, event: Outbound) {
        let world = &self.0;
        match event {
            Outbound::Log { text, detail } => world.logs.lock().unwrap().push((text, detail)),
            Outbound::Forward { request } => world.handle_forward(request),
            Outbound::AfterGameExit { exit_id } => {
                world.calls.lock().unwrap().after_exit.push(world.at());
                let process = &world.case["process"];
                let delay = process["afterGameExitDelayMs"].as_f64().unwrap_or(0.0);
                let error = match process["afterGameExit"].as_str() {
                    Some("throws") => Some("staging cleanup failed".to_owned()),
                    Some("throws-string") => Some("plain string failure".to_owned()),
                    _ => None,
                };
                let world = world.clone();
                tokio::spawn(async move {
                    if delay > 0.0 {
                        world.clock.sleep(delay).await;
                    }
                    world.hub.exit_reply(exit_id, error);
                });
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Driver

struct Conn {
    writer: Option<tokio::io::WriteHalf<tokio::io::DuplexStream>>,
    reader: tokio::task::JoinHandle<()>,
    client_closed: Arc<AtomicBool>,
}

#[derive(Default, Debug)]
struct Got {
    writes: Vec<(usize, f64, String)>,
    destroyed: Vec<(usize, f64)>,
    find: Vec<(f64, String)>,
    terminate: Vec<(f64, String)>,
    after_exit: Vec<f64>,
    renderer: Vec<(f64, String, bool, Value)>,
    campaign: Vec<(f64, String, f64, f64, bool)>,
    logs: Vec<(String, Option<String>)>,
    pending: bool,
}

struct Ui {
    ready_id: Option<u64>,
    known: HashSet<u64>,
    window: String,
}

impl Ui {
    fn ready(&self) -> bool {
        match self.window.as_str() {
            "missing" | "destroyed" => false,
            "otherId" => self.ready_id == Some(99),
            _ => self.ready_id == Some(1),
        }
    }
}

struct Harness {
    world: Arc<World>,
    core: Arc<Core<FakeEnv>>,
    state: Value,
    ui: Ui,
    conns: HashMap<usize, Conn>,
    writes: Arc<Mutex<Vec<(usize, f64, String)>>>,
    destroyed: Arc<Mutex<Vec<(usize, f64)>>>,
}

impl Harness {
    fn push_state(&self) {
        let state = &self.state;
        let game = state["game"].as_str().unwrap().to_owned();
        self.world.hub.set_state(AppState {
            app_version: "9.9.9-test".to_owned(),
            ready: self.ui.ready(),
            control_enabled: state["controlEnabled"].as_bool().unwrap(),
            process_name: process_name(&game).to_owned(),
            game,
            game_path: state["gamePath"].as_str().map(PathBuf::from),
            is_game_running: state["isGameRunning"].as_bool().unwrap(),
            enabled_mod_count: state["enabledModCount"].as_u64().unwrap() as u32,
        });
    }

    /// The adapter recomputes `ready` on window events without touching the rest of the state.
    fn push_ready(&self) {
        let mut state = self.world.hub.state();
        state.ready = self.ui.ready();
        self.world.hub.set_state(state);
    }

    fn conn(&mut self, index: usize) -> &mut Conn {
        if !self.conns.contains_key(&index) {
            let (client, server) = tokio::io::duplex(1 << 20);
            tokio::spawn(serve_connection(self.core.clone(), server));
            let (mut client_r, client_w) = tokio::io::split(client);
            let closed = Arc::new(AtomicBool::new(false));
            let (writes, destroyed, clock, flag) =
                (self.writes.clone(), self.destroyed.clone(), self.world.clock.clone(), closed.clone());
            let reader = tokio::spawn(async move {
                let mut buffer = Vec::new();
                let mut chunk = vec![0u8; 64 * 1024];
                loop {
                    let read = client_r.read(&mut chunk).await.unwrap_or(0);
                    if read == 0 {
                        if !flag.load(Ordering::SeqCst) {
                            destroyed.lock().unwrap().push((index, clock.now()));
                        }
                        break;
                    }
                    buffer.extend_from_slice(&chunk[..read]);
                    while let Some(end) = buffer.iter().position(|b| *b == b'\n') {
                        let line: Vec<u8> = buffer.drain(..=end).collect();
                        writes.lock().unwrap().push((index, clock.now(), String::from_utf8(line).unwrap()));
                    }
                }
            });
            self.conns.insert(index, Conn { writer: Some(client_w), reader, client_closed: closed });
        }
        self.conns.get_mut(&index).unwrap()
    }

    async fn apply(&mut self, event: &Value) {
        let conn = event["conn"].as_u64().unwrap_or(0) as usize;
        let sender = event["senderId"].as_u64().unwrap_or(1);
        match event["op"].as_str().unwrap() {
            "send" => {
                let bytes = materialize(&event["chunk"]);
                if let Some(writer) = self.conn(conn).writer.as_mut() {
                    let _ = writer.write_all(&bytes).await;
                }
            }
            "destroy" => {
                let at = self.world.clock.now();
                let target = self.conn(conn);
                target.client_closed.store(true, Ordering::SeqCst);
                target.writer = None;
                target.reader.abort();
                self.destroyed.lock().unwrap().push((conn, at));
            }
            "socketError" => {}
            "ready" => {
                self.ui.known.insert(sender);
                self.ui.ready_id = Some(sender);
                self.push_ready();
            }
            "nav" => {
                let details = &event["details"];
                if self.ui.known.contains(&sender)
                    && details["isMainFrame"] == true
                    && details["isSameDocument"] == false
                    && self.ui.ready_id == Some(sender)
                {
                    self.ui.ready_id = None;
                }
                self.push_ready();
            }
            "gone" | "senderDestroyed" => {
                if self.ui.known.contains(&sender) && self.ui.ready_id == Some(sender) {
                    self.ui.ready_id = None;
                }
                self.push_ready();
            }
            "window" => {
                self.ui.window = event["mode"].as_str().unwrap().to_owned();
                self.push_ready();
            }
            "state" => {
                for (key, value) in event["patch"].as_object().unwrap() {
                    self.state[key] = value.clone();
                }
                self.push_state();
            }
            "alive" => {
                *self.world.gone_at.lock().unwrap() = if event["alive"] == true { f64::INFINITY } else { f64::NEG_INFINITY };
            }
            "beginLaunch" => {
                let id = self.world.launch_ids.fetch_add(1, Ordering::SeqCst) + 1;
                self.world.hub.launch_begin(id);
            }
            other => panic!("unknown op {other}"),
        }
    }
}

/// How a case differs from the fixture beyond what `patch` rewrites.
#[derive(Default)]
struct Run {
    /// After the quiesce loop, advance this far (the capped 7-day timeouts).
    extra_advance: Option<f64>,
}

async fn run_flow(case: &Value, case_raw: &str, extra_advance: Option<f64>) -> Got {
    let clock = VClock::new();
    let hub = Arc::new(Hub::default());
    let process_alive = case["process"]["alive"] == true;
    let world = Arc::new(World {
        clock: clock.clone(),
        hub: hub.clone(),
        case_raw: case_raw.to_owned(),
        case: case.clone(),
        gone_at: Mutex::new(if process_alive { f64::INFINITY } else { f64::NEG_INFINITY }),
        calls: Mutex::new(Calls::default()),
        logs: Mutex::new(Vec::new()),
        launch_ids: AtomicU32::new(0),
    });
    let core = Arc::new(Core::new(FakeEnv(world.clone()), hub));
    let mut state = serde_json::json!({
        "ready": true, "controlEnabled": true, "game": "wh3", "isGameRunning": false, "enabledModCount": 0,
        "gamePath": "C:/Games/wh3"
    });
    for (key, value) in case.get("state").and_then(Value::as_object).into_iter().flatten() {
        state[key] = value.clone();
    }
    let mut harness = Harness {
        world: world.clone(),
        core,
        ui: Ui { ready_id: None, known: HashSet::new(), window: case["window"].as_str().unwrap_or("present").to_owned() },
        state,
        conns: HashMap::new(),
        writes: Arc::default(),
        destroyed: Arc::default(),
    };
    if harness.state["ready"] == true {
        harness.ui.known.insert(1);
        harness.ui.ready_id = Some(1);
    }
    harness.push_state();

    let mut events: Vec<(usize, &Value)> = case["events"].as_array().unwrap().iter().enumerate().collect();
    events.sort_by(|a, b| a.1["atMs"].as_f64().partial_cmp(&b.1["atMs"].as_f64()).unwrap().then(a.0.cmp(&b.0)));
    for (_, event) in events {
        clock.advance_to(event["atMs"].as_f64().unwrap()).await;
        harness.apply(event).await;
        VClock::settle().await;
    }
    let horizon = case["horizonMs"].as_f64().unwrap_or(1_000_000.0);
    while clock.pending() > 0 && clock.now() < horizon {
        let next = clock.now() + 250.0;
        clock.advance_to(next).await;
    }
    if let Some(target) = extra_advance {
        clock.advance_to(target).await;
    }
    // Many pipelined requests need one scheduling round per queued response.
    let mut quiet = 0;
    for _ in 0..5000 {
        let before = harness.writes.lock().unwrap().len();
        VClock::settle().await;
        quiet = if harness.writes.lock().unwrap().len() == before { quiet + 1 } else { 0 };
        if quiet >= 5 {
            break;
        }
    }
    let pending = clock.pending() > 0;
    let calls = std::mem::take(&mut *world.calls.lock().unwrap());
    let got = Got {
        writes: harness.writes.lock().unwrap().clone(),
        destroyed: harness.destroyed.lock().unwrap().clone(),
        find: calls.find,
        terminate: calls.terminate,
        after_exit: calls.after_exit,
        renderer: calls.renderer,
        campaign: calls.campaign,
        logs: world.logs.lock().unwrap().clone(),
        pending,
    };
    for (_, conn) in harness.conns {
        conn.reader.abort();
    }
    got
}

// ---------------------------------------------------------------------------------------------------------------
// Expectations

fn expected(case: &Value) -> Got {
    let expect = &case["expect"];
    let writes = expect["writes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| (w["conn"].as_u64().unwrap() as usize, w["atMs"].as_f64().unwrap_or(f64::NAN), w["raw"].as_str().unwrap().to_owned()))
        .collect();
    let destroyed = expect["destroyed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| (d["conn"].as_u64().unwrap() as usize, d["atMs"].as_f64().unwrap()))
        .collect();
    let calls = &expect["calls"];
    let timed = |key: &str| -> Vec<(f64, String)> {
        calls[key]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| (c["atMs"].as_f64().unwrap_or(f64::NAN), c["processName"].as_str().unwrap().to_owned()))
            .collect()
    };
    let logs = expect["logs"]
        .as_array()
        .unwrap()
        .iter()
        .skip(1)
        .map(|entry| {
            let entry = entry.as_array().unwrap();
            (entry[0].as_str().unwrap().to_owned(), entry.get(1).map(|d| d["error"].as_str().unwrap().to_owned()))
        })
        .collect();
    Got {
        writes,
        destroyed,
        find: timed("findGameProcessIds"),
        terminate: timed("terminateGameProcess"),
        after_exit: calls["afterGameExit"].as_array().unwrap().iter().map(|c| c["atMs"].as_f64().unwrap_or(f64::NAN)).collect(),
        renderer: calls["rendererRequests"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| {
                (
                    c["atMs"].as_f64().unwrap_or(f64::NAN),
                    c["method"].as_str().unwrap().to_owned(),
                    c["idIsUuid"].as_bool().unwrap(),
                    c["params"].clone(),
                )
            })
            .collect(),
        campaign: calls["campaignWaits"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| {
                (
                    c["atMs"].as_f64().unwrap_or(f64::NAN),
                    c["gamePath"].as_str().unwrap().to_owned(),
                    c["sinceMs"].as_f64().unwrap_or(f64::NAN),
                    match &c["timeoutMs"] {
                        Value::String(_) => f64::INFINITY,
                        other => other.as_f64().unwrap(),
                    },
                    c["isGameRunning"].as_bool().unwrap(),
                )
            })
            .collect(),
        logs,
        pending: expect["pendingAtHorizon"].as_bool().unwrap(),
    }
}

const STATUS_BODY: &str = r#""ok":true,"result":{"appVersion":"9.9.9-test","ready":true,"controlEnabled":true,"game":"wh3","isGameRunning":false,"launchInProgress":false,"enabledModCount":0}}"#;

fn stop_failed(id: &str, seconds: &str) -> String {
    format!(
        "{{\"v\":1,\"id\":\"{id}\",\"ok\":false,\"error\":{{\"code\":\"STOP_FAILED\",\"message\":\"The game is still running {seconds} seconds after being stopped.\"}}}}\n"
    )
}

fn launch_failed(id: &str, message: &str) -> String {
    format!("{{\"v\":1,\"id\":\"{id}\",\"ok\":false,\"error\":{{\"code\":\"LAUNCH_FAILED\",\"message\":\"{message}\"}}}}\n")
}

fn ticks(from: f64, to: f64, name: &str) -> Vec<(f64, String)> {
    let mut out = Vec::new();
    let mut at = from;
    while at <= to {
        out.push((at, name.to_owned()));
        at += 500.0;
    }
    out
}

/// Rewrites the fixture's expectations where a user decision changes the behaviour. Returns the extra advance for the
/// capped-timeout cases.
fn patch(id: &str, want: &mut Got) -> Run {
    let wh3 = "Warhammer3.exe";
    let mut run = Run::default();
    match id {
        // D-AC-LINE-LIMIT: the limit is per line, so 30000 small pipelined requests are all answered and the
        // connection survives.
        "frame-oversize-pipelined-small-requests" => {
            want.writes = (0..30_000).map(|_| (0, 0.0, format!("{{\"v\":1,\"id\":\"1\",{STATUS_BODY}\n"))).collect();
            want.destroyed.clear();
        }
        // The fixture's fake socket kept receiving after destroy (two destroys); a closed connection gets one.
        "frame-exactly-max-bytes-then-one-more-byte-destroys" => want.destroyed = vec![(0, 1.0)],
        // A failing kill can no longer abort the request (no synchronous throw exists in Rust): it is logged and the
        // wait decides, as for the rejected kill.
        "stop-kill-throws-synchronously-becomes-internal" => {
            let status = "{\"v\":1,\"id\":\"after\",\"ok\":true,\"result\":{\"appVersion\":\"9.9.9-test\",\"ready\":true,\"controlEnabled\":true,\"game\":\"wh3\",\"isGameRunning\":true,\"launchInProgress\":true,\"enabledModCount\":0}}\n".to_owned();
            want.writes = vec![(0, 10.0, status), (0, 30_000.0, stop_failed("s", "30"))];
            want.find = ticks(0.0, 30_000.0, wh3);
            want.logs = vec![("[appControl] Kill failed:".to_owned(), Some("taskkill exploded".to_owned()))];
        }
        // D-NUMERIC-EDGE: an overflowing seconds value is not a number, so the 30 s default applies.
        "stop-infinite-timeout-with-live-process-never-answers" => {
            want.writes = vec![(0, 30_000.0, stop_failed("inf", "30"))];
            want.find = ticks(0.0, 30_000.0, wh3);
            want.pending = false;
        }
        "campaign-timeout-seconds-values" => {
            want.campaign[5].3 = 600_000.0;
            // Infinity cannot cross the event as JSON: the renderer sees the overflowing number as null.
            want.renderer[5].3["campaignLoadTimeoutSeconds"] = Value::Null;
        }
        // The fixture's fake timers ran a 0 ms timer created inside a timer callback 1 ms late; the outcome (and the
        // campaign wait after it) really follow the forward immediately.
        "launch-restart-truthy-values" | "launch-restart-flag-true-process-gone-still-counts-as-restarted" => {
            want.writes[0].1 -= 1.0;
        }
        "campaign-since-is-time-of-forward-after-restart" => {
            want.writes[0].1 -= 1.0;
            want.campaign[0].0 -= 1.0;
        }
        // D-NUMERIC-EDGE: huge timeouts are capped at 7 days instead of firing after 1 ms.
        "launch-timeout-1e999-overflows-to-immediate-timeout" => {
            // An overflowing number is not a number: the 15 minute default applies.
            want.writes = vec![(0, 900_000.0, launch_failed("o", "No launch result within 900 seconds."))];
            want.renderer[0].3["timeoutSeconds"] = Value::Null;
            for call in &mut want.renderer {
                call.0 = 0.0;
            }
            want.pending = false;
        }
        "launch-timeout-1e12-overflows-to-immediate-timeout" | "launch-timeout-just-over-2-pow-31-ms-overflows" => {
            run.extra_advance = Some(604_800_000.0 + 5.0);
            want.writes = vec![(0, 604_800_000.0, launch_failed("o", "No launch result within 604800 seconds."))];
            for call in &mut want.renderer {
                call.0 = 0.0;
            }
            want.pending = false;
        }
        // D-AC-LAUNCH-STUCK: the outcome timeout clears launchInProgress, so the second launch (2000 ms) is no longer a
        // conflict; it begins a launch that never reports and times out after the 15 minute default.
        "launch-outcome-never-settles-leaves-launch-in-progress" => {
            let conflict = |id: &str| format!("{{\"v\":1,\"id\":\"{id}\",\"ok\":false,\"error\":{{\"code\":\"CONFLICT\",\"message\":\"A game launch or stop is already in progress.\"}}}}\n");
            let status = "{\"v\":1,\"id\":\"st\",\"ok\":true,\"result\":{\"appVersion\":\"9.9.9-test\",\"ready\":true,\"controlEnabled\":true,\"game\":\"wh3\",\"isGameRunning\":false,\"launchInProgress\":true,\"enabledModCount\":0}}\n".to_owned();
            want.writes = vec![
                (0, 1000.0, launch_failed("L", "No launch result within 1 seconds.")),
                (0, 2001.0, conflict("stop")),
                (0, 2002.0, status),
                (0, 902_000.0, launch_failed("again", "No launch result within 900 seconds.")),
            ];
            want.renderer.push((2000.0, "launch".to_owned(), true, serde_json::json!({})));
        }
        // D-AC-RESTART: restart:true stops a live game process even though the running flag is still false.
        "launch-restart-ignored-when-flag-false-though-process-alive" => {
            want.writes = vec![(
                0,
                1500.0,
                "{\"v\":1,\"ok\":true,\"result\":{\"game\":\"wh3\",\"temporary\":false,\"enabledMods\":[\"a.pack\"],\"warnings\":[\"w1\"],\"started\":true,\"restarted\":true},\"id\":\"L\"}\n".to_owned(),
            )];
            want.find = vec![(0.0, wh3.to_owned()); 3];
            want.terminate = vec![(0.0, wh3.to_owned())];
            want.after_exit = vec![0.0];
            want.renderer = vec![
                (0.0, "launch".to_owned(), true, serde_json::json!({"restart": true, "validateOnly": true})),
                (1500.0, "launch".to_owned(), true, serde_json::json!({"restart": true})),
            ];
        }
        _ => {}
    }
    run
}

fn describe(got: &Got) -> String {
    format!("{got:#?}").chars().take(6000).collect()
}

fn same(a: f64, b: f64) -> bool {
    (a.is_nan() && b.is_nan()) || a == b
}

fn compare(id: &str, got: &Got, want: &Got) -> Result<(), String> {
    let mut problems = Vec::new();
    let wild = |a: f64, b: f64| b.is_nan() || same(a, b);
    if got.writes.len() != want.writes.len()
        || got.writes.iter().zip(&want.writes).any(|(g, w)| g.0 != w.0 || !wild(g.1, w.1) || g.2 != w.2)
    {
        let first = got.writes.iter().zip(&want.writes).position(|(g, w)| g.0 != w.0 || !wild(g.1, w.1) || g.2 != w.2);
        problems.push(format!("writes differ (got {} want {}), first at {first:?}: got {:?} want {:?}", got.writes.len(), want.writes.len(), first.map(|i| &got.writes[i]), first.map(|i| &want.writes[i])));
    }
    if got.destroyed != want.destroyed {
        problems.push(format!("destroyed got {:?} want {:?}", got.destroyed, want.destroyed));
    }
    let timed = |a: &[(f64, String)], b: &[(f64, String)]| a.len() == b.len() && a.iter().zip(b).all(|(x, y)| wild(x.0, y.0) && x.1 == y.1);
    if !timed(&got.find, &want.find) {
        problems.push(format!("find got {:?} want {:?}", got.find.len(), want.find.len()));
    }
    if !timed(&got.terminate, &want.terminate) {
        problems.push(format!("terminate got {:?} want {:?}", got.terminate, want.terminate));
    }
    if got.after_exit.len() != want.after_exit.len() || got.after_exit.iter().zip(&want.after_exit).any(|(a, b)| !wild(*a, *b)) {
        problems.push(format!("afterGameExit got {:?} want {:?}", got.after_exit, want.after_exit));
    }
    if got.renderer.len() != want.renderer.len()
        || got.renderer.iter().zip(&want.renderer).any(|(a, b)| !wild(a.0, b.0) || a.1 != b.1 || a.2 != b.2 || a.3 != b.3)
    {
        problems.push(format!("renderer got {:?} want {:?}", got.renderer, want.renderer));
    }
    if got.campaign.len() != want.campaign.len()
        || got.campaign.iter().zip(&want.campaign).any(|(a, b)| !wild(a.0, b.0) || a.1 != b.1 || !wild(a.2, b.2) || a.3 != b.3 || a.4 != b.4)
    {
        problems.push(format!("campaign got {:?} want {:?}", got.campaign, want.campaign));
    }
    if got.logs != want.logs {
        problems.push(format!("logs got {:?} want {:?}", got.logs, want.logs));
    }
    if got.pending != want.pending {
        problems.push(format!("pending got {} want {}", got.pending, want.pending));
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(format!("{id}: {}\n--- got ---\n{}", problems.join("\n  "), describe(got)))
    }
}

#[test]
fn flow_cases_match_the_fixture() {
    let fixture: Value = serde_json::from_str(FIXTURE).unwrap();
    let cases = fixture["flows"].as_array().unwrap();
    assert_eq!(cases.len(), 117);
    let raw_cases: Vec<Box<serde_json::value::RawValue>> =
        serde_json::from_str::<HashMap<String, Box<serde_json::value::RawValue>>>(FIXTURE)
            .unwrap()
            .remove("flows")
            .map(|flows| serde_json::from_str(flows.get()).unwrap())
            .unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
    let mut failures = Vec::new();
    runtime.block_on(async {
        for (case, raw) in cases.iter().zip(&raw_cases) {
            let id = case["id"].as_str().unwrap();
            let mut want = expected(case);
            let run = patch(id, &mut want);
            let got = run_flow(case, raw.get(), run.extra_advance).await;
            if let Err(message) = compare(id, &got, &want) {
                failures.push(message);
            }
        }
    });
    assert!(failures.is_empty(), "{} of {} cases differ:\n{}", failures.len(), cases.len(), failures.join("\n\n"));
}
