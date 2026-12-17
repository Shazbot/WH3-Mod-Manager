//! The commands webviews may call. Every one is listed in `build.rs` (`WEBVIEW_COMMANDS`) and allowed in
//! `capabilities/main.json`; the F1 backend commands are deliberately NOT exposed (a shim member that needs one
//! gets a dedicated command here in its slice).
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::ipc::Response;
use tauri::{AppHandle, Manager, State, WebviewWindow};
use whmm_backend::Backend;

use crate::sink::TauriEventSink;

/// Name of the event `smoke_ping` makes the backend emit (through the real `EventSink`).
pub const SMOKE_EVENT: &str = "smoke_pong";
/// The smoke run gives up after this long.
pub const SMOKE_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub version: String,
    pub is_dev: bool,
    pub platform: String,
    /// True when the process was started with `WHMM_TAURI_SMOKE` (the shim then reports to `smoke_report`).
    pub smoke: bool,
}

#[tauri::command]
#[specta::specta]
pub fn app_info(app: AppHandle, smoke: State<'_, std::sync::Arc<SmokeState>>) -> AppInfo {
    AppInfo {
        version: app.package_info().version.to_string(),
        is_dev: tauri::is_dev(),
        platform: std::env::consts::OS.to_string(),
        smoke: smoke.enabled(),
    }
}

/// electron-log's levels (the renderer logger maps `log` to `info`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum RendererLogLevel {
    Error,
    Warn,
    Info,
    Verbose,
    Debug,
    Silly,
}

impl RendererLogLevel {
    fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warn => "warn",
            Self::Info => "info",
            Self::Verbose => "verbose",
            Self::Debug => "debug",
            Self::Silly => "silly",
        }
    }
}

/// Renderer log line into the app log file (`<userData>\logs\main.log`), like electron-log's renderer transport.
#[tauri::command]
#[specta::specta]
pub fn renderer_log(backend: State<'_, Backend>, level: RendererLogLevel, message: String) {
    backend.app().log_write_now(level.as_str(), &message);
}

pub(crate) async fn open_shell_target(backend: &Backend, kind: &str, target: &str) -> Result<(), String> {
    #[derive(Deserialize)]
    struct Outcome {
        ok: bool,
        error: Option<String>,
    }
    let args = serde_json::json!({ "kind": kind, "target": target }).to_string();
    let result = backend.call("shell_open", &args, None).await.map_err(|error| error.message)?;
    let result: Outcome = serde_json::from_str(&result).map_err(|error| error.to_string())?;
    if result.ok {
        Ok(())
    } else {
        Err(result.error.unwrap_or_else(|| "Could not open the requested target".to_owned()))
    }
}

#[tauri::command]
#[specta::specta]
pub async fn app_open_path(backend: State<'_, Backend>, path: String, reveal: bool) -> Result<(), String> {
    open_shell_target(&backend, if reveal { "reveal" } else { "path" }, &path).await
}

/// `sendApiExists`: the main renderer's listeners exist; sends the start-up facts and starts the game poll. Async so
/// it runs on the tokio runtime (the poll task is spawned there, a sync command would run on the main thread).
#[tauri::command]
#[specta::specta]
pub async fn app_send_api_exists(backend: State<'_, Backend>) -> Result<(), String> {
    backend.app().send_api_exists().map_err(|e| e.message)
}

/// `rendererMainMounted` (diagnostic only).
#[tauri::command]
#[specta::specta]
pub fn app_renderer_main_mounted(backend: State<'_, Backend>) {
    backend.app().renderer_main_mounted();
}

// ---- Config and game (T1b): thin wrappers over `whmm_backend::app` ----------------------------------------------------

type Backends<'a> = State<'a, Backend>;

/// `readAppConfig`.
#[tauri::command]
#[specta::specta]
pub async fn app_read_config(backend: Backends<'_>) -> Result<(), String> {
    backend.app().read_config().await;
    Ok(())
}

/// `saveConfig`: `payload_json` is the renderer's `{ currentGame, config, mods }`, as JSON text so key
/// order survives into `config.json`.
#[tauri::command]
#[specta::specta]
pub async fn app_save_config(backend: Backends<'_>, payload_json: String) -> Result<(), String> {
    backend.app().save_config_sync(&payload_json, 0).map(|_| ()).map_err(|e| e.message)
}

