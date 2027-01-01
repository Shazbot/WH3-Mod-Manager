// Frozen fixtures: the Vitest writers of the recorded TypeScript answers under `test/` were removed with Electron
// (tag `last-electron`). Do not edit a golden to make a test pass.
//! The Rust driver of the shared scenario table (`test/fixtures/wh3AssetHostIpcScenarios.json`, written in S16-0 against
//! the TypeScript handlers). It runs every row whose steps only use lifecycle, decision, app-exit and respond calls, with
//! `expectRust` merged over `expect`, and prints the rows it skips, grouped by reason, so steps 1b and 1c can enable them.
//!
//! The driver plays the adapter, as documented in `asset_host_manager/mod.rs`:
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
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use serde::Deserialize;
use serde_json::{json, Value};

use super::super::exports::{AssetHostPackPathsError, AssetHostSnapshot};
use super::super::js::JsValue;
use super::super::lifecycle::StartInputs;
use super::super::painter::AssetHostPainterSavePathRespondArgs;
use super::super::painter::{AssetHostPainterExportArgs, AssetHostPainterOpenArgs};
use super::super::sanitize::sanitize_enabled_mods;
use super::super::{AssetHostManager, ManagerConfig};
use super::clock::ManualClock;
use super::fake::{FakeLauncher, World};
use crate::events::EventSink;
use tokio::sync::Notify;

#[derive(Deserialize)]
struct Table {
    rows: Vec<Row>,
}

