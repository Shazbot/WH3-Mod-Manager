//! The host launcher seam. The manager talks to the host only through [`HostLauncher`] and [`HostSession`]:
//! the real launcher spawns `WH3AssetHost.exe serve`, connects its named pipe (on Linux: accepts its loopback
//! connection, see `asset_host_loopback`; a Windows host then runs under Proton, see `asset_host_proton`) and runs the
//! S15 session core (`serve_core`); the test launcher (`tests/fake.rs`) is a scripted fake host over `tokio::io::duplex` that speaks the
//! same frames through the same session core.
//!
//! **Session errors and the messages the manager returns** (the TypeScript handlers return `error.message`; the Rust
//! session core already builds the `wh3AssetHostClientCore.ts` / `wh3AssetHostClient.ts` texts, so a [`CommandError`]'s
//! message passes through unchanged):
//!
//! | situation | message |
//! | --- | --- |
//! | `dispose()` of a session, also of a start still connecting (a cancelled serve command) | `WH3AssetHost client was disposed.` |
//! | no connected session | `WH3AssetHost is not connected.` |
//! | request timeout | `WH3AssetHost '<command>' request '<id>' timed out after <n> ms.` |
//! | host exit | `WH3AssetHost exited unexpectedly (code <c>, signal <s>).` + stderr tail |
//! | spawn or process failure | `WH3AssetHost failed to start or run.` |
//! | connect failure | `Unable to connect to WH3AssetHost pipe '<path>'.` (Linux: `WH3AssetHost 127.0.0.1:<port>.`) `<os error>`, under Proton followed by the last output lines |
//! | serve command ended before connecting | `WH3AssetHost session ended before it connected.` |
//! | framing and protocol failures | the session core's text (`MalformedResponse`, `MalformedHello`, `MissingCapabilities`, ...) |
//! | a `success:false` response | the host's `error.message`, or `WH3AssetHost request failed.` ([`remote_error_message`]) |
//! | Linux without Protontricks (and a Windows host) | `Protontricks was not found.`; the app layer says `protontricksRequired` before this |
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use crate::asset_host_serve_run::AssetHostSessions;
use crate::error::CommandError;

pub(crate) type BoxFut<T> = Pin<Box<dyn Future<Output = T> + Send>>;

/// What a launch needs.
pub(crate) struct LaunchParams {
    pub(crate) executable: PathBuf,
    /// The app's process id (`--parent-pid`): the host exits with it.
    pub(crate) parent_pid: u32,
    /// The app data folder; only Linux needs it.
    #[cfg_attr(windows, expect(dead_code, reason = "the named pipe needs no files"))]
    pub(crate) app_data: Option<PathBuf>,
    /// Unique per launch; names the session in logs and in the pipe name.
    pub(crate) session_id: String,
    /// Receives each validated host `decisionRequest` frame (raw JSON). Answer it with [`HostSession::decide`].
    pub(crate) on_decision: Arc<dyn Fn(String) + Send + Sync>,
}

/// One host process and its session. The TypeScript client object: it exists before it is started, so a dispose can
/// reach a host that is still starting.
pub(crate) trait HostSession: Send + Sync {
    /// Spawns and connects. The synchronous part (spawning, recording) runs when this is called, not when the returned
    /// future is polled, so the caller's synchronous section includes it.
    fn start(&self) -> BoxFut<Result<(), CommandError>>;
    /// One request; returns the host's raw response payload (including `success:false` ones).
    fn request(
        &self,
        command: &str,
        fields_json: &str,
        timeout: Duration,
    ) -> BoxFut<Result<String, CommandError>>;
    /// Answers a host decision request (`continueWithoutSkeleton`; anything else is `cancelExport`).
    fn decide(&self, decision_request_id: &str, action: &str);
    /// Synchronous in effect: pending requests reject `Disposed` at once and `is_connected` is false afterwards.
    fn dispose(&self);
    fn is_connected(&self) -> bool;
    /// The host process id once it is running.
    fn pid(&self) -> Option<u32>;
    /// Resolves when the session has ended (host exit, failure or dispose).
    fn closed(&self) -> BoxFut<()>;
}

pub(crate) trait HostLauncher: Send + Sync {
    /// Creates the client object without starting it.
    fn launch(&self, params: LaunchParams) -> Result<Arc<dyn HostSession>, CommandError>;
}

/// The `error.message` of a `success:false` response (`new Wh3AssetHostRemoteError(response)`), or its default.
pub(crate) fn remote_error_message(payload: &str) -> String {
    const DEFAULT: &str = "WH3AssetHost request failed.";
    serde_json::from_str::<serde_json::Value>(payload)
        .ok()
        .and_then(|value| {
            value
                .get("error")?
                .get("message")?
                .as_str()
                .map(str::to_string)
        })
        .unwrap_or_else(|| DEFAULT.to_string())
}

/// `true` when the response payload says `success:true`.
pub(crate) fn response_succeeded(payload: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(payload)
        .ok()
        .and_then(|value| value.get("success")?.as_bool())
        == Some(true)
}

