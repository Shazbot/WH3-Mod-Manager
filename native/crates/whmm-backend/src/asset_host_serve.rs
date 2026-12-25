//! Session core of the Rust WH3AssetHost serve client: framing, request correlation, timeouts, decision requests,
//! failure and teardown over any `AsyncRead` + `AsyncWrite` pair (a named pipe on Windows in step 3, `tokio::io::duplex`
//! in the tests). Mirrors `src/wh3AssetHostClient.ts` (`request`, `handleResponse`, `handleDecisionRequest`,
//! `sendDecisionResponse`, `failConnection`, `hello`, `shutdown`, `dispose`) code for code and message for message.
//!
//! Responses cross back as the raw payload string. Rust only routes them: the frame is scanned (see [`json`]) rather than
//! parsed into `serde_json::Value`, because `Value` rejects lone surrogate escapes, caps nesting at 128 levels and
//! cannot hold what `JSON.parse` accepts (duplicate keys, out-of-range numbers).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::de::IgnoredAny;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::AbortHandle;

use crate::asset_host_frame::{encode_frame, FrameDecoder};
use crate::error::CommandError;

pub(crate) const PROTOCOL_VERSION: u32 = 1;
/// `REQUIRED_CAPABILITIES`, in the TypeScript order (the `MissingCapabilities` message lists them in this order).
pub(crate) const REQUIRED_CAPABILITIES: [&str; 11] = [
    "hello",
    "initialize",
    "getAnimationCatalog",
    "exportModel",
    "exportModelBatch",
    "exportAnimations",
    "exportPaintedVariant",
    "paintedVariantRgba",
    "paintedVariantSourceOverride",
    "missingSkeletonDecision",
    "shutdown",
];
const READ_CHUNK_BYTES: usize = 64 * 1024;

fn client_error(code: &str, message: impl Into<String>) -> CommandError {
    CommandError::new(code, message)
}

pub(crate) fn not_connected() -> CommandError {
    client_error("NotConnected", "WH3AssetHost is not connected.")
}

fn disposed() -> CommandError {
    client_error("Disposed", "WH3AssetHost client was disposed.")
}

fn timeout_error(command: &str, request_id: &str, timeout: Duration) -> CommandError {
    client_error(
        "RequestTimeout",
        format!("WH3AssetHost '{command}' request '{request_id}' timed out after {} ms.", timeout.as_millis()),
    )
}

