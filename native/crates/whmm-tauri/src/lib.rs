//! WHMM Tauri shell: the windows and webview commands around `whmm-backend`; the renderer reaches them through the
//! `window.api` shim (docs/NATIVE.md).
pub mod commands;
mod asset_frame;
mod asset_host;
pub mod dialogs;
#[cfg(target_os = "linux")]
mod linux;
pub mod platform;
pub mod sink;
mod update;
pub mod user_data;
#[cfg(windows)]
mod web_process;
#[cfg(any(windows, test))]
mod webview2;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tauri::webview::{NewWindowResponse, PageLoadEvent};
use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};
use tauri_specta::{collect_commands, ErrorHandlingMode};

use sink::TauriEventSink;

/// The page number the main webview reports to the app control host (it has one main webview).
pub const MAIN_PAGE_SOURCE: u64 = 1;

#[derive(Default)]
struct ExitState {
    pending: AtomicBool,
    allowed: AtomicBool,
}

/// The running control server: stopped on quit (the Unix socket is removed before the process ends).
#[derive(Default)]
struct ControlServer(
    std::sync::Mutex<
        Option<(
            tokio::sync::oneshot::Sender<()>,
            tauri::async_runtime::JoinHandle<()>,
        )>,
    >,
);

impl ControlServer {
    /// Asks the server to stop; returns its task, once.
    fn stop(&self) -> Option<tauri::async_runtime::JoinHandle<()>> {
        let (stop, task) = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()?;
        let _ = stop.send(());
        Some(task)
    }
}

/// The window labels (`capabilities/main.json` lists the same four). T0 creates only `main`.
pub const MAIN_WINDOW: &str = "main";
/// Page of the main window inside `frontendDist` (must keep `/main_window` in the path: `TopBar.tsx` routes on it).
pub const MAIN_PAGE: &str = "main_window/index.html";

/// Painted behind every window before and while its page draws: the body colour of `src/index.css`. Without it the area a
/// window grows into shows whatever was on screen there, and a new window can flash white.
pub(crate) const BACKGROUND: tauri::window::Color = tauri::window::Color(38, 38, 38, 255);

/// Windows are built hidden and shown here, so the first visible frame has the place, size and maximized state the
/// window-state plugin restored (it restores while building and shows a remembered window itself; this covers the rest).
pub(crate) fn show_built<R: tauri::Runtime>(window: &tauri::WebviewWindow<R>) {
    if let Err(error) = window.show() {
        log::warn!("Could not show the {} window: {error}", window.label());
    }
    #[cfg(windows)]
    if let Err(error) = window.set_focus() {
        log::warn!("Could not focus the {} window: {error}", window.label());
    }
}

/// Run in every window before its page: where `assetUrls.ts` finds the asset protocol.
pub(crate) fn asset_base_script() -> String {
    format!("window.__WHMM_ASSET_BASE__ = '{}';", whmm_backend::app::asset_url::SHELL_BASE)
}

/// The WebView2 default context menu cannot be switched off through Tauri 2.13's builder, so the page
/// suppresses it (bubble phase: React `onContextMenu` handlers still run). Electron shows no menu either.
pub(crate) const NO_CONTEXT_MENU: &str =
    "document.addEventListener('contextmenu', function (e) { e.preventDefault(); });";

/// The WebView2 arguments of this run (`-nogpu`), which every window must be made with.
pub(crate) fn browser_args() -> Option<&'static str> {
    (cfg!(windows) && std::env::args().any(|arg| arg == "-nogpu"))
        .then_some("--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --disable-gpu")
}

/// Written to the log at start-up, and looked for in the exe by `scripts/package-tauri.cjs`, which only packages a
/// `release` one: not a debug build, not one that loads `devUrl`, and without the updater's test endpoint.
const BUILD_KIND: &str = if cfg!(debug_assertions) || tauri::is_dev() || cfg!(feature = "update-test-endpoint") {
    "whmm-build-kind=development"
} else {
    "whmm-build-kind=release"
};

/// Not a debug, `devUrl` or test-endpoint build.
pub(crate) fn is_release_build() -> bool {
    BUILD_KIND == "whmm-build-kind=release"
}

/// The folder with the bundled `schema_<game>.json.zst` files: `WHMM_SCHEMA_DIR`, else `<exe>/schema`, else the nearest
/// `schema/` above the executable that has them (development only: a dev run from `native/target`).
pub(crate) fn schema_dir() -> String {
    if let Some(dir) = std::env::var_os("WHMM_SCHEMA_DIR").filter(|dir| !dir.is_empty()) {
        return std::path::PathBuf::from(dir).to_string_lossy().into_owned();
    }
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(std::path::Path::to_path_buf))
        .unwrap_or_default();
    let beside = exe_dir.join("schema");
    // A packaged app looks only inside its own folder.
    if beside.is_dir() || !tauri::is_dev() {
        return beside.to_string_lossy().into_owned();
    }
    exe_dir
        .ancestors()
        .map(|dir| dir.join("schema"))
        .find(|dir| dir.join("schema_wh3.json.zst").is_file())
        .unwrap_or(beside)
        .to_string_lossy()
        .into_owned()
}