pub(crate) fn disposed_error() -> CommandError {
    CommandError::new("Disposed", "WH3AssetHost client was disposed.")
}

/// The real launcher: the S15 serve process and pipe.
#[derive(Default)]
pub(crate) struct RealLauncher {
    registry: Arc<AssetHostSessions>,
}

impl HostLauncher for RealLauncher {
    fn launch(&self, params: LaunchParams) -> Result<Arc<dyn HostSession>, CommandError> {
        Ok(Arc::new(real::RealHost::new(params, self.registry.clone())))
    }
}

#[cfg(all(test, unix))]
#[path = "launcher_unix_tests.rs"]
mod unix_tests;

mod real {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::{Arc, Mutex};

    use tokio::sync::watch;

    use super::*;
    use crate::asset_host_serve::Session;
    use crate::asset_host_serve_run::{serve_core, ServeEvent, ServeExit, ServeParams};

    type Emit = Arc<dyn Fn(ServeEvent) + Send + Sync>;
    type ReadySender = Arc<Mutex<Option<tokio::sync::oneshot::Sender<Result<(), CommandError>>>>>;

    pub(super) struct RealShared {
        params: LaunchParams,
        registry: Arc<AssetHostSessions>,
        session: Mutex<Option<Session>>,
        pid: AtomicU32,
        disposed: AtomicBool,
        /// The host runs under Proton, so requests and responses have their paths translated.
        proton: AtomicBool,
        cancel: watch::Sender<bool>,
        ended: watch::Sender<bool>,
    }

    pub(super) struct RealHost(Arc<RealShared>);

    impl RealHost {
        pub(super) fn new(params: LaunchParams, registry: Arc<AssetHostSessions>) -> Self {
            Self(Arc::new(RealShared::new(params, registry)))
        }
    }

    impl RealShared {
        fn new(params: LaunchParams, registry: Arc<AssetHostSessions>) -> Self {
            Self {
                params,
                registry,
                session: Mutex::new(None),
                pid: AtomicU32::new(0),
                disposed: AtomicBool::new(false),
                proton: AtomicBool::new(false),
                cancel: watch::channel(false).0,
                ended: watch::channel(false).0,
            }
        }

        fn current_session(&self) -> Option<Session> {
            self.session.lock().unwrap().clone()
        }

        #[cfg(windows)]
        async fn serve(&self, emit: Emit, cancel: BoxFut<()>) -> Result<ServeExit, CommandError> {
            use crate::asset_host_serve_run::{open_pipe, pipe_path, serve_command, PIPE_FAILURE_GRACE};

            const CONNECT_TIMEOUT: Duration = Duration::from_millis(5000);
            const RETRY_DELAY: Duration = Duration::from_millis(50);
            let pipe_name = format!(
                "wh3mm-asset-host-{}-{}-{:x}",
                self.params.parent_pid,
                self.params.session_id,
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_nanos())
            );
            let path = pipe_path(&pipe_name);
            let serve = ServeParams {
                command: serve_command(&self.params.executable, &pipe_name, self.params.parent_pid),
                executable: self.params.executable.clone(),
                session_id: self.params.session_id.clone(),
                endpoint: format!("pipe '{path}'"),
                connect_timeout: CONNECT_TIMEOUT,
                retry_delay: RETRY_DELAY,
                end_grace: PIPE_FAILURE_GRACE,
                own_group: false,
            };
            serve_core(serve, &self.registry, emit, || open_pipe(&path), cancel).await
        }

        #[cfg(unix)]
        async fn serve(&self, emit: Emit, mut cancel: BoxFut<()>) -> Result<ServeExit, CommandError> {
            use crate::asset_host_loopback::Loopback;
            use crate::asset_host_proton::{find, serve_launch};
            use crate::asset_host_serve_run::PIPE_FAILURE_GRACE;

            /// Proton needs to start the prefix and unpack the single-file host the first time.
            const CONNECT_TIMEOUT: Duration = Duration::from_secs(60);
            const RETRY_DELAY: Duration = Duration::from_millis(50);
            /// The container outlives the host by about 2 s, and only its exit tells what went wrong.
            const PROTON_END_GRACE: Duration = Duration::from_secs(8);

            let app_data = self
                .params
                .app_data
                .clone()
                .ok_or_else(|| CommandError::internal("The app data folder is unknown."))?;
            let executable = self.params.executable.clone();
            let prepare = async {
                let loopback = Arc::new(Loopback::bind(&app_data.join("assetHost")).await?);
                let (folder, host, connect_file) = (app_data.clone(), executable.clone(), loopback.connect_file().to_path_buf());
                let launch = tokio::task::spawn_blocking(move || serve_launch(&host, &folder, &connect_file, find))
                    .await
                    .map_err(|error| CommandError::internal(error.to_string()))?
                    .map_err(CommandError::internal)?;
                Ok::<_, CommandError>((loopback, launch))
            };
            let (loopback, launch) = tokio::select! {
                biased;
                () = &mut cancel => return Err(CommandError::cancelled()),
                prepared = prepare => prepared?,
            };
            self.proton.store(launch.proton, Ordering::SeqCst);
            let serve = ServeParams {
                command: launch.command,
                executable,
                session_id: self.params.session_id.clone(),
                endpoint: loopback.address(),
                connect_timeout: CONNECT_TIMEOUT,
                retry_delay: RETRY_DELAY,
                end_grace: if launch.proton { PROTON_END_GRACE } else { PIPE_FAILURE_GRACE },
                own_group: launch.proton,
            };
            let deadline = tokio::time::Instant::now() + CONNECT_TIMEOUT;
            let connect = move || {
                let loopback = loopback.clone();
                async move { loopback.accept(deadline).await }
            };
            serve_core(serve, &self.registry, emit, connect, cancel).await
        }

