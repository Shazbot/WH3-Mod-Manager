//! The control endpoint: a per-user Windows named pipe or a Unix domain socket, newline-delimited request lines, the
//! per-line size limit and the startup and shutdown rules of `src/appControl/server.ts`.
use std::future::Future;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::task::JoinSet;
use whmm_flows::js_coerce::js_trim;

use super::core::{Core, Env, Outbound};
use super::wire::{json_string, PROTOCOL_VERSION};
use crate::node_fs_error::node_fs_error_message;

/// A request line (its newline included) or an unfinished line longer than this closes the connection unanswered.
pub const MAX_LINE_BYTES: usize = 1024 * 1024;

/// Splits a byte stream into request lines. D-AC-LINE-LIMIT: the limit applies to each line, so many small pipelined
/// requests in one chunk are fine (TypeScript measured the whole buffer after every chunk).
#[derive(Default)]
pub struct LineAssembler {
    buffer: Vec<u8>,
    scanned: usize,
}

pub struct Pushed {
    /// Non-blank lines, trimmed, in order. Lines before an oversize one are still returned.
    pub lines: Vec<String>,
    /// A line is over the limit: close the connection.
    pub oversize: bool,
}

impl LineAssembler {
    pub fn push(&mut self, bytes: &[u8]) -> Pushed {
        self.buffer.extend_from_slice(bytes);
        let mut lines = Vec::new();
        let mut oversize = false;
        while let Some(offset) = self.buffer[self.scanned..].iter().position(|byte| *byte == b'\n') {
            let end = self.scanned + offset;
            if end + 1 > MAX_LINE_BYTES {
                oversize = true;
                break;
            }
            let line: Vec<u8> = self.buffer.drain(..=end).collect();
            self.scanned = 0;
            let text = String::from_utf8_lossy(&line[..line.len() - 1]);
            let trimmed = js_trim(&text);
            if !trimmed.is_empty() {
                lines.push(trimmed.to_owned());
            }
        }
        if !oversize {
            self.scanned = self.buffer.len();
            oversize = self.buffer.len() > MAX_LINE_BYTES;
        }
        Pushed { lines, oversize }
    }
}

/// Reads request lines from one client and answers each on its own task, in completion order (responses may
/// interleave). Returns when the client closes or sends an oversize line; work already started keeps running and its
/// answer is dropped, as a destroyed socket drops it in TypeScript.
pub async fn serve_connection<E: Env, S>(core: Arc<Core<E>>, stream: S)
where
    S: AsyncRead + AsyncWrite + Send + 'static,
{
    let (mut reader, writer) = tokio::io::split(stream);
    let writer = Arc::new(tokio::sync::Mutex::new(Some(writer)));
    let mut assembler = LineAssembler::default();
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        let read = match reader.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(read) => read,
        };
        let pushed = assembler.push(&chunk[..read]);
        for line in pushed.lines {
            let (core, writer) = (core.clone(), writer.clone());
            tokio::spawn(async move {
                let response = core.handle_line(&line).await;
                if let Some(writer) = writer.lock().await.as_mut() {
                    let _ = writer.write_all(format!("{response}\n").as_bytes()).await;
                    let _ = writer.flush().await;
                }
            });
        }
        if pushed.oversize {
            break;
        }
    }
    *writer.lock().await = None;
}

/// Where the app's path is recorded for the CLI (packaged builds only; the adapter decides).
pub struct InfoFile {
    pub path: PathBuf,
    pub exe_path: String,
}

pub struct ServeConfig {
    pub endpoint: String,
    pub info_file: Option<InfoFile>,
}

fn log<E: Env>(core: &Core<E>, text: &str, detail: Option<String>) {
    core.env.emit(Outbound::Log { text: text.to_owned(), detail });
}

/// Node's `listen` error text for an address that is taken; other errors keep the OS text (D-LOG-TEXT).
fn listen_error_message(error: &io::Error, endpoint: &str) -> String {
    if is_addr_in_use(error) {
        format!("listen EADDRINUSE: address already in use {endpoint}")
    } else {
        error.to_string()
    }
}

#[cfg(unix)]
fn is_addr_in_use(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::AddrInUse
}

/// `FILE_FLAG_FIRST_PIPE_INSTANCE` on a taken name fails with access denied; busy and already-exists are the same story.
#[cfg(windows)]
fn is_addr_in_use(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::AddrInUse || matches!(error.raw_os_error(), Some(5 | 183 | 231))
}

#[cfg(unix)]
mod platform {
    use std::os::unix::fs::MetadataExt;
    use std::path::{Path, PathBuf};

    use tokio::net::{UnixListener, UnixStream};

    use super::*;

    pub struct Listener {
        inner: UnixListener,
        path: PathBuf,
        /// Device and inode of the socket file this instance created (D-AC-QUIT-UNLINK).
        identity: Option<(u64, u64)>,
    }

