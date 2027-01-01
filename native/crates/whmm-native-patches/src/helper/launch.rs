//! `launchNativePatchHelper` and `launchNativePatchPlan` of `launch.ts`: the state machine that waits for the helper to
//! activate, releases the held game and cancels on failure; and the retry loop that drops failed optional packages.
use std::path::Path;
use std::sync::Arc;

use whmm_core::json::Json;

use super::files::{write_launch_files, WriteFilesInput};
use super::host::{HelperProcess, LaunchHost, SpawnRequest};
use super::invocation::{resolve_launch_invocation, InvocationInput};
use super::status::{read_status, write_decision, write_signal, Decision, HelperStatus};
use super::{Invocation, LaunchFiles, Launcher, Platform, Timings};
use crate::failure::{skip_failed_native_patches, NativePatchIdentity, NativePatchPackageError, PatchSource, SkippedNotice};
use crate::jsx::{get, text};
use crate::payloads::PreparedPackage;
use crate::plan::NativePatchLaunchPlan;

/// A failed attempt: why, and whether the helper is known to be stopped (`cancellationAcknowledged`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelperFailure {
    pub message: String,
    pub cancellation_acknowledged: bool,
    pub failed_package_ids: Option<Vec<String>>,
    /// The helper's own message for each of several failed packages, as (id, message).
    pub failed_package_messages: Vec<(String, String)>,
    pub retryable: Option<bool>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum LaunchResult {
    /// The game was released; `status` is the `released` status as the helper wrote it.
    Started { status: Json },
    Failed(HelperFailure),
}

fn failed(message: impl Into<String>, cancellation_acknowledged: bool) -> LaunchResult {
    LaunchResult::Failed(HelperFailure { message: message.into(), cancellation_acknowledged, failed_package_ids: None, failed_package_messages: Vec::new(), retryable: None })
}

/// The message of a launch the caller gave up.
pub const CANCELED_MESSAGE: &str = "The native patch launch was canceled.";

/// Why the activation or release steps stopped.
enum Abort {
    /// An error the TS code throws.
    Error(String),
    /// D-NP-LINUX-EXIT: the launcher is gone and no status of this run ever appeared.
    LauncherExited(String),
}

struct Run<'a> {
    host: &'a dyn LaunchHost,
    files: &'a LaunchFiles,
    run_id: &'a str,
    windows: bool,
    timings: &'a Timings,
    process: Box<dyn HelperProcess>,
    child_exit: Option<String>,
    current: Option<HelperStatus>,
    /// Any status of this run was read at some point (`protocol === 1` and the run id match).
    saw_status: bool,
}