/// `requestGameChange`.
#[tauri::command]
#[specta::specta]
pub async fn app_request_game_change(backend: Backends<'_>, game: String, payload_json: String) -> Result<(), String> {
    backend.app().request_game_change(&game, &payload_json).await.map_err(|e| e.message)
}

/// `requestLanguageChange`.
#[tauri::command]
#[specta::specta]
pub async fn app_request_language_change(backend: Backends<'_>, language: String) -> Result<(), String> {
    backend.app().request_language_change(&language);
    Ok(())
}

/// `syncIsFeaturesForModdersEnabled`.
#[tauri::command]
#[specta::specta]
pub async fn app_sync_features_for_modders(backend: Backends<'_>, enabled: bool) -> Result<(), String> {
    backend.app().sync_features_for_modders(enabled);
    Ok(())
}

/// `syncModdersPrefix`.
#[tauri::command]
#[specta::specta]
pub async fn app_sync_modders_prefix(backend: Backends<'_>, prefix: String) -> Result<(), String> {
    backend.app().sync_modders_prefix(&prefix);
    Ok(())
}

/// `syncTreeDisplayModes`.
#[tauri::command]
#[specta::specta]
pub async fn app_sync_tree_display_modes(backend: Backends<'_>, skills: String, technology: String) -> Result<(), String> {
    backend.app().sync_tree_display_modes(&skills, &technology);
    Ok(())
}

/// `setSkillsViewOptions` (the options object as JSON text).
#[tauri::command]
#[specta::specta]
pub async fn app_set_skills_view_options(backend: Backends<'_>, json: String) -> Result<(), String> {
    backend.app().set_skills_view_options(&json).map_err(|e| e.message)
}

/// `getDataFolder`.
#[tauri::command]
#[specta::specta]
pub async fn app_get_data_folder(backend: Backends<'_>) -> Result<Option<String>, String> {
    Ok(backend.app().data_folder())
}

/// `readMods`: analyses enabled pack indexes and answers with paths the Electron adapter still needs to read fully.
#[tauri::command]
#[specta::specta]
pub async fn app_read_mods(
    backend: Backends<'_>,
    mods: Vec<whmm_backend::app::ReadModArg>,
    skip_collision_check: bool,
    can_use_customizable_cache: bool,
) -> Result<Vec<String>, String> {
    Ok(backend.app().read_mods(mods, skip_collision_check, can_use_customizable_cache).await)
}

/// `getCustomizableMods`: refreshes the renderer-owned customizable table map through the shared Rust app state.
#[tauri::command]
#[specta::specta]
pub async fn app_get_customizable_mods(backend: Backends<'_>, paths: Vec<String>, tables: Vec<String>) -> Result<(), String> {
    backend.app().get_customizable_mods(paths, tables).await;
    Ok(())
}

/// `requestSaves`: Rust answers with `savesPopulated`.
#[tauri::command]
#[specta::specta]
pub async fn app_request_saves(backend: Backends<'_>) -> Result<(), String> {
    backend.app().request_saves().await;
    Ok(())
}

/// `getPacksInSave`: Rust answers with `packsInSave`.
#[tauri::command]
#[specta::specta]
pub async fn app_get_packs_in_save(backend: Backends<'_>, save_name: String) -> Result<(), String> {
    backend.app().send_packs_in_save(&save_name).await;
    Ok(())
}

/// `getListOfPacksInSave`.
#[tauri::command]
#[specta::specta]
pub async fn app_get_list_of_packs_in_save(backend: Backends<'_>, save_name: String) -> Result<Vec<String>, String> {
    Ok(backend.app().packs_in_save(&save_name).await)
}

/// `getCustomModFolderStatuses`: `{ path: isFolder }` JSON.
#[tauri::command]
#[specta::specta]
pub async fn app_custom_mod_folder_statuses(backend: Backends<'_>, paths: Vec<String>) -> Result<String, String> {
    Ok(backend.app().custom_mod_folder_statuses(&paths))
}

