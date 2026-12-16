//! Registers the webview-callable commands as an explicit app manifest, so each one needs a permission in
//! `capabilities/` (`allow-<command-with-dashes>`). Add a command here, in `lib.rs` and in the capability together.
const WEBVIEW_COMMANDS: &[&str] = &[
    "app_info",
    "app_send_api_exists",
    "app_renderer_main_mounted",
    "renderer_log",
    "app_open_path",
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
    "app_control_ready",
    "app_control_response",
    "smoke_ping",
    "smoke_report",
    "app_read_config",
    "app_save_config",
    "app_request_game_change",
    "app_request_language_change",
    "app_sync_features_for_modders",
    "app_sync_modders_prefix",
    "app_sync_tree_display_modes",
    "app_set_skills_view_options",
    "app_get_data_folder",
    "app_read_mods",
    "app_get_customizable_mods",
    "app_request_saves",
    "app_get_packs_in_save",
    "app_get_list_of_packs_in_save",
    "app_custom_mod_folder_statuses",
    "app_update_custom_mod_sources",
    "app_select_content_folder",
    "app_select_game_folder",
];

fn main() {
    tauri_build::try_build(
        tauri_build::Attributes::new().app_manifest(tauri_build::AppManifest::new().commands(WEBVIEW_COMMANDS)),
    )
    .expect("failed to run tauri-build");
}