impl Run<'_> {
    fn read(&mut self) {
        self.current = read_status(&self.files.status_path, self.run_id);
        if self.current.is_some() {
            self.saw_status = true;
        }
    }

    fn state(&self) -> Option<&str> {
        self.current.as_ref().and_then(HelperStatus::state)
    }

    fn exit(&mut self) -> Option<String> {
        if self.child_exit.is_none() {
            self.child_exit = self.process.exit_text();
        }
        self.child_exit.clone()
    }

    fn failure_message(&self, fallback: &str) -> String {
        self.current.as_ref().and_then(HelperStatus::message).unwrap_or(fallback).to_string()
    }

    fn launcher_exit_error(text: &str) -> Abort {
        Abort::LauncherExited(format!("Native patch helper exited before reporting any state ({text})."))
    }

    fn activate(&mut self) -> Result<(), Abort> {
        let start = self.host.now_ms();
        let mut exit_seen_at: Option<u64> = None;
        while self.host.now_ms().saturating_sub(start) < self.timings.activation_timeout_ms {
            if self.host.cancelled() {
                return Err(Abort::Error(CANCELED_MESSAGE.into()));
            }
            self.read();
            match self.state() {
                Some("failed") => return Err(Abort::Error(self.failure_message("Native patch helper failed before activation."))),
                Some("activated") => break,
                _ => {}
            }
            if let Some(exit) = self.exit() {
                if self.windows {
                    return Err(Abort::Error(exit));
                }
                if !self.saw_status {
                    let now = self.host.now_ms();
                    let seen = *exit_seen_at.get_or_insert(now);
                    if now.saturating_sub(seen) >= self.timings.linux_exit_grace_ms {
                        return Err(Self::launcher_exit_error(&exit));
                    }
                }
            }
            self.host.sleep_ms(self.timings.poll_ms);
        }
        if self.state() != Some("activated") {
            if !self.windows && !self.saw_status {
                if let Some(exit) = self.exit() {
                    return Err(Self::launcher_exit_error(&exit));
                }
            }
            return Err(Abort::Error("Native patch helper timed out before activation completed.".into()));
        }
        Ok(())
    }

    fn release(&mut self) -> Result<Json, Abort> {
        write_signal(&self.files.release_path, self.run_id).map_err(Abort::Error)?;
        let start = self.host.now_ms();
        while self.host.now_ms().saturating_sub(start) < self.timings.release_window_ms {
            if self.host.cancelled() {
                return Err(Abort::Error(CANCELED_MESSAGE.into()));
            }
            self.read();
            if self.state() == Some("release_ready") && write_decision(&self.files.decision_path, self.run_id, Decision::Release).map_err(Abort::Error)? != Some(Decision::Release) {
                return Err(Abort::Error("Native patch helper did not accept the release decision.".into()));
            }
            match self.state() {
                Some("released") => {
                    self.process.detach();
                    return Ok(self.current.as_ref().map(|status| status.raw.clone()).unwrap_or(Json::Null));
                }
                Some("failed") => return Err(Abort::Error(self.failure_message("Native patch helper failed while releasing the game."))),
                _ => {}
            }
            if self.windows {
                if let Some(exit) = self.exit() {
                    return Err(Abort::Error(exit));
                }
            }
            self.host.sleep_ms(self.timings.poll_ms);
        }
        Err(Abort::Error("Native patch helper did not acknowledge game release.".into()))
    }

    fn started(&mut self) -> LaunchResult {
        self.process.detach();
        LaunchResult::Started { status: self.current.as_ref().map(|status| status.raw.clone()).unwrap_or(Json::Null) }
    }

    /// The `catch` of `launchNativePatchHelper`: decide, cancel and wait for the helper to acknowledge. An `Err` is an
    /// fs failure writing the decision, which the TS code lets escape.
    fn recover(&mut self, abort: Abort) -> Result<LaunchResult, String> {
        if self.state() == Some("released") {
            return Ok(self.started());
        }
        let (message, launcher_exited) = match abort {
            Abort::Error(message) => (message, false),
            Abort::LauncherExited(message) => (message, true),
        };
        let decision = write_decision(&self.files.decision_path, self.run_id, Decision::Cancel)?;
        if decision == Some(Decision::Release) {
            let deadline = self.host.now_ms() + self.timings.cancel_ack_ms;
            while self.host.now_ms() < deadline {
                self.read();
                if self.state() == Some("released") {
                    return Ok(self.started());
                }
                self.host.sleep_ms(self.timings.poll_ms);
            }
            return Ok(failed("The game release decision was already committed, but the helper did not acknowledge it.", false));
        }
        // A helper that has already exited cannot acknowledge a cancellation signal.
        let _ = write_signal(&self.files.cancel_path, self.run_id);
        if launcher_exited {
            return Ok(failed(message, true));
        }
        let start = self.host.now_ms();
        while self.host.now_ms().saturating_sub(start) < self.timings.cancel_ack_ms {
            self.read();
            if matches!(self.state(), Some("failed" | "released")) {
                break;
            }
            if self.windows && self.exit().is_some() {
                break;
            }
            self.host.sleep_ms(self.timings.poll_ms);
        }
        if self.state() == Some("released") {
            // D-NP-CANCEL-RELEASED: the release landed before the cancellation could: the game was started.
            return Ok(self.started());
        }
        let status_failed = self.state() == Some("failed");
        let current = self.current.clone();
        let acknowledged = if status_failed { current.as_ref().is_none_or(HelperStatus::termination_confirmed) } else { self.windows && self.exit().is_some() };
        let message = if status_failed { current.as_ref().and_then(HelperStatus::message).map(str::to_string).unwrap_or(message) } else { message };
        Ok(LaunchResult::Failed(HelperFailure {
            message,
            cancellation_acknowledged: acknowledged,
            failed_package_ids: if status_failed { current.as_ref().and_then(HelperStatus::failed_package_ids) } else { None },
            failed_package_messages: current.as_ref().filter(|_| status_failed).map(HelperStatus::failed_package_messages).unwrap_or_default(),
            retryable: if status_failed { current.as_ref().and_then(HelperStatus::retryable) } else { None },
        }))
    }
}

pub struct HelperLaunch<'a> {
    pub invocation: &'a Invocation,
    pub files: &'a LaunchFiles,
    pub run_id: &'a str,
    pub cwd: &'a str,
}

/// `launchNativePatchHelper`: waits for activation, releases the held game explicitly, and cancels and awaits the helper
/// on failure. Never kills the helper or the game.
pub fn launch_helper(host: &dyn LaunchHost, request: &HelperLaunch, timings: &Timings) -> Result<LaunchResult, String> {
    let spawn = SpawnRequest { command: &request.invocation.command, args: &request.invocation.args, cwd: request.cwd, run_id: request.run_id, files: request.files };
    let process = match host.spawn(&spawn) {
        Ok(process) => process,
        Err(message) => return Ok(failed(message, true)),
    };
    let mut run = Run {
        host,
        files: request.files,
        run_id: request.run_id,
        windows: request.invocation.launcher == Launcher::Windows,
        timings,
        process,
        child_exit: None,
        current: None,
        saw_status: false,
    };
    let outcome = run.activate().and_then(|()| run.release());
    let result = match outcome {
        Ok(status) => Ok(LaunchResult::Started { status }),
        Err(abort) => run.recover(abort),
    };
    if let Some(line) = run.current.as_ref().and_then(HelperStatus::timings_line) {
        host.log_info(&line);
    }
    result
}

