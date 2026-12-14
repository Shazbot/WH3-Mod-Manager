//! Registers the webview-callable commands as an explicit app manifest, so each one needs a permission in
//! `capabilities/` (`allow-<command-with-dashes>`). Add a command here, in `lib.rs` and in the capability together.
const WEBVIEW_COMMANDS: &[&str] = &[
    "app_info",
    "app_send_api_exists",
    "app_renderer_main_mounted",
    "renderer_log",
    "smoke_ping",
    "smoke_report",
];

fn main() {
    tauri_build::try_build(
        tauri_build::Attributes::new().app_manifest(tauri_build::AppManifest::new().commands(WEBVIEW_COMMANDS)),
    )
    .expect("failed to run tauri-build");
}
