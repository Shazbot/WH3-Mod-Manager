//! A scripted fake host. The launcher builds the real S15 session core over `tokio::io::duplex`, and a task plays the
//! host on the other end: it reads the real frames the session writes and answers them with real frames, so scenario rows
//! can script host frames (`hostFrame`, including an empty `requestId`) and decision requests.
//!
//! The fake mirrors the TypeScript fake client of the scenario driver where the table depends on it: the start, hello and
//! other calls are recorded as `host:<n>:<command>` events when they are *called*; a disposed fake still resolves its
//! `start` and its `hello` (the TypeScript fake does), which is what lets the table pin "start, stop, hello, ensure,
//! dispose again" for a start that a stop overtook.
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt, ReadHalf, WriteHalf, duplex};
use tokio::sync::{mpsc, watch};

use super::super::launcher::{BoxFut, HostLauncher, HostSession, LaunchParams, disposed_error};
use crate::asset_host_frame::{FrameDecoder, encode_frame};
use crate::asset_host_serve::{REQUIRED_CAPABILITIES, Session, SessionOptions};
use crate::error::CommandError;

#[derive(Default)]
pub(super) struct World {
    /// The `events` log of the scenario table.
    pub(super) events: Mutex<Vec<String>>,
    pub(super) activity: AtomicUsize,
    pub(super) activity_notify: tokio::sync::Notify,
    pub(super) hosts: Mutex<Vec<Arc<FakeInner>>>,
    pub(super) script: Mutex<HashMap<String, VecDeque<Value>>>,
    holds: Mutex<HashMap<String, watch::Sender<bool>>>,
    /// `[{client, command, args}]`.
    pub(super) host_calls: Mutex<Vec<Value>>,
    /// `decisionResponse` frames the fake hosts received: `(client, requestId, action)`.
    pub(super) decision_frames: Mutex<Vec<(usize, String, String)>>,
    output_root: Mutex<Option<PathBuf>>,
    hello_capabilities: Option<Vec<String>>,
    completed_output_paths: Mutex<HashSet<String>>,
    decision_waiters: Mutex<HashMap<(usize, String), tokio::sync::oneshot::Sender<String>>>,
}

impl World {
    pub(super) fn touch(&self, event: Option<String>) {
        self.activity.fetch_add(1, Ordering::SeqCst);
        self.activity_notify.notify_waiters();
        if let Some(event) = event {
            self.events.lock().unwrap().push(event);
        }
    }

    pub(super) fn event_count(&self) -> usize {
        self.events.lock().unwrap().len()
    }

    fn hold_receiver(&self, name: &str) -> watch::Receiver<bool> {
        self.holds
            .lock()
            .unwrap()
            .entry(name.to_string())
            .or_insert_with(|| watch::channel(false).0)
            .subscribe()
    }

    pub(super) fn release(&self, name: &str) {
        self.holds
            .lock()
            .unwrap()
            .entry(name.to_string())
            .or_insert_with(|| watch::channel(false).0)
            .send_replace(true);
    }

    pub(super) async fn wait_hold(&self, name: &str) {
        let mut receiver = self.hold_receiver(name);
        let _ = receiver.wait_for(|open| *open).await;
    }

    /// The next scripted reply of `command` (`{}` when the script is exhausted).
    pub(super) fn next_reply(&self, command: &str) -> Value {
        self.script
            .lock()
            .unwrap()
            .get_mut(command)
            .and_then(VecDeque::pop_front)
            .unwrap_or_else(|| json!({}))
    }

    pub(super) fn with_script(
        script: HashMap<String, Vec<Value>>,
        capabilities: Option<Vec<String>>,
    ) -> Arc<World> {
        let world = World {
            hello_capabilities: capabilities,
            ..World::default()
        };
        *world.script.lock().unwrap() = script
            .into_iter()
            .map(|(command, replies)| (command, replies.into()))
            .collect();
        Arc::new(world)
    }

    pub(super) fn set_output_root(&self, root: PathBuf) {
        *self.output_root.lock().unwrap() = Some(root);
    }

    pub(super) fn completed_output_paths(&self) -> HashSet<String> {
        self.completed_output_paths.lock().unwrap().clone()
    }