/// Minimal reading of valid JSON text with `JSON.parse` semantics (see the module note).
mod json {
    /// One member of a top-level object: its decoded key and the raw text of its value.
    pub(super) type Member<'a> = (String, &'a str);

    struct Scanner<'a> {
        text: &'a str,
        pos: usize,
    }

    impl<'a> Scanner<'a> {
        fn byte(&self) -> Option<u8> {
            self.text.as_bytes().get(self.pos).copied()
        }
        fn skip_ws(&mut self) {
            while matches!(self.byte(), Some(b' ' | b'\t' | b'\r' | b'\n')) {
                self.pos += 1;
            }
        }
        /// Skips one value iteratively (any nesting depth).
        fn skip_value(&mut self) -> Option<()> {
            let mut depth = 0usize;
            loop {
                match self.byte()? {
                    b'"' => self.skip_string()?,
                    b'{' | b'[' => {
                        depth += 1;
                        self.pos += 1;
                    }
                    b'}' | b']' => {
                        depth = depth.checked_sub(1)?;
                        self.pos += 1;
                    }
                    b',' | b':' if depth > 0 => self.pos += 1,
                    b' ' | b'\t' | b'\r' | b'\n' if depth > 0 => self.pos += 1,
                    _ => self.skip_scalar(),
                }
                if depth == 0 {
                    return Some(());
                }
            }
        }
        fn skip_scalar(&mut self) {
            while let Some(b) = self.byte() {
                if matches!(b, b',' | b']' | b'}' | b':' | b' ' | b'\t' | b'\r' | b'\n') {
                    break;
                }
                self.pos += 1;
            }
        }
        fn skip_string(&mut self) -> Option<()> {
            self.pos += 1; // opening quote
            loop {
                match self.byte()? {
                    b'"' => {
                        self.pos += 1;
                        return Some(());
                    }
                    b'\\' => self.pos += 2,
                    _ => self.pos += 1,
                }
            }
        }
    }

    /// The members of `text` when it is a JSON object (`isRecord`), last duplicate last; `None` for anything else.
    pub(super) fn members(text: &str) -> Option<Vec<Member<'_>>> {
        let mut scanner = Scanner { text, pos: 0 };
        scanner.skip_ws();
        if scanner.byte()? != b'{' {
            return None;
        }
        scanner.pos += 1;
        let mut out = Vec::new();
        loop {
            scanner.skip_ws();
            match scanner.byte()? {
                b'}' => return Some(out),
                b',' => {
                    scanner.pos += 1;
                    continue;
                }
                b'"' => {}
                _ => return None,
            }
            let key_start = scanner.pos;
            scanner.skip_string()?;
            let key = string_value(&text[key_start..scanner.pos])?;
            scanner.skip_ws();
            if scanner.byte()? != b':' {
                return None;
            }
            scanner.pos += 1;
            scanner.skip_ws();
            let start = scanner.pos;
            scanner.skip_value()?;
            out.push((key, &text[start..scanner.pos]));
        }
    }

    /// The elements of a JSON array as raw texts; `None` when `text` is not an array.
    pub(super) fn elements(text: &str) -> Option<Vec<&str>> {
        let mut scanner = Scanner { text, pos: 0 };
        scanner.skip_ws();
        if scanner.byte()? != b'[' {
            return None;
        }
        scanner.pos += 1;
        let mut out = Vec::new();
        loop {
            scanner.skip_ws();
            match scanner.byte()? {
                b']' => return Some(out),
                b',' => {
                    scanner.pos += 1;
                    continue;
                }
                _ => {}
            }
            let start = scanner.pos;
            scanner.skip_value()?;
            out.push(&text[start..scanner.pos]);
        }
    }

    /// Last member named `name` (`JSON.parse` keeps the last duplicate).
    pub(super) fn find<'a>(members: &[Member<'a>], name: &str) -> Option<&'a str> {
        members.iter().rev().find(|(key, _)| key == name).map(|(_, value)| *value)
    }

    /// The decoded string when `raw` is a JSON string. A lone surrogate escape (legal in `JSON.parse`, not in a Rust
    /// `String`) decodes to U+FFFD, which no routing key or id the host uses can contain.
    pub(super) fn string_value(raw: &str) -> Option<String> {
        let inner = raw.trim().strip_prefix('"')?.strip_suffix('"')?;
        if !inner.contains('\\') {
            return Some(inner.to_owned());
        }
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        let mut units: Vec<u16> = Vec::new();
        let flush = |units: &mut Vec<u16>, out: &mut String| {
            out.extend(char::decode_utf16(units.drain(..)).map(|c| c.unwrap_or('\u{fffd}')));
        };
        while let Some(c) = chars.next() {
            if c != '\\' {
                flush(&mut units, &mut out);
                out.push(c);
                continue;
            }
            match chars.next()? {
                'u' => {
                    let hex: String = chars.by_ref().take(4).collect();
                    units.push(u16::from_str_radix(&hex, 16).ok()?);
                    continue;
                }
                other => {
                    flush(&mut units, &mut out);
                    out.push(match other {
                        '"' => '"',
                        '\\' => '\\',
                        '/' => '/',
                        'b' => '\u{8}',
                        'f' => '\u{c}',
                        'n' => '\n',
                        'r' => '\r',
                        't' => '\t',
                        _ => return None,
                    });
                }
            }
        }
        flush(&mut units, &mut out);
        Some(out)
    }

    /// `typeof x === "number"`: the value as a JS number (`1`, `1.0` and `1e0` are all 1; `1e999` is Infinity).
    pub(super) fn number_value(raw: &str) -> Option<f64> {
        let raw = raw.trim();
        match raw.as_bytes().first()? {
            b'-' | b'0'..=b'9' => raw.parse::<f64>().ok(),
            _ => None,
        }
    }

    pub(super) fn bool_value(raw: &str) -> Option<bool> {
        match raw.trim() {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        }
    }
}