/// `updateCustomModSources` (the request and the answer as JSON text).
#[tauri::command]
#[specta::specta]
pub async fn app_update_custom_mod_sources(backend: Backends<'_>, json: String) -> Result<String, String> {
    backend.app().update_custom_mod_sources(&json).await.map_err(|e| e.message)
}

// ---- Game logs (T2b): thin wrappers over `whmm_backend::app` ------------------------------------------------------------

/// `gameLogList`.
#[tauri::command]
#[specta::specta]
pub async fn app_game_log_list(backend: Backends<'_>) -> Result<whmm_backend::app::GameLogListResult, String> {
    Ok(backend.app().game_log_list().await)
}

/// `gameLogOpen`: the log's lines now, `gameLogAppend` events after. The newest open wins.
#[tauri::command]
#[specta::specta]
pub async fn app_game_log_open(backend: Backends<'_>, path: Option<String>) -> Result<whmm_backend::app::GameLogOpenResult, String> {
    Ok(backend.app().game_log_open(path).await)
}

/// `gameLogClose`.
#[tauri::command]
#[specta::specta]
pub async fn app_game_log_close(backend: Backends<'_>) -> Result<whmm_backend::app::GameLogDone, String> {
    Ok(backend.app().game_log_close())
}

/// The main window's renderer is ready for the CLI and MCP (`sendAppControlReady`). The one main webview is page 1.
#[tauri::command]
#[specta::specta]
pub fn app_control_ready(backend: Backends<'_>) {
    backend.app().app_control_ready(crate::MAIN_PAGE_SOURCE);
}

/// An `appControlResponse` of the renderer: its JSON text, so the member order the CLI sees stays the renderer's.
#[tauri::command]
#[specta::specta]
pub fn app_control_response(backend: Backends<'_>, response_json: String) {
    backend.app().app_control_forward_reply(&response_json);
}

/// `gameLogStopWatching`.
#[tauri::command]
#[specta::specta]
pub async fn app_game_log_stop_watching(backend: Backends<'_>) -> Result<whmm_backend::app::GameLogDone, String> {
    Ok(backend.app().game_log_stop_watching())
}

/// `gameLogSearch`.
#[tauri::command]
#[specta::specta]
pub async fn app_game_log_search(backend: Backends<'_>, request: whmm_backend::app::GameLogSearchArgs) -> Result<whmm_backend::app::GameLogSearchResult, String> {
    Ok(backend.app().game_log_search(request).await)
}

/// `selectContentFolder`: the dialog, then the shared state logic.
#[tauri::command]
#[specta::specta]
pub async fn app_select_content_folder(
    app: AppHandle,
    window: WebviewWindow,
    backend: Backends<'_>,
    last: State<'_, crate::dialogs::LastDialogDirectory>,
    game: Option<String>,
) -> Result<(), String> {
    if let Some(path) = crate::dialogs::pick_folder(&app, &window, &last).await {
        backend.app().set_content_folder(game.as_deref(), &path.to_string_lossy()).await;
    }
    Ok(())
}

/// `selectWarhammer3Folder`: the dialog, then the shared state logic.
#[tauri::command]
#[specta::specta]
pub async fn app_select_game_folder(
    app: AppHandle,
    window: WebviewWindow,
    backend: Backends<'_>,
    last: State<'_, crate::dialogs::LastDialogDirectory>,
    game: Option<String>,
) -> Result<(), String> {
    if let Some(path) = crate::dialogs::pick_folder(&app, &window, &last).await {
        backend.app().set_game_folder(game.as_deref(), &path.to_string_lossy()).await;
    }
    Ok(())
}

/// What every command that answers a member's final JSON text returns: the text goes to the page as the response body (see
/// `member_answer`); a failing command still rejects with its message.
pub type MemberAnswer = Result<Response, String>;

/// The member's JSON text as the IPC response body, unchanged: the webview gets `application/json` and `response.json()` yields the
/// object, so the text is neither JSON-encoded a second time nor parsed again by the shim.
pub fn member_answer(text: String) -> Response {
    Response::new(text)
}

// ---- The Unit Viewer and Visuals (T3c): each member answers the final JSON text of the shared `AppApi` method -----------
// The mods arrive sorted (`sortByNameAndLoadOrder`, by the shim).