    fn wait_for_decision(
        &self,
        client: usize,
        request_id: String,
    ) -> tokio::sync::oneshot::Receiver<String> {
        let (sender, receiver) = tokio::sync::oneshot::channel();
        self.decision_waiters
            .lock()
            .unwrap()
            .insert((client, request_id), sender);
        receiver
    }

    fn settle_decision(&self, client: usize, request_id: &str, action: &str) {
        if let Some(sender) = self
            .decision_waiters
            .lock()
            .unwrap()
            .remove(&(client, request_id.to_string()))
        {
            let _ = sender.send(action.to_string());
        }
    }

    fn cancel_decisions(&self, client: usize) {
        let mut waiters = self.decision_waiters.lock().unwrap();
        let keys: Vec<(usize, String)> = waiters
            .keys()
            .filter(|(index, _)| *index == client)
            .cloned()
            .collect();
        for key in keys {
            if let Some(sender) = waiters.remove(&key) {
                let _ = sender.send("cancelExport".to_string());
            }
        }
    }
}

enum HostCommand {
    /// Sends a `decisionRequest` frame.
    Decision {
        request_id: String,
        skeleton_name: String,
    },
    /// Answers the next request with this raw frame instead of the default reply.
    ReplaceNextReply(String),
    ScriptResult(Value),
}

pub(super) struct FakeInner {
    pub(super) index: usize,
    world: Arc<World>,
    session: Session,
    pub(super) connected: AtomicBool,
    pub(super) disposed: AtomicBool,
    pub(super) dispose_count: AtomicUsize,
    pub(super) calls: AtomicUsize,
    commands: mpsc::UnboundedSender<HostCommand>,
}

impl FakeInner {
    pub(super) fn is_connected(&self) -> bool {
        self.connected.load(Ordering::SeqCst)
            && !self.disposed.load(Ordering::SeqCst)
            && self.session.is_connected()
    }

    pub(super) fn send_decision(&self, request_id: &str, skeleton_name: &str) {
        let _ = self.commands.send(HostCommand::Decision {
            request_id: request_id.to_string(),
            skeleton_name: skeleton_name.to_string(),
        });
    }

    /// The host's own frame for the next request, e.g. an error frame with an empty `requestId`.
    pub(super) fn reply_next_with_raw_frame(&self, frame: String) {
        let _ = self.commands.send(HostCommand::ReplaceNextReply(frame));
    }

    fn reply_next_with_result(&self, result: Value) {
        let _ = self.commands.send(HostCommand::ScriptResult(result));
    }
}

pub(super) fn hello_result(override_capabilities: Option<&[String]>) -> Value {
    let capabilities: Vec<String> = override_capabilities.map_or_else(
        || {
            let mut values: Vec<String> = REQUIRED_CAPABILITIES
                .iter()
                .map(|value| (*value).to_string())
                .collect();
            values.push("exportModel.ddsTextures".to_string());
            values
        },
        |extras| {
            let mut values: Vec<String> = REQUIRED_CAPABILITIES
                .iter()
                .map(|value| (*value).to_string())
                .collect();
            for value in extras {
                if !values.contains(value) {
                    values.push(value.clone());
                }
            }
            values
        },
    );
    json!({"hostVersion": "fake", "protocolVersion": 1, "capabilities": capabilities, "maxFrameBytes": 8388608})
}

/// The name the TypeScript fake client records for a protocol command.
fn script_name(command: &str) -> &str {
    match command {
        "exportModelBatch" => "exportModels",
        other => other,
    }
}

pub(super) struct FakeLauncher {
    pub(super) world: Arc<World>,
}

impl HostLauncher for FakeLauncher {
    fn launch(&self, params: LaunchParams) -> Result<Arc<dyn HostSession>, CommandError> {
        let (client, host) = duplex(1 << 20);
        let (client_reader, client_writer) = tokio::io::split(client);
        let (host_reader, host_writer) = tokio::io::split(host);
        let session = Session::new(
            client_reader,
            client_writer,
            SessionOptions {
                on_decision: params.on_decision,
                end_grace: Duration::ZERO,
            },
        );
        session.fail_oldest_on_empty_request_id();
        let (commands, command_rx) = mpsc::unbounded_channel();
        let mut hosts = self.world.hosts.lock().unwrap();
        let inner = Arc::new(FakeInner {
            index: hosts.len(),
            world: self.world.clone(),
            session,
            connected: AtomicBool::new(false),
            disposed: AtomicBool::new(false),
            dispose_count: AtomicUsize::new(0),
            calls: AtomicUsize::new(0),
            commands,
        });
        hosts.push(inner.clone());
        tokio::spawn(host_loop(
            self.world.clone(),
            inner.index,
            host_reader,
            host_writer,
            command_rx,
        ));
        Ok(Arc::new(FakeHandle(inner)))
    }
}