#[derive(Deserialize)]
struct Row {
    name: String,
    #[serde(default, rename = "windowsOnly")]
    windows_only: bool,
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

struct TempRoot(PathBuf);

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const RUNNABLE_CALLS: [&str; 11] = [
    "startWh3AssetHost",
    "stopWh3AssetHost",
    "respondWh3AssetHostDecision",
    "exportVisualsModel",
    "exportVisualsModelAnimations",
    "exportVisualsModelBatch",
    "getVisualsModelAnimationCatalog",
    "releaseVisualsModelPreview",
    "reportVisualsModelPreviewTiming",
    "exportUnitPainterTextures",
    "openUnitPainterProject",
];
const RUNNABLE_STEP_KEYS: [&str; 18] = [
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
    "protocol",
    "snapshot",
    "game",
    "description",
    "holdProjectBuild",
];

/// `None` when the driver runs the row, otherwise why it does not.
fn skip_reason(row: &Row) -> Option<&'static str> {
    let calls: Vec<&str> = row
        .steps
        .iter()
        .filter_map(|step| step["call"].as_str())
        .collect();
    if row.adapter_only {
        return Some("adapter only (the synchronous pid kill belongs to S16-2)");
    }
    if row.windows_only && cfg!(not(windows)) {
        return Some("Windows-only path semantics");
    }
    if row
        .setup
        .as_ref()
        .is_some_and(|setup| setup.get("readPack").is_some())
    {
        return Some("TypeScript-only scripted readPack fixture");
    }
    if row.steps.iter().any(|step| {
        step["call"] == json!("openUnitPainterProject")
            && step["args"]
                .as_array()
                .and_then(|args| args.first())
                .and_then(Value::as_str)
                .is_none_or(|path| path.trim().is_empty())
    }) {
        return Some("adapter-only open dialog");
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

/// The adapter side: the event sink the manager emits into.
struct Adapter {
    world: Arc<World>,
    manager: OnceLock<AssetHostManager>,
    window: Mutex<Window>,
    sends: Mutex<Vec<Value>>,
    decisions: Mutex<Vec<Value>>,
    last_pid: Mutex<Option<u64>>,
    save_dialog: Value,
    dialogs: Mutex<Vec<Value>>,
    temp_root: PathBuf,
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
                let id = payload["requestId"].as_str().unwrap_or_default();
                let mut decisions = self.decisions.lock().unwrap();
                if !decisions
                    .iter()
                    .any(|entry| entry["requestId"] == id && entry["action"] == "<pending>")
                {
                    decisions.push(json!({"requestId": id, "action": "<pending>"}));
                }
                drop(decisions);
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
            "asset_host_painter_save_path_request" => {
                let with_owner = *self.window.lock().unwrap() == Window::Present;
                self.dialogs.lock().unwrap().push(json!({
                    "kind":"save","withOwner":with_owner,"options":{
                        "title":"Save painted WH3 mod","buttonLabel":"Save Mod","defaultPath":payload["defaultPath"],
                        "filters":[{"name":"Total War pack","extensions":["pack"]}]
                    }
                }));
                let world = self.world.clone();
                let manager = self.manager.get().unwrap().clone();
                let reply = self.save_dialog.clone();
                let temp_root = self.temp_root.clone();
                let request_id = payload["requestId"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string();
                tokio::spawn(async move {
                    if let Some(hold) = reply["hold"].as_str() {
                        world.wait_hold(hold).await;
                    }
                    let file_path = if reply["canceled"] == json!(true) {
                        None
                    } else {
                        reply["filePath"]
                            .as_str()
                            .map(|path| path.replace("<tmp>", &temp_root.to_string_lossy()))
                    };
                    manager.respond_painter_save_path(AssetHostPainterSavePathRespondArgs {
                        request_id,
                        file_path: if reply.get("error").is_some() {
                            None
                        } else {
                            file_path
                        },
                        error: reply
                            .get("error")
                            .and_then(Value::as_str)
                            .map(str::to_string),
                    });
                    world.touch(None);
                });
            }
            other => panic!("unexpected manager event {other}"),
        }
    }
}

/// Runs until nothing has happened for a while, matching the TypeScript driver's bounded quiescence wait.
async fn settle(world: &World) {
    let mut stable = 0;
    let mut last = world.activity.load(Ordering::SeqCst);
    for _ in 0..15_000 {
        tokio::time::sleep(Duration::from_millis(1)).await;
        let now = world.activity.load(Ordering::SeqCst);
        if now == last {
            stable += 1;
            if stable >= 6 {
                return;
            }
        } else {
            stable = 0;
            last = now;
        }
    }
}

/// `awaitPrev` waits for all currently issued operations, so later placeholder decoding cannot observe a pending result.
async fn await_previous_results(
    results: &Arc<Mutex<Vec<Value>>>,
    world: &World,
    row_name: &str,
) -> Result<(), String> {
    let wait = async {
        loop {
            let notified = world.activity_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if results
                .lock()
                .unwrap()
                .iter()
                .all(|result| result.get("$pending").is_none())
            {
                return;
            }
            notified.await;
        }
    };
    tokio::time::timeout(Duration::from_secs(30), wait)
        .await
        .map_err(|_| format!("{row_name}: awaitPrev timed out waiting for prior results"))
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

fn asset_snapshot(setup: &Value, game: &str, output_root: &str) -> AssetHostSnapshot {
    let pack_paths_error = setup
        .get("packPathsError")
        .and_then(Value::as_object)
        .map(|value| AssetHostPackPathsError {
            code: value
                .get("code")
                .and_then(Value::as_str)
                .unwrap_or("MissingPackPaths")
                .to_string(),
            message: value
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
        });
    let pack_paths = setup
        .get("packPaths")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .or_else(|| Some(vec!["C:\\packs\\a.pack".to_string()]));
    AssetHostSnapshot {
        game: game.to_string(),
        pack_paths,
        pack_paths_error,
        vanilla_pack_files_cache_path: Some(
            setup
                .get("vanillaPackFilesCachePath")
                .and_then(Value::as_str)
                .unwrap_or("C:\\cache\\vanilla.bin")
                .to_string(),
        ),
        output_root: output_root.to_string(),
    }
}

fn operation_value(args: &[Value], index: usize) -> Value {
    args.get(index)
        .cloned()
        .unwrap_or_else(|| json!({"$undefined":true}))
}

fn resolve_scenario_tmp(value: Value, temp_root: &Path) -> Value {
    match value {
        Value::String(text) if text == "<tmp>" => {
            Value::String(temp_root.to_string_lossy().to_string())
        }
        Value::String(text) if text.starts_with("<tmp>/") => {
            let relative = text[6..].replace('/', std::path::MAIN_SEPARATOR_STR);
            Value::String(temp_root.join(relative).to_string_lossy().to_string())
        }
        Value::Array(values) => Value::Array(
            values
                .into_iter()
                .map(|value| resolve_scenario_tmp(value, temp_root))
                .collect(),
        ),
        Value::Object(values) => Value::Object(
            values
                .into_iter()
                .map(|(key, value)| (key, resolve_scenario_tmp(value, temp_root)))
                .collect(),
        ),
        other => other,
    }
}

fn attach_scenario_buffers(value: Value, buffers: &mut Vec<Vec<u8>>) -> Value {
    match value {
        Value::Object(object)
            if object.len() == 2 && object.contains_key("seed") && object.contains_key("size") =>
        {
            let seed = object
                .get("seed")
                .and_then(Value::as_u64)
                .unwrap_or_default();
            let size = object
                .get("size")
                .and_then(Value::as_u64)
                .unwrap_or_default() as usize;
            let index = buffers.len();
            buffers.push((0..size).map(|i| (i as u64 * 31 + seed) as u8).collect());
            json!({"$buffer":index})
        }
        Value::Array(values) => Value::Array(
            values
                .into_iter()
                .map(|value| attach_scenario_buffers(value, buffers))
                .collect(),
        ),
        Value::Object(values) => Value::Object(
            values
                .into_iter()
                .map(|(key, value)| (key, attach_scenario_buffers(value, buffers)))
                .collect(),
        ),
        other => other,
    }
}

fn scenario_previews(results: &[Value]) -> Vec<String> {
    let mut ids = Vec::new();
    for result in results {
        let add = |value: &Value, ids: &mut Vec<String>| {
            if let Some(id) = value.get("previewId").and_then(Value::as_str) {
                if !ids.contains(&id.to_string()) {
                    ids.push(id.to_string());
                }
            }
        };
        add(result, &mut ids);
        if let Some(items) = result.get("items").and_then(Value::as_array) {
            for item in items {
                add(item, &mut ids);
            }
        }
    }
    ids
}

fn decode_preview_placeholders(value: &Value, previews: &[String]) -> Value {
    match value {
        Value::String(text) => {
            let mut out = text.clone();
            for (index, id) in previews.iter().enumerate() {
                out = out.replace(&format!("<preview:{}>", index + 1), id);
                out = out.replace(&format!("$preview:{}", index + 1), id);
            }
            Value::String(out)
        }
        Value::Array(values) => Value::Array(
            values
                .iter()
                .map(|value| decode_preview_placeholders(value, previews))
                .collect(),
        ),
        Value::Object(values) if values.len() == 1 && values.contains_key("$repeat") => {
            let repeat = &values["$repeat"];
            let value = decode_preview_placeholders(&repeat["value"], previews);
            Value::Array(
                (0..repeat["count"].as_u64().unwrap_or_default())
                    .map(|_| value.clone())
                    .collect(),
            )
        }
        Value::Object(values) => Value::Object(
            values
                .iter()
                .map(|(key, value)| (key.clone(), decode_preview_placeholders(value, previews)))
                .collect(),
        ),
        _ => value.clone(),
    }
}

fn decode_component(input: &str) -> Result<String, ()> {
    let bytes = input.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            if index + 2 >= bytes.len() {
                return Err(());
            }
            let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).map_err(|_| ())?;
            decoded.push(u8::from_str_radix(hex, 16).map_err(|_| ())?);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(decoded).map_err(|_| ())
}

/// WHATWG URL parsing removes literal and percent-encoded dot segments before the protocol handler decodes pathname
/// components. Encoded separators stay within a component until `decode_component` below.
fn normalize_url_dot_segments(path: &str) -> String {
    let segments: Vec<&str> = path.split('/').collect();
    let mut normalized = Vec::with_capacity(segments.len());
    for (index, segment) in segments.iter().enumerate() {
        let folded = segment.to_ascii_lowercase();
        let single_dot = matches!(folded.as_str(), "." | "%2e");
        let double_dot = matches!(folded.as_str(), ".." | ".%2e" | "%2e." | "%2e%2e");
        let last = index + 1 == segments.len();
        if single_dot {
            if last {
                normalized.push("");
            }
        } else if double_dot {
            if !normalized.is_empty() {
                normalized.pop();
            }
            if last {
                normalized.push("");
            }
        } else {
            normalized.push(*segment);
        }
    }
    normalized.join("/")
}

async fn protocol_observation(manager: &AssetHostManager, url: &str) -> Value {
    let Some(path) = url.strip_prefix("whmm://model-preview/") else {
        return json!({"status":404});
    };
    let canonical_path = normalize_url_dot_segments(path);
    let mut segments = canonical_path.split('/');
    let Some(encoded_id) = segments.next() else {
        return json!({"status":404});
    };
    let Ok(preview_id) = decode_component(encoded_id) else {
        return json!({"status":500});
    };
    let mut decoded = Vec::new();
    for segment in segments {
        match decode_component(segment) {
            Ok(segment) => decoded.push(segment),
            Err(()) => return json!({"status":500}),
        }
    }
    let read = manager.preview_read(&preview_id, &decoded).await;
    if read.status != 200 {
        return json!({"status":read.status});
    }
    json!({
        "status":read.status,
        "contentType":read.mime_type.unwrap_or("application/octet-stream"),
        "cacheControl":super::super::previews::IMMUTABLE_CACHE_CONTROL,
        "body":{"size":read.bytes.len(),"sha256":whmm_core::sha256::sha256_hex(&read.bytes)},
    })
}

fn list_files(root: &Path) -> Vec<Value> {
    fn walk(root: &Path, dir: &Path, output: &mut Vec<Value>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let mut entries: Vec<_> = entries.filter_map(Result::ok).collect();
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let path = entry.path();
            let relative = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if path.is_dir() {
                output.push(json!({"path":format!("{relative}/")}));
                walk(root, &path, output);
            } else if let Ok(bytes) = std::fs::read(&path) {
                output.push(json!({"path":relative,"size":bytes.len(),"sha256":whmm_core::sha256::sha256_hex(&bytes)}));
            }
        }
    }
    let mut output = Vec::new();
    if root.is_dir() {
        walk(root, root, &mut output);
    }
    output
}

