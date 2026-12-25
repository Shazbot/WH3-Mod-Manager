//! A fake app on a pipe or socket of its own, and a context that can only reach it. Nothing here may reach the signed-in
//! user's app: every endpoint has a random name and every user folder is a temporary one.
#![allow(dead_code, reason = "each test binary uses a part of these helpers")]
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use whmm_automation::app_client::{AppHost, Link};
use whmm_automation::policy::FilesystemPolicy;
use whmm_automation::registry::execute;
use whmm_automation::{AutomationError, CancelToken, Context, Json};

/// A folder of its own, removed with the value.
pub struct Folder(pub PathBuf);

impl Folder {
    pub fn new() -> Self {
        let root = std::env::temp_dir().join(format!("whmm-app-{}", unique()));
        std::fs::create_dir_all(&root).unwrap();
        Folder(root)
    }
    pub fn text(&self, name: &str) -> String {
        self.0.join(name).to_string_lossy().into_owned()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn unique() -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let time = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!(
        "{}-{}-{time:x}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

/// A name no app listens on.
pub fn endpoint(folder: &Folder) -> String {
    if cfg!(windows) {
        format!(r"\\.\pipe\whmm-test-{}", unique())
    } else {
        folder.text("app.sock")
    }
}

/// A context whose app is `link`, with user folders inside `folder` and no other environment.
pub fn context(folder: &Folder, link: Link) -> Context {
    let cancel = CancelToken::default();
    let mut context = Context::new(FilesystemPolicy::new(None, None, cancel));
    context.environment = HashMap::from(
        ["HOME", "USERPROFILE", "APPDATA", "XDG_CONFIG_HOME"]
            .map(|name| (name.to_string(), folder.text("user"))),
    );
    context.app = Some(AppHost {
        link,
        tool_directory: None,
        powershell: folder.0.join("no-powershell"),
        wslpath: folder.0.join("no-wslpath"),
    });
    context
}

pub fn run(context: &Context, request: &str) -> Result<(String, Vec<String>), AutomationError> {
    execute(context, &Json::parse(request).unwrap()).map(|outcome| {
        let diagnostics = outcome.diagnostics.iter().map(|d| d.to_json()).collect();
        (outcome.data.to_json(), diagnostics)
    })
}

#[derive(Clone)]
pub enum Reply {
    /// The fields of the response after `v` and `id`.
    Answer(String),
    /// The same, written in small pieces.
    Pieces(String),
    Close,
    Garbage,
    Silent,
}

pub fn ok(result: &str) -> Reply {
    Reply::Answer(format!(r#""ok":true,"result":{result}"#))
}

pub fn refused(code: &str) -> Reply {
    Reply::Answer(format!(
        r#""ok":false,"error":{{"code":"{code}","message":"app says {code}"}}"#
    ))
}

/// Answers each request with the next reply; the last one repeats.
pub struct FakeApp {
    requests: Arc<Mutex<Vec<Json>>>,
    // Dropping it ends the server and closes its pipe.
    _runtime: tokio::runtime::Runtime,
}

impl FakeApp {
    pub fn requests(&self) -> Vec<Json> {
        self.requests.lock().unwrap().clone()
    }

    pub fn start(endpoint: &str, replies: Vec<Reply>) -> FakeApp {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let requests: Arc<Mutex<Vec<Json>>> = Arc::default();
        let seen = requests.clone();
        let answer = move |stream| {
            let (seen, replies) = (seen.clone(), replies.clone());
            tokio::spawn(converse(stream, seen, replies));
        };
        {
            let _entered = runtime.enter();
            listen(endpoint.to_string(), answer);
        }
        FakeApp {
            requests,
            _runtime: runtime,
        }
    }
}

#[cfg(unix)]
fn listen(endpoint: String, answer: impl Fn(tokio::net::UnixStream) + Send + Sync + 'static) {
    let listener = tokio::net::UnixListener::bind(endpoint).unwrap();
    tokio::spawn(async move {
        loop {
            answer(listener.accept().await.unwrap().0);
        }
    });
}

#[cfg(windows)]
fn listen(
    endpoint: String,
    answer: impl Fn(tokio::net::windows::named_pipe::NamedPipeServer) + Send + 'static,
) {
    use tokio::net::windows::named_pipe::ServerOptions;
    let mut server = ServerOptions::new()
        .first_pipe_instance(true)
        .reject_remote_clients(true)
        .create(&endpoint)
        .unwrap();
    tokio::spawn(async move {
        loop {
            server.connect().await.unwrap();
            let next = ServerOptions::new().create(&endpoint).unwrap();
            answer(std::mem::replace(&mut server, next));
        }
    });
}

async fn converse(
    mut stream: impl AsyncRead + AsyncWrite + Unpin,
    seen: Arc<Mutex<Vec<Json>>>,
    replies: Vec<Reply>,
) {
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    while stream.read(&mut byte).await.is_ok_and(|read| read == 1) && byte[0] != b'\n' {
        line.push(byte[0]);
    }
    let request = Json::parse(&String::from_utf8(line).unwrap()).unwrap();
    let id = request
        .get("id")
        .and_then(Json::as_str)
        .unwrap()
        .to_string();
    let reply = {
        let mut seen = seen.lock().unwrap();
        seen.push(request);
        replies[(seen.len() - 1).min(replies.len() - 1)].clone()
    };
    let response = |fields: &str| format!("{{\"v\":1,\"id\":\"{id}\",{fields}}}\n");
    match reply {
        Reply::Answer(fields) => {
            let _ = stream.write_all(response(&fields).as_bytes()).await;
        }
        Reply::Pieces(fields) => {
            for piece in response(&fields).as_bytes().chunks(4096) {
                let _ = stream.write_all(piece).await;
                let _ = stream.flush().await;
                tokio::task::yield_now().await;
            }
        }
        // Dropping the stream hangs up.
        Reply::Close => return,
        Reply::Garbage => {
            let _ = stream.write_all(b"not json\n").await;
        }
        Reply::Silent => std::future::pending().await,
    }
    let _ = stream.flush().await;
    // A Windows pipe loses what the client has not read when the server closes first.
    let _ = stream.read(&mut byte).await;
}
