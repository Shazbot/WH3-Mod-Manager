//! WHMM Tauri shell (T0 scaffold): opens the unchanged React main window through the `window.api` shim.
//! No orchestration is ported yet; see docs/NATIVE.md "Tauri shell (T0)".
pub mod commands;
pub mod platform;
pub mod sink;
pub mod user_data;

use std::sync::Arc;

use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};
use tauri_specta::{collect_commands, ErrorHandlingMode};

use sink::TauriEventSink;

/// The window labels (`capabilities/main.json` lists the same four). T0 creates only `main`.
pub const MAIN_WINDOW: &str = "main";
/// Page of the main window inside `frontendDist` (must keep `/main_window` in the path: `TopBar.tsx` routes on it).
pub const MAIN_PAGE: &str = "main_window/index.html";

/// The WebView2 default context menu cannot be switched off through Tauri 2.13's builder, so the page
/// suppresses it (bubble phase: React `onContextMenu` handlers still run). Electron shows no menu either.
const NO_CONTEXT_MENU: &str = "document.addEventListener('contextmenu', function (e) { e.preventDefault(); });";

/// tauri-specta builder: the one place that lists the webview-callable commands (keep `build.rs` and the
/// capability in step). Also used by the bindings test.
pub fn specta_builder() -> tauri_specta::Builder<tauri::Wry> {
    tauri_specta::Builder::<tauri::Wry>::new()
        .commands(collect_commands![
            commands::app_info,
            commands::app_send_api_exists,
            commands::app_renderer_main_mounted,
            commands::renderer_log,
            commands::app_read_config,
            commands::app_save_config,
            commands::app_request_game_change,
            commands::app_request_language_change,
            commands::app_sync_features_for_modders,
            commands::app_sync_modders_prefix,
            commands::app_sync_tree_display_modes,
            commands::app_set_skills_view_options,
            commands::app_get_data_folder,
            commands::app_custom_mod_folder_statuses,
            commands::app_update_custom_mod_sources,
            commands::app_select_content_folder,
            commands::app_select_game_folder,
            commands::smoke_ping,
            commands::smoke_report
        ])
        .error_handling(ErrorHandlingMode::Throw)
}

/// Starts the app. Exits the process itself when the machine cannot run it (no WebView2).
pub fn run() {
    if !platform::webview2_installed() {
        platform::fatal_message(
            "WH3 Mod Manager",
            "The Microsoft Edge WebView2 Runtime is not installed, and WH3 Mod Manager cannot start without it.\n\n\
             Install it from https://developer.microsoft.com/microsoft-edge/webview2/ and start the app again.",
        );
        std::process::exit(1);
    }
    let builder = specta_builder();
    let result = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(builder.invoke_handler())
        .setup(move |app| {
            builder.mount_events(app);
            let smoke = commands::manage(app.handle());
            let user_data = user_data::resolve_current(tauri::is_dev());
            let webview_dir = user_data::webview_data_dir(&user_data);
            std::fs::create_dir_all(&webview_dir)?;
            eprintln!("whmm-tauri: user data folder {}", user_data.display());

            let sink = Arc::new(TauriEventSink::new(app.handle().clone()));
            let backend = whmm_backend::Backend::new(app.package_info().version.to_string(), sink);
            backend
                .app()
                .state_init(whmm_backend::app::PlatformFacts {
                    is_dev: tauri::is_dev(),
                    app_version: app.package_info().version.to_string(),
                    user_data_dir: user_data.to_string_lossy().into_owned(),
                    exe_dir: std::env::current_exe().ok().and_then(|exe| exe.parent().map(|dir| dir.to_string_lossy().into_owned())).unwrap_or_default(),
                    start_args: std::env::args().skip(1).collect(),
                    os_locale: None,
                    // No TypeScript runs next to the Tauri shell: game switches have no unported side effects to wait for.
                    external_hooks: false,
                })
                .map_err(|e| e.message)?;
            // `log` records (Rust code, plugins) go to the app log file, as electron-log's file transport did.
            whmm_backend::log_bridge::install(backend.app().log_sink(), log::LevelFilter::Info);
            app.manage(backend);
            app.manage(user_data::UserDataDir(user_data));

            let mut window = WebviewWindowBuilder::new(app, MAIN_WINDOW, WebviewUrl::App(MAIN_PAGE.into()))
                .title("WH3 Mod Manager")
                .inner_size(1280.0, 900.0)
                .decorations(true)
                .data_directory(webview_dir)
                // HTML5 drag and drop (mod rows, node editor) needs Tauri's own drop handler off; native file
                // drops are only wanted in the viewer window (audit section 5).
                .disable_drag_drop_handler();
            if !tauri::is_dev() {
                window = window.initialization_script(NO_CONTEXT_MENU);
            }
            if let Some(icon) = app.default_window_icon() {
                window = window.icon(icon.clone())?;
            }
            window.build()?;
            smoke.start_watchdog(app.handle().clone());
            Ok(())
        })
        .run(tauri::generate_context!());
    if let Err(error) = result {
        platform::fatal_message("WH3 Mod Manager", &format!("The application failed to start:\n\n{error}"));
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bindings_path() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../src/platform/tauriBindings.ts")
    }

    /// Generates the bindings next to the target dir and returns the text (LF).
    fn generate() -> String {
        let out = std::env::temp_dir().join(format!("whmm-tauri-bindings-{}.ts", std::process::id()));
        specta_builder()
            .export(specta_typescript::Typescript::default().header("/* eslint-disable */"), &out)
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
        let current = std::fs::read_to_string(&path).unwrap_or_default().replace("\r\n", "\n");
        assert!(
            current == fresh,
            "src/platform/tauriBindings.ts is stale. Regenerate: cd native && WHMM_UPDATE_BINDINGS=1 cargo test -p whmm-tauri tauri_bindings"
        );
    }

    #[test]
    fn bindings_expose_only_the_webview_commands() {
        let text = generate();
        for needle in ["appInfo", "appSendApiExists", "appRendererMainMounted", "appReadConfig", "appSaveConfig", "appSelectContentFolder", "rendererLog", "smokePing", "smokeReport"] {
            assert!(text.contains(needle), "missing {needle}");
        }
        for banned in ["backendCommand", "nativeStatus", "devTicker"] {
            assert!(!text.contains(banned), "F1 command {banned} must not be exposed");
        }
    }

    /// `build.rs` (app manifest), the capability and the specta list must name the same commands.
    #[test]
    fn capability_and_manifest_list_the_same_commands() {
        let build_rs = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("build.rs")).unwrap();
        let cap = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("capabilities/main.json")).unwrap();
        for name in std::iter::once("app_info").chain(["renderer_log", "smoke_ping", "smoke_report"]).chain(["app_send_api_exists", "app_renderer_main_mounted", "app_read_config", "app_save_config", "app_request_game_change", "app_request_language_change", "app_sync_features_for_modders", "app_sync_modders_prefix", "app_sync_tree_display_modes", "app_set_skills_view_options", "app_get_data_folder", "app_custom_mod_folder_statuses", "app_update_custom_mod_sources", "app_select_content_folder", "app_select_game_folder"]) {
            assert!(build_rs.contains(&format!("\"{name}\"")), "build.rs misses {name}");
            let perm = format!("allow-{}", name.replace('_', "-"));
            assert!(cap.contains(&perm), "capability misses {perm}");
        }
    }
}
