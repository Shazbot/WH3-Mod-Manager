//! The host launcher seam. The manager talks to the host only through [`HostLauncher`] and [`HostSession`]:
//! the real launcher spawns `WH3AssetHost.exe serve`, connects its named pipe and runs the S15 session core
//! (`serve_core`); the test launcher (`tests/fake.rs`) is a scripted fake host over `tokio::io::duplex` that speaks the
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
//! | pipe connect failure | `Unable to connect to WH3AssetHost pipe '<path>'. <os error>` |
//! | serve command ended before connecting | `WH3AssetHost session ended before it connected.` |
//! | framing and protocol failures | the session core's text (`MalformedResponse`, `MalformedHello`, `MissingCapabilities`, ...) |
//! | a `success:false` response | the host's `error.message`, or `WH3AssetHost request failed.` ([`remote_error_message`]) |
//! | non-Windows platforms | `WH3AssetHost serve mode requires Windows.` (`UNSUPPORTED_PLATFORM`; the TS client would fail at spawn) |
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
    /// The Electron main process id (`--parent-pid`): the host exits with it.
    pub(crate) parent_pid: u32,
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
    #[cfg_attr(not(windows), expect(dead_code, reason = "the serve sessions are Windows only"))]
    registry: Arc<AssetHostSessions>,
}

impl HostLauncher for RealLauncher {
    fn launch(&self, params: LaunchParams) -> Result<Arc<dyn HostSession>, CommandError> {
        Ok(Arc::new(real::RealHost::new(params, self.registry.clone())))
    }
}

mod real {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::{Arc, Mutex};

    use tokio::sync::watch;

    use super::*;
    use crate::asset_host_serve::Session;

    pub(super) struct RealShared {
        #[cfg_attr(not(windows), expect(dead_code, reason = "the serve sessions are Windows only"))]
        params: LaunchParams,
        #[cfg_attr(not(windows), expect(dead_code, reason = "the serve sessions are Windows only"))]
        registry: Arc<AssetHostSessions>,
        session: Mutex<Option<Session>>,
        pid: AtomicU32,
        disposed: AtomicBool,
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
                cancel: watch::channel(false).0,
                ended: watch::channel(false).0,
            }
        }

        fn current_session(&self) -> Option<Session> {
            self.session.lock().unwrap().clone()
        }
    }

    impl HostSession for RealHost {
        #[cfg(not(windows))]
        fn start(&self) -> BoxFut<Result<(), CommandError>> {
            let _ = (
                &self.0.params,
                &self.0.registry,
                &self.0.pid,
                &self.0.cancel,
            );
            self.0.ended.send_replace(true);
            Box::pin(async {
                Err(CommandError::new(
                    "UNSUPPORTED_PLATFORM",
                    "WH3AssetHost serve mode requires Windows.",
                ))
            })
        }

        #[cfg(windows)]
        fn start(&self) -> BoxFut<Result<(), CommandError>> {
            use crate::asset_host_serve_run::{
                open_pipe, pipe_path, serve_command, serve_core, ServeEvent, ServeParams,
            };

            const CONNECT_TIMEOUT: Duration = Duration::from_millis(5000);
            const RETRY_DELAY: Duration = Duration::from_millis(50);
            let host = self.0.clone();
            let (ready_tx, ready_rx) = tokio::sync::oneshot::channel::<Result<(), CommandError>>();
            let ready = Arc::new(Mutex::new(Some(ready_tx)));
            let pipe_name = format!(
                "wh3mm-asset-host-{}-{}-{:x}",
                host.params.parent_pid,
                host.params.session_id,
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_nanos())
            );
            let path = pipe_path(&pipe_name);
            let serve = ServeParams {
                command: serve_command(&host.params.executable, &pipe_name, host.params.parent_pid),
                executable: host.params.executable.clone(),
                session_id: host.params.session_id.clone(),
                pipe_path: path.clone(),
                connect_timeout: CONNECT_TIMEOUT,
                retry_delay: RETRY_DELAY,
            };
            let emit_host = host.clone();
            let emit_ready = ready.clone();
            let emit: Arc<dyn Fn(ServeEvent) + Send + Sync> = Arc::new(move |event| match event {
                ServeEvent::Connected { pid } => {
                    if let Some(session) = emit_host.registry.get(&emit_host.params.session_id) {
                        session.fail_oldest_on_empty_request_id();
                        *emit_host.session.lock().unwrap() = Some(session);
                    }
                    emit_host.pid.store(pid, Ordering::SeqCst);
                    if let Some(tx) = emit_ready.lock().unwrap().take() {
                        let _ = tx.send(Ok(()));
                    }
                }
                ServeEvent::Decision(json) => (emit_host.params.on_decision)(json),
            });
            let mut cancel_rx = host.cancel.subscribe();
            tokio::spawn(async move {
                let cancel = async move {
                    let _ = cancel_rx.wait_for(|cancelled| *cancelled).await;
                };
                let outcome =
                    serve_core(serve, &host.registry, emit, || open_pipe(&path), cancel).await;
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
            let (command, fields) = (command.to_string(), fields_json.to_string());
            Box::pin(async move { session.request(&command, &fields, timeout).await })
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