fn preview_names_from_host_calls(
    calls: &[Value],
    completed_output_paths: &std::collections::HashSet<String>,
) -> (HashMap<String, String>, Vec<String>) {
    fn add_preview(names: &mut HashMap<String, String>, preview_ids: &mut Vec<String>, id: &str) {
        if !names.contains_key(id) {
            let name = format!("<preview:{}>", preview_ids.len() + 1);
            names.insert(id.to_string(), name);
            preview_ids.push(id.to_string());
        }
    }
    let mut names = HashMap::new();
    let mut preview_ids = Vec::new();
    let mut batch_ids = Vec::new();
    let mut stage_ids = Vec::new();
    for call in calls {
        let command = call["command"].as_str().unwrap_or_default();
        let args = call["args"]
            .as_array()
            .and_then(|args| args.first())
            .unwrap_or(&Value::Null);
        if command == "exportPaintedVariant" {
            if let Some(output) = args["outputDirectory"].as_str() {
                if let Some(id) = output
                    .split('\\')
                    .next()
                    .filter(|id| id.starts_with("unit-painter-"))
                {
                    if !names.contains_key(id) {
                        let name = format!("unit-painter-<stage:{}>", stage_ids.len() + 1);
                        names.insert(id.to_string(), name);
                        stage_ids.push(id.to_string());
                    }
                }
            }
        }
        let mut paths = Vec::new();
        if matches!(command, "exportModel" | "exportAnimations") {
            if let Some(path) = args["outputPath"].as_str() {
                if completed_output_paths.contains(path) {
                    paths.push(path);
                }
            }
        } else if command == "exportModels" {
            if let Some(items) = args["items"].as_array() {
                paths.extend(
                    items
                        .iter()
                        .filter_map(|item| item["outputPath"].as_str())
                        .filter(|path| completed_output_paths.contains(*path)),
                );
            }
        }
        for path in paths {
            let parts: Vec<_> = path.split('\\').collect();
            if command == "exportModels" && parts.len() >= 3 {
                let batch_id = parts[0];
                if !names.contains_key(batch_id) {
                    let name = format!("<batch:{}>", batch_ids.len() + 1);
                    names.insert(batch_id.to_string(), name);
                    batch_ids.push(batch_id.to_string());
                }
                add_preview(&mut names, &mut preview_ids, parts[1]);
            } else if let Some(id) = parts.first() {
                add_preview(&mut names, &mut preview_ids, id);
            }
        }
    }
    (names, preview_ids)
}