pub(super) struct FakeHandle(Arc<FakeInner>);

impl FakeHandle {
    fn record(&self, name: &str, args: Value) {
        let inner = &self.0;
        inner.calls.fetch_add(1, Ordering::SeqCst);
        let mut call = json!({"client": inner.index, "command": name, "args": args});
        if name == "exportPaintedVariant" {
            let root = inner.world.output_root.lock().unwrap().clone();
            let staged=call["args"].as_array().and_then(|args|args.first()).and_then(|fields|fields["textures"].as_array()).into_iter().flatten().filter_map(|texture|{
                let relative=texture["rgbaPath"].as_str()?;
                let path=generated_path(root.clone(),relative)?;
                let bytes=std::fs::read(path).ok()?;
                Some(json!({"rgbaPath":relative,"size":bytes.len(),"sha256":whmm_core::sha256::sha256_hex(&bytes)}))
            }).collect::<Vec<_>>();
            call["staged"] = json!(staged);
        }
        inner.world.host_calls.lock().unwrap().push(call);
        inner
            .world
            .touch(Some(format!("host:{}:{name}", inner.index)));
    }
}

impl HostSession for FakeHandle {
    fn start(&self) -> BoxFut<Result<(), CommandError>> {
        self.record("start", json!([]));
        let inner = self.0.clone();
        let reply = inner.world.next_reply("start");
        Box::pin(async move {
            if let Some(hold) = reply["hold"].as_str() {
                inner.world.wait_hold(hold).await;
            }
            if reply["never"] == json!(true) {
                std::future::pending::<()>().await;
            }
            inner.world.touch(None);
            if reply.get("hostFrame").is_none() {
                if let Some(message) = reply["error"].as_str() {
                    return Err(CommandError::new("X", message));
                }
            }
            inner.connected.store(true, Ordering::SeqCst);
            Ok(())
        })
    }

    fn request(
        &self,
        command: &str,
        fields_json: &str,
        timeout: Duration,
    ) -> BoxFut<Result<String, CommandError>> {
        let name = script_name(command).to_string();
        let fields: Value = serde_json::from_str(fields_json).unwrap_or_else(|_| json!({}));
        self.record(
            &name,
            if command == "hello" {
                json!([])
            } else {
                json!([fields])
            },
        );
        let inner = self.0.clone();
        let reply = inner.world.next_reply(&name);
        let decision_spec = reply.get("emitsDecision").cloned();
        let decision_receiver = decision_spec.as_ref().map(|spec| {
            let request_id = spec["requestId"].as_str().unwrap_or("decision").to_string();
            let receiver = inner
                .world
                .wait_for_decision(inner.index, request_id.clone());
            inner.send_decision(
                &request_id,
                spec["skeletonName"].as_str().unwrap_or("missing_skeleton"),
            );
            receiver
        });
        if let Some(frame) = reply.get("hostFrame") {
            // A real host frame in place of the reply (an empty `requestId` is the unattributable error frame).
            let raw = json!({
                "protocolVersion": 1, "requestId": frame["requestId"], "success": false, "command": Value::Null,
                "result": Value::Null,
                "error": {"code": frame["code"], "message": frame["message"], "details": Value::Null}
            });
            inner.reply_next_with_raw_frame(raw.to_string());
        } else if reply.get("error").is_none() && decision_receiver.is_none() {
            inner.reply_next_with_result(fake_result(command, &fields, &reply, &inner.world));
        }
        let (command, fields_json) = (command.to_string(), fields_json.to_string());
        Box::pin(async move {
            if let Some(hold) = reply["hold"].as_str() {
                inner.world.wait_hold(hold).await;
            }
            if reply["never"] == json!(true) {
                std::future::pending::<()>().await;
            }
            if reply["disconnect"] == json!(true) {
                inner.connected.store(false, Ordering::SeqCst);
            }
            inner.world.touch(None);
            if reply.get("hostFrame").is_none() {
                if let Some(message) = reply["error"].as_str() {
                    return Err(CommandError::new("X", message));
                }
            }
            let mut resolved = reply.clone();
            if let Some(receiver) = decision_receiver {
                let action = receiver.await.map_err(|_| disposed_error())?;
                resolved.as_object_mut().unwrap().remove("emitsDecision");
                if let Some(extra) = decision_spec
                    .as_ref()
                    .and_then(|spec| spec["then"][&action].as_object())
                {
                    for (key, value) in extra {
                        resolved[key] = value.clone();
                    }
                }
            }
            if inner.disposed.load(Ordering::SeqCst) {
                // Like the TypeScript scenario fake, an export scripted around a host decision can fulfill after stop;
                // this lets the manager's generation check produce the same stale-operation result. Other disposed
                // requests still fail as a real pipe request would.
                if decision_spec.is_some() || reply.get("hold").is_some() {
                    let result = fake_result(&command, &fields, &resolved, &inner.world);
                    return Ok(json!({"protocolVersion":1,"requestId":"0","success":true,"command":command,"result":result,"error":null}).to_string());
                }
                return if command == "hello" {
                    Ok(json!({"protocolVersion":1,"requestId":"0","success":true,"command":"hello","result":hello_result(inner.world.hello_capabilities.as_deref())}).to_string())
                } else {
                    Err(disposed_error())
                };
            }
            if decision_spec.is_some() {
                inner.reply_next_with_result(fake_result(
                    &command,
                    &fields,
                    &resolved,
                    &inner.world,
                ));
            }
            inner.session.request(&command, &fields_json, timeout).await
        })
    }

