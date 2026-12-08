//! The Rust driver of the shared scenario table (`test/fixtures/wh3AssetHostIpcScenarios.json`, written in S16-0 against
//! the TypeScript handlers). It runs every row whose steps only use lifecycle, decision, app-exit and respond calls, with
//! `expectRust` merged over `expect`, and prints the rows it skips, grouped by reason, so steps 1b and 1c can enable them.
//!
//! The driver plays the Electron adapter, as documented in `asset_host_manager/mod.rs`:
//! - an `asset_host_reset` / `asset_host_decision_cancelled` event is forwarded as `wh3AssetHostReset` /
//!   `wh3AssetHostDecisionCancelled` when a window exists (not for `none`, `destroyed` or a throwing `send`);
//! - an `asset_host_decision_request` is forwarded as `wh3AssetHostDecisionRequest`; with no usable window, or when `send`
//!   throws, the adapter answers `cancelExport` at once;
//! - an `asset_host_vanilla_cache_request` is answered from the row's `$ensureVanillaCache` script (`hold`, `never`,
//!   `error`) and recorded as the `ensure` event;
//! - the executable is resolved at call time (the resolve error text is rebuilt here with the row's `<tmp>` placeholders);
//! - `exitHook` records a kill of the last announced pid;
//! - the ordinal of every `start`/`stop`/quit is a counter taken in call order.
//!
//! Time is the manual clock of `tests/clock.rs` (`advance` steps). Not covered here: the 120 s timeout semantics of the
//! TypeScript fake client; with the real session core a row's `hostFrame` is a real frame instead.
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use serde::Deserialize;
use serde_json::{json, Value};

use super::super::lifecycle::StartInputs;
use super::super::{AssetHostManager, ManagerConfig};
use super::clock::ManualClock;
use super::fake::{FakeLauncher, World};
use crate::events::EventSink;

#[derive(Deserialize)]
struct Table {
    rows: Vec<Row>,
}

#[derive(Deserialize)]
struct Row {
    name: String,
    #[serde(default, rename = "adapterOnly")]
    adapter_only: bool,
    #[serde(default)]
    setup: Option<Value>,
    steps: Vec<Value>,
    #[serde(default, rename = "hostScript")]
    host_script: HashMap<String, Vec<Value>>,
    expect: Value,
    #[serde(default, rename = "expectRust")]
    expect_rust: Option<Value>,
}

const RUNNABLE_CALLS: [&str; 3] = [
    "startWh3AssetHost",
    "stopWh3AssetHost",
    "respondWh3AssetHostDecision",
];
const RUNNABLE_STEP_KEYS: [&str; 14] = [
    "call",
    "args",
    "awaitPrev",
    "quiesce",
    "release",
    "advance",
    "decision",
    "window",
    "quit",
    "exitHook",
    "disconnect",
    "fs",
    "protocolFree",
    "description",
];

/// `None` when the driver runs the row, otherwise why it does not.
fn skip_reason(row: &Row) -> Option<&'static str> {
    let calls: Vec<&str> = row
        .steps
        .iter()
        .filter_map(|step| step["call"].as_str())
        .collect();
    let uses = |names: &[&str]| calls.iter().any(|call| names.contains(call));
    if row.adapter_only {
        return Some("adapter only (the synchronous pid kill belongs to S16-2)");
    }
    if uses(&["exportUnitPainterTextures", "openUnitPainterProject"]) {
        return Some("Unit Painter (1c)");
    }
    if row.steps.iter().any(|step| step.get("protocol").is_some())
        || uses(&[
            "releaseVisualsModelPreview",
            "reportVisualsModelPreviewTiming",
        ])
    {
        return Some("previews, protocol reads and the timing report (1b)");
    }
    if uses(&[
        "exportVisualsModel",
        "exportVisualsModelAnimations",
        "exportVisualsModelBatch",
        "getVisualsModelAnimationCatalog",
    ]) {
        return Some("exports, catalog and batch (1b)");
    }
    let only_lifecycle = calls.iter().all(|call| RUNNABLE_CALLS.contains(call))
        && row.steps.iter().all(|step| {
            step.as_object()
                .unwrap()
                .keys()
                .all(|key| RUNNABLE_STEP_KEYS.contains(&key.as_str()))
        });
    if !only_lifecycle {
        return Some("other steps (snapshot, game switch, ...)");
    }
    None
}

#[derive(Clone, Copy, PartialEq)]
enum Window {
    Present,
    None,
    Destroyed,
    ThrowingSend,
}

