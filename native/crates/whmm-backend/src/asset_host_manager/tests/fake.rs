//! A scripted fake host. The launcher builds the real S15 session core over `tokio::io::duplex`, and a task plays the
//! host on the other end: it reads the real frames the session writes and answers them with real frames, so scenario rows
//! can script host frames (`hostFrame`, including an empty `requestId`) and decision requests.
//!
//! The fake mirrors the TypeScript fake client of the scenario driver where the table depends on it: the start, hello and
//! other calls are recorded as `host:<n>:<command>` events when they are *called*; a disposed fake still resolves its
//! `start` and its `hello` (the TypeScript fake does), which is what lets the table pin "start, stop, hello, ensure,
//! dispose again" for a start that a stop overtook.
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{duplex, AsyncReadExt, AsyncWriteExt, ReadHalf, WriteHalf};
use tokio::sync::{mpsc, watch};

use super::super::launcher::{disposed_error, BoxFut, HostLauncher, HostSession, LaunchParams};
use crate::asset_host_frame::{encode_frame, FrameDecoder};
use crate::asset_host_serve::{Session, SessionOptions, REQUIRED_CAPABILITIES};
use crate::error::CommandError;

#[derive(Default)]
pub(super) struct World {
    /// The `events` log of the scenario table.
    pub(super) events: Mutex<Vec<String>>,
    pub(super) activity: AtomicUsize,
    pub(super) hosts: Mutex<Vec<Arc<FakeInner>>>,
    pub(super) script: Mutex<HashMap<String, VecDeque<Value>>>,
    holds: Mutex<HashMap<String, watch::Sender<bool>>>,
    /// `[{client, command, args}]`.
    pub(super) host_calls: Mutex<Vec<Value>>,
    /// `decisionResponse` frames the fake hosts received: `(client, requestId, action)`.
    pub(super) decision_frames: Mutex<Vec<(usize, String, String)>>,
}

impl World {
    pub(super) fn touch(&self, event: Option<String>) {
        self.activity.fetch_add(1, Ordering::SeqCst);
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

    pub(super) fn with_script(script: HashMap<String, Vec<Value>>) -> Arc<World> {
        let world = World::default();
        *world.script.lock().unwrap() = script
            .into_iter()
            .map(|(command, replies)| (command, replies.into()))
            .collect();
        Arc::new(world)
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
}

pub(super) fn hello_result() -> Value {
    let mut capabilities: Vec<&str> = REQUIRED_CAPABILITIES.to_vec();
    capabilities.push("exportModel.ddsTextures");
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
    fn record(&self, name: &str) {
        let inner = &self.0;
        inner.calls.fetch_add(1, Ordering::SeqCst);
        inner
            .world
            .host_calls
            .lock()
            .unwrap()
            .push(json!({"client": inner.index, "command": name, "args": []}));
        inner
            .world
            .touch(Some(format!("host:{}:{name}", inner.index)));
    }
}

impl HostSession for FakeHandle {
    fn start(&self) -> BoxFut<Result<(), CommandError>> {
        self.record("start");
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
            if let Some(message) = reply["error"].as_str() {
                return Err(CommandError::new("X", message));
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
        self.record(&name);
        let inner = self.0.clone();
        let reply = inner.world.next_reply(&name);
        if let Some(frame) = reply.get("hostFrame") {
            // A real host frame in place of the reply (an empty `requestId` is the unattributable error frame).
            let raw = json!({
                "protocolVersion": 1, "requestId": frame["requestId"], "success": false, "command": Value::Null,
                "result": Value::Null,
                "error": {"code": frame["code"], "message": frame["message"], "details": Value::Null}
            });
            inner.reply_next_with_raw_frame(raw.to_string());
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
            if let Some(message) = reply["error"].as_str() {
                return Err(CommandError::new("X", message));
            }
            if inner.disposed.load(Ordering::SeqCst) {
                // The TypeScript fake keeps resolving after a dispose; a real session would say "disposed".
                return if command == "hello" {
                    Ok(json!({"protocolVersion":1,"requestId":"0","success":true,"command":"hello","result":hello_result()}).to_string())
                } else {
                    Err(disposed_error())
                };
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
    loop {
        tokio::select! {
            // Commands first: a replacement is queued synchronously by `request`, before its frame is even written.
            biased;
            command = commands.recv() => match command {
                None => return,
                Some(HostCommand::ReplaceNextReply(raw)) => replacements.push_back(raw),
                Some(HostCommand::Decision { request_id, skeleton_name }) => {
                    let frame = json!({"protocolVersion":1,"requestId":request_id,"command":"decisionRequest","decisionType":"missingSkeleton","skeletonName":skeleton_name});
                    io.send_raw(&frame.to_string()).await;
                }
            },
            frame = io.next() => {
                let Some(frame) = frame else { return };
                if frame["command"] == "decisionResponse" {
                    world.decision_frames.lock().unwrap().push((
                        index,
                        frame["requestId"].as_str().unwrap_or_default().to_string(),
                        frame["action"].as_str().unwrap_or_default().to_string(),
                    ));
                    continue;
                }
                if let Some(raw) = replacements.pop_front() {
                    io.send_raw(&raw).await;
                    continue;
                }
                let result = if frame["command"] == "hello" { hello_result() } else { json!({}) };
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
        let world = World::with_script(script);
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
