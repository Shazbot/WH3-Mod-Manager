//! The commands webviews may call. Every one is listed in `build.rs` (`WEBVIEW_COMMANDS`) and allowed in
//! `capabilities/main.json`; the F1 backend commands are deliberately NOT exposed (a shim member that needs one
//! gets a dedicated command here in its slice).
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{de::DeserializeOwned, Deserialize, Serialize};
use tauri::ipc::Response;
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};
use whmm_backend::Backend;

use crate::sink::TauriEventSink;

pub const VIEWER_WINDOW: &str = "viewer";
pub const SKILLS_WINDOW: &str = "skills";
pub const TECH_TREES_WINDOW: &str = "tech_trees";

/// The shared viewer window, or one opened for a single pack (`viewer-<n>`).
pub fn is_viewer_label(label: &str) -> bool {
    label.strip_prefix(VIEWER_WINDOW).is_some_and(|rest| {
        rest.is_empty()
            || rest.strip_prefix('-').is_some_and(|number| !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()))
    })
}

/// The label of the calling window when it is a viewer window.
fn viewer_label(window: &WebviewWindow) -> Option<&str> {
    Some(window.label()).filter(|label| is_viewer_label(label))
}

/// Opening and closing packs must not interleave: a close releases a pack that an open may be about to use.
static OPEN_VIEWER: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Smoke only: what the main window hears about the other windows.
pub const SMOKE_WINDOW_EVENT: &str = "smoke_window";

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
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub smoke_onnx_pack: Option<String>,
    /// The synthetic game folder `yarn tauri:smoke` made for the skills and technology windows.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub smoke_game_dir: Option<String>,
}

#[tauri::command]
#[specta::specta]
pub fn app_info(app: AppHandle, smoke: State<'_, std::sync::Arc<SmokeState>>) -> AppInfo {
    AppInfo {
        version: app.package_info().version.to_string(),
        is_dev: tauri::is_dev(),
        platform: std::env::consts::OS.to_string(),
        smoke: smoke.enabled(),
        smoke_onnx_pack: smoke.enabled().then(|| std::env::var("WHMM_TAURI_SMOKE_ONNX_PACK").ok()).flatten(),
        smoke_game_dir: smoke.enabled().then(|| std::env::var("WHMM_TAURI_SMOKE_GAME_DIR").ok()).flatten(),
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

pub(crate) async fn open_shell_target(
    backend: &Backend,
    kind: &str,
    target: &str,
) -> Result<(), String> {
    backend.app().open_shell_target(kind, target).await
}

#[tauri::command]
#[specta::specta]
pub async fn app_open_path(
    backend: State<'_, Backend>,
    path: String,
    reveal: bool,
) -> Result<(), String> {
    open_shell_target(&backend, if reveal { "reveal" } else { "path" }, &path).await
}

/// An external link of the page (`window.open`, `target="_blank"`), opened in the system browser. Web links only.
#[tauri::command]
#[specta::specta]
pub async fn app_open_external_url(backend: State<'_, Backend>, url: String) -> Result<(), String> {
    if !is_web_link(&url) {
        return Err("Only web links can be opened".to_owned());
    }
    open_shell_target(&backend, "url", &url).await
}

/// The scheme in any case, as the page's own `^https?://` test.
fn is_web_link(url: &str) -> bool {
    ["https://", "http://"].iter().any(|scheme| {
        url.get(..scheme.len()).is_some_and(|start| start.eq_ignore_ascii_case(scheme))
    })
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
pub fn app_renderer_main_mounted(backend: State<'_, Backend>, smoke: State<'_, std::sync::Arc<SmokeState>>) {
    backend.app().renderer_main_mounted();
    // Once per start: unused low-detail test assets go. Not in the smoke run.
    static CLEANED: std::sync::Once = std::sync::Once::new();
    if !smoke.enabled() {
        let backend = backend.inner().clone();
        CLEANED.call_once(move || {
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_secs(3));
                backend.app().remove_unused_low_detail_assets();
            });
        });
    }
    // Once, after the first start-up work. Never in a development build or the smoke run.
    static STARTED: std::sync::Once = std::sync::Once::new();
    if crate::is_release_build() && !smoke.enabled() {
        let backend = backend.inner().clone();
        STARTED.call_once(move || {
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_secs(3));
                backend.app().remove_electron_leftovers();
            });
        });
    }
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
pub async fn app_save_config(app: AppHandle, backend: Backends<'_>, payload_json: String) -> Result<(), String> {
    backend
        .app()
        .save_config_sync(&payload_json, 0)
        .map_err(|e| e.message)?;
    if let Some(window) = app.get_webview_window(crate::MAIN_WINDOW) {
        let title = backend.app().main_window_title(&payload_json, &app.package_info().version.to_string());
        if let Err(error) = window.set_title(&title) {
            log::warn!("Could not set the window title: {error}");
        }
    }
    Ok(())
}

/// `requestGameChange`.
#[tauri::command]
#[specta::specta]
pub async fn app_request_game_change(
    backend: Backends<'_>,
    game: String,
    payload_json: String,
) -> Result<(), String> {
    backend
        .app()
        .request_game_change(&game, &payload_json)
        .await
        .map_err(|e| e.message)
}

/// `getInstalledGames`: the ids of the games found on this machine.
#[tauri::command]
#[specta::specta]
pub async fn app_get_installed_games(backend: Backends<'_>) -> Result<Vec<String>, String> {
    backend.app().installed_games().await.map_err(|e| e.message)
}

/// `createGameShortcut`: `location` is `desktop` or `menu`; answers the shortcut's path.
#[tauri::command]
#[specta::specta]
pub async fn app_create_game_shortcut(backend: Backends<'_>, game: String, location: String) -> Result<String, String> {
    backend.app().create_game_shortcut(&game, &location).await.map_err(|e| e.message)
}

/// `requestLanguageChange`.
#[tauri::command]
#[specta::specta]
pub async fn app_request_language_change(
    backend: Backends<'_>,
    language: String,
) -> Result<(), String> {
    backend.app().request_language_change(&language);
    Ok(())
}