/// What `launchNativePatchPlan` takes besides the callbacks.
pub struct LaunchPlanInput<'a> {
    pub plan: &'a NativePatchLaunchPlan,
    pub app_data_path: &'a Path,
    pub platform: &'a Platform,
    pub steam_id: &'a str,
    /// The game's launch arguments as UTF-16 code units.
    pub game_arguments: &'a [Vec<u16>],
    pub game_working_directory: &'a str,
    pub helper_resource_path: &'a Path,
    pub timings: Timings,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchOutcome {
    Started,
    Unpatched,
    Failed { message: String, cancellation_acknowledged: bool, packages: Vec<NativePatchIdentity> },
}

fn first_target_hash(packages: &[Arc<PreparedPackage>]) -> Option<String> {
    packages.iter().find_map(|item| get(&item.manifest, "target").and_then(|target| text(target, "sha256")).filter(|hash| !hash.is_empty()).map(str::to_string))
}

/// `launchNativePatchPlan`: each failed startup is terminated before retrying with a smaller package set.
pub fn launch_plan(host: &dyn LaunchHost, input: &LaunchPlanInput, on_skipped_package: &mut dyn FnMut(SkippedNotice), on_attempt: &mut dyn FnMut(&Invocation)) -> LaunchOutcome {
    let mut packages: Vec<Arc<PreparedPackage>> = input.plan.packages.clone();
    while !packages.is_empty() {
        if host.cancelled() {
            return LaunchOutcome::Failed { message: CANCELED_MESSAGE.into(), cancellation_acknowledged: true, packages: Vec::new() };
        }
        let plan = NativePatchLaunchPlan {
            protocol: input.plan.protocol,
            run_id: host.new_run_id(),
            target_path: input.plan.target_path.clone(),
            target_sha256: first_target_hash(&packages),
            packages: packages.clone(),
        };
        let mut files: Option<LaunchFiles> = None;
        let mut safe_to_cleanup = true;
        let attempt: Result<LaunchResult, String> = (|| {
            let written = write_launch_files(&WriteFilesInput { plan: &plan, app_data_path: input.app_data_path, platform: input.platform, game_arguments: input.game_arguments, game_working_directory: input.game_working_directory })?;
            files = Some(written.clone());
            let invocation = resolve_launch_invocation(host, &InvocationInput { app_data_path: input.app_data_path, helper_resource_path: input.helper_resource_path, plan_files: &written, platform: input.platform, steam_id: input.steam_id })?;
            on_attempt(&invocation);
            safe_to_cleanup = false;
            launch_helper(host, &HelperLaunch { invocation: &invocation, files: &written, run_id: &plan.run_id, cwd: input.game_working_directory }, &input.timings)
        })();
        let failure = match attempt {
            Ok(LaunchResult::Started { .. }) => {
                cleanup(host, files.as_ref());
                return LaunchOutcome::Started;
            }
            Ok(LaunchResult::Failed(failure)) => {
                safe_to_cleanup = failure.cancellation_acknowledged;
                failure
            }
            Err(message) => HelperFailure { message, cancellation_acknowledged: safe_to_cleanup, failed_package_ids: None, failed_package_messages: Vec::new(), retryable: None },
        };
        if safe_to_cleanup {
            cleanup(host, files.as_ref());
        }
        let failed_ids = failure.failed_package_ids.clone().unwrap_or_default();
        let failed_packages: Vec<NativePatchIdentity> = packages.iter().filter(|item| failed_ids.is_empty() || failed_ids.iter().any(|id| id == &package_id_of(item))).map(|item| item.identity()).collect();
        if !failure.cancellation_acknowledged {
            return LaunchOutcome::Failed { message: failure.message, cancellation_acknowledged: false, packages: failed_packages };
        }
        if host.cancelled() {
            return LaunchOutcome::Failed { message: failure.message, cancellation_acknowledged: true, packages: failed_packages };
        }
        if failure.retryable == Some(false) {
            return LaunchOutcome::Failed { message: failure.message, cancellation_acknowledged: true, packages: failed_packages };
        }
        // Several packages can fail at once; each skipped one is reported with its own reason, not all of them.
        let mut notify = |mut notice: SkippedNotice| {
            if let Some((_, message)) = failure.failed_package_messages.iter().find(|(id, _)| *id == notice.identity.package_id) {
                notice.message = message.clone();
            }
            on_skipped_package(notice)
        };
        packages = match skip_failed_native_patches(packages, &failed_ids, &failure.message, &mut notify) {
            Ok(remaining) => remaining,
            Err(NativePatchPackageError { message, packages, .. }) => return LaunchOutcome::Failed { message, cancellation_acknowledged: true, packages },
        };
    }
    LaunchOutcome::Unpatched
}

fn package_id_of(item: &Arc<PreparedPackage>) -> String {
    crate::compose::package_id(item.manifest()).to_string()
}

fn cleanup(host: &dyn LaunchHost, files: Option<&LaunchFiles>) {
    let Some(files) = files else { return };
    host.before_cleanup(&files.run_directory);
    if let Err(error) = std::fs::remove_dir_all(&files.run_directory) {
        eprintln!("Failed to clean native patch launch files: {error}");
    }
}