// Not core::js `number_to_string`: a tie between two shortest forms takes the upper one, not the even one.
/// `String(n)` for a JS number (the `protocolVersion` in the mismatch message).
fn js_number_to_string(n: f64) -> String {
    if n.is_nan() {
        return "NaN".to_string();
    }
    if n == 0.0 {
        return "0".to_string();
    }
    if n.is_infinite() {
        return if n < 0.0 { "-Infinity" } else { "Infinity" }.to_string();
    }
    let sign = if n < 0.0 { "-" } else { "" };
    // `{:e}` gives the shortest round-trip digits as `d.ddde<exp>`.
    let scientific = format!("{:e}", n.abs());
    let (mantissa, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let k = digits.len() as i32;
    let n_exp = exponent.parse::<i32>().unwrap_or(0) + 1; // the spec's `n`
    let body = if k <= n_exp && n_exp <= 21 {
        format!("{digits}{}", "0".repeat((n_exp - k) as usize))
    } else if 0 < n_exp && n_exp <= 21 {
        format!("{}.{}", &digits[..n_exp as usize], &digits[n_exp as usize..])
    } else if -6 < n_exp && n_exp <= 0 {
        format!("0.{}{digits}", "0".repeat((-n_exp) as usize))
    } else {
        let e = n_exp - 1;
        let sign_e = if e < 0 { '-' } else { '+' };
        if k == 1 {
            format!("{digits}e{sign_e}{}", e.abs())
        } else {
            format!("{}.{}e{sign_e}{}", &digits[..1], &digits[1..], e.abs())
        }
    };
    format!("{sign}{body}")
}

/// Validates `fields_json` and returns the members to splice (empty string for `{}`).
fn envelope_fields(fields_json: &str) -> Result<&str, CommandError> {
    serde_json::from_str::<IgnoredAny>(fields_json)
        .map_err(|error| CommandError::invalid_args(format!("fieldsJson is not valid JSON: {error}")))?;
    let members = json::members(fields_json)
        .ok_or_else(|| CommandError::invalid_args("fieldsJson must be a JSON object."))?;
    for reserved in ["protocolVersion", "requestId", "command"] {
        if members.iter().any(|(key, _)| key == reserved) {
            return Err(CommandError::invalid_args(format!("fieldsJson must not contain '{reserved}'.")));
        }
    }
    let open = fields_json.find('{').unwrap_or(0);
    let close = fields_json.rfind('}').unwrap_or(fields_json.len());
    Ok(fields_json[open + 1..close].trim())
}

fn build_envelope(request_id: &str, command: &str, fields: &str) -> String {
    let command = serde_json::to_string(command).unwrap_or_else(|_| "\"\"".to_string());
    let id = serde_json::to_string(request_id).unwrap_or_else(|_| "\"\"".to_string());
    if fields.is_empty() {
        format!("{{\"protocolVersion\":{PROTOCOL_VERSION},\"requestId\":{id},\"command\":{command}}}")
    } else {
        format!("{{\"protocolVersion\":{PROTOCOL_VERSION},\"requestId\":{id},\"command\":{command},{fields}}}")
    }
}

/// `hello()`'s check of the response payload's `result`.
fn validate_hello(payload: &str) -> Result<(), CommandError> {
    let members = json::members(payload).unwrap_or_default();
    let result = json::find(&members, "result");
    let result_members = result.and_then(json::members);
    let version_ok = result_members
        .as_ref()
        .and_then(|m| json::find(m, "protocolVersion"))
        .and_then(json::number_value)
        .is_some_and(|v| v == f64::from(PROTOCOL_VERSION));
    let Some(result_members) = result_members.filter(|_| version_ok) else {
        return Err(client_error(
            "ProtocolVersionMismatch",
            format!("WH3AssetHost did not report protocol version {PROTOCOL_VERSION}."),
        ));
    };
    let capabilities = json::find(&result_members, "capabilities").and_then(json::elements).ok_or_else(|| {
        client_error("MalformedHello", "WH3AssetHost hello response has no capability list.")
    })?;
    let names: Vec<String> = capabilities.iter().filter_map(|raw| json::string_value(raw)).collect();
    let missing: Vec<&str> =
        REQUIRED_CAPABILITIES.iter().copied().filter(|cap| !names.iter().any(|name| name == cap)).collect();
    if missing.is_empty() {
        Ok(())
    } else {
        Err(client_error(
            "MissingCapabilities",
            format!("WH3AssetHost is missing required capabilities: {}.", missing.join(", ")),
        ))
    }
}

/// The manager-facing fields of a validated host `decisionRequest` frame (`parseDecisionRequest`).
pub(crate) struct DecisionRequestFields {
    pub(crate) request_id: String,
    pub(crate) skeleton_name: String,
    /// Present only when the frame's `message` is a string.
    pub(crate) message: Option<String>,
}

/// Reads a `decisionRequest` frame with the same checks the session applies before it hands the frame out; `None` when
/// it is not a valid one.
pub(crate) fn parse_decision_request(payload: &str) -> Option<DecisionRequestFields> {
    let members = json::members(payload)?;
    let get = |name: &str| json::find(&members, name);
    if get("command").and_then(json::string_value).as_deref() != Some("decisionRequest")
        || get("protocolVersion").and_then(json::number_value) != Some(f64::from(PROTOCOL_VERSION))
        || get("decisionType").and_then(json::string_value).as_deref() != Some("missingSkeleton")
    {
        return None;
    }
    let request_id = get("requestId").and_then(json::string_value).filter(|id| !id.is_empty())?;
    let skeleton_name = get("skeletonName").and_then(json::string_value)?;
    Some(DecisionRequestFields { request_id, skeleton_name, message: get("message").and_then(json::string_value) })
}

type Reply = Result<String, CommandError>;

enum Outgoing {
    Request { id: String, command: String, frame: Vec<u8> },
    Decision { frame: Vec<u8> },
    #[cfg(test)]
    Close,
}

struct State {
    pending: HashMap<String, oneshot::Sender<Reply>>,
    next_request_id: u64,
    connected: bool,
    /// First failure of the session (`None` after a clean `shutdown`).
    failure: Option<CommandError>,
    outgoing: Option<mpsc::UnboundedSender<Outgoing>>,
}

pub(crate) struct SessionOptions {
    /// Receives each validated `decisionRequest` frame (raw JSON). The decision goes back through [`Session::decide`].
    pub(crate) on_decision: Arc<dyn Fn(String) + Send + Sync>,
    /// How long the reader waits after a pipe EOF or read error before failing the session itself. The process layer
    /// uses it so a child exit (`ProcessExited` plus stderr) wins over the pipe breaking at the same moment.
    pub(crate) end_grace: Duration,
}

struct Inner {
    state: Mutex<State>,
    shutting_down: AtomicBool,
    connected_tx: watch::Sender<bool>,
    tasks: Mutex<Vec<AbortHandle>>,
    on_decision: Arc<dyn Fn(String) + Send + Sync>,
    end_grace: Duration,
    /// S16 bug fix 1: a `success:false` frame with an empty `requestId` fails the oldest pending request. Off by
    /// default (the S15 behaviour: such a frame is ignored); the asset-host manager switches it on.
    empty_id_fails_oldest: AtomicBool,
}

/// Handle to a running session; cheap to clone.
#[derive(Clone)]
pub(crate) struct Session {
    inner: Arc<Inner>,
}

/// Removes a request from the pending map if its future is dropped before a reply (the late reply is then ignored).
struct PendingGuard<'a> {
    inner: &'a Inner,
    id: &'a str,
}