/// `syncIsFeaturesForModdersEnabled`.
#[tauri::command]
#[specta::specta]
pub async fn app_sync_features_for_modders(
    backend: Backends<'_>,
    enabled: bool,
) -> Result<(), String> {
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
pub async fn app_sync_tree_display_modes(
    app: AppHandle,
    backend: Backends<'_>,
    skills: String,
    technology: String,
) -> Result<(), String> {
    backend.app().sync_tree_display_modes(&skills, &technology);
    // Window management is the shell's: a tree shown in a tab has no window.
    for (mode, label) in [(&skills, SKILLS_WINDOW), (&technology, TECH_TREES_WINDOW)] {
        if mode != "window" {
            if let Some(window) = app.get_webview_window(label) {
                window.close().map_err(|error| error.to_string())?;
            }
        }
    }
    Ok(())
}

/// `setSkillsViewOptions` (the options object as JSON text).
#[tauri::command]
#[specta::specta]
pub async fn app_set_skills_view_options(
    backend: Backends<'_>,
    json: String,
) -> Result<(), String> {
    backend
        .app()
        .set_skills_view_options(&json)
        .map_err(|e| e.message)
}

/// `setViewerTableOptions` (the options object as JSON text).
#[tauri::command]
#[specta::specta]
pub async fn app_set_viewer_table_options(
    backend: Backends<'_>,
    json: String,
) -> Result<(), String> {
    backend
        .app()
        .set_viewer_table_options(&json)
        .map_err(|e| e.message)
}

#[tauri::command]
#[specta::specta]
pub async fn app_viewer_pack_files(
    backend: Backends<'_>,
    path: String,
) -> Result<Vec<String>, String> {
    backend
        .app()
        .viewer_pack_files(path)
        .await
        .map_err(|error| error.message)
}

#[tauri::command]
#[specta::specta]
pub async fn app_viewer_bulk_rename(
    backend: Backends<'_>,
    path: String,
    search_pattern: String,
    replace_target: String,
    use_regex: bool,
    is_dev: bool,
    path_filter: Option<String>,
) -> Result<String, String> {
    backend
        .app()
        .viewer_bulk_rename_text(
            path,
            search_pattern,
            replace_target,
            use_regex,
            is_dev,
            path_filter,
        )
        .await
        .map_err(|error| error.message)
}

/// Viewer payload as a raw JSON IPC response; the Tauri shim forwards it to local `setPacksData` subscribers.
#[tauri::command]
#[specta::specta]
pub async fn app_viewer_pack_view(
    backend: Backends<'_>,
    path: String,
    selector_json: Option<String>,
    get_locs: bool,
) -> MemberAnswer {
    let captured_game = backend.app().current_game_name();
    let schema = crate::schema_dir();
    let schema_path = std::path::Path::new(&schema)
        .join(format!("schema_{captured_game}.json.zst"))
        .to_string_lossy()
        .into_owned();
    let text = backend
        .app()
        .viewer_pack_view_text(path, selector_json, get_locs, schema_path)
        .await
        .map_err(|error| error.message)?;
    if backend.app().current_game_name() != captured_game {
        return Ok(member_answer("null".to_owned()));
    }
    Ok(member_answer(text))
}

/// Reload a disk pack from Rust, dropping cached and staged edits only after invalidation succeeds.
#[tauri::command]
#[specta::specta]
pub async fn app_viewer_reload_pack(
    backend: Backends<'_>,
    path: String,
) -> MemberAnswer {
    backend
        .app()
        .viewer_invalidate_pack(path.clone())
        .await
        .map_err(|error| error.message)?;
    let game = backend.app().current_game_name();
    let schema = crate::schema_dir();
    let schema_path = std::path::Path::new(&schema)
        .join(format!("schema_{game}.json.zst"))
        .to_string_lossy()
        .into_owned();
    let pack_data = backend
        .app()
        .viewer_pack_view_text(path.clone(), None, false, schema_path)
        .await
        .map_err(|error| error.message)?;
    if pack_data == "null" || backend.app().current_game_name() != game {
        return Ok(member_answer(
            serde_json::json!({"success": false, "error": "Pack could not be reloaded"})
                .to_string(),
        ));
    }
    backend
        .app()
        .viewer_discard_pack(path)
        .await
        .map_err(|error| error.message)?;
    Ok(member_answer(format!(
        "{{\"success\":true,\"packData\":{pack_data}}}"
    )))
}

/// Read a packed file and return the shared Rust reader's JSON result as the invoke response body.
#[tauri::command]
#[specta::specta]
pub async fn app_viewer_read_file(
    backend: Backends<'_>,
    path: String,
    file_name: String,
    want_bytes: bool,
    preview_image: bool,
) -> MemberAnswer {
    let source_path = backend
        .app()
        .viewer_vanilla_source_path(&path, &file_name)
        .await;
    let result = backend
        .app()
        .viewer_read_file_text(source_path, file_name, want_bytes, preview_image)
        .await
        .map_err(|error| error.message)?;
    Ok(member_answer(result))
}

/// Extract editable rows for serialization with the pack and schema readers of the other commands.
#[tauri::command]
#[specta::specta]
pub async fn app_viewer_rows_for_save(
    backend: Backends<'_>,
    path: String,
    tables: Vec<String>,
    include_locs: bool,
) -> MemberAnswer {
    let game = backend.app().current_game_name();
    let schema = crate::schema_dir();
    let schema_path = std::path::Path::new(&schema)
        .join(format!("schema_{game}.json.zst"))
        .to_string_lossy()
        .into_owned();
    let result = backend
        .app()
        .viewer_rows_for_save_text(path, game, schema_path, tables, include_locs)
        .await
        .map_err(|error| error.message)?;
    Ok(member_answer(result))
}

/// Stage JSON operations in the shared pack overlay; only the named operations are deserialized by Rust's pack API.
#[tauri::command]
#[specta::specta]
pub async fn app_viewer_pack_stage(
    backend: Backends<'_>,
    path: String,
    operations_json: String,
    rebase_source: bool,
) -> MemberAnswer {
    let operations = serde_json::from_str::<serde_json::Value>(&operations_json)
        .map_err(|error| error.to_string())?;
    let game = backend.app().current_game_name();
    let schema = crate::schema_dir();
    let schema_path = std::path::Path::new(&schema)
        .join(format!("schema_{game}.json.zst"))
        .to_string_lossy()
        .into_owned();
    let result = backend
        .app()
        .viewer_stage_text(path, game, schema_path, operations, rebase_source)
        .await
        .map_err(|error| error.message)?;
    Ok(member_answer(result))
}

/// Commit a staged viewer pack, preserving staged edits on failure and falling back to `_modified.pack` when locked.
#[tauri::command]
#[specta::specta]
pub async fn app_viewer_pack_save(backend: Backends<'_>, path: String) -> MemberAnswer {
    let game = backend.app().current_game_name();
    let staged = backend
        .app()
        .viewer_staging_text(path.clone())
        .await
        .map_err(|error| error.message)?;
    let (result, warning) = match backend.app().viewer_save_pack_text(path.clone(), game.clone(), None, false).await {
        Ok(result) => (result, None),
        Err(error) if error.code == "PACK_TARGET_LOCKED" => {
            let source = std::path::Path::new(&path);
            let stem = source
                .file_stem()
                .and_then(std::ffi::OsStr::to_str)
                .unwrap_or("pack");
            let destination = source
                .with_file_name(format!("{stem}_modified.pack"))
                .to_string_lossy()
                .into_owned();
            (backend.app().viewer_save_pack_text(path.clone(), game, Some(destination), true).await.map_err(|error| error.message)?, Some("Could not replace the original pack because it is in use. Saved as _modified.pack instead."))
        }
        Err(error) => {
            return Ok(member_answer(
                serde_json::json!({"success": false, "error": error.message}).to_string(),
            ))
        }
    };
    let result: serde_json::Value =
        serde_json::from_str(&result).map_err(|error| error.to_string())?;
    if let Some(saved_path) = result.get("savedPath").and_then(serde_json::Value::as_str) {
        // The atomic writer replaced the on-disk identity; drop retained analysis/customizable state immediately.
        backend.app().viewer_saved_pack(saved_path, result["replacedOriginal"] == true).await;
        if result["replacedOriginal"] == true {
            let stem = std::path::Path::new(&path).file_stem().and_then(std::ffi::OsStr::to_str);
            backend.app().update_saved_pack_load_order_rules(saved_path, &staged, stem);
        }
    }
    let mut response = serde_json::json!({"success": true, "savedPath": result["savedPath"], "replacedOriginal": result["replacedOriginal"]});
    if let Some(warning) = warning {
        response["warning"] = warning.into();
    }
    Ok(member_answer(response.to_string()))
}

/// Create a new empty viewer pack using the shared atomic Rust pack writer.
#[tauri::command]
#[specta::specta]
pub async fn app_viewer_create_empty_pack(
    backend: Backends<'_>,
    pack_name: String,
    pack_directory: String,
) -> MemberAnswer {
    let path = std::path::PathBuf::from(&pack_directory)
        .join(format!("{pack_name}.pack"))
        .to_string_lossy()
        .into_owned();
    match backend.app().viewer_create_empty_pack_text(path.clone(), backend.app().current_game_name()).await {
        Ok(result) => {
            let created: serde_json::Value = serde_json::from_str(&result).map_err(|error| error.to_string())?;
            if let Some(saved_path) = created.get("savedPath").and_then(serde_json::Value::as_str) {
                backend.app().forget_pack(saved_path).await;
            }
            Ok(member_answer(serde_json::json!({"success": true, "packPath": created["savedPath"]}).to_string()))
        }
        Err(error) => Ok(member_answer(serde_json::json!({"success": false, "error": if error.code == "PACK_TARGET_EXISTS" { format!("Pack file already exists at: {path}") } else { error.message }}).to_string())),
    }
}

/// Save the Rust staging overlay as a new pack path, including a no-edit copy and overwrite confirmation outcome.
#[tauri::command]
#[specta::specta]
pub async fn app_viewer_pack_save_as(
    backend: Backends<'_>,
    path: String,
    new_pack_name: String,
    new_pack_directory: String,
    overwrite_existing: bool,
) -> MemberAnswer {
    let destination = std::path::PathBuf::from(&new_pack_directory)
        .join(format!("{new_pack_name}.pack"))
        .to_string_lossy()
        .into_owned();
    let staging = backend
        .app()
        .viewer_staging_text(path.clone())
        .await
        .map_err(|error| error.message)?;
    let staging: serde_json::Value =
        serde_json::from_str(&staging).map_err(|error| error.to_string())?;
    let changed = staging["upserts"]
        .as_array()
        .is_some_and(|files| !files.is_empty())
        || staging["deleted"]
            .as_array()
            .is_some_and(|files| !files.is_empty());
    if path.starts_with("memory://") && !changed {
        return Ok(member_answer(serde_json::json!({"success": false, "error": "This pack is empty, so there is nothing to save yet."}).to_string()));
    }
    let target_exists = std::fs::symlink_metadata(&destination).is_ok();
    if target_exists && !overwrite_existing {
        return Ok(member_answer(serde_json::json!({"success": false, "alreadyExists": true, "savedPath": destination, "error": format!("Pack file already exists at: {destination}")}).to_string()));
    }
    let same_source = target_exists
        && if cfg!(windows) {
            path.replace('/', "\\")
                .eq_ignore_ascii_case(&destination.replace('/', "\\"))
        } else {
            std::path::Path::new(&path) == std::path::Path::new(&destination)
        };
    if !changed && same_source {
        return Ok(member_answer(serde_json::json!({"success": true, "savedPath": destination, "warning": "There were no unsaved changes, so the pack was left as it is."}).to_string()));
    }
    let game = backend.app().current_game_name();
    match backend.app().viewer_save_pack_text(path, game, Some(destination.clone()), overwrite_existing).await {
        Ok(result) => {
            let saved: serde_json::Value = serde_json::from_str(&result).map_err(|error| error.to_string())?;
            if let Some(saved_path) = saved.get("savedPath").and_then(serde_json::Value::as_str) {
                backend.app().viewer_saved_pack(saved_path, overwrite_existing || saved["replacedOriginal"] == true).await;
                backend.app().update_saved_pack_load_order_rules(saved_path, &staging.to_string(), None);
            }
            Ok(member_answer(serde_json::json!({"success": true, "savedPath": saved["savedPath"]}).to_string()))
        }
        Err(error) if error.code == "PACK_TARGET_EXISTS" => Ok(member_answer(serde_json::json!({"success": false, "alreadyExists": true, "savedPath": destination, "error": error.message}).to_string())),
        Err(error) => Ok(member_answer(serde_json::json!({"success": false, "error": error.message}).to_string())),
    }
}

/// Export selected packed-file bytes under a chosen directory, rejecting absolute and parent-traversal paths.
#[tauri::command]
#[specta::specta]
pub async fn app_viewer_export_files(
    backend: Backends<'_>,
    path: String,
    output_directory: String,
    file_paths_json: String,
) -> MemberAnswer {
    let game = backend.app().current_game_name();
    let schema = std::path::Path::new(&crate::schema_dir())
        .join(format!("schema_{game}.json.zst"))
        .to_string_lossy()
        .into_owned();
    let result = backend
        .app()
        .viewer_export_files_text(path, output_directory, &file_paths_json, &schema)
        .await
        .map_err(|error| error.message)?;
    Ok(member_answer(result))
}

/// Plan disk imports with the Rust conflict and path validation.
#[tauri::command]
#[specta::specta]
pub async fn app_viewer_import_plan(
    backend: Backends<'_>,
    path: String,
    sources_json: String,
    target_folder: String,
    unsaved_paths_json: String,
) -> MemberAnswer {
    let result = backend
        .app()
        .viewer_import_plan_for_pack(path, &sources_json, &target_folder, &unsaved_paths_json)
        .await
        .map_err(|error| error.message)?;
    Ok(member_answer(result))
}

/// Apply raw file imports into the shared Rust staging overlay, preserving per-file failures.
#[tauri::command]
#[specta::specta]
pub async fn app_viewer_apply_import(
    backend: Backends<'_>,
    path: String,
    items_json: String,
) -> MemberAnswer {
    let game = backend.app().current_game_name();
    let schema_path = std::path::Path::new(&crate::schema_dir())
        .join(format!("schema_{game}.json.zst"))
        .to_string_lossy()
        .into_owned();
    let result = backend
        .app()
        .viewer_apply_import_files_text(path, &items_json, &schema_path)
        .await
        .map_err(|error| error.message)?;
    Ok(member_answer(result))
}

/// Return the Rust app's current mod snapshot for the viewer pack picker.
#[tauri::command]
#[specta::specta]
pub fn app_viewer_pack_catalog(backend: Backends<'_>) -> Response {
    member_answer(backend.app().viewer_pack_catalog_text())
}

fn same_vanilla_index_capture(first_json: &str, second_json: &str) -> bool {
    let first: serde_json::Value = serde_json::from_str(first_json).unwrap_or_default();
    let second: serde_json::Value = serde_json::from_str(second_json).unwrap_or_default();
    first.get("game") == second.get("game")
        && first.get("dataFolder") == second.get("dataFolder")
        && first.get("generation") == second.get("generation")
}

/// Read immediate vanilla pack tree children from the captured and confirmed WVPI.
#[tauri::command]
#[specta::specta]
pub async fn app_viewer_vanilla_file_tree(
    backend: Backends<'_>,
    path: String,
    prefix: String,
) -> MemberAnswer {
    if !backend.app().is_current_vanilla_db_pack(&path) {
        return Ok(member_answer(
            r#"{"success":false,"error":"Not the current DB pack"}"#.to_owned(),
        ));
    }
    let request = match backend.app().capture_vanilla_index_request_json() {
        Ok(request) => request,
        Err(error) => {
            return Ok(member_answer(
                serde_json::json!({"success": true, "children": [], "error": error.message})
                    .to_string(),
            ))
        }
    };
    let resolution = match backend
        .app()
        .resolve_vanilla_index_request_text(&request)
        .await
    {
        Ok(result) => result,
        Err(_) => {
            return Ok(member_answer(
                r#"{"success":true,"children":[]}"#.to_owned(),
            ))
        }
    };
    let resolution: serde_json::Value = serde_json::from_str(&resolution).unwrap_or_default();
    let Some(index_path) = resolution
        .get("arg")
        .and_then(|arg| arg.get("path"))
        .and_then(serde_json::Value::as_str)
    else {
        return Ok(member_answer(
            r#"{"success":true,"children":[]}"#.to_owned(),
        ));
    };
    let result = match backend
        .app()
        .viewer_vanilla_tree_text(index_path.to_owned(), prefix)
        .await
    {
        Ok(result) => result,
        Err(error) => {
            return Ok(member_answer(
                serde_json::json!({"success": false, "error": error.message}).to_string(),
            ))
        }
    };
    let current = backend
        .app()
        .capture_vanilla_index_request_json()
        .unwrap_or_default();
    if !same_vanilla_index_capture(&request, &current)
        || !backend.app().is_current_vanilla_db_pack(&path)
    {
        return Ok(member_answer(
            r#"{"success":true,"children":[]}"#.to_owned(),
        ));
    }
    let mut result: serde_json::Value = serde_json::from_str(&result).unwrap_or_default();
    result["success"] = true.into();
    Ok(member_answer(result.to_string()))
}

/// Search vanilla files with a capped WVPI query.
#[tauri::command]
#[specta::specta]
pub async fn app_viewer_search_vanilla_pack_files(
    backend: Backends<'_>,
    path: String,
    query: String,
) -> MemberAnswer {
    if !backend.app().is_current_vanilla_db_pack(&path) {
        return Ok(member_answer(
            r#"{"success":false,"error":"Not the current DB pack"}"#.to_owned(),
        ));
    }
    let request = match backend.app().capture_vanilla_index_request_json() {
        Ok(request) => request,
        Err(error) => return Ok(member_answer(serde_json::json!({"success": true, "filePaths": [], "folderPaths": [], "truncated": false, "error": error.message}).to_string())),
    };
    let resolution = match backend
        .app()
        .resolve_vanilla_index_request_text(&request)
        .await
    {
        Ok(result) => result,
        Err(_) => {
            return Ok(member_answer(
                r#"{"success":true,"filePaths":[],"folderPaths":[],"truncated":false}"#.to_owned(),
            ))
        }
    };
    let resolution: serde_json::Value = serde_json::from_str(&resolution).unwrap_or_default();
    let Some(index_path) = resolution
        .get("arg")
        .and_then(|arg| arg.get("path"))
        .and_then(serde_json::Value::as_str)
    else {
        return Ok(member_answer(
            r#"{"success":true,"filePaths":[],"folderPaths":[],"truncated":false}"#.to_owned(),
        ));
    };
    let result = match backend.app().viewer_vanilla_search_text(index_path.to_owned(), query).await {
        Ok(result) => result,
        Err(error) => {
            return Ok(member_answer(
                serde_json::json!({"success": false, "error": error.message}).to_string(),
            ))
        }
    };
    let current = backend
        .app()
        .capture_vanilla_index_request_json()
        .unwrap_or_default();
    if !same_vanilla_index_capture(&request, &current)
        || !backend.app().is_current_vanilla_db_pack(&path)
    {
        return Ok(member_answer(
            r#"{"success":true,"filePaths":[],"folderPaths":[],"truncated":false}"#.to_owned(),
        ));
    }
    let mut result: serde_json::Value = serde_json::from_str(&result).unwrap_or_default();
    result["success"] = true.into();
    Ok(member_answer(result.to_string()))
}

/// Search the configured pack sources for the requesting window.
#[tauri::command]
#[specta::specta]
pub async fn app_run_desktop_search(backend: Backends<'_>, window: WebviewWindow, request_json: String) -> MemberAnswer {
    Ok(member_answer(backend.app().run_desktop_search(&request_json, viewer_label(&window)).await))
}

/// Cancel the requesting window's search.
#[tauri::command]
#[specta::specta]
pub fn app_cancel_desktop_search(backend: Backends<'_>, window: WebviewWindow) {
    backend.app().cancel_desktop_search(viewer_label(&window));
}

/// Check the requested mods and emit the main-window compatibility result.
#[tauri::command]
#[specta::specta]
pub async fn app_check_compatibility(backend: Backends<'_>, mods: Vec<whmm_backend::app::feature::ModArg>) -> Result<(), String> {
    backend.app().check_compatibility(mods).await;
    Ok(())
}

/// Stream-search raw pack files in input order; the shim routes the result to the main window's legacy channel.
#[tauri::command]
#[specta::specta]
pub async fn app_search_inside_packs(
    backend: Backends<'_>,
    search_term: String,
    pack_paths_json: String,
) -> MemberAnswer {
    let paths: Vec<String> =
        serde_json::from_str(&pack_paths_json).map_err(|error| error.to_string())?;
    let result = backend
        .app()
        .search_inside_packs_text(search_term, paths)
        .await
        .map_err(|error| error.message)?;
    Ok(member_answer(result))
}

/// Ask the shared backend to refresh Workshop metadata for the supplied published file ids.
#[tauri::command]
#[specta::specta]
pub async fn app_fetch_mod_data(backend: Backends<'_>, ids: Vec<String>) -> Result<(), String> {
    backend.app().fetch_mod_data(ids);
    Ok(())
}

/// `subscribeToMods` on the Steam sidecar; `subscribedToMods` follows when the downloads started.
#[tauri::command]
#[specta::specta]
pub async fn app_workshop_subscribe(backend: Backends<'_>, ids: Vec<String>) -> Result<(), String> {
    backend.app().workshop_subscribe(ids);
    Ok(())
}

/// `unsubscribeToMod`: `name` only names the mod in a refusal.
#[tauri::command]
#[specta::specta]
pub async fn app_workshop_unsubscribe(backend: Backends<'_>, workshop_id: String, name: String) -> Result<(), String> {
    backend.app().workshop_unsubscribe(workshop_id, name);
    Ok(())
}

/// `forceModDownload` (`wait` false) and `forceDownloadMods` (`wait` true).
#[tauri::command]
#[specta::specta]
pub async fn app_workshop_download(backend: Backends<'_>, ids: Vec<String>, wait: bool) -> Result<(), String> {
    backend.app().workshop_download(ids, wait);
    Ok(())
}

/// `forceResubscribeMods`.
#[tauri::command]
#[specta::specta]
pub async fn app_workshop_force_resubscribe(backend: Backends<'_>, ids: Vec<String>) -> Result<(), String> {
    backend.app().workshop_force_resubscribe(ids);
    Ok(())
}

/// `repairOutdatedWorkshopMods`: `[workshop id, remote timestamp in ms]` per mod.
#[tauri::command]
#[specta::specta]
pub async fn app_workshop_repair(backend: Backends<'_>, requests: Vec<(String, f64)>) -> Result<(), String> {
    backend.app().workshop_repair(requests);
    Ok(())
}

/// `cancelWorkshopRepairAndResubscribeMods`.
#[tauri::command]
#[specta::specta]
pub async fn app_workshop_cancel_repair(backend: Backends<'_>, ids: Vec<String>) -> Result<(), String> {
    backend.app().workshop_cancel_repair(ids);
    Ok(())
}

/// `uploadMod` (no `workshop_id`) and `updateMod`.
#[tauri::command]
#[specta::specta]
pub async fn app_workshop_publish(backend: Backends<'_>, request: whmm_backend::app::WorkshopPublish) -> Result<(), String> {
    backend.app().workshop_publish(request);
    Ok(())
}

/// Resolve a Steam Community collection ID using the shared, bounded HTTP lookup.
#[tauri::command]
#[specta::specta]
pub async fn app_steam_collection_lookup(
    backend: Backends<'_>,
    collection_id: String,
    include_items: bool,
) -> MemberAnswer {
    let result = backend
        .app()
        .steam_collection_lookup_text(collection_id, include_items)
        .await
        .map_err(|error| error.message)?;
    Ok(member_answer(result))
}

fn staged_onnx_runtime() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    #[cfg(target_os = "linux")]
    return whmm_backend::app::staged_onnx_runtime(&exe.parent()?.to_string_lossy(), !tauri::is_dev());
    #[cfg(not(target_os = "linux"))]
    {
        let path = exe.parent()?.join("onnxruntime.dll");
        path.is_file().then(|| path.to_string_lossy().into_owned())
    }
}