        fn emitter(self: &Arc<Self>, ready: ReadySender) -> Emit {
            let host = self.clone();
            Arc::new(move |event| match event {
                ServeEvent::Connected { pid } => {
                    if let Some(session) = host.registry.get(&host.params.session_id) {
                        session.fail_oldest_on_empty_request_id();
                        *host.session.lock().unwrap() = Some(session);
                    }
                    host.pid.store(pid, Ordering::SeqCst);
                    if let Some(tx) = ready.lock().unwrap().take() {
                        let _ = tx.send(Ok(()));
                    }
                }
                ServeEvent::Decision(json) => (host.params.on_decision)(json),
            })
        }
    }

    impl HostSession for RealHost {
        fn start(&self) -> BoxFut<Result<(), CommandError>> {
            let host = self.0.clone();
            let (ready_tx, ready_rx) = tokio::sync::oneshot::channel::<Result<(), CommandError>>();
            let ready: ReadySender = Arc::new(Mutex::new(Some(ready_tx)));
            let emit = host.emitter(ready.clone());
            let mut cancel_rx = host.cancel.subscribe();
            tokio::spawn(async move {
                let cancel: BoxFut<()> = Box::pin(async move {
                    let _ = cancel_rx.wait_for(|cancelled| *cancelled).await;
                });
                let outcome = host.serve(emit, cancel).await;
                host.ended.send_replace(true);
                // Before it connected: the failure of the start. After: the session already reported its own end.
                if let Some(tx) = ready.lock().unwrap().take() {
                    let error = match outcome {
                        Err(error)
                            if error.code == crate::error::CANCELLED
                                && host.disposed.load(Ordering::SeqCst) =>
                        {
                            disposed_error()
                        }
                        Err(error) => error,
                        Ok(_) => CommandError::new(
                            "Disconnected",
                            "WH3AssetHost session ended before it connected.",
                        ),
                    };
                    let _ = tx.send(Err(error));
                }
            });
            Box::pin(async move { ready_rx.await.unwrap_or_else(|_| Err(disposed_error())) })
        }

        fn request(
            &self,
            command: &str,
            fields_json: &str,
            timeout: Duration,
        ) -> BoxFut<Result<String, CommandError>> {
            let Some(session) = self
                .0
                .current_session()
                .filter(|_| !self.0.disposed.load(Ordering::SeqCst))
            else {
                return Box::pin(async { Err(crate::asset_host_serve::not_connected()) });
            };
            let (command, mut fields) = (command.to_string(), fields_json.to_string());
            let proton = self.0.proton.load(Ordering::SeqCst);
            Box::pin(async move {
                if proton {
                    // `initialize` may write the translated vanilla index.
                    let name = command.clone();
                    fields = tokio::task::spawn_blocking(move || {
                        crate::asset_host_proton::serve_request_fields(&name, &fields)
                    })
                    .await
                    .map_err(|error| CommandError::internal(error.to_string()))?
                    .map_err(CommandError::internal)?;
                }
                let reply = session.request(&command, &fields, timeout).await?;
                Ok(if proton { crate::asset_host_proton::serve_response(reply) } else { reply })
            })
        }

        fn decide(&self, decision_request_id: &str, action: &str) {
            if let Some(session) = self.0.current_session() {
                let _ = session.decide(decision_request_id, action);
            }
        }

        fn dispose(&self) {
            self.0.disposed.store(true, Ordering::SeqCst);
            if let Some(session) = self.0.current_session() {
                session.dispose();
            }
            self.0.cancel.send_replace(true);
        }

        fn is_connected(&self) -> bool {
            !self.0.disposed.load(Ordering::SeqCst)
                && self
                    .0
                    .current_session()
                    .is_some_and(|session| session.is_connected())
        }

        fn pid(&self) -> Option<u32> {
            Some(self.0.pid.load(Ordering::SeqCst)).filter(|pid| *pid != 0)
        }

        fn closed(&self) -> BoxFut<()> {
            let mut ended = self.0.ended.subscribe();
            let session = self.0.current_session();
            Box::pin(async move {
                match session {
                    Some(session) => {
                        let _ = session.closed().await;
                    }
                    None => {
                        let _ = ended.wait_for(|ended| *ended).await;
                    }
                }
            })
        }
    }
}