    fn decide(&self, decision_request_id: &str, action: &str) {
        let _ = self.0.session.decide(decision_request_id, action);
    }

    fn dispose(&self) {
        let inner = &self.0;
        inner.disposed.store(true, Ordering::SeqCst);
        inner.dispose_count.fetch_add(1, Ordering::SeqCst);
        inner.world.touch(Some(format!("dispose:{}", inner.index)));
        inner.world.cancel_decisions(inner.index);
        inner.session.dispose();
    }

    fn is_connected(&self) -> bool {
        self.0.is_connected()
    }

    fn pid(&self) -> Option<u32> {
        Some(1000 + self.0.index as u32)
    }

    fn closed(&self) -> BoxFut<()> {
        let session = self.0.session.clone();
        Box::pin(async move {
            let _ = session.closed().await;
        })
    }
}

fn script_messages(value: &Value) -> Vec<Value> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .map(|message| json!({"code":"X", "message":message}))
        .collect()
}

pub(super) fn write_seed_file(path: &std::path::Path, seed: u64, size: usize) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let bytes: Vec<u8> = (0..size)
        .map(|index| (index as u64 * 31 + seed) as u8)
        .collect();
    let _ = std::fs::write(path, bytes);
}

fn generated_path(root: Option<PathBuf>, relative: &str) -> Option<PathBuf> {
    let mut path = root?;
    for segment in relative.split('\\') {
        path.push(segment);
    }
    Some(path)
}

fn build_export(root: Option<PathBuf>, spec: &Value, relative: &str) -> Value {
    let warnings = script_messages(&spec["warnings"]);
    let errors = script_messages(&spec["errors"]);
    if spec["fail"] == json!(true) {
        return json!({"success":false, "primaryFile":null, "auxiliaryFiles":[], "warnings":warnings, "errors":errors});
    }
    let primary = generated_path(root.clone(), relative);
    if spec["ghost"] != json!(true) {
        let bytes = &spec["bytes"];
        let seed = bytes["seed"].as_u64().unwrap_or(1);
        let size = bytes["size"].as_u64().unwrap_or(3) as usize;
        if let Some(path) = &primary {
            write_seed_file(path, seed, size);
        }
    }
    if let (Some(primary), Some(extra)) = (primary.as_ref(), spec["extra"].as_array()) {
        for file in extra {
            let mut path = primary
                .parent()
                .unwrap_or_else(|| std::path::Path::new(""))
                .to_path_buf();
            for segment in file["rel"].as_str().unwrap_or_default().split('/') {
                path.push(segment);
            }
            write_seed_file(
                &path,
                file["seed"].as_u64().unwrap_or_default(),
                file["size"].as_u64().unwrap_or_default() as usize,
            );
        }
    }
    json!({"success":true, "primaryFile":primary.map(|path| path.to_string_lossy().to_string()), "auxiliaryFiles":[], "warnings":warnings, "errors":errors})
}