impl Drop for PendingGuard<'_> {
    fn drop(&mut self) {
        self.inner.state.lock().unwrap().pending.remove(self.id);
    }
}

impl Session {
    /// Starts the reader and writer tasks on the current tokio runtime.
    pub(crate) fn new<R, W>(reader: R, writer: W, options: SessionOptions) -> Session
    where
        R: AsyncRead + Send + Unpin + 'static,
        W: AsyncWrite + Send + Unpin + 'static,
    {
        let (outgoing_tx, outgoing_rx) = mpsc::unbounded_channel();
        let (connected_tx, _) = watch::channel(true);
        let inner = Arc::new(Inner {
            state: Mutex::new(State {
                pending: HashMap::new(),
                next_request_id: 1,
                connected: true,
                failure: None,
                outgoing: Some(outgoing_tx),
            }),
            shutting_down: AtomicBool::new(false),
            connected_tx,
            tasks: Mutex::new(Vec::new()),
            on_decision: options.on_decision,
            end_grace: options.end_grace,
            empty_id_fails_oldest: AtomicBool::new(false),
        });
        let reader_task = tokio::spawn(reader_loop(inner.clone(), reader));
        let writer_task = tokio::spawn(writer_loop(inner.clone(), writer, outgoing_rx));
        inner.tasks.lock().unwrap().extend([reader_task.abort_handle(), writer_task.abort_handle()]);
        Session { inner }
    }

