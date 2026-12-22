//! The WH3AssetHost and Unit Painter commands of the Tauri shell (main window only, `capabilities/asset-host.json`):
//! what `src/wh3AssetHostIpcNative.ts` does in Electron. The orchestration itself is `whmm_backend::app::asset_host`.
//!
//! **Call order.** Async commands start in no particular order, so the page asks for an ordinal first, with the sync
//! command [`app_asset_host_ordinal`]: sync commands run one by one on the main thread in the order their messages
//! arrive, the requests are tiny and issued in call order, and the manager admits the later calls in ordinal order.
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::ipc::{InvokeBody, Request, Response};
use tauri::{AppHandle, Manager, State, WebviewWindow};
use whmm_backend::Backend;

use crate::asset_frame::{join_response, split_request};
use crate::commands::{member_answer, MemberAnswer};
use crate::dialogs::{self, LastDialogDirectory};

/// The header of the painter export that carries its ordinal (the frame is built before the ordinal is known).
const ORDINAL_HEADER: &str = "x-whmm-ordinal";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum AssetHostOperation {
    Start,
    Stop,
    ExportModel,
    ExportAnimations,
    ExportBatch,
    AnimationCatalog,
    ReleasePreview,
    ReportTiming,
    RespondDecision,
    FactionMaskBindings,
}

impl AssetHostOperation {
    fn command(self) -> &'static str {
        match self {
            Self::Start => "asset_host_manager_start",
            Self::Stop => "asset_host_manager_stop",
            Self::ExportModel => "asset_host_export_model",
            Self::ExportAnimations => "asset_host_export_animations",
            Self::ExportBatch => "asset_host_export_batch",
            Self::AnimationCatalog => "asset_host_animation_catalog",
            Self::ReleasePreview => "asset_host_preview_release",
            Self::ReportTiming => "asset_host_preview_timing_report",
            Self::RespondDecision => "asset_host_decision_respond",
            Self::FactionMaskBindings => "unit_painter_faction_mask_bindings",
        }
    }
}

/// The next call-order number. Sync on purpose (see the module note).
#[tauri::command]
#[specta::specta]
pub fn app_asset_host_ordinal(backend: State<'_, Backend>) -> u32 {
    backend.app().asset_host_ordinal()
}

/// One host or preview call; `args_json` holds the ordinal (when the operation has one) and the renderer's values.
#[tauri::command]
#[specta::specta]
pub async fn app_asset_host_request(
    backend: State<'_, Backend>,
    operation: AssetHostOperation,
    args_json: String,
) -> MemberAnswer {
    let result = backend
        .call(operation.command(), &args_json, None)
        .await
        .map_err(|error| error.message)?;
    if operation != AssetHostOperation::ReportTiming {
        return Ok(member_answer(result));
    }
    let result: Value = serde_json::from_str(&result).map_err(|error| error.to_string())?;
    if let Some(line) = result["logLine"].as_str() {
        log::info!("{line}");
    }
    Ok(member_answer(serde_json::json!({ "success": result["success"] }).to_string()))
}

/// The request frame. Tauri's fallback IPC (`postMessage`, used for good once a request of its own protocol has
/// failed) sends binary bodies as number arrays.
fn frame_bytes(body: &InvokeBody) -> Result<std::borrow::Cow<'_, [u8]>, String> {
    let bad = || "Invalid binary request: the body is not binary".to_owned();
    match body {
        InvokeBody::Raw(bytes) => Ok(bytes.into()),
        InvokeBody::Json(Value::Array(values)) => values
            .iter()
            .map(|value| value.as_u64().and_then(|byte| u8::try_from(byte).ok()).ok_or_else(bad))
            .collect::<Result<Vec<u8>, _>>()
            .map(Into::into),
        InvokeBody::Json(_) => Err(bad()),
    }
}

fn failure(error: &str) -> String {
    serde_json::json!({ "success": false, "error": error }).to_string()
}

/// `exportUnitPainterTextures`: the body is a request frame. A failed save dialog rejects; anything else that goes
/// wrong is a failed export.
#[tauri::command]
#[specta::specta]
pub async fn app_asset_host_painter_export(
    backend: State<'_, Backend>,
    request: Request<'_>,
) -> MemberAnswer {
    let ordinal: u32 = request
        .headers()
        .get(ORDINAL_HEADER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse().ok())
        .ok_or("Invalid binary request: no ordinal")?;
    let body = frame_bytes(request.body())?;
    let (mut args, buffers) = match split_request(&body) {
        Ok(split) => split,
        Err(error) => {
            // The call still has to use up its ordinal, or the next one waits for it.
            let args = serde_json::json!({ "ordinal": ordinal }).to_string();
            let _ = backend.call(AssetHostOperation::ReleasePreview.command(), &args, None).await;
            return Ok(member_answer(failure(&error)));
        }
    };
    args.insert("ordinal".to_owned(), ordinal.into());
    let args = Value::Object(args).to_string();
    match backend.call_with_buffers("asset_host_painter_export", &args, buffers, None).await {
        Ok((result, _)) => Ok(member_answer(result)),
        Err(error) if error.code == "DialogError" => Err(error.message),
        Err(error) => Ok(member_answer(failure(&error.message))),
    }
}