/// List, stage, or save flows and read flow templates using the shared pack registry.
#[tauri::command]
#[specta::specta]
pub async fn app_manual_flow_pack(backend: Backends<'_>, request_json: String) -> MemberAnswer {
    backend.app().manual_flow_pack(&request_json).await.map(member_answer).map_err(|error| error.message)
}

/// Execute a graph in the editor and return its result and saved-file open requests.
#[tauri::command]
#[specta::specta]
pub async fn app_execute_manual_flow(backend: Backends<'_>, request_json: String, utc_offset_minutes: f64) -> MemberAnswer {
    backend.app().execute_manual_flow(&request_json, utc_offset_minutes, staged_onnx_runtime()).await
        .map(member_answer).map_err(|error| error.message)
}

/// Inspect ONNX models and bindings using the desktop runtime.
#[tauri::command]
#[specta::specta]
pub async fn app_inspect_manual_flow_onnx(backend: Backends<'_>, request_json: String) -> MemberAnswer {
    backend.app().inspect_manual_flow_onnx(&request_json, staged_onnx_runtime()).await
        .map(member_answer).map_err(|error| error.message)
}

fn parse_request<T: DeserializeOwned>(request_json: &str) -> Result<T, String> {
    serde_json::from_str(request_json).map_err(|error| error.to_string())
}