    /// Switches on S16 bug fix 1 (see `Inner::empty_id_fails_oldest`): a host error frame whose `requestId` is `""`
    /// (a framing or JSON failure the host could not attribute) completes the oldest pending request with the raw
    /// payload instead of leaving it to the request timeout. With nothing pending the frame is dropped as before.
    pub(crate) fn fail_oldest_on_empty_request_id(&self) {
        self.inner.empty_id_fails_oldest.store(true, Ordering::SeqCst);
    }

    /// `isConnected`.
    pub(crate) fn is_connected(&self) -> bool {
        self.inner.state.lock().unwrap().connected
    }

    /// True while `shutdown` is in progress (the host's exit is then expected).
    pub(crate) fn is_shutting_down(&self) -> bool {
        self.inner.shutting_down.load(Ordering::SeqCst)
    }

    /// Waits until the session has ended and returns its failure (`None` after `shutdown`).
    pub(crate) async fn closed(&self) -> Option<CommandError> {
        let mut rx = self.inner.connected_tx.subscribe();
        let _ = rx.wait_for(|connected| !*connected).await;
        self.inner.state.lock().unwrap().failure.clone()
    }

    /// Fails the session with `error` (the process failure step 3 feeds in): rejects every pending request.
    pub(crate) fn fail(&self, error: CommandError) {
        self.inner.fail(error);
    }

    /// Sends `command` with the members of the `fields_json` object after the envelope and returns the raw response
    /// payload (including `success:false` ones). The timer starts once the request is registered, before the write, as in
    /// TypeScript.
    pub(crate) async fn request(&self, command: &str, fields_json: &str, timeout: Duration) -> Reply {
        let fields = envelope_fields(fields_json)?;
        let inner = &*self.inner;
        let (id, frame, rx, sender) = {
            let mut state = inner.state.lock().unwrap();
            if !state.connected {
                return Err(not_connected());
            }
            let id = state.next_request_id.to_string();
            state.next_request_id += 1;
            let frame = encode_frame(&build_envelope(&id, command, fields)).map_err(|e| e.into_command_error())?;
            let (tx, rx) = oneshot::channel();
            state.pending.insert(id.clone(), tx);
            let Some(sender) = state.outgoing.clone() else {
                state.pending.remove(&id);
                return Err(not_connected());
            };
            (id, frame, rx, sender)
        };
        let _guard = PendingGuard { inner, id: &id };
        if sender.send(Outgoing::Request { id: id.clone(), command: command.to_string(), frame }).is_err() {
            return Err(not_connected());
        }
        let mut rx = rx;
        let reply = match tokio::time::timeout(timeout, &mut rx).await {
            Ok(Ok(reply)) => reply,
            Ok(Err(_)) => return Err(not_connected()),
            Err(_) => {
                // A reply that raced the timer wins; otherwise this request alone times out and the session stays up.
                let removed = inner.state.lock().unwrap().pending.remove(&id).is_some();
                match rx.try_recv() {
                    Ok(reply) if !removed => reply,
                    _ => return Err(timeout_error(command, &id, timeout)),
                }
            }
        };
        if command == "hello" {
            let payload = reply?;
            // A host-side `success:false` goes back raw like any response; TypeScript raises its remote error first.
            let succeeded = json::members(&payload)
                .and_then(|m| json::find(&m, "success").and_then(json::bool_value))
                .unwrap_or(false);
            if succeeded {
                validate_hello(&payload)?;
            }
            return Ok(payload);
        }
        reply
    }

