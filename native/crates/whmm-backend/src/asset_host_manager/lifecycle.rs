//! Port of `startHost`, `disposeRunningHost`, `disposeOperationHost`, `assertHostLifecycleActive`, the start and stop
//! handlers and `stopHostForAppExit` (audit part 2).
//!
//! Every command runs a synchronous entry section under the ordinal gate (see `gate.rs`) and drops its ticket before its
//! first await on anything else:
//! - `start`: activate and bump the generation if inactive, then `start_entry` (reuse, join, or create the client and
//!   begin its start). Creating the client and the synchronous first part of `HostSession::start` belong to the entry
//!   section, as `createWh3AssetHostClient` and `client.start()` do in TypeScript.
//! - `stop`: deactivate, bump, clear starting, dispose. No await at all.
//! - `app_exit`: shutdown, deactivate, bump, clear starting, clear the preview registry, dispose. No await at all.
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, OnceLock, Weak};

#[cfg(test)]
use tokio::sync::oneshot;
use tokio::sync::watch;

use super::commands::AssetHostManagerResult;
use super::events::{AssetHostPid, AssetHostReset};
#[cfg(test)]
use super::events::AssetHostVanillaCacheRequest;
use super::launcher::{
    remote_error_message, response_succeeded, BoxFut, HostSession, LaunchParams,
};
use super::{AssetHostManager, HostClient, Inner, StartOutcome, Starting, State};
use crate::error::CommandError;

pub(crate) const INACTIVE_MESSAGE: &str =
    "WH3AssetHost is no longer needed because its viewer tab is inactive.";
pub(crate) const SHUTTING_DOWN_MESSAGE: &str = "WH3AssetHost is shutting down.";

/// What the adapter passes at start.
#[derive(Clone)]
pub(crate) struct StartInputs {
    /// The resolved executable, or the text of the resolve error.
    pub(crate) executable: Result<PathBuf, String>,
    pub(crate) parent_pid: u32,
    /// The app data folder: where Linux keeps the host copy and its connect file.
    pub(crate) app_data: Option<PathBuf>,
}

/// `assertHostLifecycleActive`.
pub(crate) fn assert_active(state: &State, generation: u32) -> Result<(), String> {
    if !state.active || generation != state.generation {
        return Err(INACTIVE_MESSAGE.to_string());
    }
    Ok(())
}

enum Entry {
    Ready(StartOutcome),
    /// Waits for another start; `same` is `startingHostGeneration === generation`.
    Join {
        rx: watch::Receiver<Option<StartOutcome>>,
        same: bool,
    },
    Created {
        rx: watch::Receiver<Option<StartOutcome>>,
    },
}

async fn wait_outcome(mut rx: watch::Receiver<Option<StartOutcome>>) -> StartOutcome {
    match rx.wait_for(|outcome| outcome.is_some()).await {
        Ok(outcome) => outcome
            .clone()
            .unwrap_or_else(|| Err("WH3AssetHost start was aborted.".to_string())),
        Err(_) => Err("WH3AssetHost start was aborted.".to_string()),
    }
}

impl Inner {
    /// `disposeRunningHost` (the caller holds the state lock): cancel the pending decisions of the hosts being disposed,
    /// dispose the running and the starting client, and reset if either existed.
    pub(crate) fn dispose_running_locked(&self, state: &mut State) {
        let had_host = state.running.is_some() || state.starting_client.is_some();
        let sessions: Vec<String> = state
            .running
            .iter()
            .chain(state.starting_client.iter())
            .map(|client| client.session_id.clone())
            .collect();
        self.cancel_session_decisions(&sessions.iter().map(String::as_str).collect::<Vec<_>>());
        if let Some(running) = state.running.take() {
            self.dispose_client(&running);
        }
        if let Some(starting) = state.starting_client.take() {
            self.dispose_client(&starting);
        }
        if had_host {
            self.emit(&AssetHostReset {});
        }
    }

    /// `client.dispose()` plus the pid-gone event. Always disposes the session (the TypeScript code disposes twice in
    /// some paths and the scenario table counts it).
    pub(crate) fn dispose_client(&self, client: &Arc<HostClient>) {
        client.disposed.store(true, Ordering::SeqCst);
        client.disposed_tx.send_replace(true);
        client.session.dispose();
        self.announce_gone(client);
    }

