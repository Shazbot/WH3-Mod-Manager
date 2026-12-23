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
    use std::fs::Permissions;
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    use std::os::unix::net::SocketAddr;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU32, Ordering};

    use tokio::net::{UnixListener, UnixStream};

    use super::*;

    pub struct Listener {
        inner: UnixListener,
        path: PathBuf,
        /// Device and inode of the socket file this instance created (D-AC-QUIT-UNLINK).
        identity: Option<(u64, u64)>,
    }

    /// A new folder only this user can enter, beside the endpoint; dropping it removes it and the socket in it.
    struct PrivateFolder(PathBuf);

    impl PrivateFolder {
        /// The name is at most 11 bytes, so the socket's path in it is shorter than any real endpoint's and stays within
        /// what a socket address holds.
        fn beside(path: &Path) -> io::Result<Self> {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let parent = path.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or(Path::new("."));
            let mut attempts = 0;
            loop {
                let number = NEXT.fetch_add(1, Ordering::Relaxed) % 0x1000;
                let folder = parent.join(format!(".{:x}.{number:x}", std::process::id()));
                match std::fs::DirBuilder::new().mode(0o700).create(&folder) {
                    Ok(()) => {
                        let folder = PrivateFolder(folder);
                        // The process's umask may have taken the owner's own bits away.
                        std::fs::set_permissions(&folder.0, Permissions::from_mode(0o700))?;
                        return Ok(folder);
                    }
                    // A crashed run can leave one behind.
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists && attempts < 100 => attempts += 1,
                    Err(error) => return Err(error),
                }
            }
        }

        fn socket(&self) -> PathBuf {
            self.0.join("s")
        }
    }

    impl Drop for PrivateFolder {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(self.socket());
            let _ = std::fs::remove_dir(&self.0);
        }
    }

    /// D-SOCKET-UMASK: the socket is bound inside a private folder, made owner-only there and then hard-linked to the
    /// endpoint, so it is never visible with looser permissions. The umask belongs to the whole process and is left
    /// alone. An existing endpoint gives `AddrInUse`, as binding to it would.
    fn bind_restricted(path: &Path) -> io::Result<UnixListener> {
        // The link below takes any length; clients could not connect to a name a socket address cannot hold.
        SocketAddr::from_pathname(path)?;
        let folder = PrivateFolder::beside(path)?;
        let socket = folder.socket();
        let std_listener = std::os::unix::net::UnixListener::bind(&socket)?;
        std::fs::set_permissions(&socket, Permissions::from_mode(0o600))?;
        std::fs::hard_link(&socket, path).map_err(|error| match error.kind() {
            io::ErrorKind::AlreadyExists => io::Error::from_raw_os_error(libc::EADDRINUSE),
            _ => error,
        })?;
        std_listener
            .set_nonblocking(true)
            .and_then(|()| UnixListener::from_std(std_listener))
            .inspect_err(|_| {
                let _ = std::fs::remove_file(path);
            })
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

    #[cfg(test)]
    mod tests {
        use std::collections::BTreeSet;
        use std::sync::atomic::{AtomicBool, AtomicUsize};

        use super::*;

        fn mode_of(path: &Path) -> u32 {
            std::fs::symlink_metadata(path).unwrap().permissions().mode() & 0o777
        }

        fn names(root: &Path) -> BTreeSet<String> {
            std::fs::read_dir(root).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect()
        }

        fn fresh(tag: &str) -> PathBuf {
            let root = std::env::temp_dir().join(format!("whmm-ac-{tag}-{}", std::process::id()));
            std::fs::create_dir(&root).unwrap();
            root
        }

        /// The mode of a new folder shows the process's umask without changing it.
        fn new_folder_mode(root: &Path) -> u32 {
            let folder = root.join("probe");
            std::fs::create_dir(&folder).unwrap();
            let mode = mode_of(&folder);
            std::fs::remove_dir(&folder).unwrap();
            mode
        }

        /// Binding must not touch anything process-wide: other threads make folders while many sockets are bound.
        #[test]
        fn parallel_binds_leave_other_threads_folders_alone() {
            let root = fresh("par");
            let before = new_folder_mode(&root);
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            let stop = AtomicBool::new(false);
            let damaged = AtomicUsize::new(0);
            let loose = AtomicUsize::new(0);
            std::thread::scope(|scope| {
                for creator in 0..4 {
                    let (root, stop, damaged) = (&root, &stop, &damaged);
                    scope.spawn(move || {
                        let folder = root.join(format!("d{creator}"));
                        while !stop.load(Ordering::Relaxed) {
                            std::fs::create_dir(&folder).unwrap();
                            if mode_of(&folder) != before {
                                damaged.fetch_add(1, Ordering::Relaxed);
                            }
                            std::fs::remove_dir(&folder).unwrap();
                        }
                    });
                }
                let binders: Vec<_> = (0..4)
                    .map(|binder| {
                        let (root, runtime, loose) = (&root, &runtime, &loose);
                        scope.spawn(move || {
                            let _entered = runtime.enter();
                            let endpoint = root.join(format!("wh3mm-control-{binder}.sock"));
                            for _ in 0..500 {
                                let listener = bind_restricted(&endpoint).unwrap();
                                if mode_of(&endpoint) != 0o600 {
                                    loose.fetch_add(1, Ordering::Relaxed);
                                }
                                drop(listener);
                                std::fs::remove_file(&endpoint).unwrap();
                            }
                        })
                    })
                    .collect();
                let results: Vec<_> = binders.into_iter().map(|binder| binder.join()).collect();
                stop.store(true, Ordering::Relaxed);
                assert!(results.iter().all(Result::is_ok), "a bind failed");
            });
            assert_eq!(damaged.load(Ordering::Relaxed), 0, "folders of other threads got other permissions");
            assert_eq!(loose.load(Ordering::Relaxed), 0, "a socket was not owner-only");
            assert_eq!(new_folder_mode(&root), before, "the umask stayed changed");
            assert_eq!(names(&root), BTreeSet::new(), "leftovers");
            std::fs::remove_dir(&root).unwrap();
        }

        #[tokio::test]
        async fn a_failed_bind_leaves_nothing_behind() {
            let root = fresh("fail");
            let endpoint = root.join("wh3mm-control-test.sock");
            std::fs::write(&endpoint, b"taken").unwrap();
            assert_eq!(bind_restricted(&endpoint).unwrap_err().kind(), io::ErrorKind::AddrInUse);
            assert_eq!(std::fs::read(&endpoint).unwrap(), b"taken");
            // One byte past what a socket address holds, although the folder itself is fine.
            let long = root.join("x".repeat(108 - root.as_os_str().len() - 1));
            assert_eq!(long.as_os_str().len(), 108);
            assert_eq!(bind_restricted(&long).unwrap_err().kind(), io::ErrorKind::InvalidInput);
            assert_eq!(names(&root), BTreeSet::from(["wh3mm-control-test.sock".to_owned()]));
            std::fs::remove_file(&endpoint).unwrap();
            // The longest name a socket address holds still works, and a client can reach it.
            let longest = root.join("x".repeat(107 - root.as_os_str().len() - 1));
            let listener = bind_restricted(&longest).unwrap();
            UnixStream::connect(&longest).await.unwrap();
            drop(listener);
            std::fs::remove_file(&longest).unwrap();
            assert_eq!(names(&root), BTreeSet::new());
            std::fs::remove_dir(&root).unwrap();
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