/// Start the shared launch orchestrator. The shim returns its run ID immediately; this command owns the rest of the run.
#[tauri::command]
#[specta::specta]
pub async fn app_start_game(backend: Backends<'_>, request_json: String) -> MemberAnswer {
    let result = backend.app().start_game(&request_json).await.map_err(|error| error.message)?;
    // After a launch nothing queued for the skills window is current any more.
    if serde_json::from_str::<serde_json::Value>(&result).is_ok_and(|value| value["started"] == true) {
        backend.app().skills_window(whmm_backend::app::feature::SkillsWindowEvent::Launched);
    }
    Ok(member_answer(result))
}

#[tauri::command]
#[specta::specta]
pub async fn app_terminate_game(backend: Backends<'_>) -> Result<(), String> {
    backend.app().terminate_game().await.map_err(|error| error.message)
}

#[tauri::command]
#[specta::specta]
pub async fn app_cancel_workshop_staging(backend: Backends<'_>, request_json: String) -> Result<(), String> {
    backend.app().cancel_workshop_staging(&request_json);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn app_skip_workshop_optimization(backend: Backends<'_>, request_json: String) -> Result<(), String> {
    backend.app().skip_workshop_optimization(&request_json);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn app_get_workshop_staging_info(backend: Backends<'_>) -> MemberAnswer {
    Ok(member_answer(backend.app().workshop_staging_folder_info().await.to_string()))
}

#[tauri::command]
#[specta::specta]
pub async fn app_clear_workshop_staging(backend: Backends<'_>) -> MemberAnswer {
    Ok(member_answer(backend.app().clear_workshop_staging_folder().await.to_string()))
}

#[tauri::command]
#[specta::specta]
pub async fn app_cancel_launch(backend: Backends<'_>) -> Result<(), String> {
    backend.cancel_launch();
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn app_set_enabled_mods(backend: Backends<'_>, mods_json: String) -> Result<(), String> {
    backend.app().set_enabled_mods(&mods_json).map_err(|error| error.message)
}

#[tauri::command]
#[specta::specta]
pub async fn app_workshop_optimizer_update(
    backend: Backends<'_>,
    options_json: String,
    compress_rigid_models: bool,
    optimize: bool,
    workshop_mod_staging_mode: String,
) -> Result<(), String> {
    if !optimize || backend.app().current_game_name() != "wh3" || workshop_mod_staging_mode != "copy" {
        return backend.app().workshop_optimizer_background_disable().await.map_err(|error| error.message);
    }
    use whmm_backend::workshop_optimizer::background::scheduler::{ContextArgs, UpdateArgs};
    use whmm_backend::workshop_optimizer::host_lines::WorkshopOptimizerOptions;
    use whmm_backend::workshop_optimizer::optimizer::WorkshopOptimizerOpenArgs;
    let options: WorkshopOptimizerOptions = parse_request(&options_json)?;
    let open_args = WorkshopOptimizerOpenArgs {
        handle_id: String::new(), game_folder_units: Vec::new(), cache_root_units: None,
        data_folder_units: Vec::new(), host_exe_units: Vec::new(), schema_path_units: None,
        user_data_units: Vec::new(), game: String::new(), vanilla_pack_names: Vec::new(),
        wvfc_generation: 0, options, compress_rigid_models, low_priority: true, parent_pid: None,
        load_order: Vec::new(),
    };
    backend.app().workshop_optimizer_background_context(ContextArgs { open_args, data_pack_names: Vec::new() }).await
        .map_err(|error| error.message)?;
    backend.app().workshop_optimizer_background_update(UpdateArgs { mods: None }).await
        .map_err(|error| error.message)
}

#[tauri::command]
#[specta::specta]
pub async fn app_workshop_optimizer_status(backend: Backends<'_>) -> Result<whmm_backend::workshop_optimizer::background::scheduler::StatusResult, String> {
    backend.app().workshop_optimizer_background_status().await.map_err(|error| error.message)
}

#[tauri::command]
#[specta::specta]
pub async fn app_workshop_optimizer_cancel(backend: Backends<'_>) -> Result<(), String> {
    backend.app().workshop_optimizer_background_cancel().await.map_err(|error| error.message)
}

#[tauri::command]
#[specta::specta]
pub async fn app_workshop_optimizer_run_now(backend: Backends<'_>) -> Result<whmm_backend::workshop_optimizer::background::scheduler::RunResult, String> {
    Ok(whmm_backend::workshop_optimizer::background::scheduler::RunResult {
        result: backend.app().optimize_workshop_now("tauri-main").await,
    })
}

#[tauri::command]
#[specta::specta]
pub async fn app_workshop_optimizer_stop(backend: Backends<'_>) -> Result<(), String> {
    backend.app().workshop_optimizer_background_stop().await.map_err(|error| error.message)
}

#[tauri::command]
#[specta::specta]
pub async fn app_workshop_optimizer_cache_info(backend: Backends<'_>) -> MemberAnswer {
    Ok(member_answer(backend.app().optimizer_cache_info().await.to_string()))
}

#[tauri::command]
#[specta::specta]
pub async fn app_workshop_optimizer_report(backend: Backends<'_>) -> Result<Option<String>, String> {
    backend.app().optimizer_run_report().await.map_err(|error| error.message)
}

#[tauri::command]
#[specta::specta]
pub async fn app_open_workshop_optimizer_report(backend: Backends<'_>, mod_name: String) -> MemberAnswer {
    let failure = match backend.app().optimizer_report_path(&mod_name) {
        Ok(path) => match open_shell_target(backend.inner(), "path", &path).await {
            Ok(()) => None,
            Err(error) => {
                backend.app().info_toast(&error);
                Some(error)
            }
        },
        Err(message) => Some(message),
    };
    let answer = match failure {
        None => serde_json::json!({"success": true}),
        Some(error) => serde_json::json!({"success": false, "error": error}),
    };
    Ok(member_answer(answer.to_string()))
}

#[tauri::command]
#[specta::specta]
pub async fn app_workshop_optimizer_clear_cache(backend: Backends<'_>, stop_background: bool) -> MemberAnswer {
    Ok(member_answer(backend.app().clear_optimizer_cache(stop_background).await.to_string()))
}

#[tauri::command]
#[specta::specta]
pub async fn app_visual_check_start(
    backend: Backends<'_>,
    mod_name: String,
    mod_path: String,
    dependency_paths_json: String,
) -> Result<whmm_backend::workshop_optimizer::visual_check::WorkshopVisualCheckStartResult, String> {
    let dependencies: Vec<String> = parse_request(&dependency_paths_json)?;
    backend.app().workshop_visual_check_start_for_mod(mod_name, mod_path, dependencies).await.map_err(|error| error.message)
}

#[tauri::command]
#[specta::specta]
pub async fn app_visual_check_cancel(backend: Backends<'_>) -> Result<(), String> {
    backend.app().workshop_visual_check_cancel().await.map_err(|error| error.message)
}

#[tauri::command]
#[specta::specta]
pub async fn app_visual_check_state(backend: Backends<'_>) -> Result<whmm_backend::workshop_optimizer::visual_check::WorkshopVisualCheckStateResult, String> {
    backend.app().workshop_visual_check_state().await.map_err(|error| error.message)
}

#[tauri::command]
#[specta::specta]
pub async fn app_visual_check_report_text(backend: Backends<'_>) -> Result<Option<String>, String> {
    use whmm_backend::workshop_optimizer::visual_check::WorkshopVisualCheckState;
    let state = backend.app().workshop_visual_check_state().await.map_err(|error| error.message)?;
    let WorkshopVisualCheckState::Done { report } = state.state else { return Ok(None) };
    std::fs::read_to_string(&report.report_path).map(Some).map_err(|error| error.to_string())
}

/// Return Rust's cached default DB table versions for the configured current game's vanilla DB pack.
#[tauri::command]
#[specta::specta]
pub async fn app_get_default_table_versions(backend: Backends<'_>) -> MemberAnswer {
    let game = backend.app().current_game_name();
    let Some(user_data) = backend.app().user_data_dir() else {
        return Ok(member_answer("{}".into()));
    };
    let Some(db_pack_path) = backend.app().current_vanilla_db_pack_path() else {
        return Ok(member_answer("{}".into()));
    };
    let schema = std::path::Path::new(&crate::schema_dir())
        .join(format!("schema_{game}.json.zst"))
        .to_string_lossy()
        .into_owned();
    let result = backend
        .app()
        .default_table_versions_text(game, db_pack_path, schema, user_data)
        .await
        .map_err(|error| error.message)?;
    let result: serde_json::Value = serde_json::from_str(&result).unwrap_or_default();
    Ok(member_answer(
        result
            .get("versions")
            .cloned()
            .unwrap_or_else(|| serde_json::json!({}))
            .to_string(),
    ))
}

/// Return the current game's ordered schema versions using the shared Rust schema service.
#[tauri::command]
#[specta::specta]
pub async fn app_get_schema_db_versions(backend: Backends<'_>) -> MemberAnswer {
    let game = backend.app().current_game_name();
    let schema = std::path::Path::new(&crate::schema_dir())
        .join(format!("schema_{game}.json.zst"))
        .to_string_lossy()
        .into_owned();
    let result = backend
        .app()
        .schema_db_versions_text(game, schema)
        .await
        .map_err(|error| error.message)?;
    let payload: serde_json::Value =
        serde_json::from_str(&result).map_err(|error| error.to_string())?;
    Ok(member_answer(
        payload
            .get("versions")
            .cloned()
            .unwrap_or_default()
            .to_string(),
    ))
}

/// Write renderer text outputs through the safe relative-path resolver.
#[tauri::command]
#[specta::specta]
pub async fn app_write_text_files(
    backend: Backends<'_>,
    base_directory: String,
    files_json: String,
) -> MemberAnswer {
    let files: serde_json::Value =
        serde_json::from_str(&files_json).map_err(|error| error.to_string())?;
    let result = backend
        .app()
        .write_text_files_text(base_directory, files)
        .await
        .map_err(|error| error.message)?;
    Ok(member_answer(result))
}

/// Viewer listener registration has completed; return the authoritative tabs to replay after a page reload.
#[tauri::command]
#[specta::specta]
pub async fn app_viewer_ready(
    app: AppHandle,
    window: WebviewWindow,
    backend: State<'_, Backend>,
) -> Result<whmm_backend::app::ViewerSessionSnapshot, String> {
    let label = window.label();
    let session = backend.app().viewer_ready(label);
    // Before anything that can fail: a page without these keeps the defaults and never saves a change.
    let _ = app.emit_to(
        label,
        "setViewerTableOptions",
        backend.app().viewer_table_options(),
    );
    let game = backend.app().current_game_name();
    let schema = crate::schema_dir();
    let schema_path = std::path::Path::new(&schema)
        .join(format!("schema_{game}.json.zst"))
        .to_string_lossy()
        .into_owned();
    let schema_json = backend
        .app()
        .schema_db_versions_text(game.clone(), schema_path)
        .await
        .map_err(|error| error.message)?;
    let schema: serde_json::Value =
        serde_json::from_str(&schema_json).map_err(|error| error.to_string())?;
    let _ = app.emit_to(
        label,
        "setDBNameToDBVersions",
        (
            schema.get("versions").cloned().unwrap_or_default(),
            schema.get("thatReference").cloned().unwrap_or_default(),
            schema.get("references").cloned().unwrap_or_default(),
        ),
    );
    let changes: serde_json::Value =
        serde_json::from_str(&backend.app().changes_since(0)).map_err(|error| error.to_string())?;
    let fields = changes.get("changes").cloned().unwrap_or_default();
    // Sent from the current value: `changes` holds only fields that were written, not a game left at its default.
    let _ = app.emit_to(label, "setCurrentGameNaive", &game);
    for (field, channel) in [
        ("startArgs", "setStartArgs"),
        ("currentLanguage", "setCurrentLanguage"),
        (
            "isFeaturesForModdersEnabled",
            "setIsFeaturesForModdersEnabled",
        ),
        ("moddersPrefix", "setModdersPrefix"),
        ("recentPackPaths", "setRecentPackPaths"),
    ] {
        if let Some(value) = fields.get(field) {
            let _ = app.emit_to(label, channel, value);
        }
    }
    for path in session.replay_order() {
        // Staging first: the page holds pack data back until it has the staged files.
        emit_viewer_staging(&app, &backend, label, &path).await;
        let _ = app.emit_to(label, "openModInViewer", &path);
    }
    Ok(session)
}

/// The staged edits Rust holds for a pack, for a viewer page that does not have the pack open.
async fn emit_viewer_staging(app: &AppHandle, backend: &Backend, label: &str, path: &str) {
    let Ok(text) = backend.app().viewer_staging_text(path.to_owned()).await else { return };
    let Ok(staging) = serde_json::from_str::<serde_json::Value>(&text) else { return };
    let report = serde_json::json!({"path": path, "files": staging["upserts"], "deleted": staging["deleted"]});
    let _ = app.emit_to(label, crate::sink::PACK_STAGING_CHANNEL, report);
}

/// The names, sizes and revisions of a pack's staged edits.
#[tauri::command]
#[specta::specta]
pub async fn app_viewer_pack_staging(backend: Backends<'_>, path: String) -> MemberAnswer {
    let result = backend
        .app()
        .viewer_staging_text(path)
        .await
        .map_err(|error| error.message)?;
    Ok(member_answer(result))
}

/// The rows of staged DB and LOC files, for a page that was only told their names.
#[tauri::command]
#[specta::specta]
pub async fn app_viewer_staged_view(backend: Backends<'_>, path: String, names_json: String) -> MemberAnswer {
    let names = serde_json::from_str::<Vec<String>>(&names_json).map_err(|error| error.to_string())?;
    let game = backend.app().current_game_name();
    let schema = crate::schema_dir();
    let schema_path = std::path::Path::new(&schema)
        .join(format!("schema_{game}.json.zst"))
        .to_string_lossy()
        .into_owned();
    let result = backend
        .app()
        .viewer_staged_view_text(path, schema_path, names)
        .await
        .map_err(|error| error.message)?;
    Ok(member_answer(result))
}

/// The native title of a viewer window: the active pack, and how many further tabs it has.
fn viewer_title(session: &whmm_backend::app::ViewerSessionSnapshot) -> String {
    let name = session
        .active_pack_path
        .as_deref()
        .and_then(|active| std::path::Path::new(active).file_name())
        .and_then(std::ffi::OsStr::to_str)
        .unwrap_or("WH3 Mod Manager Mod Viewer");
    let extra = session.open_pack_paths.len().saturating_sub(1);
    if extra > 0 {
        format!("{name} (+{extra} more)")
    } else {
        name.to_owned()
    }
}

/// Record the selected tab and return the session used to derive the native window title.
#[tauri::command]
#[specta::specta]
pub fn app_viewer_open_pack(
    window: WebviewWindow,
    backend: State<'_, Backend>,
    path: String,
) -> whmm_backend::app::ViewerSessionSnapshot {
    let session = backend.app().viewer_open_pack(window.label(), &path);
    let _ = window.set_title(&viewer_title(&session));
    session
}

/// Record a user-confirmed tab close; the last viewer window to close a pack drops its staged edits.
#[tauri::command]
#[specta::specta]
pub async fn app_viewer_close_pack(
    window: WebviewWindow,
    backend: Backends<'_>,
    path: String,
) -> Result<whmm_backend::app::ViewerSessionSnapshot, String> {
    let _opening = OPEN_VIEWER.lock().await;
    let session = backend
        .app()
        .viewer_close_pack(window.label(), &path)
        .await
        .map_err(|error| error.message)?;
    let _ = window.set_title(&viewer_title(&session));
    Ok(session)
}

/// Reset the calling viewer window's state when it closes (reloads do not call this).
#[tauri::command]
#[specta::specta]
pub fn app_viewer_window_closed(window: WebviewWindow, backend: State<'_, Backend>) {
    backend.app().viewer_window_closed(window.label());
}

/// Which viewer window a pack is opened in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum ViewerTarget {
    /// The one shared window.
    Shared,
    /// A window of its own for this pack.
    New,
    /// The calling window if it is a viewer, otherwise the shared one.
    Current,
}

/// Open or focus a pack viewer window, then update its active tab and native title.
#[tauri::command]
#[specta::specta]
pub async fn app_request_open_viewer(
    app: AppHandle,
    window: WebviewWindow,
    backend: State<'_, Backend>,
    user_data: State<'_, crate::user_data::UserDataDir>,
    path: String,
    target: ViewerTarget,
) -> Result<(), String> {
    // Never reused, so a late event of a closed window cannot reach a later one.
    static NEXT_OWN_WINDOW: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
    // Creating a WebView2 window must let the main thread service its callbacks.
    let _opening = OPEN_VIEWER.lock().await;
    let path = backend.app().viewer_pack_path(&path);
    backend.app().viewer_record_recent_pack(&path);
    let label = match target {
        ViewerTarget::Shared => VIEWER_WINDOW.to_owned(),
        ViewerTarget::Current => viewer_label(&window).unwrap_or(VIEWER_WINDOW).to_owned(),
        ViewerTarget::New => backend
            .app()
            .viewer_window_for(&path)
            .filter(|label| app.get_webview_window(label).is_some())
            .unwrap_or_else(|| {
                let number = NEXT_OWN_WINDOW.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                format!("{VIEWER_WINDOW}-{number}")
            }),
    };
    let was_open = backend.app().viewer_has_pack(&label, &path);
    let session = backend.app().viewer_open_pack(&label, &path);
    let title = viewer_title(&session);
    if let Some(window) = app.get_webview_window(&label) {
        window
            .set_title(&title)
            .map_err(|error| error.to_string())?;
        window.set_focus().map_err(|error| error.to_string())?;
        // A page that is not listening yet is told all of this again by `app_viewer_ready`.
        if session.ready && !was_open {
            emit_viewer_staging(&app, &backend, &label, &path).await;
        }
        let _ = window.emit_to(window.label(), "openModInViewer", &path);
        return Ok(());
    }
    let window = match build_viewer_window(&app, &user_data.0, &label, &title) {
        Ok(window) => window,
        Err(error) => {
            backend.app().viewer_window_closed(&label);
            return Err(error);
        }
    };
    if target == ViewerTarget::New {
        backend.app().viewer_set_opened_for(&label, &path);
    }
    crate::show_built(&window);
    let _ = window.emit_to(window.label(), "openModInViewer", path);
    Ok(())
}

fn build_viewer_window(app: &AppHandle, user_data: &std::path::Path, label: &str, title: &str) -> Result<WebviewWindow, String> {
    let window = tauri::WebviewWindowBuilder::new(app, label, tauri::WebviewUrl::App("viewer/index.html".into()))
        .title(title)
        .data_directory(crate::user_data::webview_data_dir(user_data))
        .inner_size(1280.0, 900.0)
        .decorations(cfg!(target_os = "macos"))
        .visible(false)
        .background_color(crate::BACKGROUND)
        .initialization_script(crate::asset_base_script());
    // Not the builder of the tree windows: the viewer keeps Tauri's native file drops.
    finish_window(app, window)?.build().map_err(|error| error.to_string())
}

// ---- The file actions on mods (T9e): `whmm-backend` `app/mod_actions.rs`; the main window only ----

/// `copyToData`: `None` is every listed pack outside data.
#[tauri::command]
#[specta::specta]
pub async fn app_copy_to_data(backend: Backends<'_>, paths: Option<Vec<String>>) -> Result<(), String> {
    backend.app().copy_to_data(paths).await;
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn app_copy_to_data_as_symbolic_link(backend: Backends<'_>, paths: Option<Vec<String>>) -> Result<(), String> {
    backend.app().copy_to_data_as_symbolic_link(paths).await;
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn app_copy_mod_to_data(backend: Backends<'_>, path: String) -> Result<(), String> {
    backend.app().copy_mod_to_data(path).await;
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn app_clean_data(backend: Backends<'_>) -> Result<(), String> {
    backend.app().clean_data().await;
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn app_clean_symbolic_links_in_data(backend: Backends<'_>) -> Result<(), String> {
    backend.app().clean_symbolic_links_in_data().await;
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn app_delete_pack(backend: Backends<'_>, path: String) -> Result<(), String> {
    backend.app().delete_pack(path).await;
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn app_fake_update_pack(backend: Backends<'_>, path: String, name: String) -> Result<(), String> {
    backend.app().back_up_pack(path, name, true).await;
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn app_make_pack_backup(backend: Backends<'_>, path: String, name: String) -> Result<(), String> {
    backend.app().back_up_pack(path, name, false).await;
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn app_copy_mods_to_new_custom_folder(
    backend: Backends<'_>,
    destination_path: String,
    mod_paths: Vec<String>,
    overwrite: bool,
) -> MemberAnswer {
    let answer = backend.app().copy_mods_to_new_custom_folder(destination_path, mod_paths, overwrite).await;
    Ok(member_answer(answer))
}

#[tauri::command]
#[specta::specta]
pub async fn app_sync_workshop_mods_to_custom_folder(
    backend: Backends<'_>,
    custom_source_id: String,
    enabled_workshop_mod_names: Vec<String>,
) -> MemberAnswer {
    let answer =
        backend.app().sync_workshop_mods_to_custom_folder(custom_source_id, enabled_workshop_mod_names).await;
    Ok(member_answer(answer))
}

/// `getDataFolder`.
#[tauri::command]
#[specta::specta]
pub async fn app_get_data_folder(backend: Backends<'_>) -> Result<Option<String>, String> {
    Ok(backend.app().data_folder())
}

/// `readMods`: analyses enabled pack indexes and answers with paths the caller still needs to read fully.
#[tauri::command]
#[specta::specta]
pub async fn app_read_mods(
    backend: Backends<'_>,
    mods: Vec<whmm_backend::app::ReadModArg>,
    skip_collision_check: bool,
    can_use_customizable_cache: bool,
) -> Result<Vec<String>, String> {
    Ok(backend
        .app()
        .read_mods(mods, skip_collision_check, can_use_customizable_cache)
        .await)
}

/// `getCustomizableMods`: refreshes the renderer-owned customizable table map through the shared Rust app state.
#[tauri::command]
#[specta::specta]
pub async fn app_get_customizable_mods(
    backend: Backends<'_>,
    paths: Vec<String>,
    tables: Vec<String>,
) -> Result<(), String> {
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
pub async fn app_get_list_of_packs_in_save(
    backend: Backends<'_>,
    save_name: String,
) -> Result<Vec<String>, String> {
    Ok(backend.app().packs_in_save(&save_name).await)
}

/// `getCustomModFolderStatuses`: `{ path: isFolder }` JSON.
#[tauri::command]
#[specta::specta]
pub async fn app_custom_mod_folder_statuses(
    backend: Backends<'_>,
    paths: Vec<String>,
) -> Result<String, String> {
    Ok(backend.app().custom_mod_folder_statuses(&paths))
}

/// `updateCustomModSources` (the request and the answer as JSON text).
#[tauri::command]
#[specta::specta]
pub async fn app_update_custom_mod_sources(
    backend: Backends<'_>,
    json: String,
) -> Result<String, String> {
    backend
        .app()
        .update_custom_mod_sources(&json)
        .await
        .map_err(|e| e.message)
}

// ---- Game logs (T2b): thin wrappers over `whmm_backend::app` ------------------------------------------------------------

/// `gameLogList`.
#[tauri::command]
#[specta::specta]
pub async fn app_game_log_list(
    backend: Backends<'_>,
) -> Result<whmm_backend::app::GameLogListResult, String> {
    Ok(backend.app().game_log_list().await)
}

/// `gameLogOpen`: the log's lines now, `gameLogAppend` events after. The newest open wins.
#[tauri::command]
#[specta::specta]
pub async fn app_game_log_open(
    backend: Backends<'_>,
    path: Option<String>,
) -> Result<whmm_backend::app::GameLogOpenResult, String> {
    Ok(backend.app().game_log_open(path).await)
}

/// `gameLogClose`.
#[tauri::command]
#[specta::specta]
pub async fn app_game_log_close(
    backend: Backends<'_>,
) -> Result<whmm_backend::app::GameLogDone, String> {
    Ok(backend.app().game_log_close())
}

/// The main window's renderer is ready for the CLI and MCP (`sendAppControlReady`). The one main webview is page 1.
#[tauri::command]
#[specta::specta]
pub fn app_control_ready(backend: Backends<'_>) {
    backend.app().app_control_ready(crate::MAIN_PAGE_SOURCE);
}

/// The main page has its first state (`sendMainPageReady`), with or without a game folder. It takes game requests of
/// later launches from now on. On Linux the launcher also takes the start for good, and a later web process death
/// reloads the window.
#[tauri::command]
#[specta::specta]
pub fn app_main_page_ready(backend: Backends<'_>) {
    backend.app().set_game_requests_ready(true);
    #[cfg(target_os = "linux")]
    crate::linux::main_page_ready();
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
pub async fn app_game_log_stop_watching(
    backend: Backends<'_>,
) -> Result<whmm_backend::app::GameLogDone, String> {
    Ok(backend.app().game_log_stop_watching())
}

/// `gameLogSearch`.
#[tauri::command]
#[specta::specta]
pub async fn app_game_log_search(
    backend: Backends<'_>,
    request: whmm_backend::app::GameLogSearchArgs,
) -> Result<whmm_backend::app::GameLogSearchResult, String> {
    Ok(backend.app().game_log_search(request).await)
}

/// `gameLogScriptMods`.
#[tauri::command]
#[specta::specta]
pub async fn app_game_log_script_mods(
    backend: Backends<'_>,
    scripts: Vec<String>,
) -> Result<std::collections::HashMap<String, Vec<String>>, String> {
    Ok(backend.app().game_log_script_mods(scripts).await)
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
        backend
            .app()
            .set_content_folder(game.as_deref(), &path.to_string_lossy())
            .await;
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
        backend
            .app()
            .set_game_folder(game.as_deref(), &path.to_string_lossy())
            .await;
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
pub async fn app_get_visuals_units_data(
    backend: Backends<'_>,
    mods: Vec<whmm_backend::app::feature::ModArg>,
) -> MemberAnswer {
    Ok(member_answer(
        backend.app().visuals_units_data_text(mods).await,
    ))
}

/// `getVisualsUnitParts`.
#[tauri::command]
#[specta::specta]
pub async fn app_get_visuals_unit_parts(
    backend: Backends<'_>,
    mods: Vec<whmm_backend::app::feature::ModArg>,
) -> MemberAnswer {
    Ok(member_answer(
        backend.app().unit_viewer_parts_text(mods).await,
    ))
}

/// `getUnitViewerCatalog`.
#[tauri::command]
#[specta::specta]
pub async fn app_get_unit_viewer_catalog(
    backend: Backends<'_>,
    mods: Vec<whmm_backend::app::feature::ModArg>,
) -> MemberAnswer {
    Ok(member_answer(
        backend.app().unit_viewer_catalog_text(mods).await,
    ))
}

/// `getUnitViewerModVariants`.
#[tauri::command]
#[specta::specta]
pub async fn app_get_unit_viewer_mod_variants(
    backend: Backends<'_>,
    session_id: String,
    unit_key: String,
) -> MemberAnswer {
    Ok(member_answer(
        backend
            .app()
            .unit_viewer_mod_variants_text(&session_id, &unit_key)
            .await,
    ))
}

/// `getUnitViewerLookChanges`.
#[tauri::command]
#[specta::specta]
pub async fn app_get_unit_viewer_look_changes(
    backend: Backends<'_>,
    session_id: String,
) -> MemberAnswer {
    Ok(member_answer(
        backend
            .app()
            .unit_viewer_look_changes_text(&session_id)
            .await,
    ))
}

/// `getUnitViewerLookSides`.
#[tauri::command]
#[specta::specta]
pub async fn app_get_unit_viewer_look_sides(
    backend: Backends<'_>,
    session_id: String,
    unit_key: String,
    mod_paths: Vec<String>,
) -> MemberAnswer {
    Ok(member_answer(
        backend
            .app()
            .unit_viewer_look_sides_text(&session_id, &unit_key, mod_paths)
            .await,
    ))
}

/// `getUnitViewerDetails`.
#[tauri::command]
#[specta::specta]
pub async fn app_get_unit_viewer_details(
    backend: Backends<'_>,
    session_id: String,
    unit_key: String,
) -> MemberAnswer {
    Ok(member_answer(
        backend
            .app()
            .unit_viewer_details_text(&session_id, &unit_key)
            .await,
    ))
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
    Ok(member_answer(
        backend
            .app()
            .unit_viewer_bin_clips_text(
                &session_id,
                &table_name,
                profile.map(serde_json::Value::from),
            )
            .await,
    ))
}

/// `getUnitViewerSkeletonAnim`.
#[tauri::command]
#[specta::specta]
pub async fn app_get_unit_viewer_skeleton_anim(
    backend: Backends<'_>,
    session_id: String,
    asset_path: String,
) -> MemberAnswer {
    Ok(member_answer(
        backend
            .app()
            .unit_viewer_skeleton_anim_text(&session_id, &asset_path)
            .await,
    ))
}

/// `getUnitViewerVariantMeshCatalog`.
#[tauri::command]
#[specta::specta]
pub async fn app_get_unit_viewer_variant_mesh_catalog(
    backend: Backends<'_>,
    session_id: String,
    asset_path: String,
) -> MemberAnswer {
    Ok(member_answer(
        backend
            .app()
            .unit_viewer_vmd_catalog_text(&session_id, &asset_path)
            .await,
    ))
}

/// `getVisualsVariantMeshCatalog`.
#[tauri::command]
#[specta::specta]
pub async fn app_get_visuals_variant_mesh_catalog(
    backend: Backends<'_>,
    session_id: String,
    asset_path: String,
) -> MemberAnswer {
    Ok(member_answer(
        backend
            .app()
            .visuals_vmd_catalog_text(&session_id, &asset_path)
            .await,
    ))
}

/// `prewarmUnitViewerAssets`.
#[tauri::command]
#[specta::specta]
pub async fn app_prewarm_unit_viewer_assets(
    backend: Backends<'_>,
    session_id: String,
    asset_paths: Vec<String>,
) -> MemberAnswer {
    Ok(member_answer(
        backend
            .app()
            .unit_viewer_prewarm_text(&session_id, asset_paths)
            .await,
    ))
}

/// `readVariantMeshDefinition`.
#[tauri::command]
#[specta::specta]
pub async fn app_read_variant_mesh_definition(
    backend: Backends<'_>,
    session_id: String,
    file_name: String,
) -> MemberAnswer {
    Ok(member_answer(
        backend
            .app()
            .visuals_read_vmd_text(&session_id, &file_name)
            .await,
    ))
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
    Ok(member_answer(
        backend
            .app()
            .visuals_search_text(&session_id, &query, value(offset), value(limit))
            .await,
    ))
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
    Ok(member_answer(
        backend
            .app()
            .open_in_asset_editor_text(
                &session_id,
                &pack_internal_path,
                &mode,
                preferred_pack_path.as_deref(),
            )
            .await,
    ))
}

/// `extractVisualsFilesToDirectory` (the folder was picked by `selectDirectory`).
#[tauri::command]
#[specta::specta]
pub async fn app_extract_visuals_files_to_directory(
    backend: Backends<'_>,
    args: whmm_backend::app::feature::ExtractArgs,
) -> MemberAnswer {
    Ok(member_answer(
        backend.app().visuals_extract_text(args).await,
    ))
}

// ---- DB Clone (T5) ----

/// Builds the DB Clone reference tree using the shared Rust engine.
#[tauri::command]
#[specta::specta]
pub async fn app_db_clone_tree(
    backend: Backends<'_>,
    args_json: String,
) -> Result<String, String> {
    backend.app().db_clone_tree(&args_json).await.map_err(|error| error.message)
}

/// Finds indirect DB Clone references using the shared Rust engine.
#[tauri::command]
#[specta::specta]
pub async fn app_db_clone_indirect_refs(
    backend: Backends<'_>,
    args_json: String,
) -> Result<String, String> {
    backend.app().db_clone_indirect_refs(&args_json).await.map_err(|error| error.message)
}

/// Executes DB Clone using dispatcher-scoped progress and cancellation.
#[tauri::command]
#[specta::specta]
pub async fn app_db_clone_execute(
    backend: Backends<'_>,
    args_json: String,
    request_id: Option<String>,
) -> Result<String, String> {
    match backend.app().db_clone_execute(&args_json, request_id.as_deref()).await {
        Ok(result) => Ok(result),
        // The shim sees only a message, so the wording of `describeDBCloneSaveError` for a full disk is made here.
        Err(error) if error.code == "PACK_DISK_FULL" => Ok(serde_json::json!({"status": "error", "error": "Not enough free disk space to write the DB Clone pack. Free some space and try again."}).to_string()),
        Err(error) => Err(error.message),
    }
}

/// Cancels one in-flight DB Clone request.
#[tauri::command]
#[specta::specta]
pub fn app_db_clone_cancel(backend: Backends<'_>, request_id: String) {
    backend.cancel(&request_id);
}

/// Runs one of the pack viewer's table tools (`src/dbTableTools`).
#[tauri::command]
#[specta::specta]
pub async fn app_db_table_tool(
    backend: Backends<'_>,
    request_json: String,
) -> Result<String, String> {
    backend.app().db_table_tool(&request_json).await.map_err(|error| error.message)
}

// ---- Pack compression ----

#[tauri::command]
#[specta::specta]
pub async fn app_compression_analysis(backend: Backends<'_>, args_json: String) -> Result<String, String> {
    backend.app().compression_analysis_json(&args_json).await.map_err(|error| error.message)
}

#[tauri::command]
#[specta::specta]
pub async fn app_compress_pack(backend: Backends<'_>, args_json: String) -> Result<String, String> {
    backend.app().compress_pack_json(&args_json).await.map_err(|error| error.message)
}

#[tauri::command]
#[specta::specta]
pub fn app_cancel_compression_analysis(backend: Backends<'_>, request_id: String) {
    backend.cancel(&request_id);
}

// ---- Buildings, Ancillaries and campaign map (T3d) ----

/// `getBuildingsCatalog`.
#[tauri::command]
#[specta::specta]
pub async fn app_get_buildings_catalog(
    backend: Backends<'_>,
    args: whmm_backend::app::feature::AppBuildingsCatalogArgs,
) -> MemberAnswer {
    Ok(member_answer(
        backend
            .app()
            .buildings_catalog_text(args.mods, args.pending_rows)
            .await,
    ))
}

/// `getBuildingsRegionView`.
#[tauri::command]
#[specta::specta]
pub async fn app_get_buildings_region_view(
    backend: Backends<'_>,
    args: whmm_backend::app::feature::AppBuildingsRegionArgs,
) -> MemberAnswer {
    Ok(member_answer(
        backend
            .app()
            .buildings_region_view_text(args.mods, args.query, args.pending_rows)
            .await,
    ))
}

/// `getBuildingsLandmarks`.
#[tauri::command]
#[specta::specta]
pub async fn app_get_buildings_landmarks(
    backend: Backends<'_>,
    args: whmm_backend::app::feature::AppBuildingsLandmarksArgs,
) -> MemberAnswer {
    Ok(member_answer(
        backend
            .app()
            .buildings_landmarks_text(args.mods, args.query)
            .await,
    ))
}

/// `getBuildingsCaiRows`.
#[tauri::command]
#[specta::specta]
pub async fn app_get_buildings_cai_rows(
    backend: Backends<'_>,
    args: whmm_backend::app::feature::AppBuildingsCaiArgs,
) -> MemberAnswer {
    Ok(member_answer(
        backend
            .app()
            .buildings_cai_rows_text(args.mods, &args.chain_key, args.pending_rows)
            .await,
    ))
}

/// `getAncillariesCatalog`.
#[tauri::command]
#[specta::specta]
pub async fn app_get_ancillaries_catalog(
    backend: Backends<'_>,
    args: whmm_backend::app::feature::AppAncillariesCatalogArgs,
) -> MemberAnswer {
    Ok(member_answer(
        backend
            .app()
            .ancillaries_catalog_text(args.mods, args.pending_rows)
            .await,
    ))
}

/// `getAncillariesDetail`.
#[tauri::command]
#[specta::specta]
pub async fn app_get_ancillaries_detail(
    backend: Backends<'_>,
    args: whmm_backend::app::feature::AppAncillariesDetailArgs,
) -> MemberAnswer {
    Ok(member_answer(
        backend
            .app()
            .ancillaries_detail_text(args.mods, &args.key, args.pending_rows)
            .await,
    ))
}

// ---- Skills and Technology (T8b) -------------------------------------------------------------------------------

/// `requestSkillsData`.
#[tauri::command]
#[specta::specta]
pub async fn app_skills_request_data(backend: Backends<'_>, mods: Vec<whmm_backend::app::feature::ModArg>) -> Result<(), String> {
    backend.app().skills_request_data(mods).await.map_err(|error| error.message)
}

/// The cached part of `requestOpenSkillsWindow`.
#[tauri::command]
#[specta::specta]
pub async fn app_skills_show_cached(backend: Backends<'_>, mods: Vec<whmm_backend::app::feature::ModArg>) -> Result<bool, String> {
    backend.app().skills_show_cached(mods).await.map_err(|error| error.message)
}

/// `getSkillsForSubtype`.
#[tauri::command]
#[specta::specta]
pub async fn app_skills_for_subtype(backend: Backends<'_>, args: whmm_backend::app::feature::AppSkillsForSubtypeArgs) -> Result<(), String> {
    backend
        .app()
        .skills_for_subtype(&args.subtype, args.subtype_index, args.request_id.as_deref(), args.enabled_mods)
        .await
        .map_err(|error| error.message)
}

/// `prefetchSkillsForSubtype`.
#[tauri::command]
#[specta::specta]
pub async fn app_skills_prefetch(backend: Backends<'_>, args: whmm_backend::app::feature::AppSubtypeArgs) -> MemberAnswer {
    let text = backend.app().skills_prefetch(&args.subtype, args.subtype_index).await;
    Ok(member_answer(text.unwrap_or_else(|| "null".to_owned())))
}

/// `setSkillsSelection`.
#[tauri::command]
#[specta::specta]
pub async fn app_skills_set_selection(backend: Backends<'_>, args: whmm_backend::app::feature::AppSubtypeArgs) -> Result<(), String> {
    backend.app().skills_set_selection(&args.subtype, args.subtype_index);
    Ok(())
}

/// `createNewSkillTree`.
#[tauri::command]
#[specta::specta]
pub async fn app_skills_create_tree(backend: Backends<'_>, args: whmm_backend::app::feature::AppSkillsCreateTreeArgs) -> Result<(), String> {
    backend.app().skills_create_tree(&args.subtype, args.enabled_mods).await.map_err(|error| error.message)
}

/// `getSkillsEditorData`.
#[tauri::command]
#[specta::specta]
pub async fn app_skills_editor_data(backend: Backends<'_>) -> MemberAnswer {
    let text = backend.app().skills_editor_data_text().await.map_err(|error| error.message)?;
    Ok(member_answer(text.unwrap_or_else(|| "null".to_owned())))
}

/// `requestOpenSkillsWindow`: focuses the open window; else queues the last selection (or starts the build) and makes it.
#[tauri::command]
#[specta::specta]
pub async fn app_request_open_skills_window(
    app: AppHandle,
    backend: State<'_, Backend>,
    user_data: State<'_, crate::user_data::UserDataDir>,
    mods: Vec<whmm_backend::app::feature::ModArg>,
) -> Result<(), String> {
    // One window when the request comes twice before it exists.
    static OPENING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _opening = OPENING.lock().await;
    if let Some(window) = app.get_webview_window(SKILLS_WINDOW) {
        return window.set_focus().map_err(|error| error.to_string());
    }
    // With a usable model the selection is queued before the window is made; without one the window opens at once and
    // the data follows.
    let cached = backend.app().skills_show_cached(mods.clone()).await.unwrap_or_else(|error| {
        log::warn!("getSkillsForSubtype failed: {}", error.message);
        true
    });
    if !cached {
        let backend = backend.inner().clone();
        tauri::async_runtime::spawn(async move {
            if let Err(error) = backend.app().skills_request_data(mods).await {
                log::warn!("getSkillsData failed: {}", error.message);
            }
        });
    }
    tree_window(&app, &backend, &user_data.0, SKILLS_WINDOW, "skills/index.html", "WH3 Mod Manager Mod Viewer")
}

/// `requestOpenTechTreesWindow` (WH3 only).
#[tauri::command]
#[specta::specta]
pub async fn app_request_open_tech_trees_window(
    app: AppHandle,
    backend: State<'_, Backend>,
    user_data: State<'_, crate::user_data::UserDataDir>,
) -> Result<(), String> {
    static OPENING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _opening = OPENING.lock().await;
    if backend.app().current_game_name() != "wh3" {
        return Ok(());
    }
    if let Some(window) = app.get_webview_window(TECH_TREES_WINDOW) {
        return window.set_focus().map_err(|error| error.to_string());
    }
    tree_window(&app, &backend, &user_data.0, TECH_TREES_WINDOW, "tech_trees/index.html", "WH3 Mod Manager Tech Trees")
}

/// What every secondary window has: the browser arguments, no browser context menu (release) and the app's icon.
fn finish_window<'a>(
    app: &'a AppHandle,
    mut window: tauri::WebviewWindowBuilder<'a, tauri::Wry, AppHandle>,
) -> Result<tauri::WebviewWindowBuilder<'a, tauri::Wry, AppHandle>, String> {
    // WebView2 windows that share a data folder must be made with the same browser arguments.
    if let Some(args) = crate::browser_args() {
        window = window.additional_browser_args(args);
    }
    if !tauri::is_dev() {
        window = window.initialization_script(crate::NO_CONTEXT_MENU);
    }
    if let Some(icon) = app.default_window_icon() {
        window = window.icon(icon.clone()).map_err(|error| error.to_string())?;
    }
    Ok(window)
}

fn tree_window(
    app: &AppHandle,
    backend: &Backend,
    user_data: &std::path::Path,
    label: &str,
    page: &str,
    title: &str,
) -> Result<(), String> {
    let backend = backend.clone();
    let mut window = tauri::WebviewWindowBuilder::new(app, label, tauri::WebviewUrl::App(page.into()))
        .title(title)
        .data_directory(crate::user_data::webview_data_dir(user_data))
        .inner_size(1280.0, 900.0)
        .decorations(cfg!(target_os = "macos"))
        .visible(false)
        .background_color(crate::BACKGROUND)
        // The skill and technology trees drag their nodes with HTML5 drag and drop.
        .disable_drag_drop_handler()
        .initialization_script(crate::asset_base_script())
        .on_new_window(move |url, _| {
            if matches!(url.scheme(), "http" | "https") {
                let backend = backend.clone();
                tauri::async_runtime::spawn(async move {
                    if let Err(error) = open_shell_target(&backend, "url", url.as_str()).await {
                        log::warn!("Could not open external URL: {error}");
                    }
                });
            }
            tauri::webview::NewWindowResponse::Deny
        });
    window = finish_window(app, window)?;
    let window = window.build().map_err(|error| error.to_string())?;
    crate::show_built(&window);
    Ok(())
}

/// `skillsAreReady` and `techTreesAreReady`: the calling window listens.
#[tauri::command]
#[specta::specta]
pub async fn app_tree_window_ready(window: WebviewWindow, backend: Backends<'_>) -> Result<(), String> {
    let target = match window.label() {
        SKILLS_WINDOW => whmm_backend::WindowTarget::Skills,
        TECH_TREES_WINDOW => whmm_backend::WindowTarget::TechTrees,
        other => return Err(format!("{other} is not a tree window")),
    };
    backend.app().tree_window_ready(target);
    Ok(())
}

/// `saveSkillsPack`.
#[tauri::command]
#[specta::specta]
pub async fn app_save_skills_pack(backend: Backends<'_>, data_json: String, now_ms: f64) -> Result<whmm_backend::app::feature::SaveResult, String> {
    Ok(backend.app().save_skills(whmm_backend::app::feature::SaveKind::Pack, data_json, now_ms).await)
}

/// `saveSkillsChanges`.
#[tauri::command]
#[specta::specta]
pub async fn app_save_skills_changes(backend: Backends<'_>, data_json: String, now_ms: f64) -> Result<whmm_backend::app::feature::SaveResult, String> {
    Ok(backend.app().save_skills(whmm_backend::app::feature::SaveKind::Changes, data_json, now_ms).await)
}

/// `getTechnologyNodeSets`.
#[tauri::command]
#[specta::specta]
pub async fn app_tech_node_sets(backend: Backends<'_>, args: whmm_backend::app::feature::AppTechArgs) -> MemberAnswer {
    Ok(member_answer(backend.app().tech_node_sets_text(args.mods).await.map_err(|error| error.message)?))
}

/// `getTechnologyTree`.
#[tauri::command]
#[specta::specta]
pub async fn app_tech_tree(backend: Backends<'_>, args: whmm_backend::app::feature::AppTechTreeArgs) -> MemberAnswer {
    let text = backend.app().tech_tree_text(&args.set_key, args.mods).await.map_err(|error| error.message)?;
    Ok(member_answer(text.unwrap_or_else(|| "null".to_owned())))
}

/// `getTechnologyModelKey`.
#[tauri::command]
#[specta::specta]
pub async fn app_tech_model_key(backend: Backends<'_>, args: whmm_backend::app::feature::AppTechArgs) -> Result<Option<String>, String> {
    backend.app().tech_model_key(args.mods).await.map_err(|error| error.message)
}

/// `getTechnologyCatalog`.
#[tauri::command]
#[specta::specta]
pub async fn app_tech_catalog(backend: Backends<'_>, args: whmm_backend::app::feature::AppTechArgs) -> MemberAnswer {
    let text = backend.app().tech_catalog_text(args.mods).await.map_err(|error| error.message)?;
    Ok(member_answer(text.unwrap_or_else(|| "null".to_owned())))
}

/// `saveTechnologyPack`.
#[tauri::command]
#[specta::specta]
pub async fn app_save_technology_pack(backend: Backends<'_>, data_json: String, now_ms: f64, mods: Option<Vec<whmm_backend::app::feature::ModArg>>) -> Result<whmm_backend::app::feature::SaveResult, String> {
    Ok(backend.app().save_technology(whmm_backend::app::feature::SaveKind::Pack, data_json, now_ms, mods).await)
}

/// `saveTechnologyChanges`.
#[tauri::command]
#[specta::specta]
pub async fn app_save_technology_changes(backend: Backends<'_>, data_json: String, now_ms: f64, mods: Option<Vec<whmm_backend::app::feature::ModArg>>) -> Result<whmm_backend::app::feature::SaveResult, String> {
    Ok(backend.app().save_technology(whmm_backend::app::feature::SaveKind::Changes, data_json, now_ms, mods).await)
}

/// `getEsfMap`.
#[tauri::command]
#[specta::specta]
pub async fn app_get_esf_map(
    backend: Backends<'_>,
    mods: Vec<whmm_backend::app::feature::ModArg>,
    campaign: Option<String>,
) -> MemberAnswer {
    Ok(member_answer(
        backend.app().esf_map_text(mods, campaign).await,
    ))
}

/// Process-wide smoke state. `path` is the `WHMM_TAURI_SMOKE` result file.
pub struct SmokeState {
    path: Option<PathBuf>,
    started: Instant,
    done: Mutex<bool>,
}

impl SmokeState {
    pub fn from_env() -> Self {
        let path = std::env::var_os("WHMM_TAURI_SMOKE")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        Self {
            path,
            started: Instant::now(),
            done: Mutex::new(false),
        }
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
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub t5_verified: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub trees_verified: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub viewer_verified: Option<bool>,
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

/// Smoke only: the synthetic game folder becomes the current game's.
#[tauri::command]
#[specta::specta]
pub async fn smoke_use_game_folder(backend: Backends<'_>, smoke: State<'_, std::sync::Arc<SmokeState>>) -> Result<(), String> {
    let dir = std::env::var("WHMM_TAURI_SMOKE_GAME_DIR").ok().filter(|_| smoke.enabled());
    let dir = dir.ok_or("smoke mode is off")?;
    backend.app().set_game_folder(None, &dir).await;
    Ok(())
}

/// Smoke only: a secondary window tells the main window what it received.
#[tauri::command]
#[specta::specta]
pub fn smoke_window_report(
    window: WebviewWindow,
    smoke: State<'_, std::sync::Arc<SmokeState>>,
    detail_json: String,
) -> Result<(), String> {
    if !smoke.enabled() {
        return Err("smoke mode is off".into());
    }
    let message = serde_json::json!({"label": window.label(), "detail": detail_json});
    window.emit_to("main", SMOKE_WINDOW_EVENT, message).map_err(|error| error.to_string())
}

/// Smoke only: tells the main window that another window is gone.
pub fn smoke_window_closed(app: &AppHandle, label: &str) {
    if app.try_state::<std::sync::Arc<SmokeState>>().is_some_and(|smoke| smoke.enabled()) && label != "main" {
        let _ = app.emit_to("main", SMOKE_WINDOW_EVENT, serde_json::json!({"label": label, "closed": true}));
    }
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
    let handshake_ok = [
        "setIsDev",
        "setStartArgs",
        "setIsAdmin",
        "setCanCreateSymbolicLinks",
    ]
    .iter()
    .all(|channel| report.handshake_events.iter().any(|seen| seen == channel));
    let ok = report.mounted
        && report.app_info_ok
        && report.pong_received
        && report.errors.is_empty()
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

    #[test]
    fn only_web_links_are_opened_outside_the_app() {
        for url in ["http://a", "https://a.example/x?y=1", "HTTPS://A"] {
            assert!(is_web_link(url), "{url}");
        }
        for url in ["file:///C:/x", "steam://run/1", "javascript:alert(1)", "ftp://a", "https:/a", " https://a", "C:\\x", "", "http\u{e9}://"] {
            assert!(!is_web_link(url), "{url}");
        }
    }

    /// The member answer goes out as the JSON body with exactly the text it was given: no second encoding, no change of
    /// localised text or of U+2028/U+2029 (valid in JSON; the page's `response.json()` decodes them).
    #[test]
    fn member_answers_send_the_text_unchanged_as_a_json_body() {
        let text = "{\"success\":true,\"name\":\"K\u{f6}nigsm\u{f6}rder \u{2028} \u{2029} \u{65e5}\u{672c}\u{8a9e} \u{1f409}\",\"q\":\"a\\\"b\\\\c\"}";
        let body = member_answer(text.to_owned()).body().expect("body");
        assert!(
            matches!(&body, InvokeResponseBody::Json(sent) if sent == text),
            "{body:?}"
        );
        let empty = member_answer(String::new()).body().expect("body");
        assert!(matches!(&empty, InvokeResponseBody::Json(sent) if sent.is_empty()));
    }
}