    fn announce_gone(&self, client: &HostClient) {
        if client.pid_announced.swap(false, Ordering::SeqCst) {
            self.emit(&AssetHostPid { pid: None });
        }
    }

    /// `disposeOperationHost`: dispose only the host an operation used.
    pub(crate) fn dispose_operation_host(&self, client: &Arc<HostClient>) {
        let mut state = self.state();
        if state
            .running
            .as_ref()
            .is_some_and(|running| Arc::ptr_eq(running, client))
        {
            self.dispose_running_locked(&mut state);
            return;
        }
        self.dispose_client(client);
        self.emit(&AssetHostReset {});
    }

    /// The synchronous part of `startHost(generation)`.
    fn start_entry(self: &Arc<Self>, generation: u32, inputs: &StartInputs) -> Entry {
        let mut state = self.state();
        if state.shutdown {
            return Entry::Ready(Err(SHUTTING_DOWN_MESSAGE.to_string()));
        }
        if let Err(message) = assert_active(&state, generation) {
            return Entry::Ready(Err(message));
        }
        if let Some(running) = &state.running {
            if running.session.is_connected() {
                return Entry::Ready(Ok(running.clone()));
            }
        }
        if let Some(starting) = &state.starting {
            return Entry::Join {
                rx: starting.rx.clone(),
                same: starting.generation == generation,
            };
        }

        self.dispose_running_locked(&mut state);
        let start_id = self.next_id();
        let (tx, rx) = watch::channel(None);
        // The executable error, or a launch failure, is raised inside the attempt but before the client's `try`: no
        // dispose, no reset, no decision cancel beyond what `dispose_running_locked` just did.
        let launched = match &inputs.executable {
            Err(message) => Err(message.clone()),
            Ok(executable) => {
                let session_id = format!("host-{start_id}");
                let slot: Arc<OnceLock<Weak<dyn HostSession>>> = Arc::new(OnceLock::new());
                let callback_slot = slot.clone();
                let weak = self.weak();
                let callback_session = session_id.clone();
                let on_decision: Arc<dyn Fn(String) + Send + Sync> = Arc::new(move |payload| {
                    let (Some(inner), Some(session)) =
                        (weak.upgrade(), callback_slot.get().cloned())
                    else {
                        return;
                    };
                    inner.on_host_decision(&callback_session, session, &payload);
                });
                let launcher = self
                    .launcher
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .clone();
                launcher
                    .launch(LaunchParams {
                        executable: executable.clone(),
                        parent_pid: inputs.parent_pid,
                        app_data: inputs.app_data.clone(),
                        session_id: session_id.clone(),
                        on_decision,
                    })
                    .map(|session| {
                        let _ = slot.set(Arc::downgrade(&session));
                        (session_id, session)
                    })
                    .map_err(|error| error.message)
            }
        };
        state.starting = Some(Starting {
            id: start_id,
            generation,
            rx: rx.clone(),
        });
        match launched {
            Err(message) => {
                let inner = self.clone();
                tokio::spawn(async move { inner.finish_start(None, start_id, tx, Err(message)) });
            }
            Ok((session_id, session)) => {
                let (disposed_tx, _) = watch::channel(false);
                let client = Arc::new(HostClient {
                    session_id,
                    session,
                    disposed: Default::default(),
                    disposed_tx,
                    pid_announced: Default::default(),
                    capabilities: Mutex::new(Default::default()),
                    init_state_key: Mutex::new(None),
                });
                state.starting_client = Some(client.clone());
                let start = client.session.start();
                let inner = self.clone();
                tokio::spawn(async move {
                    let result = inner.start_sequence(&client, start, generation).await;
                    let outcome = match result {
                        Ok(()) => Ok(client.clone()),
                        Err(message) => {
                            inner.fail_start(&client, generation);
                            Err(message)
                        }
                    };
                    inner.finish_start(Some(&client), start_id, tx, outcome);
                });
            }
        }
        Entry::Created { rx }
    }