/// The Electron side: the event sink the manager emits into.
struct Adapter {
    world: Arc<World>,
    manager: OnceLock<AssetHostManager>,
    window: Mutex<Window>,
    sends: Mutex<Vec<Value>>,
    decisions: Mutex<Vec<Value>>,
    last_pid: Mutex<Option<u64>>,
}

impl Adapter {
    fn send(&self, channel: &str, payload: Option<Value>) {
        if *self.window.lock().unwrap() != Window::Present {
            return;
        }
        let mut entry = json!({"channel": channel, "order": self.world.event_count()});
        if let Some(payload) = payload {
            entry["payload"] = payload;
        }
        self.sends.lock().unwrap().push(entry);
        self.world.touch(Some(format!("send:{channel}")));
    }

    fn settle_decision(&self, request_id: &str, action: &str) {
        let mut decisions = self.decisions.lock().unwrap();
        if let Some(entry) = decisions
            .iter_mut()
            .rev()
            .find(|entry| entry["requestId"] == request_id && entry["action"] == "<pending>")
        {
            entry["action"] = json!(action);
        }
        drop(decisions);
        self.world.touch(None);
    }

    fn respond(&self, request_id: &str, action: &str) -> Value {
        let result = self
            .manager
            .get()
            .unwrap()
            .respond_decision(Some(request_id.to_string()), Some(action.to_string()));
        if result.success {
            self.settle_decision(request_id, action);
        }
        serde_json::to_value(&result).unwrap()
    }
}

impl EventSink for Adapter {
    fn emit(&self, name: &str, payload_json: String) {
        let payload: Value = serde_json::from_str(&payload_json).unwrap();
        match name {
            "asset_host_reset" => self.send("wh3AssetHostReset", None),
            "asset_host_decision_cancelled" => {
                self.settle_decision(payload["requestId"].as_str().unwrap(), "cancelExport");
                self.send(
                    "wh3AssetHostDecisionCancelled",
                    Some(json!({"requestId": payload["requestId"]})),
                );
            }
            "asset_host_decision_request" => {
                if *self.window.lock().unwrap() == Window::Present {
                    self.send(
                        "wh3AssetHostDecisionRequest",
                        Some(payload["decision"].clone()),
                    );
                } else {
                    // No window (or a destroyed one, or a throwing send): cancel at once.
                    self.respond(payload["requestId"].as_str().unwrap(), "cancelExport");
                }
            }
            "asset_host_vanilla_cache_request" => {
                self.world.touch(Some("ensure".to_string()));
                let reply = self.world.next_reply("$ensureVanillaCache");
                let (world, manager) = (self.world.clone(), self.manager.get().unwrap().clone());
                let id = payload["requestId"].as_str().unwrap().to_string();
                tokio::spawn(async move {
                    if let Some(hold) = reply["hold"].as_str() {
                        world.wait_hold(hold).await;
                    }
                    if reply["never"] == json!(true) {
                        return;
                    }
                    world.touch(None);
                    manager.respond_vanilla_cache(&id, reply["error"].as_str().map(str::to_string));
                });
            }
            "asset_host_pid" => *self.last_pid.lock().unwrap() = payload["pid"].as_u64(),
            other => panic!("unexpected manager event {other}"),
        }
    }
}

/// Runs until nothing has happened for a while: the tasks of a current-thread runtime take their turns while we yield.
async fn settle(world: &World) {
    let mut stable = 0;
    let mut last = world.activity.load(Ordering::SeqCst);
    for _ in 0..200 {
        for _ in 0..100 {
            tokio::task::yield_now().await;
        }
        let now = world.activity.load(Ordering::SeqCst);
        if now == last {
            stable += 1;
            if stable >= 2 {
                return;
            }
        } else {
            stable = 0;
            last = now;
        }
    }
}

fn not_found(configured: &str) -> String {
    format!(
        "WH3AssetHost.exe was not found. Provide tools/WH3AssetHost/WH3AssetHost.exe or set WH3_ASSET_HOST_PATH. Checked: {configured} | <tmp>/app/tools/WH3AssetHost/WH3AssetHost.exe | <tmp>/assedFork/Tools/WH3AssetHost/bin/Debug/net10.0-windows/WH3AssetHost.exe | <tmp>/assedFork/Tools/WH3AssetHost/bin/Release/net10.0-windows/WH3AssetHost.exe | <tmp>/assedFork/Tools/WH3AssetHost/bin/Release/net10.0-windows/win-x64/WH3AssetHost.exe | <tmp>/assedFork/Tools/WH3AssetHost/bin/Release/net10.0-windows/win-x64/publish/WH3AssetHost.exe"
    )
}