fn normalise_value(
    value: Value,
    names: &HashMap<String, String>,
    temp_root: &Path,
    key: Option<&str>,
) -> Value {
    match value {
        Value::String(mut text) => {
            for (id, name) in names {
                text = text.replace(id, name);
            }
            text = text.replace(&temp_root.to_string_lossy().to_string(), "<tmp>");
            if text.contains("protocolRead=") && !text.contains("protocolRequests=0,") {
                for field in ["protocolRead=", "protocolWindow="] {
                    if let Some(start) = text.find(field) {
                        if let Some(end) = text[start..].find("ms") {
                            text.replace_range(start + field.len()..start + end + 2, "<ms>ms");
                        }
                    }
                }
            }
            if text.contains("<tmp>") {
                text = text.replace('\\', "/");
            }
            Value::String(text)
        }
        Value::Array(values) => {
            let mut values: Vec<Value> = values
                .into_iter()
                .map(|value| normalise_value(value, names, temp_root, None))
                .collect();
            if key == Some("files") {
                values.sort_by(|left, right| left["path"].as_str().cmp(&right["path"].as_str()));
            }
            Value::Array(values)
        }
        Value::Object(values) if key == Some("timings") => Value::Object(
            values
                .into_iter()
                .map(|(key, value)| {
                    let kind = if key == "ddsTextures" {
                        "boolean"
                    } else {
                        value.as_str().unwrap_or("number")
                    };
                    (key, Value::String(kind.to_string()))
                })
                .collect(),
        ),
        Value::Object(values) if key == Some("serveTimings") => Value::Object(
            values
                .into_iter()
                .map(|(id, timing)| {
                    let timing = timing.as_object().cloned().unwrap_or_default();
                    let timing = timing
                        .into_iter()
                        .map(|(name, value)| {
                            let value = if matches!(name.as_str(), "requestCount" | "bytesRead") {
                                value
                            } else {
                                Value::String("number".to_string())
                            };
                            (name, value)
                        })
                        .collect();
                    (
                        normalise_value(Value::String(id), names, temp_root, None)
                            .as_str()
                            .unwrap()
                            .to_string(),
                        Value::Object(timing),
                    )
                })
                .collect(),
        ),
        Value::Object(values) => Value::Object(
            values
                .into_iter()
                .map(|(key, value)| {
                    let normalised_key =
                        normalise_value(Value::String(key.clone()), names, temp_root, None)
                            .as_str()
                            .unwrap()
                            .to_string();
                    let normalised = normalise_value(value, names, temp_root, Some(&key));
                    (normalised_key, normalised)
                })
                .collect(),
        ),
        other => other,
    }
}

