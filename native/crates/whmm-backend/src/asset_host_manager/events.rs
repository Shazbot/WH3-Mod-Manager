//! Events of the asset-host manager. The Electron adapter forwards each to the renderer (`wh3AssetHostReset`,
//! `wh3AssetHostDecisionRequest`, `wh3AssetHostDecisionCancelled`) or keeps it main-side (pid, vanilla cache request).
use serde::{Deserialize, Serialize};

use crate::events::BackendEvent;

/// `wh3AssetHostReset`: the host was disposed (or a start failed); the renderer drops its host state.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AssetHostReset {}
impl BackendEvent for AssetHostReset {
    const NAME: &'static str = "asset_host_reset";
}

/// The host process id when a host process started, `null` when that host is gone. The adapter's synchronous exit hook
/// kills the last announced pid (`process.once("exit")` cannot await the async `asset_host_manager_app_exit`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AssetHostPid {
    pub pid: Option<u32>,
}
impl BackendEvent for AssetHostPid {
    const NAME: &'static str = "asset_host_pid";
}

/// The `Wh3AssetHostDecisionRequest` the renderer receives (`parseDecisionRequest`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AssetHostDecisionPayload {
    pub protocol_version: u32,
    pub request_id: String,
    /// Always `decisionRequest`.
    pub command: String,
    /// Always `missingSkeleton`.
    pub decision_type: String,
    pub skeleton_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// A host decision request for the user. Answer it with `asset_host_decision_respond`. The adapter's rule: when no window
/// exists or sending throws, it answers `cancelExport` at once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AssetHostDecisionRequest {
    pub request_id: String,
    pub decision: AssetHostDecisionPayload,
}
impl BackendEvent for AssetHostDecisionRequest {
    const NAME: &'static str = "asset_host_decision_request";
}

/// A pending decision was settled by anything but a successful respond (the 110 s timeout, reset, stop, app exit, a
/// stale start or the end of its session): the renderer closes the modal for this id without answering.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AssetHostDecisionCancelled {
    pub request_id: String,
}
impl BackendEvent for AssetHostDecisionCancelled {
    const NAME: &'static str = "asset_host_decision_cancelled";
}

/// After hello the manager asks the adapter to run `ensureWh3AssetHostVanillaCache`; the adapter answers with
/// `asset_host_vanilla_cache_respond`. There is no timeout; dispose or stop of the start cancels the wait.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AssetHostVanillaCacheRequest {
    pub request_id: String,
}
impl BackendEvent for AssetHostVanillaCacheRequest {
    const NAME: &'static str = "asset_host_vanilla_cache_request";
}

/// A painter export needs the Electron save dialog but remains in the Rust FIFO slot while the user decides.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AssetHostPainterSavePathRequest {
    pub request_id: String,
    pub default_path: String,
}
impl BackendEvent for AssetHostPainterSavePathRequest {
    const NAME: &'static str = "asset_host_painter_save_path_request";
}