    /// Writes `decisionResponse` for the host's decision request. Anything but `continueWithoutSkeleton` becomes
    /// `cancelExport`. A session that is gone is not an error (TypeScript returns silently).
    pub(crate) fn decide(&self, decision_request_id: &str, action: &str) -> Result<(), CommandError> {
        let action = if action == "continueWithoutSkeleton" { action } else { "cancelExport" };
        let sender = {
            let state = self.inner.state.lock().unwrap();
            if !state.connected {
                return Ok(());
            }
            state.outgoing.clone()
        };
        let Some(sender) = sender else { return Ok(()) };
        let id = serde_json::to_string(decision_request_id).unwrap_or_else(|_| "\"\"".to_string());
        let json = format!(
            "{{\"protocolVersion\":{PROTOCOL_VERSION},\"requestId\":{id},\"command\":\"decisionResponse\",\"success\":true,\"action\":\"{action}\"}}"
        );
        let frame = encode_frame(&json).map_err(|e| e.into_command_error())?;
        let _ = sender.send(Outgoing::Decision { frame });
        Ok(())
    }

    /// Sends `shutdown`, waits for its reply, closes the writer and rejects every other pending request with `Shutdown`.
    /// A session that is not connected is disposed instead (`Ok(None)`).
    #[cfg(test)]
    pub(crate) async fn shutdown(&self, timeout: Duration) -> Result<Option<String>, CommandError> {
        if !self.is_connected() {
            self.dispose();
            return Ok(None);
        }
        self.inner.shutting_down.store(true, Ordering::SeqCst);
        let result = self.request("shutdown", "{}", timeout).await;
        let (pending, sender) = {
            let mut state = self.inner.state.lock().unwrap();
            state.connected = false;
            (std::mem::take(&mut state.pending), state.outgoing.take())
        };
        if let Some(sender) = sender {
            let _ = sender.send(Outgoing::Close);
        }
        // The writer task ends after the close; the reader is released now.
        if let Some(reader) = self.inner.tasks.lock().unwrap().first() {
            reader.abort();
        }
        let shutdown = client_error("Shutdown", "WH3AssetHost client shut down.");
        for (_, tx) in pending {
            let _ = tx.send(Err(shutdown.clone()));
        }
        self.inner.connected_tx.send_replace(false);
        self.inner.shutting_down.store(false, Ordering::SeqCst);
        result.map(Some)
    }

    /// Synchronous: rejects every pending request with `Disposed` and closes both halves.
    pub(crate) fn dispose(&self) {
        self.inner.shutting_down.store(true, Ordering::SeqCst);
        self.inner.fail(disposed());
    }
}

impl Inner {
    /// `failConnection` (also `dispose`): marks the session ended, closes the tasks and rejects every pending request.
    fn fail(&self, error: CommandError) {
        let (pending, sender) = {
            let mut state = self.state.lock().unwrap();
            if !state.connected {
                // Already ended (shutdown, an earlier failure or dispose): the first outcome stands.
                return;
            }
            state.connected = false;
            state.failure = Some(error.clone());
            (std::mem::take(&mut state.pending), state.outgoing.take())
        };
        drop(sender);
        for handle in self.tasks.lock().unwrap().iter() {
            handle.abort();
        }
        for (_, tx) in pending {
            let _ = tx.send(Err(error.clone()));
        }
        self.connected_tx.send_replace(false);
    }

    async fn grace(&self) {
        if !self.end_grace.is_zero() && !self.shutting_down.load(Ordering::SeqCst) {
            tokio::time::sleep(self.end_grace).await;
        }
    }

    fn take_pending(&self, id: &str) -> Option<oneshot::Sender<Reply>> {
        self.state.lock().unwrap().pending.remove(id)
    }

    /// The pending request registered first (request ids are an increasing counter).
    fn take_oldest_pending(&self) -> Option<oneshot::Sender<Reply>> {
        let mut state = self.state.lock().unwrap();
        let oldest = state.pending.keys().min_by_key(|id| id.parse::<u64>().unwrap_or(u64::MAX)).cloned()?;
        state.pending.remove(&oldest)
    }

