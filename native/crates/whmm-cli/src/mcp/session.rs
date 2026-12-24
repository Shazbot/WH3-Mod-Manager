//! What the threads of the server share: the calls that have no answer yet, the output, and the reading of stdin.
//!
//! One thread reads, one runs the operations, one writes. The reader waits while too much is unanswered or unwritten,
//! so a client that only sends cannot fill the memory.
use std::collections::HashMap;
use std::io::{BufRead, Write as _};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

use tokio::sync::{mpsc as channel, oneshot};
use whmm_automation::{CancelToken, Json, Value};

use super::options::Options;
use super::protocol::{self, Message};
use super::tools::Tools;
use super::worker::Job;

const MAX_PENDING_CALLS: usize = 256;
const MAX_PENDING_BYTES: usize = 32 * 1024 * 1024;
const MAX_UNWRITTEN_BYTES: usize = 16 * 1024 * 1024;

/// A call for the SDK: our number for it, which no client can repeat, and the tool.
pub struct Call {
    pub id: i64,
    pub name: &'static str,
}

struct Pending {
    client_id: Json,
    cancel: CancelToken,
    /// Cancelled by the client: nothing is answered.
    dropped: bool,
    bytes: usize,
    reply: Option<oneshot::Receiver<Value>>,
    result: Option<Value>,
}

#[derive(Default)]
struct State {
    pending: HashMap<i64, Pending>,
    pending_bytes: usize,
    unwritten_bytes: usize,
    next: i64,
}

enum Output {
    Line(String),
    Close(mpsc::Sender<()>),
}

pub struct Session {
    state: Mutex<State>,
    room: Condvar,
    closing: AtomicBool,
    output: mpsc::Sender<Output>,
    written: Mutex<Option<mpsc::Receiver<Output>>>,
}