/// `getVisualsUnitsData`.
#[tauri::command]
#[specta::specta]
pub async fn app_get_visuals_units_data(backend: Backends<'_>, mods: Vec<whmm_backend::app::feature::ModArg>) -> MemberAnswer {
    Ok(member_answer(backend.app().visuals_units_data_text(mods).await))
}

/// `getVisualsUnitParts`.
#[tauri::command]
#[specta::specta]
pub async fn app_get_visuals_unit_parts(backend: Backends<'_>, mods: Vec<whmm_backend::app::feature::ModArg>) -> MemberAnswer {
    Ok(member_answer(backend.app().unit_viewer_parts_text(mods).await))
}

/// `getUnitViewerCatalog`.
#[tauri::command]
#[specta::specta]
pub async fn app_get_unit_viewer_catalog(backend: Backends<'_>, mods: Vec<whmm_backend::app::feature::ModArg>) -> MemberAnswer {
    Ok(member_answer(backend.app().unit_viewer_catalog_text(mods).await))
}

/// `getUnitViewerDetails`.
#[tauri::command]
#[specta::specta]
pub async fn app_get_unit_viewer_details(backend: Backends<'_>, session_id: String, unit_key: String) -> MemberAnswer {
    Ok(member_answer(backend.app().unit_viewer_details_text(&session_id, &unit_key).await))
}

/// `getUnitViewerAnimationBinClips` (`profile` defaults to `ground`).
#[tauri::command]
#[specta::specta]
pub async fn app_get_unit_viewer_animation_bin_clips(
    backend: Backends<'_>,
    session_id: String,
    table_name: String,
    profile: Option<String>,
) -> MemberAnswer {
    Ok(member_answer(backend.app().unit_viewer_bin_clips_text(&session_id, &table_name, profile.map(serde_json::Value::from)).await))
}

/// `getUnitViewerSkeletonAnim`.
#[tauri::command]
#[specta::specta]
pub async fn app_get_unit_viewer_skeleton_anim(backend: Backends<'_>, session_id: String, asset_path: String) -> MemberAnswer {
    Ok(member_answer(backend.app().unit_viewer_skeleton_anim_text(&session_id, &asset_path).await))
}

/// `getUnitViewerVariantMeshCatalog`.
#[tauri::command]
#[specta::specta]
pub async fn app_get_unit_viewer_variant_mesh_catalog(backend: Backends<'_>, session_id: String, asset_path: String) -> MemberAnswer {
    Ok(member_answer(backend.app().unit_viewer_vmd_catalog_text(&session_id, &asset_path).await))
}

/// `getVisualsVariantMeshCatalog`.
#[tauri::command]
#[specta::specta]
pub async fn app_get_visuals_variant_mesh_catalog(backend: Backends<'_>, session_id: String, asset_path: String) -> MemberAnswer {
    Ok(member_answer(backend.app().visuals_vmd_catalog_text(&session_id, &asset_path).await))
}

/// `prewarmUnitViewerAssets`.
#[tauri::command]
#[specta::specta]
pub async fn app_prewarm_unit_viewer_assets(backend: Backends<'_>, session_id: String, asset_paths: Vec<String>) -> MemberAnswer {
    Ok(member_answer(backend.app().unit_viewer_prewarm_text(&session_id, asset_paths).await))
}

/// `readVariantMeshDefinition`.
#[tauri::command]
#[specta::specta]
pub async fn app_read_variant_mesh_definition(backend: Backends<'_>, session_id: String, file_name: String) -> MemberAnswer {
    Ok(member_answer(backend.app().visuals_read_vmd_text(&session_id, &file_name).await))
}

/// `searchVisualsFiles` (`offset` defaults to 0, `limit` to 1000).
#[tauri::command]
#[specta::specta]
pub async fn app_search_visuals_files(
    backend: Backends<'_>,
    session_id: String,
    query: String,
    offset: Option<f64>,
    limit: Option<f64>,
) -> MemberAnswer {
    let value = |number: Option<f64>| number.map(|number| serde_json::json!(number));
    Ok(member_answer(backend.app().visuals_search_text(&session_id, &query, value(offset), value(limit)).await))
}