    /// `handleResponse` / `handleDecisionRequest`. `false` ends the reader (the session failed).
    fn handle_payload(&self, payload: String) -> bool {
        let Some(members) = json::members(&payload) else {
            self.fail(client_error("MalformedResponse", "WH3AssetHost response was not an object."));
            return false;
        };
        let get = |name: &str| json::find(&members, name);

        if get("command").and_then(json::string_value).as_deref() == Some("decisionRequest") {
            let valid = get("protocolVersion").and_then(json::number_value) == Some(f64::from(PROTOCOL_VERSION))
                && get("requestId").and_then(json::string_value).is_some_and(|id| !id.is_empty())
                && get("decisionType").and_then(json::string_value).as_deref() == Some("missingSkeleton")
                && get("skeletonName").and_then(json::string_value).is_some();
            if !valid {
                self.fail(client_error("MalformedDecisionRequest", "WH3AssetHost decision request was malformed."));
                return false;
            }
            (self.on_decision)(payload);
            return true;
        }

        let version = get("protocolVersion").and_then(json::number_value);
        let request_id = get("requestId").and_then(json::string_value);
        let success = get("success").and_then(json::bool_value);
        let (Some(version), Some(request_id), Some(success)) = (version, request_id, success) else {
            self.fail(client_error("MalformedResponse", "WH3AssetHost response was missing envelope fields."));
            return false;
        };
        if request_id.is_empty() && !success && self.empty_id_fails_oldest.load(Ordering::SeqCst) {
            if let Some(pending) = self.take_oldest_pending() {
                let _ = pending.send(Ok(payload));
            }
            return true;
        }
        let Some(pending) = self.take_pending(&request_id) else { return true };
        if version != f64::from(PROTOCOL_VERSION) {
            let _ = pending.send(Err(client_error(
                "ProtocolVersionMismatch",
                format!(
                    "WH3AssetHost response used protocol version {}; expected {PROTOCOL_VERSION}.",
                    js_number_to_string(version)
                ),
            )));
            return true;
        }
        // `success:false` is returned as the raw payload too; the TypeScript side builds `Wh3AssetHostRemoteError`.
        let _ = pending.send(Ok(payload));
        true
    }
}

async fn reader_loop<R: AsyncRead + Unpin>(inner: Arc<Inner>, mut reader: R) {
    let mut decoder = FrameDecoder::new();
    let mut buf = vec![0u8; READ_CHUNK_BYTES];
    loop {
        match reader.read(&mut buf).await {
            Ok(0) => {
                inner.grace().await;
                if let Err(error) = decoder.finish() {
                    inner.fail(error.into_command_error());
                } else if !inner.shutting_down.load(Ordering::SeqCst) {
                    inner.fail(client_error("Disconnected", "WH3AssetHost pipe ended."));
                }
                return;
            }
            Ok(n) => match decoder.push(&buf[..n]) {
                Ok(payloads) => {
                    for payload in payloads {
                        if !inner.handle_payload(payload) {
                            return;
                        }
                    }
                }
                Err(error) => {
                    inner.fail(error.into_command_error());
                    return;
                }
            },
            Err(error) => {
                inner.grace().await;
                if !inner.shutting_down.load(Ordering::SeqCst) {
                    inner.fail(client_error("PipeError", format!("WH3AssetHost pipe failed: {error}")));
                }
                return;
            }
        }
    }
}

async fn write_frame<W: AsyncWrite + Unpin>(writer: &mut W, frame: &[u8]) -> std::io::Result<()> {
    writer.write_all(frame).await?;
    writer.flush().await
}

async fn writer_loop<W: AsyncWrite + Unpin>(
    inner: Arc<Inner>,
    mut writer: W,
    mut outgoing: mpsc::UnboundedReceiver<Outgoing>,
) {
    while let Some(item) = outgoing.recv().await {
        match item {
            Outgoing::Request { id, command, frame } => {
                if write_frame(&mut writer, &frame).await.is_err() {
                    // Only this request fails; the connection stays up (as in TypeScript).
                    if let Some(tx) = inner.take_pending(&id) {
                        let _ = tx.send(Err(client_error(
                            "WriteFailed",
                            format!("Failed to send WH3AssetHost '{command}' request."),
                        )));
                    }
                }
            }
            Outgoing::Decision { frame } => {
                if write_frame(&mut writer, &frame).await.is_err() {
                    inner.fail(client_error("WriteFailed", "Failed to send WH3AssetHost decision response."));
                    return;
                }
            }
            #[cfg(test)]
            Outgoing::Close => {
                let _ = writer.shutdown().await;
                return;
            }
        }
    }
}

#[cfg(test)]
#[path = "asset_host_serve_tests.rs"]
mod tests;