/// tauri-specta builder: the one place that lists the webview-callable commands (keep `build.rs` and the
/// capability in step). Also used by the bindings test.
pub fn specta_builder() -> tauri_specta::Builder<tauri::Wry> {
    tauri_specta::Builder::<tauri::Wry>::new()
        .commands(collect_commands![
            commands::app_info,
            commands::app_send_api_exists,
            commands::app_renderer_main_mounted,
            commands::renderer_log,
            commands::app_open_path,
            commands::app_open_external_url,
            dialogs::app_copy_text,
            dialogs::app_select_directory,
            dialogs::app_select_import_files,
            dialogs::app_select_import_folders,
            dialogs::app_select_flow_pack_file,
            dialogs::app_select_flow_pack_save_path,
            dialogs::app_export_compat_report,
            dialogs::app_open_diagnostic_path,
            dialogs::app_open_in_steam,
            dialogs::app_compare_files,
            commands::app_game_log_list,
            commands::app_game_log_open,
            commands::app_game_log_close,
            commands::app_game_log_stop_watching,
            commands::app_game_log_search,
            commands::app_game_log_script_mods,
            commands::app_control_ready,
            commands::app_main_page_ready,
            commands::app_control_response,
            commands::app_read_config,
            commands::app_save_config,
            commands::app_request_game_change,
            commands::app_get_installed_games,
            commands::app_create_game_shortcut,
            commands::app_request_language_change,
            commands::app_sync_features_for_modders,
            commands::app_sync_modders_prefix,
            commands::app_sync_tree_display_modes,
            commands::app_set_skills_view_options,
            commands::app_set_viewer_table_options,
            commands::app_get_data_folder,
            commands::app_viewer_pack_files,
            commands::app_viewer_bulk_rename,
            commands::app_viewer_pack_view,
            commands::app_viewer_reload_pack,
            commands::app_viewer_read_file,
            commands::app_viewer_rows_for_save,
            commands::app_viewer_pack_stage,
            commands::app_viewer_pack_staging,
            commands::app_viewer_staged_view,
            commands::app_viewer_pack_save,
            commands::app_viewer_create_empty_pack,
            commands::app_viewer_pack_save_as,
            commands::app_viewer_export_files,
            commands::app_viewer_import_plan,
            commands::app_viewer_apply_import,
            commands::app_viewer_pack_catalog,
            commands::app_viewer_vanilla_file_tree,
            commands::app_viewer_search_vanilla_pack_files,
            commands::app_search_inside_packs,
            commands::app_fetch_mod_data,
            commands::app_workshop_subscribe,
            commands::app_workshop_unsubscribe,
            commands::app_workshop_download,
            commands::app_workshop_force_resubscribe,
            commands::app_workshop_repair,
            update::app_get_update_data,
            update::app_download_and_install_update,
            commands::app_workshop_cancel_repair,
            commands::app_workshop_publish,
            commands::app_copy_to_data,
            commands::app_copy_to_data_as_symbolic_link,
            commands::app_copy_mod_to_data,
            commands::app_clean_data,
            commands::app_clean_symbolic_links_in_data,
            commands::app_delete_pack,
            commands::app_fake_update_pack,
            commands::app_make_pack_backup,
            commands::app_copy_mods_to_new_custom_folder,
            commands::app_sync_workshop_mods_to_custom_folder,
            commands::app_steam_collection_lookup,
            commands::app_run_desktop_search,
            commands::app_cancel_desktop_search,
            commands::app_check_compatibility,
            commands::app_manual_flow_pack,
            commands::app_execute_manual_flow,
            commands::app_inspect_manual_flow_onnx,
            commands::app_start_game,
            commands::app_terminate_game,
            commands::app_cancel_launch,
            commands::app_cancel_workshop_staging,
            commands::app_skip_workshop_optimization,
            commands::app_get_workshop_staging_info,
            commands::app_clear_workshop_staging,
            commands::app_set_enabled_mods,
            commands::app_workshop_optimizer_update,
            commands::app_workshop_optimizer_status,
            commands::app_workshop_optimizer_cancel,
            commands::app_workshop_optimizer_run_now,
            commands::app_workshop_optimizer_stop,
            commands::app_workshop_optimizer_cache_info,
            commands::app_workshop_optimizer_report,
            commands::app_open_workshop_optimizer_report,
            commands::app_workshop_optimizer_clear_cache,
            commands::app_visual_check_start,
            commands::app_visual_check_cancel,
            commands::app_visual_check_state,
            commands::app_visual_check_report_text,
            commands::app_get_default_table_versions,
            commands::app_get_schema_db_versions,
            commands::app_write_text_files,
            commands::app_viewer_ready,
            commands::app_viewer_open_pack,
            commands::app_viewer_close_pack,
            commands::app_viewer_window_closed,
            commands::app_request_open_viewer,
            commands::app_read_mods,
            commands::app_get_customizable_mods,
            commands::app_request_saves,
            commands::app_get_packs_in_save,
            commands::app_get_list_of_packs_in_save,
            commands::app_custom_mod_folder_statuses,
            commands::app_update_custom_mod_sources,
            commands::app_select_content_folder,
            commands::app_select_game_folder,
            commands::app_get_visuals_units_data,
            commands::app_get_visuals_unit_parts,
            commands::app_get_unit_viewer_catalog,
            commands::app_get_unit_viewer_details,
            commands::app_get_unit_viewer_mod_variants,
            commands::app_get_unit_viewer_look_changes,
            commands::app_get_unit_viewer_look_sides,
            commands::app_get_unit_viewer_animation_bin_clips,
            commands::app_get_unit_viewer_skeleton_anim,
            commands::app_get_unit_viewer_variant_mesh_catalog,
            commands::app_get_visuals_variant_mesh_catalog,
            commands::app_prewarm_unit_viewer_assets,
            commands::app_read_variant_mesh_definition,
            commands::app_search_visuals_files,
            commands::app_open_in_asset_editor,
            commands::app_extract_visuals_files_to_directory,
            commands::app_db_clone_tree,
            commands::app_db_clone_indirect_refs,
            commands::app_db_clone_execute,
            commands::app_db_clone_cancel,
            commands::app_db_table_tool,
            commands::app_compression_analysis,
            commands::app_compress_pack,
            commands::app_cancel_compression_analysis,
            commands::app_get_buildings_catalog,
            commands::app_get_buildings_region_view,
            commands::app_get_buildings_landmarks,
            commands::app_get_buildings_cai_rows,
            commands::app_get_ancillaries_catalog,
            commands::app_get_ancillaries_detail,
            commands::app_get_esf_map,
            commands::app_skills_request_data,
            commands::app_skills_show_cached,
            commands::app_skills_for_subtype,
            commands::app_skills_prefetch,
            commands::app_skills_set_selection,
            commands::app_skills_create_tree,
            commands::app_skills_editor_data,
            commands::app_request_open_skills_window,
            commands::app_request_open_tech_trees_window,
            commands::app_tree_window_ready,
            commands::app_save_skills_pack,
            commands::app_save_skills_changes,
            commands::app_tech_node_sets,
            commands::app_tech_tree,
            commands::app_tech_model_key,
            commands::app_tech_catalog,
            commands::app_save_technology_pack,
            commands::app_save_technology_changes,
            dialogs::app_export_region_ownership,
            dialogs::app_import_region_ownership,
            dialogs::app_export_campaign_save,
            asset_host::app_asset_host_ordinal,
            asset_host::app_asset_host_request,
            asset_host::app_asset_host_painter_export,
            asset_host::app_asset_host_painter_open,
            commands::smoke_ping,
            commands::smoke_report,
            commands::smoke_window_report,
            commands::smoke_use_game_folder
        ])
        .error_handling(ErrorHandlingMode::Throw)
}