/// `openInAssetEditor`.
#[tauri::command]
#[specta::specta]
pub async fn app_open_in_asset_editor(
    backend: Backends<'_>,
    session_id: String,
    pack_internal_path: String,
    mode: String,
    preferred_pack_path: Option<String>,
) -> MemberAnswer {
    Ok(member_answer(backend.app().open_in_asset_editor_text(&session_id, &pack_internal_path, &mode, preferred_pack_path.as_deref()).await))
}

/// `extractVisualsFilesToDirectory` (the folder was picked by `selectDirectory`).
#[tauri::command]
#[specta::specta]
pub async fn app_extract_visuals_files_to_directory(backend: Backends<'_>, args: whmm_backend::app::feature::ExtractArgs) -> MemberAnswer {
    Ok(member_answer(backend.app().visuals_extract_text(args).await))
}

// ---- Buildings, Ancillaries and campaign map (T3d) ----

/// `getBuildingsCatalog`.
#[tauri::command]
#[specta::specta]
pub async fn app_get_buildings_catalog(
    backend: Backends<'_>,
    args: whmm_backend::app::feature::AppBuildingsCatalogArgs,
) -> MemberAnswer {
    Ok(member_answer(backend.app().buildings_catalog_text(args.mods, args.pending_rows).await))
}

/// `getBuildingsRegionView`.
#[tauri::command]
#[specta::specta]
pub async fn app_get_buildings_region_view(
    backend: Backends<'_>,
    args: whmm_backend::app::feature::AppBuildingsRegionArgs,
) -> MemberAnswer {
    Ok(member_answer(backend.app().buildings_region_view_text(args.mods, args.query, args.pending_rows).await))
}

/// `getBuildingsCaiRows`.
#[tauri::command]
#[specta::specta]
pub async fn app_get_buildings_cai_rows(
    backend: Backends<'_>,
    args: whmm_backend::app::feature::AppBuildingsCaiArgs,
) -> MemberAnswer {
    Ok(member_answer(backend.app().buildings_cai_rows_text(args.mods, &args.chain_key, args.pending_rows).await))
}

/// `getAncillariesCatalog`.
#[tauri::command]
#[specta::specta]
pub async fn app_get_ancillaries_catalog(
    backend: Backends<'_>,
    args: whmm_backend::app::feature::AppAncillariesCatalogArgs,
) -> MemberAnswer {
    Ok(member_answer(backend.app().ancillaries_catalog_text(args.mods, args.pending_rows).await))
}

/// `getAncillariesDetail`.
#[tauri::command]
#[specta::specta]
pub async fn app_get_ancillaries_detail(
    backend: Backends<'_>,
    args: whmm_backend::app::feature::AppAncillariesDetailArgs,
) -> MemberAnswer {
    Ok(member_answer(backend.app().ancillaries_detail_text(args.mods, &args.key, args.pending_rows).await))
}

/// `getEsfMap`.
#[tauri::command]
#[specta::specta]
pub async fn app_get_esf_map(
    backend: Backends<'_>,
    mods: Vec<whmm_backend::app::feature::ModArg>,
    campaign: Option<String>,
) -> MemberAnswer {
    Ok(member_answer(backend.app().esf_map_text(mods, campaign).await))
}

/// Process-wide smoke state. `path` is the `WHMM_TAURI_SMOKE` result file.
pub struct SmokeState {
    path: Option<PathBuf>,
    started: Instant,
    done: Mutex<bool>,
}

impl SmokeState {
    pub fn from_env() -> Self {
        let path = std::env::var_os("WHMM_TAURI_SMOKE").filter(|v| !v.is_empty()).map(PathBuf::from);
        Self { path, started: Instant::now(), done: Mutex::new(false) }
    }

    pub fn enabled(&self) -> bool {
        self.path.is_some()
    }

    /// Writes the result file once and returns whether this call wrote it.
    fn finish(&self, result: &serde_json::Value) -> bool {
        let Some(path) = &self.path else { return false };
        let mut done = self.done.lock().unwrap_or_else(|e| e.into_inner());
        if *done {
            return false;
        }
        *done = true;
        let text = serde_json::to_string_pretty(result).unwrap_or_else(|_| "{}".into());
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Err(error) = std::fs::write(path, text) {
            eprintln!("smoke: cannot write {}: {error}", path.display());
        }
        true
    }