impl Session {
    pub fn new() -> Arc<Self> {
        let (output, written) = mpsc::channel();
        Arc::new(Self {
            state: Mutex::default(),
            room: Condvar::new(),
            closing: AtomicBool::new(false),
            output,
            written: Mutex::new(Some(written)),
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn closing(&self) -> bool {
        self.closing.load(Ordering::SeqCst)
    }

    /// Cancels every call; calls are not answered any more.
    pub fn shut_down(&self) {
        let state = self.state();
        self.closing.store(true, Ordering::SeqCst);
        for pending in state.pending.values() {
            pending.cancel.cancel();
        }
        self.room.notify_all();
    }

    /// One protocol message on stdout.
    pub fn write(&self, line: String) {
        self.state().unwritten_bytes += line.len();
        let _ = self.output.send(Output::Line(line));
    }

    fn wait_for_room(&self) {
        let mut state = self.state();
        while !self.closing()
            && (state.pending.len() >= MAX_PENDING_CALLS
                || state.pending_bytes >= MAX_PENDING_BYTES
                || state.unwritten_bytes >= MAX_UNWRITTEN_BYTES)
        {
            state = self
                .room
                .wait(state)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
    }

    fn register(&self, pending: Pending) -> i64 {
        let mut state = self.state();
        state.next += 1;
        let id = state.next;
        if self.closing() {
            pending.cancel.cancel();
        }
        state.pending_bytes += pending.bytes;
        state.pending.insert(id, pending);
        id
    }

    fn cancel(&self, client_id: &Json) {
        for pending in self.state().pending.values_mut() {
            if pending.client_id == *client_id {
                pending.cancel.cancel();
                pending.dropped = true;
            }
        }
    }

    /// Waits for the operation of a call.
    pub async fn finish(&self, id: i64) {
        let reply = self
            .state()
            .pending
            .get_mut(&id)
            .and_then(|pending| pending.reply.take());
        let Some(reply) = reply else { return };
        let result = reply.await.ok();
        if let Some(pending) = self.state().pending.get_mut(&id) {
            pending.result = result;
        }
    }

    /// Writes the answer of a finished call, unless none is wanted any more.
    pub fn answer(&self, id: i64) {
        let line = {
            let mut state = self.state();
            let Some(pending) = state.pending.remove(&id) else {
                return;
            };
            state.pending_bytes -= pending.bytes;
            match pending.result {
                Some(result) if !pending.dropped && !self.closing() => {
                    Some(protocol::result_line(&pending.client_id, &result))
                }
                _ => None,
            }
        };
        if let Some(line) = line {
            self.write(line);
        }
        self.room.notify_all();
    }
}

pub struct Writer(Arc<Session>);

impl Writer {
    /// Waits until everything given to [`Session::write`] is out.
    pub fn close(self, wait: Duration) {
        let (done, finished) = mpsc::channel();
        if self.0.output.send(Output::Close(done)).is_ok() {
            let _ = finished.recv_timeout(wait);
        }
    }
}

pub fn start_writer(session: Arc<Session>) -> Writer {
    let written = session
        .written
        .lock()
        .ok()
        .and_then(|mut written| written.take());
    let shared = session.clone();
    std::thread::spawn(move || {
        let mut stdout = std::io::stdout();
        for output in written.into_iter().flatten() {
            match output {
                Output::Line(mut line) => {
                    let bytes = line.len();
                    line.push('\n');
                    let sent = stdout
                        .write_all(line.as_bytes())
                        .and_then(|()| stdout.flush());
                    {
                        let mut state = shared.state();
                        state.unwritten_bytes -= bytes;
                    }
                    shared.room.notify_all();
                    // Nobody reads any more.
                    if sent.is_err() {
                        shared.shut_down();
                    }
                }
                Output::Close(done) => {
                    let _ = done.send(());
                }
            }
        }
    });
    Writer(session)
}

/// The next line without its newline: `None` at the end, `Some(None)` for one over the limit, which is skipped.
fn read_line(input: &mut impl BufRead, limit: usize) -> Option<Option<Vec<u8>>> {
    let mut line = Vec::new();
    let mut too_long = false;
    loop {
        let buffer = match input.fill_buf() {
            Ok(buffer) => buffer,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return None,
        };
        if buffer.is_empty() {
            // A last line without its newline is not a message.
            return None;
        }
        let end = buffer.iter().position(|&byte| byte == b'\n');
        let taken = end.unwrap_or(buffer.len());
        if too_long || line.len() + taken > limit {
            too_long = true;
            line = Vec::new();
        } else {
            line.extend_from_slice(&buffer[..taken]);
        }
        input.consume(end.map_or(taken, |end| end + 1));
        if end.is_some() {
            return Some((!too_long).then_some(line));
        }
    }
}

struct Reader {
    session: Arc<Session>,
    tools: Tools,
    jobs: mpsc::Sender<Job>,
    calls: channel::UnboundedSender<Call>,
}

impl Reader {
    fn log(text: &str) {
        let _ = writeln!(std::io::stderr(), "MCP transport: {text}");
    }

    fn take(&self, line: &[u8]) {
        match protocol::parse(&String::from_utf8_lossy(line)) {
            Message::Request { id, method, params } => {
                let params = params.as_ref();
                let answer = match method.as_str() {
                    "ping" => Ok(Value::Obj(Vec::new())),
                    "initialize" => protocol::initialize(params)
                        .map_err(|message| (protocol::INTERNAL_ERROR, message)),
                    "tools/list" => protocol::list_params(params)
                        .map(|()| self.tools.list())
                        .map_err(|message| (protocol::INTERNAL_ERROR, message)),
                    "tools/call" => match self.call(&id, params, line.len()) {
                        Some(answer) => answer,
                        None => return,
                    },
                    _ => Err((protocol::METHOD_NOT_FOUND, "Method not found".to_string())),
                };
                self.session.write(match answer {
                    Ok(result) => protocol::result_line(&id, &result),
                    Err((code, message)) => protocol::error_line(&id, code, &message),
                });
            }
            Message::Notification { method, params } => {
                if method == "notifications/cancelled" {
                    if let Some(id) = params.as_ref().and_then(|params| params.get("requestId")) {
                        self.session.cancel(id);
                    }
                }
            }
            Message::Response => Self::log("received a response to no request"),
            Message::Invalid => Self::log("received an invalid JSON-RPC message"),
            Message::Noise => {}
        }
    }

    /// Queues a tool call (`None`), or says what to answer at once.
    fn call(
        &self,
        id: &Json,
        params: Option<&whmm_automation::JsonObject>,
        bytes: usize,
    ) -> Option<Result<Value, (i32, String)>> {
        let (name, arguments) = match protocol::call_params(params) {
            Ok(call) => call,
            Err(message) => return Some(Err((protocol::INVALID_PARAMS, message))),
        };
        let (name, request) = match self.tools.request(name, &arguments) {
            None => {
                let message = format!("Tool {name} not found");
                return Some(Err((protocol::INVALID_PARAMS, message)));
            }
            Some(Err(text)) => return Some(Ok(tool_error(&text))),
            Some(Ok(request)) => request,
        };
        let progress_token = params
            .and_then(|params| params.get("_meta"))
            .and_then(|meta| meta.get("progressToken"))
            .cloned();
        let cancel = CancelToken::default();
        let (reply, receive) = oneshot::channel();
        let call = self.session.register(Pending {
            client_id: id.clone(),
            cancel: cancel.clone(),
            dropped: false,
            bytes,
            reply: Some(receive),
            result: None,
        });
        // The queue of the worker is in the order of the lines.
        let _ = self.jobs.send(Job {
            name,
            request,
            progress_token,
            cancel,
            reply,
        });
        let _ = self.calls.send(Call { id: call, name });
        None
    }
}

/// A tool result that is only a text: how the SDK reports arguments that do not fit.
fn tool_error(text: &str) -> Value {
    whmm_automation::object!(
        "content" => vec![whmm_automation::object!("type" => "text", "text" => text)],
        "isError" => true,
    )
}

/// Reads stdin until it ends, then cancels what runs. The calls to make come out of the returned channel.
pub fn start_reader(
    options: Arc<Options>,
    session: Arc<Session>,
    jobs: mpsc::Sender<Job>,
) -> channel::UnboundedReceiver<Call> {
    let (calls, incoming) = channel::unbounded_channel();
    let reader = Reader {
        tools: Tools::new(options.allow_game_control),
        session,
        jobs,
        calls,
    };
    std::thread::spawn(move || {
        let mut input = std::io::stdin().lock();
        loop {
            reader.session.wait_for_room();
            match read_line(&mut input, protocol::MAX_LINE_BYTES) {
                None => break,
                Some(Some(line)) => reader.take(&line),
                Some(None) => {
                    let message =
                        format!("Message is longer than {} bytes", protocol::MAX_LINE_BYTES);
                    Reader::log(&message);
                    reader.session.write(protocol::error_line(
                        &Json::Null,
                        protocol::PARSE_ERROR_TOO_LONG,
                        &message,
                    ));
                }
            }
        }
        reader.session.shut_down();
    });
    incoming
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_over_the_limit_is_skipped_to_its_end() {
        let mut input = std::io::BufReader::with_capacity(4, &b"abc\n0123456789\nxy\ntail"[..]);
        assert_eq!(read_line(&mut input, 5), Some(Some(b"abc".to_vec())));
        assert_eq!(read_line(&mut input, 5), Some(None));
        assert_eq!(read_line(&mut input, 5), Some(Some(b"xy".to_vec())));
        assert_eq!(read_line(&mut input, 5), None);
    }
}