/// TypeScript fake-host reply semantics, including materialising scripted GLB and sidecar files under the test root.
fn fake_result(command: &str, fields: &Value, reply: &Value, world: &World) -> Value {
    if let Some(value) = reply.get("value") {
        return value.clone();
    }
    let root = world.output_root.lock().unwrap().clone();
    match command {
        "hello" => hello_result(world.hello_capabilities.as_deref()),
        "initialize" | "shutdown" => json!({}),
        "exportModel" | "exportAnimations" => {
            if let Some(path) = fields["outputPath"].as_str() {
                world
                    .completed_output_paths
                    .lock()
                    .unwrap()
                    .insert(path.to_string());
            }
            build_export(
                root,
                &reply["export"],
                fields["outputPath"].as_str().unwrap_or_default(),
            )
        }
        "exportModelBatch" => {
            let spec = &reply["batch"];
            let items = fields["items"].as_array().cloned().unwrap_or_default();
            let count = spec["count"]
                .as_u64()
                .map(|count| count as usize)
                .unwrap_or(items.len());
            let mut exports = Vec::new();
            for index in 0..count {
                let mut each = spec["each"].clone();
                if each.is_null() {
                    each = json!({});
                }
                if let Some(overrides) = spec["overrides"][index.to_string()].as_object() {
                    for (key, value) in overrides {
                        each[key] = value.clone();
                    }
                }
                let path = items
                    .get(index)
                    .and_then(|item| item["outputPath"].as_str())
                    .or_else(|| items.first().and_then(|item| item["outputPath"].as_str()))
                    .unwrap_or_default();
                world
                    .completed_output_paths
                    .lock()
                    .unwrap()
                    .insert(path.to_string());
                exports.push(build_export(root.clone(), &each, path));
            }
            json!({"exports":exports})
        }
        "getAnimationCatalog" => {
            json!({"success":true,"assetPath":fields["assetPath"],"hasSkeletonFile":true,"animations":[],"diagnostics":[]})
        }
        "exportPaintedVariant" => {
            let spec = &reply["painted"];
            let mut paths = Vec::new();
            let output = fields["outputDirectory"].as_str().unwrap_or_default();
            let default_files = vec![json!({"path":fields["assetPath"],"seed":1,"size":100})];
            let generated = spec["generated"].as_array().unwrap_or(&default_files);
            for file in generated {
                let relative = file["path"].as_str().unwrap_or_default();
                if let Some(path) = generated_path(root.clone(), &format!("{output}\\{relative}")) {
                    write_seed_file(
                        &path,
                        file["seed"].as_u64().unwrap_or_default(),
                        file["size"].as_u64().unwrap_or_default() as usize,
                    );
                }
                paths.push(Value::String(relative.to_string()));
            }
            let files = spec
                .get("files")
                .cloned()
                .unwrap_or_else(|| Value::Array(paths));
            json!({"success":spec.get("success").and_then(Value::as_bool).unwrap_or(true),
                "variantMeshVirtualPath":spec.get("variantMeshVirtualPath").cloned().unwrap_or_else(||fields["assetPath"].clone()),
                "files":files,"warnings":spec["warnings"].as_array().cloned().unwrap_or_default(),
                "errors":spec["errors"].as_array().cloned().unwrap_or_default()})
        }
        _ => json!({}),
    }
}

struct HostIo {
    reader: ReadHalf<tokio::io::DuplexStream>,
    writer: WriteHalf<tokio::io::DuplexStream>,
    decoder: FrameDecoder,
    queued: VecDeque<String>,
}

impl HostIo {
    /// The next frame the client wrote; `None` once the client closed its end.
    async fn next(&mut self) -> Option<Value> {
        loop {
            if let Some(frame) = self.queued.pop_front() {
                return serde_json::from_str(&frame).ok();
            }
            let mut buf = [0u8; 4096];
            match self.reader.read(&mut buf).await {
                Ok(0) | Err(_) => return None,
                Ok(n) => self.queued.extend(self.decoder.push(&buf[..n]).ok()?),
            }
        }
    }

    async fn send_raw(&mut self, json: &str) {
        let _ = self.writer.write_all(&encode_frame(json).unwrap()).await;
        let _ = self.writer.flush().await;
    }
}