/// The origins the app's own pages load from: the bundled frontend (Windows, then elsewhere) and `tauri dev`.
const PAGE_ORIGINS: [&str; 3] = ["http://tauri.localhost", "tauri://localhost", "http://localhost:3100"];

/// `Access-Control-Allow-Origin` of an asset answer. Exported models are only for the app's own pages; the other asset
/// hosts answer any origin.
fn allowed_origin<'a>(path: &str, origin: Option<&'a str>) -> Option<&'a str> {
    if path.starts_with("/model-preview/") {
        origin.filter(|origin| PAGE_ORIGINS.contains(origin))
    } else {
        Some("*")
    }
}

#[derive(Debug, PartialEq)]
enum FileRead {
    Whole(Vec<u8>),
    Part { bytes: Vec<u8>, start: u64, total: u64 },
    /// The range starts at or after the end of the file.
    Outside { total: u64 },
}

/// The file, or the piece a `Range: bytes=<first>-[<last>]` header asks for. Any other form is answered with the whole
/// file.
fn read_file_range(path: &std::path::Path, range: Option<&str>) -> std::io::Result<FileRead> {
    use std::io::{Read, Seek, SeekFrom};
    let asked = range.and_then(|range| range.strip_prefix("bytes=")?.split_once('-')).and_then(|(first, last)| {
        let first: u64 = first.parse().ok()?;
        let last: u64 = if last.is_empty() { u64::MAX } else { last.parse().ok()? };
        (first <= last).then_some((first, last))
    });
    let Some((start, last)) = asked else {
        return std::fs::read(path).map(FileRead::Whole);
    };
    let mut file = std::fs::File::open(path)?;
    let total = file.metadata()?.len();
    if start >= total {
        return Ok(FileRead::Outside { total });
    }
    let length = (last.min(total - 1) - start + 1) as usize;
    let mut bytes = vec![0; length];
    file.seek(SeekFrom::Start(start))?;
    file.read_exact(&mut bytes)?;
    Ok(FileRead::Part { bytes, start, total })
}

/// The answer to one request of the `whmm` protocol: the resolver's reply with the headers the page needs. The page is
/// `http://tauri.localhost` (`tauri://localhost` off Windows), so a fetch of the asset address is cross-origin and every answer (the 404 and the
/// 500 too) carries `Access-Control-Allow-Origin` ([`allowed_origin`]); `<img>` and canvas `drawImage` need nothing more.
async fn asset_response(
    backend: whmm_backend::Backend,
    path: String,
    query: Option<String>,
    origin: Option<String>,
    range: Option<String>,
) -> tauri::http::Response<Vec<u8>> {
    let allow = allowed_origin(&path, origin.as_deref());
    let reply =
        whmm_backend::app::asset_url::serve_path(&backend.app(), &path, query.as_deref()).await;
    reply_response(&backend, reply, range, allow).await
}

/// [`asset_response`] for a resolved reply.
async fn reply_response(
    backend: &whmm_backend::Backend,
    reply: whmm_backend::app::feature::assets::AssetReply,
    range: Option<String>,
    allow: Option<&str>,
) -> tauri::http::Response<Vec<u8>> {
    use whmm_backend::app::feature::assets::AssetReply;
    let builder = |status: u16| {
        let builder = tauri::http::Response::builder().status(status).header("Vary", "Origin");
        match allow {
            Some(origin) => builder.header("Access-Control-Allow-Origin", origin),
            None => builder,
        }
    };
    let response = match reply {
        AssetReply::Bytes {
            body,
            mime,
            cache_control,
        } => builder(200)
            .header("Content-Type", mime)
            .header("Cache-Control", cache_control)
            .body(body.into_vec()),
        // Tauri's protocol has no streaming body, and WebView2 takes about ten times a body's size while it reads one,
        // so the page reads a large file in ranges and each answer holds only its piece.
        AssetReply::File {
            path,
            mime,
            cache_control,
        } => match backend.spawn_cpu(move || read_file_range(&path, range.as_deref())).await {
            Ok(Ok(FileRead::Whole(bytes))) => builder(200)
                .header("Content-Type", mime)
                .header("Cache-Control", cache_control)
                .body(bytes),
            // The piece is not the resource: nothing may keep it under the URL.
            Ok(Ok(FileRead::Part { bytes, start, total })) => builder(206)
                .header("Content-Type", mime)
                .header("Cache-Control", "no-store")
                .header("Content-Range", format!("bytes {start}-{}/{total}", start + bytes.len() as u64 - 1))
                .header("Access-Control-Expose-Headers", "Content-Range")
                .body(bytes),
            Ok(Ok(FileRead::Outside { total })) => builder(416)
                .header("Content-Range", format!("bytes */{total}"))
                .body(Vec::new()),
            _ => builder(404).body(Vec::new()),
        },
        AssetReply::NotFound => builder(404).body(Vec::new()),
        AssetReply::Failed(_) => builder(500).body(Vec::new()),
    };
    response.unwrap_or_else(|_| tauri::http::Response::new(Vec::new()))
}

/// GTK takes Wayland when a compositor is named and `GDK_BACKEND` does not ask for X11 first.
#[cfg(any(target_os = "linux", test))]
fn is_wayland_session(display: Option<&std::ffi::OsStr>, gdk_backend: Option<&std::ffi::OsStr>) -> bool {
    display.is_some_and(|display| !display.is_empty())
        && !gdk_backend.is_some_and(|backend| backend.to_string_lossy().starts_with("x11"))
}

/// The windows whose size, position and maximized state are kept (there is one of each; a viewer window opened for a
/// single pack is not one).
fn remembers_window_state(label: &str) -> bool {
    [MAIN_WINDOW, commands::VIEWER_WINDOW, commands::SKILLS_WINDOW, commands::TECH_TREES_WINDOW].contains(&label)
}

