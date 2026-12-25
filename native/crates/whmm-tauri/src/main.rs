// Hide the console window in release builds on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() {
    // mimalloc keeps freed memory until it is told otherwise.
    whmm_backend::set_allocator_collect(|| mimalloc::collect(true));
    whmm_tauri::run();
}