async fn host_loop(
    world: Arc<World>,
    index: usize,
    reader: ReadHalf<tokio::io::DuplexStream>,
    writer: WriteHalf<tokio::io::DuplexStream>,
    mut commands: mpsc::UnboundedReceiver<HostCommand>,
) {
    let mut io = HostIo {
        reader,
        writer,
        decoder: FrameDecoder::new(),
        queued: VecDeque::new(),
    };
    let mut replacements: VecDeque<String> = VecDeque::new();
    let mut scripted_results: VecDeque<Value> = VecDeque::new();
    loop {
        tokio::select! {
            // Commands first: a replacement is queued synchronously by `request`, before its frame is even written.
            biased;
            command = commands.recv() => match command {
                None => return,
                Some(HostCommand::ReplaceNextReply(raw)) => replacements.push_back(raw),
                Some(HostCommand::ScriptResult(result)) => scripted_results.push_back(result),
                Some(HostCommand::Decision { request_id, skeleton_name }) => {
                    let frame = json!({"protocolVersion":1,"requestId":request_id,"command":"decisionRequest","decisionType":"missingSkeleton","skeletonName":skeleton_name});
                    io.send_raw(&frame.to_string()).await;
                }
            },
            frame = io.next() => {
                let Some(frame) = frame else { return };
                if frame["command"] == "decisionResponse" {
                    let request_id = frame["requestId"].as_str().unwrap_or_default().to_string();
                    let action = frame["action"].as_str().unwrap_or_default().to_string();
                    world.decision_frames.lock().unwrap().push((
                        index,
                        request_id.clone(),
                        action.clone(),
                    ));
                    world.settle_decision(index, &request_id, &action);
                    continue;
                }
                if let Some(raw) = replacements.pop_front() {
                    io.send_raw(&raw).await;
                    continue;
                }
                let result = scripted_results.pop_front().unwrap_or_else(|| {
                    if frame["command"] == "hello" { hello_result(world.hello_capabilities.as_deref()) } else { json!({}) }
                });
                let reply = json!({"protocolVersion":1,"requestId":frame["requestId"],"success":true,"command":frame["command"],"result":result,"error":null});
                io.send_raw(&reply.to_string()).await;
            }
        }
    }
}

/// An event sink that records every event, and (optionally) answers the vanilla cache relay at once.
pub(super) struct RigSink {
    pub(super) events: Mutex<Vec<(String, Value)>>,
    pub(super) manager: std::sync::OnceLock<super::super::AssetHostManager>,
    pub(super) auto_vanilla: bool,
}

impl crate::events::EventSink for RigSink {
    fn emit(&self, name: &str, payload_json: String) {
        let payload: Value = serde_json::from_str(&payload_json).unwrap();
        if self.auto_vanilla && name == "asset_host_vanilla_cache_request" {
            if let Some(manager) = self.manager.get().cloned() {
                let id = payload["requestId"].as_str().unwrap().to_string();
                tokio::spawn(async move {
                    manager.respond_vanilla_cache(&id, None);
                });
            }
        }
        self.events
            .lock()
            .unwrap()
            .push((name.to_string(), payload));
    }
}

impl RigSink {
    pub(super) fn names(&self) -> Vec<String> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .map(|(name, _)| name.clone())
            .collect()
    }
}

pub(super) struct Rig {
    pub(super) world: Arc<World>,
    pub(super) clock: super::clock::ManualClock,
    pub(super) sink: Arc<RigSink>,
    pub(super) manager: super::super::AssetHostManager,
}

impl Rig {
    pub(super) fn new(auto_vanilla: bool, script: HashMap<String, Vec<Value>>) -> Rig {
        let world = World::with_script(script, None);
        let clock = super::clock::ManualClock::default();
        let sink = Arc::new(RigSink {
            events: Mutex::new(Vec::new()),
            manager: Default::default(),
            auto_vanilla,
        });
        let manager = super::super::AssetHostManager::with_parts(
            sink.clone(),
            Arc::new(FakeLauncher {
                world: world.clone(),
            }),
            Arc::new(clock.clone()),
            super::super::ManagerConfig::default(),
        );
        let _ = sink.manager.set(manager.clone());
        Rig {
            world,
            clock,
            sink,
            manager,
        }
    }
}