/// `openUnitPainterProject`: asks for the pack when no path was given; the answer is a response frame.
#[tauri::command]
#[specta::specta]
pub async fn app_asset_host_painter_open(
    app: AppHandle,
    window: WebviewWindow,
    backend: State<'_, Backend>,
    last: State<'_, LastDialogDirectory>,
    pack_path: Option<String>,
) -> Result<Response, String> {
    let mut path = pack_path.unwrap_or_default().trim().to_owned();
    if path.is_empty() {
        match dialogs::painter_open_dialog(&app, &window, &last).await {
            Some(picked) => path = picked.to_string_lossy().into_owned(),
            None => return frame(r#"{"success":false,"canceled":true}"#, Vec::new()),
        }
    }
    let path = std::path::absolute(&path)
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or(path);
    let args = serde_json::json!({ "packPath": path }).to_string();
    match backend.call_with_buffers("asset_host_painter_open", &args, Vec::new(), None).await {
        Ok((result, buffers)) => frame(&result, buffers),
        Err(error) if error.message.is_empty() => {
            frame(&failure("Failed to open the unit painter project."), Vec::new())
        }
        Err(error) => frame(&failure(&error.message), Vec::new()),
    }
}

fn frame(result_json: &str, buffers: Vec<Vec<u8>>) -> Result<Response, String> {
    join_response(result_json, buffers).map(Response::new)
}

/// The host process to kill if the app ends before the asynchronous stop has: the exit hook cannot await. A process
/// handle, not the id, so a reused id is never killed. It is kept after the host is reported gone, because that report
/// comes before the process has ended.
#[derive(Default)]
pub struct HostProcess(Mutex<Option<process::Handle>>);

impl HostProcess {
    pub fn started(&self, pid: u32) {
        if let Some(handle) = process::Handle::open(pid) {
            *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(handle);
        }
    }

    pub fn kill(&self) {
        if let Some(handle) = self.0.lock().unwrap_or_else(|e| e.into_inner()).take() {
            handle.terminate();
        }
    }
}

#[cfg(windows)]
mod process {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};

    pub struct Handle(isize);

    impl Handle {
        pub fn open(pid: u32) -> Option<Self> {
            // SAFETY: plain FFI call; a null result means the process is not there.
            let handle = unsafe { OpenProcess(PROCESS_TERMINATE, 0, pid) };
            (!handle.is_null()).then_some(Self(handle as isize))
        }

        /// Fails harmlessly when the process has already ended.
        pub fn terminate(self) {
            // SAFETY: the handle is open until `drop`.
            unsafe { TerminateProcess(self.0 as HANDLE, 1) };
        }
    }

    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY: opened by `open`, closed once.
            unsafe { CloseHandle(self.0 as HANDLE) };
        }
    }
}

/// The host runs on Windows only.
#[cfg(not(windows))]
mod process {
    pub struct Handle;

    impl Handle {
        pub fn open(_pid: u32) -> Option<Self> {
            None
        }

        pub fn terminate(self) {}
    }
}

/// The manager's events that are for the shell, not for a page (its renderer notices reach the main window through
/// `route_event`).
pub fn handle_event<R: tauri::Runtime>(app: &AppHandle<R>, name: &str, payload_json: &str) {
    let payload = serde_json::from_str::<Value>(payload_json).unwrap_or_default();
    match name {
        "asset_host_pid" => {
            let pid = payload["pid"].as_u64().and_then(|pid| u32::try_from(pid).ok());
            if let (Some(pid), Some(host)) = (pid, app.try_state::<HostProcess>()) {
                host.started(pid);
            }
        }
        "asset_host_painter_save_path_request" => {
            let request_id = payload["requestId"].as_str().unwrap_or_default().to_owned();
            let default_path = payload["defaultPath"].as_str().unwrap_or_default().to_owned();
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let picked = dialogs::painter_save_dialog(&app, &default_path).await;
                let args = serde_json::json!({
                    "requestId": request_id,
                    "filePath": picked.map(|path| path.to_string_lossy().into_owned()),
                })
                .to_string();
                if let Some(backend) = app.try_state::<Backend>() {
                    // The manager may already have stopped.
                    let _ = backend.call("asset_host_painter_save_path_respond", &args, None).await;
                }
            });
        }
        _ => {}
    }
}

/// `stopHostForAppExit`, bounded: the exit fallback kills what is left.
pub async fn stop_for_exit(backend: &Backend) {
    let args = serde_json::json!({ "ordinal": backend.app().asset_host_ordinal() }).to_string();
    let _ = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        backend.call("asset_host_manager_app_exit", &args, None),
    )
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_is_taken_from_a_binary_or_a_number_array_body() {
        for body in [InvokeBody::Raw(vec![1, 2, 255]), InvokeBody::Json(serde_json::json!([1, 2, 255]))] {
            assert_eq!(frame_bytes(&body).unwrap().as_ref(), [1, 2, 255]);
        }
        for body in [serde_json::json!({}), serde_json::json!([256]), serde_json::json!([-1]), serde_json::json!(["a"])] {
            assert!(frame_bytes(&InvokeBody::Json(body)).is_err());
        }
    }
}