    /// After the start settled: `startingHostClient = null` and the `finally` of `startHost`, then wake the waiters.
    fn finish_start(
        &self,
        client: Option<&Arc<HostClient>>,
        start_id: u64,
        tx: watch::Sender<Option<StartOutcome>>,
        outcome: StartOutcome,
    ) {
        {
            let mut state = self.state();
            if let (Some(client), Some(current)) = (client, &state.starting_client) {
                if Arc::ptr_eq(client, current) {
                    state.starting_client = None;
                }
            }
            if state
                .starting
                .as_ref()
                .is_some_and(|starting| starting.id == start_id)
            {
                state.starting = None;
            }
        }
        tx.send_replace(Some(outcome));
    }

    /// start -> hello -> vanilla cache relay -> publish.
    async fn start_sequence(
        self: &Arc<Self>,
        client: &Arc<HostClient>,
        start: BoxFut<Result<(), CommandError>>,
        generation: u32,
    ) -> Result<(), String> {
        start.await.map_err(|error| error.message)?;
        if let Some(pid) = client.session.pid() {
            client.pid_announced.store(true, Ordering::SeqCst);
            self.emit(&AssetHostPid { pid: Some(pid) });
            let (inner, watched) = (self.clone(), client.clone());
            tokio::spawn(async move {
                watched.session.closed().await;
                inner.announce_gone(&watched);
            });
        }
        let hello = client
            .session
            .request("hello", "{}", self.config.request_timeout)
            .await
            .map_err(|error| error.message)?;
        if !response_succeeded(&hello) {
            return Err(remote_error_message(&hello));
        }
        if let Some(capabilities) = serde_json::from_str::<serde_json::Value>(&hello)
            .ok()
            .and_then(|value| {
                value
                    .get("result")?
                    .get("capabilities")?
                    .as_array()
                    .cloned()
            })
        {
            *client
                .capabilities
                .lock()
                .unwrap_or_else(|p| p.into_inner()) = capabilities
                .iter()
                .filter_map(|capability| capability.as_str().map(str::to_string))
                .collect();
        }
        // Start the process before warming the manager-owned cache, as TypeScript does.
        self.ensure_vanilla_cache(client).await?;
        let mut state = self.state();
        if state.shutdown {
            return Err(SHUTTING_DOWN_MESSAGE.to_string());
        }
        assert_active(&state, generation)?;
        state.running = Some(client.clone());
        state.starting_client = None;
        Ok(())
    }

    /// Runs the vanilla cache warmup and waits for it: no timeout. A dispose of this client ends the wait without an
    /// error (the checks that follow report the stale start, as TypeScript does); the warmup itself runs on.
    async fn ensure_vanilla_cache(&self, client: &Arc<HostClient>) -> Result<(), String> {
        let mut disposed = client.disposed_tx.subscribe();
        let warmup = match self.warmup.get() {
            Some(warmup) => tokio::spawn(warmup()),
            #[cfg(test)]
            None => return self.relayed_vanilla_cache(client).await,
            #[cfg(not(test))]
            None => return Err("The vanilla cache warmup is not configured.".to_string()),
        };
        tokio::select! {
            outcome = warmup => outcome.unwrap_or_else(|error| Err(error.to_string())),
            _ = disposed.wait_for(|disposed| *disposed) => Ok(()),
        }
    }