    /// Spawns the watchdog that fails the run after `SMOKE_TIMEOUT`.
    pub fn start_watchdog(self: &std::sync::Arc<Self>, app: AppHandle) {
        if !self.enabled() {
            return;
        }
        let state = self.clone();
        std::thread::spawn(move || {
            std::thread::sleep(SMOKE_TIMEOUT);
            let result = serde_json::json!({
                "ok": false,
                "error": format!("timeout after {} s", SMOKE_TIMEOUT.as_secs()),
                "elapsedMs": state.started.elapsed().as_millis() as u64,
            });
            if state.finish(&result) {
                app.exit(2);
            }
        });
    }
}

/// What the main window's shim reports once it has mounted, called `app_info` and received the pong.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SmokeReport {
    pub pathname: String,
    pub mounted: bool,
    pub app_info_ok: bool,
    pub pong_received: bool,
    /// Distinct `window.api` members that were called and are not available yet.
    pub unavailable_members: Vec<String>,
    pub errors: Vec<String>,
    /// Start-up channels (`setIsDev`...) the window received after `sendApiExists`, in arrival order.
    pub handshake_events: Vec<String>,
}

/// Smoke only: makes the backend emit one `smoke_pong` event through the Tauri `EventSink`.
#[tauri::command]
#[specta::specta]
pub fn smoke_ping(
    app: AppHandle,
    smoke: State<'_, std::sync::Arc<SmokeState>>,
) -> Result<(), String> {
    if !smoke.enabled() {
        return Err("smoke mode is off".into());
    }
    use whmm_backend::EventSink;
    TauriEventSink::new(app).emit(SMOKE_EVENT, r#"{"n":1}"#.into());
    Ok(())
}

/// Smoke only: writes the result file and exits (0 when the report shows every step done).
#[tauri::command]
#[specta::specta]
pub fn smoke_report(
    app: AppHandle,
    smoke: State<'_, std::sync::Arc<SmokeState>>,
    report: SmokeReport,
) -> Result<(), String> {
    if !smoke.enabled() {
        return Err("smoke mode is off".into());
    }
    let handshake_ok = ["setIsDev", "setStartArgs", "setIsAdmin", "setCanCreateSymbolicLinks"]
        .iter()
        .all(|channel| report.handshake_events.iter().any(|seen| seen == channel));
    let ok = report.mounted
        && report.app_info_ok
        && report.pong_received
        && handshake_ok
        && report.pathname.contains("/main_window");
    let result = serde_json::json!({
        "ok": ok,
        "version": app.package_info().version.to_string(),
        "elapsedMs": smoke.started.elapsed().as_millis() as u64,
        "report": report,
    });
    if smoke.finish(&result) {
        app.exit(if ok { 0 } else { 1 });
    }
    Ok(())
}

/// Managed state helper for `lib.rs`.
pub fn manage(app: &AppHandle) -> std::sync::Arc<SmokeState> {
    app.manage(crate::dialogs::LastDialogDirectory::default());
    let state = std::sync::Arc::new(SmokeState::from_env());
    app.manage(state.clone());
    state
}

#[cfg(test)]
mod tests {
    use super::*;
    use tauri::ipc::{InvokeResponseBody, IpcResponse};

    /// The member answer goes out as the JSON body with exactly the text it was given: no second encoding, no change of
    /// localised text or of U+2028/U+2029 (valid in JSON; the page's `response.json()` decodes them).
    #[test]
    fn member_answers_send_the_text_unchanged_as_a_json_body() {
        let text = "{\"success\":true,\"name\":\"K\u{f6}nigsm\u{f6}rder \u{2028} \u{2029} \u{65e5}\u{672c}\u{8a9e} \u{1f409}\",\"q\":\"a\\\"b\\\\c\"}";
        let body = member_answer(text.to_owned()).body().expect("body");
        assert!(matches!(&body, InvokeResponseBody::Json(sent) if sent == text), "{body:?}");
        let empty = member_answer(String::new()).body().expect("body");
        assert!(matches!(&empty, InvokeResponseBody::Json(sent) if sent.is_empty()));
    }
}