/// Starts the app. Exits the process itself when the machine cannot run it (no WebView2).
pub fn run() {
    #[cfg(target_os = "linux")]
    linux::prepare();
    // Set for the one restart after a WebView2 installation; programs started from here must not inherit it.
    #[cfg(windows)]
    let webview2_retried = std::env::var_os(webview2::RETRIED_ENV).is_some();
    #[cfg(windows)]
    {
        // SAFETY: nothing else runs yet that could read the environment.
        unsafe { std::env::remove_var(webview2::RETRIED_ENV) };
        let system = webview2::windows::Windows { before_restart: &|| () };
        if let webview2::Outcome::Exit(code) = webview2::ensure_runtime(&system, webview2_retried) {
            std::process::exit(code);
        }
    }
    let builder = specta_builder();
    let state_flags = tauri_plugin_window_state::StateFlags::all()
        - tauri_plugin_window_state::StateFlags::DECORATIONS;
    // Wayland does not tell a window where it is (always 0,0), so the saved position of another session is kept.
    #[cfg(target_os = "linux")]
    let state_flags = if is_wayland_session(std::env::var_os("WAYLAND_DISPLAY").as_deref(), std::env::var_os("GDK_BACKEND").as_deref()) {
        state_flags - tauri_plugin_window_state::StateFlags::POSITION
    } else {
        state_flags
    };
    let mut window_state = tauri_plugin_window_state::Builder::default()
        .with_filter(remembers_window_state)
        .with_state_flags(state_flags);
    if std::env::var_os("WHMM_USER_DATA").is_some() {
        let path = user_data::resolve_current(tauri::is_dev()).join(".window-state.json");
        window_state = window_state.with_filename(path.to_string_lossy());
    }
    let app_builder = tauri::Builder::default();
    #[cfg(target_os = "linux")]
    let app_builder = app_builder.plugin(linux::plugin());
    #[cfg(windows)]
    let app_builder = app_builder.plugin(web_process::plugin());
    let result = app_builder
        .plugin(tauri_plugin_single_instance::init(|app, args, _| {
            // A game shortcut opened while the app runs.
            if let Some(backend) = app.try_state::<whmm_backend::Backend>() {
                backend.app().request_game_from_launch(args.get(1..).unwrap_or_default());
            }
            if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        }))
        .plugin(window_state.build())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        // The `whmm` asset protocol (`<SHELL_BASE>/<host>/<path>`). One handler for every asset host.
        .register_asynchronous_uri_scheme_protocol("whmm", |context, request, responder| {
            let backend = context
                .app_handle()
                .state::<whmm_backend::Backend>()
                .inner()
                .clone();
            let path = request.uri().path().to_owned();
            let query = request.uri().query().map(str::to_owned);
            let origin = request.headers().get("Origin").and_then(|value| value.to_str().ok()).map(str::to_owned);
            let range = request.headers().get("Range").and_then(|value| value.to_str().ok()).map(str::to_owned);
            tauri::async_runtime::spawn(async move {
                responder.respond(asset_response(backend, path, query, origin, range).await)
            });
        })
        .invoke_handler(builder.invoke_handler())
        .on_window_event(|window, event| {
            // The open game log and the log list watcher end with the main window.
            if window.label() == MAIN_WINDOW && matches!(event, tauri::WindowEvent::Destroyed) {
                if let Some(backend) = window.app_handle().try_state::<whmm_backend::Backend>() {
                    let backend = backend.inner().clone();
                    // The page is gone: the CLI and MCP must not treat the app as ready.
                    backend.app().cancel_desktop_search(None);
                    backend.app().app_control_not_ready(MAIN_PAGE_SOURCE);
                    tauri::async_runtime::spawn(
                        async move { backend.app().stop_game_logs().await },
                    );
                }
                // Closing the main window closes every other window, as in Electron. The viewer is not asked about staged
                // edits there either: they live in memory only and are lost with the app.
                for (label, other) in window.app_handle().webview_windows() {
                    let viewer = commands::is_viewer_label(&label);
                    if viewer || label == commands::SKILLS_WINDOW || label == commands::TECH_TREES_WINDOW {
                        let _ = other.close();
                        // A viewer with staged edits holds `close` back to ask about them.
                        if viewer {
                            let _ = other.destroy();
                        }
                    }
                }
            }
        })
        .setup(move |app| {
            // SIGTERM (session end, `kill`) quits like closing the window, so the window state and config are saved.
            #[cfg(target_os = "linux")]
            linux::quit_on_sigterm(app.handle().clone());
            builder.mount_events(app);
            let smoke = commands::manage(app.handle());
            let user_data = user_data::resolve_current(tauri::is_dev());
            let webview_dir = user_data::webview_data_dir(&user_data);
            std::fs::create_dir_all(&webview_dir)?;
            eprintln!("whmm-tauri: user data folder {}", user_data.display());

            let sink = Arc::new(TauriEventSink::new(app.handle().clone()));
            let backend = whmm_backend::Backend::new(app.package_info().version.to_string(), sink);
            #[cfg(all(target_arch = "x86_64", any(windows, target_os = "linux")))]
            // The smoke run never talks to the real Steam client.
            if let Some(resources) = std::env::current_exe()
                .ok()
                .filter(|_| std::env::var_os("WHMM_TAURI_SMOKE").is_none())
                .and_then(|exe| exe.parent().map(|dir| dir.join("resources")))
            {
                #[cfg(windows)]
                let (worker, library) = ("whmm-steam.exe", "steam_api64.dll");
                #[cfg(target_os = "linux")]
                let (worker, library) = ("whmm-steam", "libsteam_api.so");
                let worker = resources.join(worker);
                if worker.is_file() && resources.join(library).is_file() {
                    backend.app().configure_steam_sidecar(worker);
                }
            }
            backend
                .app()
                .state_init(whmm_backend::app::PlatformFacts {
                    is_dev: tauri::is_dev(),
                    app_version: app.package_info().version.to_string(),
                    user_data_dir: user_data.to_string_lossy().into_owned(),
                    exe_dir: std::env::current_exe()
                        .ok()
                        .and_then(|exe| exe.parent().map(|dir| dir.to_string_lossy().into_owned()))
                        .unwrap_or_default(),
                    start_args: std::env::args().skip(1).collect(),
                    os_locale: None,
                    // No TypeScript runs next to the Tauri shell: game switches have no unported side effects to wait for.
                    schema_dir: schema_dir(),
                    asset_url_base: whmm_backend::app::asset_url::SHELL_BASE.to_owned(),
                    resources_dir: String::new(),
                    // A built app uses only the host staged in its resources; `tauri dev` also searches the repository.
                    is_packaged: !tauri::is_dev(),
                })
                .map_err(|e| e.message)?;
            // `log` records (Rust code, plugins) go to the app log file, as electron-log's file transport did.
            whmm_backend::log_bridge::install(backend.app().log_sink(), log::LevelFilter::Info);
            log::info!("{BUILD_KIND}");
            app.manage(backend.clone());
            app.manage(user_data::UserDataDir(user_data));
            app.manage(asset_host::HostProcess::default());

            // The CLI and MCP control pipe. A second instance never gets here: the single-instance plugin ends it first,
            // so only the first instance serves and keeps answering.
            app.manage(ExitState::default());
            let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
            let serving = backend.clone();
            let task = tauri::async_runtime::spawn(async move {
                let shutdown = async {
                    let _ = stopped.await;
                };
                if let Err(error) = serving
                    .app()
                    .app_control_serve(!tauri::is_dev(), shutdown)
                    .await
                {
                    log::warn!("The control server failed: {}", error.message);
                }
            });
            app.manage(ControlServer(std::sync::Mutex::new(Some((stop, task)))));
            let page_backend = backend.clone();

            let mut window =
                WebviewWindowBuilder::new(app, MAIN_WINDOW, WebviewUrl::App(MAIN_PAGE.into()))
                    .title("WH3 Mod Manager")
                    .inner_size(1280.0, 900.0)
                    .decorations(cfg!(target_os = "macos"))
                    // Shown once built (`show_built`). On Linux this also matters for the size: GTK resizes a window already
                    // shown when its title bar is taken away, and on Wayland the remembered size then drifts every start.
                    .visible(false)
                    .background_color(BACKGROUND)
                    .on_new_window(move |url, _| {
                        if matches!(url.scheme(), "http" | "https") {
                            let backend = backend.clone();
                            tauri::async_runtime::spawn(async move {
                                if let Err(error) =
                                    commands::open_shell_target(&backend, "url", url.as_str()).await
                                {
                                    log::warn!("Could not open external URL: {error}");
                                }
                            });
                        }
                        NewWindowResponse::Deny
                    })
                    // A load of the main page (reload, navigation, crash recovery) drops the renderer's handlers until it
                    // reports ready again. WebView2 raises no NavigationStarting for a same-document move (a link to `#...`),
                    // so those keep the flag (checked on the release build with an `href="#"` click and a hash change).
                    .on_page_load(move |_webview, payload| {
                        if payload.event() == PageLoadEvent::Started {
                            page_backend.app().app_control_not_ready(MAIN_PAGE_SOURCE);
                            page_backend.app().set_game_requests_ready(false);
                        }
                    })
                    .data_directory(webview_dir)
                    // HTML5 drag and drop (mod rows, node editor) needs Tauri's own drop handler off; native file
                    // drops are only wanted in the viewer window (audit section 5).
                    .disable_drag_drop_handler()
                    .initialization_script(asset_base_script());
            if let Some(args) = browser_args() {
                window = window.additional_browser_args(args);
            }
            if !tauri::is_dev() {
                window = window.initialization_script(NO_CONTEXT_MENU);
            }
            if let Some(icon) = app.default_window_icon() {
                window = window.icon(icon.clone())?;
            }
            let built = window.build();
            if let Ok(window) = &built {
                show_built(window);
            }
            if let Err(error) = built {
                // Tauri panics on a failed setup, which shows nothing in a release build.
                #[cfg(windows)]
                if webview2::is_webview_error(&error) {
                    let handle = app.handle().clone();
                    // The new process would otherwise be taken for a second instance.
                    let release = move || tauri_plugin_single_instance::destroy(&handle);
                    let system = webview2::windows::Windows { before_restart: &release };
                    if let webview2::Outcome::Exit(code) =
                        webview2::window_failed(&system, &error.to_string(), webview2_retried)
                    {
                        std::process::exit(code);
                    }
                }
                platform::fatal_message("WH3 Mod Manager", &format!("The application failed to start:\n\n{error}"));
                std::process::exit(1);
            }
            smoke.start_watchdog(app.handle().clone());
            Ok(())
        })
        .build(tauri::generate_context!())
        .map(|app| {
            app.run(|app, event| {
                if let tauri::RunEvent::WindowEvent {
                    label,
                    event: tauri::WindowEvent::Destroyed,
                    ..
                } = &event
                {
                    if commands::is_viewer_label(label) {
                        if let Some(backend) = app.try_state::<whmm_backend::Backend>() {
                            backend.app().viewer_window_closed(label);
                        }
                    }
                    if label == commands::SKILLS_WINDOW {
                        if let Some(backend) = app.try_state::<whmm_backend::Backend>() {
                            backend.app().skills_window(whmm_backend::app::feature::SkillsWindowEvent::Closed);
                        }
                    }
                    commands::smoke_window_closed(app, label);
                }
                // Quit: the control server stops first (it removes the Unix socket); `Exit` waits for it.
                if let tauri::RunEvent::ExitRequested { api, code, .. } = &event {
                    let Some(exit) = app.try_state::<ExitState>() else { return };
                    if exit.allowed.swap(false, Ordering::SeqCst) { return; }
                    api.prevent_exit();
                    if exit.pending.swap(true, Ordering::SeqCst) { return; }
                    // The exit after the cleanup keeps the code asked for (a failed smoke run exits with 1).
                    let code = code.unwrap_or(0);
                    let handle = app.clone();
                    let backend = app.try_state::<whmm_backend::Backend>().map(|backend| backend.inner().clone());
                    tauri::async_runtime::spawn(async move {
                        if let Some(backend) = backend {
                            asset_host::stop_for_exit(&backend).await;
                            backend.cancel_launch_and_wait(std::time::Duration::from_secs(5)).await;
                            // A hung Steam sidecar would outlive the app.
                            #[cfg(target_os = "linux")]
                            backend.app().end_sidecars(std::time::Duration::from_secs(3)).await;
                            // A config write still queued would be lost with the process (an update restarts the app).
                            let flushed = tauri::async_runtime::spawn_blocking(move || backend.app().flush_config_writes());
                            let _ = tokio::time::timeout(std::time::Duration::from_secs(5), flushed).await;
                        }
                        if let Some(exit) = handle.try_state::<ExitState>() {
                            exit.allowed.store(true, Ordering::SeqCst);
                        }
                        handle.exit(code);
                    });
                    if let Some(backend) = app.try_state::<whmm_backend::Backend>() {
                        backend.app().cancel_esf_requests();
                    }
                    if let Some(server) = app.try_state::<ControlServer>() {
                        server.stop();
                    }
                }
                // Whatever the game log host still follows stops before the process ends.
                if let tauri::RunEvent::Exit = event {
                    if let Some(host) = app.try_state::<asset_host::HostProcess>() {
                        host.kill();
                    }
                    if let Some(server) = app.try_state::<ControlServer>() {
                        if let Some(task) = server.stop() {
                            let _ = tauri::async_runtime::block_on(async {
                                tokio::time::timeout(std::time::Duration::from_secs(1), task).await
                            });
                        }
                    }
                    if let Some(backend) = app.try_state::<whmm_backend::Backend>() {
                        let backend = backend.inner().clone();
                        tauri::async_runtime::block_on(async move {
                            backend.app().stop_game_logs().await
                        });
                    }
                }
            });
        });
    if let Err(error) = result {
        platform::fatal_message(
            "WH3 Mod Manager",
            &format!("The application failed to start:\n\n{error}"),
        );
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    /// `test/assetProtocol.node.test.ts`: the status, headers and body of every kind of answer.
    #[test]
    fn every_asset_reply_becomes_its_response() {
        use whmm_backend::app::feature::assets::{AssetReply, Body};
        struct Silent;
        impl whmm_backend::events::EventSink for Silent {
            fn emit(&self, _: &str, _: String) {}
        }
        let backend = whmm_backend::Backend::new("test", std::sync::Arc::new(Silent));
        let file = std::env::temp_dir().join(format!("whmm-tauri-asset-{}", std::process::id()));
        std::fs::write(&file, b"0123456789").unwrap();
        let answer = |reply, range: Option<&str>| {
            tauri::async_runtime::block_on(super::reply_response(&backend, reply, range.map(str::to_owned), Some("app")))
        };
        let header = |response: &tauri::http::Response<Vec<u8>>, name: &str| {
            response.headers().get(name).map(|value| value.to_str().unwrap().to_owned())
        };
        let streamed = || AssetReply::File { path: file.clone(), mime: "image/png", cache_control: "max-age=1" };

        let bytes = answer(AssetReply::Bytes { body: Body::Owned(vec![1, 2]), mime: "image/png".into(), cache_control: "max-age=2" }, None);
        assert_eq!((bytes.status().as_u16(), bytes.body().as_slice()), (200, &[1u8, 2][..]));
        assert_eq!(header(&bytes, "Content-Type").as_deref(), Some("image/png"));
        assert_eq!(header(&bytes, "Cache-Control").as_deref(), Some("max-age=2"));
        assert_eq!(header(&bytes, "Access-Control-Allow-Origin").as_deref(), Some("app"));

        let whole = answer(streamed(), None);
        assert_eq!((whole.status().as_u16(), whole.body().as_slice()), (200, &b"0123456789"[..]));
        assert_eq!(header(&whole, "Cache-Control").as_deref(), Some("max-age=1"));
        let part = answer(streamed(), Some("bytes=2-4"));
        assert_eq!((part.status().as_u16(), part.body().as_slice()), (206, &b"234"[..]));
        assert_eq!(header(&part, "Content-Range").as_deref(), Some("bytes 2-4/10"));
        assert_eq!(header(&part, "Cache-Control").as_deref(), Some("no-store"));
        assert_eq!(answer(streamed(), Some("bytes=20-")).status().as_u16(), 416);

        std::fs::remove_file(&file).unwrap();
        for (reply, status) in [(streamed(), 404), (AssetReply::NotFound, 404), (AssetReply::Failed("broken".into()), 500)] {
            let response = answer(reply, None);
            assert_eq!((response.status().as_u16(), response.body().len()), (status, 0));
            assert_eq!(header(&response, "Access-Control-Allow-Origin").as_deref(), Some("app"));
        }
    }

    use super::*;

    #[test]
    fn model_previews_answer_only_the_app_pages() {
        let path = "/model-preview/abc/model.glb";
        for origin in PAGE_ORIGINS {
            assert_eq!(allowed_origin(path, Some(origin)), Some(origin));
        }
        for origin in [None, Some("null"), Some("https://example.com"), Some("http://tauri.localhost.evil")] {
            assert_eq!(allowed_origin(path, origin), None, "{origin:?}");
        }
        assert_eq!(allowed_origin("/icon/1/a.png", Some("https://example.com")), Some("*"));
    }

    /// The address the pages get is this system's one in the shared vectors, and the CSP of this system lets them load
    /// it. The Windows CSP stays as it was: no custom scheme.
    #[test]
    fn the_asset_address_of_this_system_is_allowed_by_its_csp() {
        use whmm_backend::app::asset_url::SHELL_BASE;
        let json = |text: &str| serde_json::from_str::<serde_json::Value>(text).unwrap();
        let vectors = json(include_str!("../../../../test/fixtures/assetUrlVectors.json"));
        let key = if cfg!(windows) { "tauri" } else { "tauriLinux" };
        for vector in vectors["vectors"].as_array().unwrap() {
            assert!(vector[key].as_str().unwrap().starts_with(&format!("{SHELL_BASE}/")), "{vector}");
        }
        let windows = json(include_str!("../tauri.conf.json"));
        let linux = json(include_str!("../tauri.linux.conf.json"));
        for name in ["csp", "devCsp"] {
            assert!(!windows["app"]["security"][name].as_str().unwrap().contains("whmm:"), "{name}");
            let config = if cfg!(windows) { &windows } else { &linux };
            let csp = config["app"]["security"][name].as_str().unwrap();
            for directive in ["img-src", "connect-src"] {
                let sources = csp.split(';').find_map(|part| part.trim().strip_prefix(directive)).unwrap();
                assert!(sources.split_whitespace().any(|source| source == SHELL_BASE), "{name} {directive}");
            }
        }
    }

    /// Every window of the app; the viewer was once left out.
    #[test]
    fn every_window_keeps_its_state() {
        for label in [MAIN_WINDOW, commands::VIEWER_WINDOW, commands::SKILLS_WINDOW, commands::TECH_TREES_WINDOW] {
            assert!(remembers_window_state(label), "{label}");
        }
        let capability = include_str!("../capabilities/main.json");
        let windows: serde_json::Value = serde_json::from_str(capability).unwrap();
        for label in windows["windows"].as_array().unwrap() {
            // The pattern of the viewer windows opened for a single pack, which are not remembered.
            if label != "viewer-*" {
                assert!(remembers_window_state(label.as_str().unwrap()), "{label}");
            }
        }
    }

    #[test]
    fn own_viewer_windows_are_viewers_with_the_viewer_permissions() {
        for label in [commands::VIEWER_WINDOW, "viewer-1", "viewer-42"] {
            assert!(commands::is_viewer_label(label), "{label}");
        }
        for label in [MAIN_WINDOW, commands::SKILLS_WINDOW, "viewer-", "viewer-a", "viewer1", "viewers"] {
            assert!(!commands::is_viewer_label(label), "{label}");
        }
        assert!(!remembers_window_state("viewer-1"));
        for capability in [include_str!("../capabilities/main.json"), include_str!("../capabilities/main-window-controls.json")] {
            let capability: serde_json::Value = serde_json::from_str(capability).unwrap();
            assert!(capability["windows"].as_array().unwrap().iter().any(|window| window == "viewer-*"));
        }
    }

    #[test]
    fn a_range_reads_only_its_piece() {
        let path = std::env::temp_dir().join(format!("whmm-tauri-range-{}", std::process::id()));
        std::fs::write(&path, b"0123456789").unwrap();
        let read = |range: Option<&str>| read_file_range(&path, range).unwrap();
        let part = |bytes: &[u8], start| FileRead::Part { bytes: bytes.to_vec(), start, total: 10 };
        assert_eq!(read(Some("bytes=0-3")), part(b"0123", 0));
        assert_eq!(read(Some("bytes=8-100")), part(b"89", 8));
        assert_eq!(read(Some("bytes=4-")), part(b"456789", 4));
        assert_eq!(read(Some("bytes=10-11")), FileRead::Outside { total: 10 });
        for other in [None, Some("bytes=-3"), Some("bytes=3-1"), Some("bytes=0-1,4-5"), Some("items=0-1")] {
            assert_eq!(read(other), FileRead::Whole(b"0123456789".to_vec()), "{other:?}");
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_wayland_session_is_recognised() {
        let is = |display: Option<&str>, backend: Option<&str>| {
            super::is_wayland_session(display.map(std::ffi::OsStr::new), backend.map(std::ffi::OsStr::new))
        };
        assert!(is(Some("wayland-0"), None));
        assert!(is(Some("wayland-0"), Some("wayland,x11")));
        assert!(!is(Some("wayland-0"), Some("x11")));
        assert!(!is(Some(""), None));
        assert!(!is(None, None));
    }

    /// The commands that change mod files are for the main window only.
    #[test]
    fn mod_action_commands_are_allowed_to_the_main_window_only() {
        let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let read = |name: &str| std::fs::read_to_string(manifest.join("capabilities").join(name)).unwrap();
        let own: serde_json::Value = serde_json::from_str(&read("mod-actions.json")).unwrap();
        assert_eq!(own["windows"], serde_json::json!(["main"]));
        let shared = read("main.json");
        for permission in own["permissions"].as_array().unwrap() {
            assert!(!shared.contains(permission.as_str().unwrap()), "{permission} is for the main window only");
        }
    }

    /// The asset host commands are for the main window only.
    #[test]
    fn asset_host_commands_are_allowed_to_the_main_window_only() {
        let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let read = |name: &str| std::fs::read_to_string(manifest.join(name)).unwrap();
        let (build_rs, host, shared) =
            (read("build.rs"), read("capabilities/asset-host.json"), read("capabilities/main.json"));
        let host: serde_json::Value = serde_json::from_str(&host).unwrap();
        assert_eq!(host["windows"], serde_json::json!(["main"]));
        for name in [
            "app_asset_host_ordinal",
            "app_asset_host_request",
            "app_asset_host_painter_export",
            "app_asset_host_painter_open",
        ] {
            assert!(build_rs.contains(&format!("\"{name}\"")), "build.rs misses {name}");
            let permission = format!("allow-{}", name.replace('_', "-"));
            assert!(host["permissions"].as_array().unwrap().contains(&permission.as_str().into()), "{permission}");
            assert!(!shared.contains(&permission), "{permission} is main-only");
        }
    }

    fn bindings_path() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../src/platform/tauriBindings.ts")
    }

    /// Generates the bindings next to the target dir and returns the text (LF).
    fn generate() -> String {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT_OUTPUT: AtomicUsize = AtomicUsize::new(0);
        let id = NEXT_OUTPUT.fetch_add(1, Ordering::Relaxed);
        let out = std::env::temp_dir().join(format!(
            "whmm-tauri-bindings-{}-{id}.ts",
            std::process::id()
        ));
        specta_builder()
            .export(
                specta_typescript::Typescript::default().header("/* eslint-disable */"),
                &out,
            )
            .expect("export bindings");
        let text = std::fs::read_to_string(&out).expect("read generated bindings");
        let _ = std::fs::remove_file(&out);
        text.replace("\r\n", "\n")
    }

    #[test]
    fn tauri_bindings_are_up_to_date() {
        let fresh = generate();
        let path = bindings_path();
        if std::env::var_os("WHMM_UPDATE_BINDINGS").is_some() {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, &fresh).unwrap();
            return;
        }
        let current = std::fs::read_to_string(&path)
            .unwrap_or_default()
            .replace("\r\n", "\n");
        assert!(
            current == fresh,
            "src/platform/tauriBindings.ts is stale. Regenerate: cd native && WHMM_UPDATE_BINDINGS=1 cargo test -p whmm-tauri tauri_bindings"
        );
    }

    #[test]
    fn bindings_expose_only_the_webview_commands() {
        let text = generate();
        for needle in [
            "appInfo",
            "appSendApiExists",
            "appRendererMainMounted",
            "appReadConfig",
            "appSaveConfig",
            "appSelectContentFolder",
            "appFetchModData",
            "appWorkshopSubscribe",
            "appWorkshopUnsubscribe",
            "appWorkshopDownload",
            "appWorkshopForceResubscribe",
            "appWorkshopRepair",
            "appWorkshopCancelRepair",
            "appWorkshopPublish",
            "appSteamCollectionLookup",
            "rendererLog",
            "smokePing",
            "smokeReport",
        ] {
            assert!(text.contains(needle), "missing {needle}");
        }
        for banned in ["backendCommand", "nativeStatus", "devTicker"] {
            assert!(
                !text.contains(banned),
                "F1 command {banned} must not be exposed"
            );
        }
    }

    /// The env-gated test seam `app_test_boot` (and every main-only mod-list command) must never be callable from a webview:
    /// not in the specta list, the app manifest or the capability.
    #[test]
    fn the_test_seam_is_never_registered() {
        let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let build_rs = std::fs::read_to_string(manifest.join("build.rs")).unwrap();
        let cap = std::fs::read_to_string(manifest.join("capabilities/main.json")).unwrap();
        let lib_rs = std::fs::read_to_string(manifest.join("src/lib.rs")).unwrap();
        let commands_rs = std::fs::read_to_string(manifest.join("src/commands.rs")).unwrap();
        let bindings = generate();
        for banned in ["test_boot", "app-test-boot", "appTestBoot", "TestBoot"] {
            for (name, text) in [
                ("build.rs", &build_rs),
                ("capability", &cap),
                ("commands.rs", &commands_rs),
                ("bindings", &bindings),
            ] {
                assert!(!text.contains(banned), "{banned} must not appear in {name}");
            }
        }
        // lib.rs holds this test, which names the seam; look at the command list only.
        let list = lib_rs
            .split("collect_commands![")
            .nth(1)
            .and_then(|rest| rest.split(']').next())
            .unwrap();
        assert!(!list.contains("test_boot"));
        for main_only in [
            "app_scan_mods",
            "app_list_mods",
            "app_build_mod",
            "app_pack_found",
            "app_pack_deleted",
            "app_close_watchers",
            "app_mod_thumbnail_mime",
        ] {
            assert!(
                !list.contains(main_only)
                    && !build_rs.contains(main_only)
                    && !cap.contains(main_only),
                "{main_only} is main-only"
            );
        }
    }

    /// `build.rs` (app manifest), the capability and the specta list must name the same commands.
    #[test]
    fn capability_and_manifest_list_the_same_commands() {
        let build_rs = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("build.rs"),
        )
        .unwrap();
        let cap = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("capabilities/main.json"),
        )
        .unwrap();
        for name in std::iter::once("app_info")
            .chain([
                "renderer_log",
                "smoke_ping",
                "smoke_report",
                "smoke_window_report",
                "smoke_use_game_folder",
                "app_open_path",
                "app_open_external_url",
                "app_copy_text",
                "app_select_directory",
                "app_select_import_files",
                "app_select_import_folders",
                "app_select_flow_pack_file",
                "app_select_flow_pack_save_path",
                "app_export_compat_report",
                "app_open_diagnostic_path",
                "app_open_in_steam",
                "app_compare_files",
                "app_game_log_list",
                "app_game_log_open",
                "app_game_log_close",
                "app_game_log_stop_watching",
                "app_game_log_search",
                "app_game_log_script_mods",
                "app_control_ready",
                "app_main_page_ready",
                "app_control_response",
            ])
            .chain([
                "app_send_api_exists",
                "app_renderer_main_mounted",
                "app_read_config",
                "app_save_config",
                "app_request_game_change",
                "app_get_installed_games",
                "app_create_game_shortcut",
                "app_request_language_change",
                "app_sync_features_for_modders",
                "app_sync_modders_prefix",
                "app_sync_tree_display_modes",
                "app_set_skills_view_options",
                "app_set_viewer_table_options",
                "app_get_data_folder",
                "app_get_schema_db_versions",
                "app_write_text_files",
                "app_viewer_pack_files",
                "app_viewer_pack_staging",
                "app_viewer_staged_view",
                "app_viewer_bulk_rename",
                "app_viewer_pack_view",
                "app_viewer_reload_pack",
                "app_viewer_read_file",
                "app_viewer_ready",
                "app_viewer_open_pack",
                "app_viewer_close_pack",
                "app_viewer_window_closed",
                "app_request_open_viewer",
                "app_read_mods",
                "app_get_customizable_mods",
                "app_request_saves",
                "app_get_packs_in_save",
                "app_get_list_of_packs_in_save",
                "app_custom_mod_folder_statuses",
                "app_update_custom_mod_sources",
                "app_select_content_folder",
                "app_select_game_folder",
            ])
            .chain([
                "app_get_visuals_units_data",
                "app_get_visuals_unit_parts",
                "app_get_unit_viewer_catalog",
                "app_get_unit_viewer_details",
                "app_get_unit_viewer_mod_variants",
                "app_get_unit_viewer_look_changes",
                "app_get_unit_viewer_look_sides",
                "app_get_unit_viewer_animation_bin_clips",
                "app_get_unit_viewer_skeleton_anim",
                "app_get_unit_viewer_variant_mesh_catalog",
                "app_get_visuals_variant_mesh_catalog",
                "app_prewarm_unit_viewer_assets",
                "app_read_variant_mesh_definition",
                "app_search_visuals_files",
                "app_open_in_asset_editor",
                "app_extract_visuals_files_to_directory",
                "app_db_clone_tree",
                "app_db_clone_indirect_refs",
                "app_db_clone_execute",
                "app_db_clone_cancel",
                "app_db_table_tool",
                "app_compression_analysis",
                "app_compress_pack",
                "app_cancel_compression_analysis",
            ])
            .chain([
                "app_get_buildings_catalog",
                "app_get_buildings_region_view",
                "app_get_buildings_landmarks",
                "app_get_buildings_cai_rows",
                "app_get_ancillaries_catalog",
                "app_get_ancillaries_detail",
                "app_get_esf_map",
                "app_skills_request_data",
                "app_skills_show_cached",
                "app_skills_for_subtype",
                "app_skills_prefetch",
                "app_skills_set_selection",
                "app_skills_create_tree",
                "app_skills_editor_data",
                "app_request_open_skills_window",
                "app_request_open_tech_trees_window",
                "app_tree_window_ready",
                "app_save_skills_pack",
                "app_save_skills_changes",
                "app_tech_node_sets",
                "app_tech_tree",
                "app_tech_model_key",
                "app_tech_catalog",
                "app_save_technology_pack",
                "app_save_technology_changes",
                "app_export_region_ownership",
                "app_import_region_ownership",
                "app_export_campaign_save",
            ])
        {
            assert!(
                build_rs.contains(&format!("\"{name}\"")),
                "build.rs misses {name}"
            );
            let perm = format!("allow-{}", name.replace('_', "-"));
            assert!(cap.contains(&perm), "capability misses {perm}");
        }
    }
}