fn merged_expect(row: &Row) -> serde_json::Map<String, Value> {
    let mut expect = row.expect.as_object().unwrap().clone();
    if let Some(overrides) = row.expect_rust.as_ref().and_then(Value::as_object) {
        for (key, value) in overrides {
            expect.insert(key.clone(), value.clone());
        }
    }
    expect
}

/// `toEqual` with the table's `{"$any":"string"}` placeholder.
fn matches(expected: &Value, actual: &Value) -> bool {
    match (expected, actual) {
        (Value::Object(map), actual)
            if map.len() == 1 && map.get("$any") == Some(&json!("string")) =>
        {
            actual.is_string()
        }
        (Value::Object(expected), Value::Object(actual)) => {
            expected.len() == actual.len()
                && expected
                    .iter()
                    .all(|(key, value)| actual.get(key).is_some_and(|other| matches(value, other)))
        }
        (Value::Array(expected), Value::Array(actual)) => {
            expected.len() == actual.len()
                && expected.iter().zip(actual).all(|(a, b)| matches(a, b))
        }
        (expected, actual) => expected == actual,
    }
}

async fn run_row(row: &Row) -> Result<(), String> {
    let setup = row.setup.clone().unwrap_or_else(|| json!({}));
    let world = World::with_script(row.host_script.clone());
    let clock = ManualClock::default();
    let adapter = Arc::new(Adapter {
        world: world.clone(),
        manager: OnceLock::new(),
        window: Mutex::new(if setup["hasMainWindow"] == json!(false) {
            Window::None
        } else {
            Window::Present
        }),
        sends: Mutex::new(Vec::new()),
        decisions: Mutex::new(Vec::new()),
        last_pid: Mutex::new(None),
    });
    let manager = AssetHostManager::with_parts(
        adapter.clone(),
        Arc::new(FakeLauncher {
            world: world.clone(),
        }),
        Arc::new(clock.clone()),
        ManagerConfig::default(),
    );
    let _ = adapter.manager.set(manager.clone());

    let host_exists = Arc::new(AtomicBool::new(setup["hostExists"] != json!(false)));
    let configured = if setup["hostExists"] == json!(false) {
        "<tmp>/missing/WH3AssetHost.exe"
    } else {
        "<tmp>/WH3AssetHost.exe"
    };
    let resolve = {
        let host_exists = host_exists.clone();
        move || -> Result<PathBuf, String> {
            if host_exists.load(Ordering::SeqCst) {
                Ok(PathBuf::from("<tmp>/WH3AssetHost.exe"))
            } else {
                Err(not_found(configured))
            }
        }
    };

    let results: Arc<Mutex<Vec<Value>>> = Arc::default();
    let mut ordinal = 0u32;
    let mut kills: Vec<u64> = Vec::new();
    let mut next_ordinal = || {
        ordinal += 1;
        ordinal
    };
    let push_result = |results: &Arc<Mutex<Vec<Value>>>| {
        let mut list = results.lock().unwrap();
        list.push(json!({"$pending": true}));
        list.len() - 1
    };

    for step in &row.steps {
        if step["awaitPrev"] == json!(true) || step["quiesce"] == json!(true) {
            settle(&world).await;
        }
        if let Some(call) = step["call"].as_str() {
            let index = push_result(&results);
            let args = step["args"].as_array().cloned().unwrap_or_default();
            let (results, world, manager) = (results.clone(), world.clone(), manager.clone());
            match call {
                "startWh3AssetHost" => {
                    let (ordinal, executable) = (next_ordinal(), resolve());
                    tokio::spawn(async move {
                        let inputs = StartInputs {
                            executable,
                            parent_pid: 1,
                            output_root: None,
                        };
                        let result = manager.start(ordinal, inputs).await;
                        results.lock().unwrap()[index] = serde_json::to_value(result).unwrap();
                        world.touch(None);
                    });
                }
                "stopWh3AssetHost" => {
                    let ordinal = next_ordinal();
                    tokio::spawn(async move {
                        let result = manager.stop(ordinal).await;
                        results.lock().unwrap()[index] = serde_json::to_value(result).unwrap();
                        world.touch(None);
                    });
                }
                "respondWh3AssetHostDecision" => {
                    // The handler's body is synchronous: it settles the decision in the step's own tick (the table's
                    // "respond and the timer in the same tick" rows depend on it). The adapter passes `null` for
                    // anything that is not a string.
                    let text = |value: &Value| value.as_str().map(str::to_string);
                    let (id, action) = (text(&args[0]), text(&args[1]));
                    let value = match (&id, &action) {
                        (Some(id), Some(action)) => adapter.respond(id, action),
                        _ => serde_json::to_value(
                            manager.respond_decision(id.clone(), action.clone()),
                        )
                        .unwrap(),
                    };
                    results.lock().unwrap()[index] = value;
                    world.touch(None);
                }
                other => return Err(format!("unsupported call {other}")),
            }
        } else if step.get("quiesce").is_some() {
            // Handled above: a standalone quiesce only waits.
        } else if let Some(ms) = step["advance"].as_u64() {
            clock.advance(ms);
        } else if let Some(name) = step["release"].as_str() {
            world.release(name);
        } else if let Some(decision) = step.get("decision").filter(|value| value.is_object()) {
            let id = decision["requestId"].as_str().unwrap().to_string();
            let hosts = world.hosts.lock().unwrap();
            let host = decision["client"]
                .as_u64()
                .map_or_else(|| hosts.last(), |index| hosts.get(index as usize))
                .unwrap()
                .clone();
            drop(hosts);
            adapter
                .decisions
                .lock()
                .unwrap()
                .push(json!({"requestId": id, "action": "<pending>"}));
            world.touch(None);
            host.send_decision(
                &id,
                decision["skeletonName"]
                    .as_str()
                    .unwrap_or("missing_skeleton"),
            );
        } else if let Some(mode) = step["window"].as_str() {
            *adapter.window.lock().unwrap() = match mode {
                "present" => Window::Present,
                "none" => Window::None,
                "destroyed" => Window::Destroyed,
                "throwingSend" => Window::ThrowingSend,
                other => return Err(format!("unknown window mode {other}")),
            };
        } else if step["quit"] == json!(true) {
            let (ordinal, manager, world) = (next_ordinal(), manager.clone(), world.clone());
            tokio::spawn(async move {
                manager.app_exit(ordinal).await;
                world.touch(None);
            });
        } else if step["exitHook"] == json!(true) {
            kills.extend(*adapter.last_pid.lock().unwrap());
        } else if let Some(index) = step["disconnect"].as_u64() {
            world.hosts.lock().unwrap()[index as usize]
                .connected
                .store(false, Ordering::SeqCst);
        } else if let Some(fs) = step.get("fs") {
            if fs["op"] == "rm" && fs["path"] == "<tmp>/WH3AssetHost.exe" {
                host_exists.store(false, Ordering::SeqCst);
            }
        } else {
            return Err(format!("unsupported step {step}"));
        }
    }
    settle(&world).await;
    let _ = kills;

    let hosts = world.hosts.lock().unwrap();
    let observed = json!({
        "results": *results.lock().unwrap(),
        "sends": *adapter.sends.lock().unwrap(),
        "hostCalls": *world.host_calls.lock().unwrap(),
        "events": *world.events.lock().unwrap(),
        "clients": hosts.iter().map(|host| json!({
            "disposeCount": host.dispose_count.load(Ordering::SeqCst),
            "connected": host.is_connected(),
            "calls": host.calls.load(Ordering::SeqCst),
        })).collect::<Vec<_>>(),
        "decisions": *adapter.decisions.lock().unwrap(),
    });
    let mut failures = Vec::new();
    for (key, expected) in merged_expect(row) {
        let actual = &observed[&key];
        if !matches(&expected, actual) {
            failures.push(format!(
                "  {key}:\n    expected {expected}\n    actual   {actual}"
            ));
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(format!("{}:\n{}", row.name, failures.join("\n")))
    }
}

fn table() -> Table {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../test/fixtures/wh3AssetHostIpcScenarios.json");
    serde_json::from_str(
        &std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("{}: {error}", path.display())),
    )
    .unwrap()
}

#[tokio::test]
async fn the_shared_scenario_table_passes_for_lifecycle_decision_and_app_exit_rows() {
    let table = table();
    let mut skipped: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    let mut failures = Vec::new();
    let mut ran = Vec::new();
    for row in &table.rows {
        match skip_reason(row) {
            Some(reason) => skipped.entry(reason).or_default().push(&row.name),
            None => {
                ran.push(row.name.as_str());
                if let Err(failure) = run_row(row).await {
                    failures.push(failure);
                }
            }
        }
    }
    println!(
        "scenario table: {} rows run, {} skipped",
        ran.len(),
        skipped.values().map(Vec::len).sum::<usize>()
    );
    println!("run: {}", ran.join(", "));
    for (reason, names) in &skipped {
        println!("skipped, {reason} ({}): {}", names.len(), names.join(", "));
    }
    assert!(
        failures.is_empty(),
        "{} scenario rows failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
    assert!(ran.len() >= 23, "the driver ran only {} rows", ran.len());
}