    /// D-SOCKET-UMASK: the socket file is created under a 0177 umask, so it is never visible with looser permissions.
    fn bind_restricted(path: &Path) -> io::Result<UnixListener> {
        // SAFETY: umask only swaps the process's file mode creation mask.
        let previous = unsafe { libc::umask(0o177) };
        let bound = std::os::unix::net::UnixListener::bind(path);
        // SAFETY: as above.
        unsafe { libc::umask(previous) };
        let std_listener = bound?;
        std_listener.set_nonblocking(true)?;
        UnixListener::from_std(std_listener)
    }

    fn identity_of(path: &Path) -> Option<(u64, u64)> {
        std::fs::symlink_metadata(path).ok().map(|meta| (meta.dev(), meta.ino()))
    }

    pub async fn bind<E: Env>(core: &Core<E>, endpoint: &str) -> Option<Listener> {
        let path = PathBuf::from(endpoint);
        let first = bind_restricted(&path);
        let bound = match first {
            Err(error) if error.kind() == io::ErrorKind::AddrInUse => {
                // A crashed run can leave the socket file behind; probe it before removing it.
                if UnixStream::connect(&path).await.is_ok() {
                    log(core, "[appControl] Another WHMM instance owns the control socket; control is unavailable.", None);
                    return None;
                }
                let _ = std::fs::remove_file(&path);
                bind_restricted(&path)
            }
            other => other,
        };
        match bound {
            Ok(inner) => Some(Listener { identity: identity_of(&path), inner, path }),
            Err(error) => {
                log(core, "[appControl] Control pipe unavailable:", Some(listen_error_message(&error, endpoint)));
                None
            }
        }
    }

    impl Listener {
        pub async fn accept(&mut self) -> io::Result<UnixStream> {
            self.inner.accept().await.map(|(stream, _)| stream)
        }

        /// Closes the listener and removes the socket file, but only the one this instance created.
        pub fn release(self) {
            let Listener { inner, path, identity } = self;
            drop(inner);
            if identity.is_some() && identity_of(&path) == identity {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
}

#[cfg(windows)]
mod platform {
    use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};

    use super::*;

    pub struct Listener {
        server: NamedPipeServer,
        name: String,
    }

    pub async fn bind<E: Env>(core: &Core<E>, endpoint: &str) -> Option<Listener> {
        // D-PIPE-FIRST-INSTANCE: a process that already owns the name makes this fail instead of sharing it.
        match ServerOptions::new().first_pipe_instance(true).reject_remote_clients(true).create(endpoint) {
            Ok(server) => Some(Listener { server, name: endpoint.to_owned() }),
            Err(error) => {
                log(core, "[appControl] Control pipe unavailable:", Some(listen_error_message(&error, endpoint)));
                None
            }
        }
    }

    impl Listener {
        /// Waits for a client, then creates the next instance before handing the connected one out, so a client
        /// that connects right away never finds the pipe missing or busy.
        pub async fn accept(&mut self) -> io::Result<NamedPipeServer> {
            self.server.connect().await?;
            let next = ServerOptions::new().reject_remote_clients(true).create(&self.name)?;
            Ok(std::mem::replace(&mut self.server, next))
        }

        pub fn release(self) {}
    }
}

/// Listens on `config.endpoint` until `shutdown` resolves. Returns whether it ever listened. Nothing is logged to the
/// adapter except through [`Outbound::Log`].
pub async fn run<E: Env>(core: Arc<Core<E>>, config: ServeConfig, shutdown: impl Future<Output = ()>) -> bool {
    let Some(mut listener) = platform::bind(&core, &config.endpoint).await else { return false };
    log(&core, &format!("[appControl] Listening on {}", config.endpoint), None);
    if let Some(info) = config.info_file {
        // Lets the CLI start this app later when it isn't running.
        let core = core.clone();
        tokio::spawn(async move {
            let text = format!(
                "{{\"exePath\":{},\"protocolVersion\":{PROTOCOL_VERSION}}}",
                json_string(&info.exe_path)
            );
            let path = info.path.clone();
            let written = tokio::task::spawn_blocking(move || std::fs::write(&path, text)).await;
            if let Ok(Err(error)) = written {
                let detail = node_fs_error_message(&error, "open", &info.path);
                log(&core, "[appControl] Could not record the app path:", Some(detail));
            }
        });
    }
    let mut connections = JoinSet::new();
    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            biased;
            () = &mut shutdown => break,
            accepted = listener.accept() => match accepted {
                Ok(stream) => {
                    connections.spawn(serve_connection(core.clone(), stream));
                }
                Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
            },
        }
    }
    connections.abort_all();
    listener.release();
    true
}