async fn run_row(row: &Row) -> Result<(), String> {
    let setup = row.setup.clone().unwrap_or_else(|| json!({}));
    let temp_root = std::env::temp_dir().join(format!(
        "whmm-s16-scenario-{}-{}",
        std::process::id(),
        row.name
    ));
    let user_data = temp_root.join("userData");
    let output_root = user_data.join("model-previews");
    let _ = std::fs::remove_dir_all(&temp_root);
    let cleanup = TempRoot(temp_root.clone());
    if setup["userDataIsFile"] == json!(true) {
        std::fs::create_dir_all(&temp_root).unwrap();
        std::fs::write(&user_data, b"not a directory").unwrap();
    } else {
        std::fs::create_dir_all(&user_data).unwrap();
    }
    if let Some(preexisting) = setup["userDataPreexisting"].as_array() {
        for entry in preexisting {
            let path = user_data.join(
                entry["rel"]
                    .as_str()
                    .unwrap_or_default()
                    .replace('/', std::path::MAIN_SEPARATOR_STR),
            );
            super::fake::write_seed_file(
                &path,
                entry["seed"].as_u64().unwrap_or_default(),
                entry["size"].as_u64().unwrap_or_default() as usize,
            );
        }
    }
    let output_root_text = output_root.to_string_lossy().to_string();
    let world = World::with_script(
        row.host_script.clone(),
        setup["capabilities"].as_array().map(|values| {
            values
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        }),
    );
    world.set_output_root(output_root.clone());
    let painter_build_hold = setup
        .get("holdProjectBuild")
        .and_then(Value::as_str)
        .map(|_| (Arc::new(Notify::new()), Arc::new(Notify::new())));
    let painter_writes: Arc<Mutex<Vec<Value>>> = Arc::default();
    let writes_for_hook = painter_writes.clone();
    let write_world = world.clone();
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
        save_dialog: setup
            .get("saveDialog")
            .cloned()
            .unwrap_or_else(|| json!({"canceled":true})),
        dialogs: Mutex::new(Vec::new()),
        temp_root: temp_root.clone(),
    });
    let trace_world = world.clone();
    let config = ManagerConfig {
        windows: setup
            .get("platform")
            .and_then(Value::as_str)
            .is_none_or(|platform| platform == "win32"),
        trace: Some(Arc::new(move |line| trace_world.touch(Some(line)))),
        painter_write_error: setup
            .get("writePackError")
            .and_then(Value::as_str)
            .map(str::to_string),
        painter_pack_write: Some(Arc::new(move |path, files| {
            writes_for_hook
                .lock()
                .unwrap()
                .push(json!({"path":path,"files":files}));
            write_world.touch(Some(format!("write:{path}")));
        })),
        painter_build_hold: painter_build_hold.clone(),
        ..ManagerConfig::default()
    };
    let manager = AssetHostManager::with_parts(
        adapter.clone(),
        Arc::new(FakeLauncher {
            world: world.clone(),
        }),
        Arc::new(clock.clone()),
        config,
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
    let logs: Arc<Mutex<Vec<Value>>> = Arc::default();
    let pack_path_requests: Arc<Mutex<Vec<Value>>> = Arc::default();
    let read_pack_calls: Arc<Mutex<Vec<Value>>> = Arc::default();
    let snapshots: Arc<Mutex<serde_json::Map<String, Value>>> = Arc::default();
    let mut ordinal = 0u32;
    let mut game = setup
        .get("game")
        .and_then(Value::as_str)
        .unwrap_or("wh3")
        .to_string();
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
        if step["awaitPrev"] == json!(true) {
            await_previous_results(&results, &world, &row.name).await?;
            // A preceding `decision` or fake window/host event has no result slot, so also drain that event work.
            settle(&world).await;
        }
        if step["quiesce"] == json!(true) {
            if let Some((entered, _)) = &painter_build_hold {
                entered.notified().await;
            }
            settle(&world).await;
        }
        if let Some(call) = step["call"].as_str() {
            let index = push_result(&results);
            let previews = scenario_previews(&results.lock().unwrap());
            let args = step["args"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .map(|value| decode_preview_placeholders(value, &previews))
                .map(|value| resolve_scenario_tmp(value, &temp_root))
                .collect::<Vec<_>>();
            if matches!(
                call,
                "exportVisualsModel"
                    | "exportVisualsModelAnimations"
                    | "exportVisualsModelBatch"
                    | "getVisualsModelAnimationCatalog"
            ) {
                let mods: JsValue =
                    serde_json::from_value(args.get(1).cloned().unwrap_or(Value::Null))
                        .unwrap_or(JsValue::Null);
                let mods = sanitize_enabled_mods(&mods)
                    .into_iter()
                    .map(|item| {
                        let mut value = json!({"name":item.name,"path":item.path});
                        if let Some(load_order) = item.load_order {
                            value["loadOrder"] = json!(load_order as u64);
                        }
                        value
                    })
                    .collect::<Vec<_>>();
                pack_path_requests.lock().unwrap().push(json!(mods));
            }
            let (results, world, manager) = (results.clone(), world.clone(), manager.clone());
            match call {
                "startWh3AssetHost" => {
                    let (ordinal, executable) = (next_ordinal(), resolve());
                    tokio::spawn(async move {
                        let inputs = StartInputs {
                            executable,
                            parent_pid: 1,
                            app_data: None,
                        };
                        let result = manager.start(ordinal, inputs).await;
                        results.lock().unwrap()[index] = serde_json::to_value(result).unwrap();
                        world.touch(None);
                    });
                }
                "exportVisualsModel" => {
                    let ordinal = next_ordinal();
                    let snapshot = asset_snapshot(&setup, &game, &output_root_text);
                    let args = serde_json::from_value(json!({
                        "ordinal":ordinal,
                        "assetPath":operation_value(&args, 0),
                        "animationPaths":operation_value(&args, 2),
                        "variantSelections":operation_value(&args, 3),
                        "ddsTextures":operation_value(&args, 4),
                        "snapshot":snapshot,
                    }))
                    .unwrap();
                    tokio::spawn(async move {
                        let result = match manager.export_model(args).await {
                            Ok(value) => serde_json::to_value(value).unwrap(),
                            Err(error) => json!({"$rejected":error.message}),
                        };
                        results.lock().unwrap()[index] = result;
                        world.touch(None);
                    });
                }
                "exportVisualsModelAnimations" => {
                    let ordinal = next_ordinal();
                    let snapshot = asset_snapshot(&setup, &game, &output_root_text);
                    let args = serde_json::from_value(json!({
                        "ordinal":ordinal,
                        "assetPath":operation_value(&args, 0),
                        "animationSelections":operation_value(&args, 2),
                        "variantSelections":operation_value(&args, 3),
                        "snapshot":snapshot,
                    }))
                    .unwrap();
                    tokio::spawn(async move {
                        let result = match manager.export_animations(args).await {
                            Ok(value) => serde_json::to_value(value).unwrap(),
                            Err(error) => json!({"$rejected":error.message}),
                        };
                        results.lock().unwrap()[index] = result;
                        world.touch(None);
                    });
                }
                "exportVisualsModelBatch" => {
                    let ordinal = next_ordinal();
                    let snapshot = asset_snapshot(&setup, &game, &output_root_text);
                    let args = serde_json::from_value(json!({
                        "ordinal":ordinal,
                        "assetPath":operation_value(&args, 0),
                        "animationPaths":operation_value(&args, 2),
                        "items":operation_value(&args, 3),
                        "ddsTextures":operation_value(&args, 4),
                        "snapshot":snapshot,
                    }))
                    .unwrap();
                    tokio::spawn(async move {
                        let result = match manager.export_batch(args).await {
                            Ok(value) => serde_json::to_value(value).unwrap(),
                            Err(error) => json!({"$rejected":error.message}),
                        };
                        results.lock().unwrap()[index] = result;
                        world.touch(None);
                    });
                }
                "getVisualsModelAnimationCatalog" => {
                    let ordinal = next_ordinal();
                    let snapshot = asset_snapshot(&setup, &game, &output_root_text);
                    let args = serde_json::from_value(json!({
                        "ordinal":ordinal,
                        "assetPath":operation_value(&args, 0),
                        "snapshot":snapshot,
                    }))
                    .unwrap();
                    tokio::spawn(async move {
                        let result = match manager.animation_catalog(args).await {
                            Ok(value) => serde_json::to_value(value).unwrap(),
                            Err(error) => json!({"$rejected":error.message}),
                        };
                        results.lock().unwrap()[index] = result;
                        world.touch(None);
                    });
                }
                "releaseVisualsModelPreview" => {
                    let ordinal = next_ordinal();
                    let preview_id = operation_value(&args, 0);
                    tokio::spawn(async move {
                        let result = manager
                            .release_preview(ordinal, &serde_json::from_value(preview_id).unwrap())
                            .await;
                        results.lock().unwrap()[index] = serde_json::to_value(result).unwrap();
                        world.touch(None);
                    });
                }
                "reportVisualsModelPreviewTiming" => {
                    let ordinal = next_ordinal();
                    let report: super::super::js::JsValue =
                        serde_json::from_value(operation_value(&args, 0)).unwrap();
                    let logs = logs.clone();
                    tokio::spawn(async move {
                        let (success, line) = manager.report_preview_timing(ordinal, &report).await;
                        if let Some(line) = line {
                            logs.lock().unwrap().push(json!(line));
                        }
                        results.lock().unwrap()[index] = json!({"success":success});
                        world.touch(None);
                    });
                }
                "exportUnitPainterTextures" => {
                    let ordinal = next_ordinal();
                    let snapshot = asset_snapshot(&setup, &game, &output_root_text);
                    let mut buffers = Vec::new();
                    let textures = attach_scenario_buffers(operation_value(&args, 3), &mut buffers);
                    let project_state =
                        attach_scenario_buffers(operation_value(&args, 4), &mut buffers);
                    let mut vanilla_pack_names = vec![json!("DATA.pack")];
                    vanilla_pack_names.extend(
                        setup
                            .get("vanillaNames")
                            .and_then(Value::as_array)
                            .cloned()
                            .unwrap_or_default(),
                    );
                    let schema_path = Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("../../../schema/schema_wh3.json.zst")
                        .to_string_lossy()
                        .to_string();
                    let painter_args:AssetHostPainterExportArgs=serde_json::from_value(json!({
                        "ordinal":ordinal,"assetPath":operation_value(&args,0),"variantSelections":operation_value(&args,2),
                        "textures":textures,"projectState":project_state,"targetPackPath":operation_value(&args,5),
                        "snapshot":snapshot,"schemaPath":schema_path,"vanillaPackNames":vanilla_pack_names,
                        "dataFolder":setup.get("dataFolder").cloned().unwrap_or_else(||json!("<tmp>/data")),
                    })).unwrap();
                    tokio::spawn(async move {
                        let result = match manager.export_painter(painter_args, buffers).await {
                            Ok(value) => serde_json::to_value(value).unwrap(),
                            Err(error) => json!({"$rejected":error.message}),
                        };
                        results.lock().unwrap()[index] = result;
                        world.touch(None);
                    });
                }
                "openUnitPainterProject" => {
                    let pack_path = operation_value(&args, 0)
                        .as_str()
                        .unwrap_or_default()
                        .trim()
                        .to_string();
                    read_pack_calls
                        .lock()
                        .unwrap()
                        .push(json!({"path":pack_path,"options":{"skipParsingTables":true}}));
                    let painter_args = AssetHostPainterOpenArgs { pack_path };
                    tokio::spawn(async move {
                        let result = match manager.open_painter(painter_args).await {
                            Ok((value, _buffers)) => serde_json::to_value(value).unwrap(),
                            Err(error) => json!({"$rejected":error.message}),
                        };
                        results.lock().unwrap()[index] = result;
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
        } else if let Some(protocol) = step.get("protocol") {
            let previews = scenario_previews(&results.lock().unwrap());
            let url = decode_preview_placeholders(&protocol["url"], &previews)
                .as_str()
                .unwrap_or_default()
                .to_string();
            let index = push_result(&results);
            let (results, manager, world) = (results.clone(), manager.clone(), world.clone());
            let logs = logs.clone();
            tokio::spawn(async move {
                let result = protocol_observation(&manager, &url).await;
                if result["status"] == json!(500) {
                    logs.lock().unwrap().push(json!({"level":"error","text":format!("Failed to serve asset: {url} URIError: URI malformed")}));
                }
                results.lock().unwrap()[index] = result;
                world.touch(None);
            });
        } else if let Some(ms) = step["advance"].as_u64() {
            clock.advance(ms);
            world.touch(None);
        } else if let Some(name) = step["release"].as_str() {
            world.release(name);
            if let Some((_, release)) = &painter_build_hold {
                release.notify_one();
            }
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
        } else if let Some(next_game) = step["game"].as_str() {
            game = next_game.to_string();
        } else if let Some(snapshot) = step["snapshot"].as_str() {
            let capture = || {
                let settled = results
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|result| result.get("$pending").is_none())
                    .count();
                json!({
                    "hostCalls":world.host_calls.lock().unwrap().iter().map(|call| format!("{}:{}", call["client"], call["command"].as_str().unwrap_or_default())).collect::<Vec<_>>(),
                    "settledResults":settled,
                })
            };
            // A quiet period can end while a slow machine is still working, so wait for the expected state itself. Then
            // settle, so calls past that state still fail the row. On a timeout the comparison reports what was reached.
            let expected = &merged_expect(row)["snapshots"][snapshot];
            let _ = tokio::time::timeout(Duration::from_secs(10), async {
                while !matches(expected, &capture()) {
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
            })
            .await;
            settle(&world).await;
            let captured = capture();
            snapshots
                .lock()
                .unwrap()
                .insert(snapshot.to_string(), captured);
        } else if let Some(index) = step["disconnect"].as_u64() {
            world.hosts.lock().unwrap()[index as usize]
                .connected
                .store(false, Ordering::SeqCst);
        } else if let Some(fs) = step.get("fs") {
            if fs["op"] == "rm" && fs["path"] == "<tmp>/WH3AssetHost.exe" {
                host_exists.store(false, Ordering::SeqCst);
            } else {
                let target = if fs["path"] == "<userData>" {
                    user_data.clone()
                } else {
                    let relative = fs["path"]
                        .as_str()
                        .unwrap_or_default()
                        .trim_start_matches("<tmp>/");
                    temp_root.join(relative.replace('/', std::path::MAIN_SEPARATOR_STR))
                };
                match fs["op"].as_str().unwrap_or_default() {
                    "rm" => {
                        let _ = std::fs::remove_dir_all(&target);
                        let _ = std::fs::remove_file(&target);
                    }
                    "mkdir" => {
                        let _ = std::fs::create_dir_all(&target);
                    }
                    "write" => super::fake::write_seed_file(
                        &target,
                        fs["seed"].as_u64().unwrap_or_default(),
                        fs["size"].as_u64().unwrap_or_default() as usize,
                    ),
                    _ => return Err(format!("unknown fs operation {fs}")),
                }
            }
        } else {
            return Err(format!("unsupported step {step}"));
        }
    }
    settle(&world).await;
    await_previous_results(&results, &world, &row.name).await?;
    let _ = kills;

    let raw_host_calls = world.host_calls.lock().unwrap().clone();
    let registry_ids: Vec<String> = manager
        .inner
        .previews
        .lock()
        .unwrap()
        .iter()
        .map(|entry| entry.id.clone())
        .collect();
    let completed_output_paths = world.completed_output_paths();
    let (names, _) = preview_names_from_host_calls(&raw_host_calls, &completed_output_paths);
    let host_calls = raw_host_calls
        .into_iter()
        .map(|mut call| {
            let command = call["command"].as_str().unwrap_or_default().to_string();
            if command == "getAnimationCatalog" {
                if let Some(fields) = call["args"].as_array().and_then(|args| args.first()) {
                    call["args"] = json!([fields["assetPath"].clone()]);
                }
            }
            if matches!(
                command.as_str(),
                "exportModel" | "exportAnimations" | "exportModels"
            ) {
                if let Some(fields) = call["args"]
                    .as_array_mut()
                    .and_then(|args| args.first_mut())
                    .and_then(Value::as_object_mut)
                {
                    for key in ["exportMaterials", "includeSkeleton", "mirrorMesh"] {
                        fields.remove(key);
                    }
                    if matches!(command.as_str(), "exportModel" | "exportModels") {
                        fields
                            .entry("ddsTextures".to_string())
                            .or_insert(json!(false));
                        if !fields.contains_key("animationSelections") {
                            let refs = fields
                                .get("animationPaths")
                                .and_then(Value::as_array)
                                .cloned()
                                .unwrap_or_default()
                                .into_iter()
                                .map(|path| json!({"path":path}))
                                .collect::<Vec<_>>();
                            fields.insert("animationSelections".to_string(), json!(refs));
                        }
                    }
                }
            }
            call
        })
        .collect::<Vec<_>>();
    let registry_timing = registry_ids.iter().filter_map(|id| {
        manager.inner.serve_timing(id).map(|timing| {
            let mut observed = json!({"requestCount":timing.request_count,"bytesRead":timing.bytes_read,"fileReadMs":timing.file_read_ms});
            if let Some(value) = timing.first_request_start_ms { observed["firstRequestStartMs"] = json!(value); }
            if let Some(value) = timing.last_response_ready_ms { observed["lastResponseReadyMs"] = json!(value); }
            (id.clone(), observed)
        })
    }).collect::<serde_json::Map<String, Value>>();
    let logs = logs
        .lock()
        .unwrap()
        .iter()
        .map(|line| {
            if line.get("level").is_some() {
                line.clone()
            } else {
                json!({"level":"log","text":line})
            }
        })
        .collect::<Vec<_>>();
    let registry = json!({"previewIds":registry_ids,"serveTimings":registry_timing});
    let hosts = world.hosts.lock().unwrap();
    let observed = json!({
        "results": *results.lock().unwrap(),
        "sends": *adapter.sends.lock().unwrap(),
        "hostCalls": host_calls,
        "events": *world.events.lock().unwrap(),
        "clients": hosts.iter().map(|host| json!({
            "disposeCount": host.dispose_count.load(Ordering::SeqCst),
            "connected": host.is_connected(),
            "calls": host.calls.load(Ordering::SeqCst),
        })).collect::<Vec<_>>(),
        "decisions": *adapter.decisions.lock().unwrap(),
        "registry":registry,
        "files":list_files(&user_data),
        "logs":logs,
        "packPathRequests":*pack_path_requests.lock().unwrap(),
        "writes":*painter_writes.lock().unwrap(),
        "readPackCalls":*read_pack_calls.lock().unwrap(),
        "dialogs":*adapter.dialogs.lock().unwrap(),
        "snapshots":*snapshots.lock().unwrap(),
    });
    let observed = normalise_value(observed, &names, &temp_root, None);
    let mut failures = Vec::new();
    for (key, expected) in merged_expect(row) {
        let actual = &observed[&key];
        if !matches(&expected, actual) {
            failures.push(format!(
                "  {key}:\n    expected {expected}\n    actual   {actual}"
            ));
        }
    }
    drop(cleanup);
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
async fn the_shared_scenario_table_passes_for_lifecycle_exports_and_previews() {
    let table = table();
    let mut skipped: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    let mut failures = Vec::new();
    let mut ran = Vec::new();
    for row in &table.rows {
        match skip_reason(row) {
            Some(reason) => skipped.entry(reason).or_default().push(&row.name),
            None => {
                ran.push(row.name.as_str());
                match tokio::time::timeout(Duration::from_secs(30), run_row(row)).await {
                    Ok(Ok(())) => {}
                    Ok(Err(failure)) => failures.push(failure),
                    Err(_) => failures.push(format!(
                        "{}: scenario row exceeded the 30 second driver timeout",
                        row.name
                    )),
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