    #[cfg(test)]
    async fn relayed_vanilla_cache(&self, client: &Arc<HostClient>) -> Result<(), String> {
        let request_id = format!("vanilla-cache-{}", self.next_id());
        let (tx, rx) = oneshot::channel();
        self.vanilla_waits
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(request_id.clone(), tx);
        self.emit(&AssetHostVanillaCacheRequest {
            request_id: request_id.clone(),
        });
        let mut disposed = client.disposed_tx.subscribe();
        let outcome = tokio::select! {
            answer = rx => answer.unwrap_or(Ok(())),
            _ = disposed.wait_for(|disposed| *disposed) => Ok(()),
        };
        self.vanilla_waits
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&request_id);
        outcome
    }

    /// The catch of the start IIFE. A start that a newer start *superseded* (active again with another generation)
    /// cancels only its own decisions and sends no reset (bug fix 2): the stop that made it stale sent one already.
    /// Every other failure: cancel, dispose, reset.
    fn fail_start(&self, client: &Arc<HostClient>, generation: u32) {
        let superseded = {
            let state = self.state();
            state.active && state.generation != generation
        };
        self.cancel_session_decisions(&[client.session_id.as_str()]);
        if superseded {
            if !client.disposed.load(Ordering::SeqCst) {
                self.dispose_client(client);
            }
            return;
        }
        self.dispose_client(client);
        self.emit(&AssetHostReset {});
    }

    /// `startHost(generation)` as the exports call it: the whole function, with the executable the last
    /// `asset_host_manager_start` resolved.
    pub(crate) async fn start_host(self: &Arc<Self>, generation: u32) -> StartOutcome {
        let inputs = self
            .start_inputs
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let Some(inputs) = inputs else {
            return Err(INACTIVE_MESSAGE.to_string());
        };
        let entry = self.start_entry(generation, &inputs);
        self.finish_entry(entry, generation, &inputs).await
    }

    /// `startHost` after the entry section: waits for the shared start, retrying when it belongs to another generation.
    async fn finish_entry(
        self: &Arc<Self>,
        mut entry: Entry,
        generation: u32,
        inputs: &StartInputs,
    ) -> StartOutcome {
        loop {
            match entry {
                Entry::Ready(outcome) => return outcome,
                Entry::Created { rx } | Entry::Join { rx, same: true } => {
                    return wait_outcome(rx).await
                }
                Entry::Join { rx, same: false } => {
                    let _ = wait_outcome(rx).await;
                    entry = self.start_entry(generation, inputs);
                }
            }
        }
    }
}

impl AssetHostManager {
    /// `startWh3AssetHost`.
    pub(crate) async fn start(&self, ordinal: u32, inputs: StartInputs) -> AssetHostManagerResult {
        let inner = &self.inner;
        let ticket = inner.gate.enter(ordinal).await;
        let generation = {
            let mut state = inner.state();
            if !state.active {
                state.active = true;
                state.generation += 1;
            }
            state.generation
        };
        *inner.start_inputs.lock().unwrap_or_else(|p| p.into_inner()) = Some(inputs.clone());
        let entry = inner.start_entry(generation, &inputs);
        drop(ticket);
        match inner.finish_entry(entry, generation, &inputs).await {
            Ok(_) => AssetHostManagerResult::ok(),
            Err(message) => {
                let mut state = inner.state();
                if generation == state.generation && state.active {
                    inner.dispose_running_locked(&mut state);
                }
                AssetHostManagerResult::failed(message)
            }
        }
    }

    /// `stopWh3AssetHost`.
    pub(crate) async fn stop(&self, ordinal: u32) -> AssetHostManagerResult {
        let inner = &self.inner;
        let _ticket = inner.gate.enter(ordinal).await;
        let mut state = inner.state();
        state.active = false;
        state.generation += 1;
        state.starting = None;
        inner.dispose_running_locked(&mut state);
        AssetHostManagerResult::ok()
    }

    /// Ends the running or starting host but, unlike `stop`, stays active: the next preview starts a new one. Under
    /// Proton the game cannot start while the host still runs in its prefix.
    pub(crate) async fn suspend(&self) {
        let ordinal = self.next_ordinal();
        let inner = &self.inner;
        let _ticket = inner.gate.enter(ordinal).await;
        let mut state = inner.state();
        state.generation += 1;
        state.starting = None;
        inner.dispose_running_locked(&mut state);
    }

    /// `stopHostForAppExit`: idempotent.
    pub(crate) async fn app_exit(&self, ordinal: u32) -> AssetHostManagerResult {
        let inner = &self.inner;
        let _ticket = inner.gate.enter(ordinal).await;
        let mut state = inner.state();
        state.shutdown = true;
        state.active = false;
        state.generation += 1;
        state.starting = None;
        inner.revoke_all_previews();
        inner.dispose_running_locked(&mut state);
        AssetHostManagerResult::ok()
    }

    /// The answer to the test relay; `false` when nothing is waiting for it.
    #[cfg(test)]
    pub(crate) fn respond_vanilla_cache(&self, request_id: &str, error: Option<String>) -> bool {
        let waiter = self
            .inner
            .vanilla_waits
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(request_id);
        match waiter {
            Some(tx) => {
                let _ = tx.send(error.map_or(Ok(()), Err));
                true
            }
            None => false,
        }
    }
}
