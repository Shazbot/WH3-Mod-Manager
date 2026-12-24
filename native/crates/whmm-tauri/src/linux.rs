//! The app's side of the Linux package (docs/NATIVE.md, "Tauri package for Linux"): what `whmm-launcher` asks for at
//! start, the report that the main page is ready, and what happens when a web process dies.
use std::cell::Cell;
use std::ffi::{c_char, c_int, c_void, CString};
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use webkit2gtk::{WebProcessTerminationReason, WebView, WebViewExt};

/// The launcher takes both codes as they are written here.
const EXIT_WEB_PROCESS: i32 = 70;
const EXIT_NO_DISPLAY: i32 = 78;
/// The packaged `libwebkit2gtk` looks for its helper processes under `/proc/self/fd/200` (the package script rewrites
/// the compiled-in folder), so this descriptor is the package's `lib` folder. No working directory is involved, and the
/// descriptor is close-on-exec, so no other program inherits it.
const LIB_FD: c_int = 200;
const O_CLOEXEC: c_int = 0o2000000;
const SECOND_DEATH: Duration = Duration::from_secs(60);

static MAIN_PAGE_READY: AtomicBool = AtomicBool::new(false);

#[link(name = "gtk-3")]
extern "C" {
    fn gtk_init_check(argc: *mut c_int, argv: *mut *mut *mut c_char) -> c_int;
    fn gtk_message_dialog_new(
        parent: *mut c_void,
        flags: c_int,
        kind: c_int,
        buttons: c_int,
        format: *const c_char,
        ...
    ) -> *mut c_void;
    fn gtk_window_set_title(window: *mut c_void, title: *const c_char);
    fn gtk_dialog_run(dialog: *mut c_void) -> c_int;
    fn gtk_widget_destroy(widget: *mut c_void);
}

#[link(name = "glib-2.0")]
extern "C" {
    fn g_unix_signal_add(signum: c_int, handler: unsafe extern "C" fn(*mut c_void) -> c_int, data: *mut c_void) -> u32;
}

extern "C" {
    fn dup3(old: c_int, new: c_int, flags: c_int) -> c_int;
}

/// `-nogpu`: the WebKitGTK switches for software rendering. The user's own values are recorded as the launcher records
/// them, so programs the app starts get those back.
fn disable_gpu() {
    for name in ["WEBKIT_DISABLE_DMABUF_RENDERER", "WEBKIT_DISABLE_COMPOSITING_MODE"] {
        let record = format!("{}{name}", whmm_backend::host_env::MARKER_PREFIX);
        if std::env::var_os(&record).is_none() {
            match std::env::var_os(name) {
                Some(value) => {
                    let mut original = std::ffi::OsString::from("=");
                    original.push(value);
                    std::env::set_var(record, original);
                }
                None => std::env::set_var(record, "-"),
            }
        }
        std::env::set_var(name, "1");
    }
}

/// Before anything else, while the process has one thread. Ends the process without a display.
pub fn prepare() {
    if let Some(lib) = std::env::var_os("WHMM_BUNDLE") {
        let opened = std::fs::File::open(&lib).and_then(|folder| {
            // SAFETY: duplicates a descriptor this function owns.
            match unsafe { dup3(folder.as_raw_fd(), LIB_FD, O_CLOEXEC) } {
                -1 => Err(std::io::Error::last_os_error()),
                _ => Ok(()),
            }
        });
        if let Err(error) = opened {
            eprintln!("whmm-tauri: cannot open the library folder: {error}");
            std::process::exit(1);
        }
        // The loader has read the path by now. Nothing this process starts may get it.
        let record = format!("{}LD_LIBRARY_PATH", whmm_backend::host_env::MARKER_PREFIX);
        match std::env::var_os(&record)
            .and_then(|value| whmm_backend::host_env::original_value(&value))
        {
            Some(value) => std::env::set_var("LD_LIBRARY_PATH", value),
            None => std::env::remove_var("LD_LIBRARY_PATH"),
        }
        std::env::remove_var(record);
    }
    if std::env::args_os().any(|arg| arg == "-nogpu") {
        disable_gpu();
    }
    // SAFETY: both arguments may be null.
    if unsafe { gtk_init_check(std::ptr::null_mut(), std::ptr::null_mut()) } == 0 {
        eprintln!("whmm-tauri: no graphical display is available (DISPLAY or WAYLAND_DISPLAY)");
        std::process::exit(EXIT_NO_DISPLAY);
    }
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() == Some("--show-start-error") {
        dialog(&args.next().unwrap_or_default());
        std::process::exit(0);
    }
}

fn dialog(text: &str) {
    let text = CString::new(text.replace('\0', " ")).unwrap_or_default();
    // SAFETY: GTK is initialised on this thread, and every string is NUL-terminated and outlives the call.
    unsafe {
        // Modal, error, a Close button.
        let dialog =
            gtk_message_dialog_new(std::ptr::null_mut(), 1, 3, 2, c"%s".as_ptr(), text.as_ptr());
        gtk_window_set_title(dialog, c"WH3 Mod Manager".as_ptr());
        gtk_dialog_run(dialog);
        gtk_widget_destroy(dialog);
    }
}

/// The main page reported ready: from here on nothing restarts the app.
pub fn main_page_ready() {
    MAIN_PAGE_READY.store(true, Ordering::SeqCst);
    if let Some(file) = std::env::var_os("WHMM_READY_FILE") {
        if let Err(error) = std::fs::write(file, b"ready") {
            log::warn!("Could not report the ready window to the launcher: {error}");
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum AfterDeath {
    Reload,
    Tell,
}

/// A window is reloaded once; a second death within a minute is told to the user instead.
fn after_death(last: &mut Option<Instant>, now: Instant) -> AfterDeath {
    match last.replace(now) {
        Some(before) if now.duration_since(before) < SECOND_DEATH => AfterDeath::Tell,
        _ => AfterDeath::Reload,
    }
}

fn web_process_gone(view: &WebView, reason: WebProcessTerminationReason, label: &str, last_death: &Cell<Option<Instant>>) {
    let message = format!("The web process of window '{label}' ended (reason {reason:?})");
    eprintln!("whmm-tauri: {message}");
    log::error!("{message}");
    if !MAIN_PAGE_READY.load(Ordering::SeqCst) {
        // The start failed: the launcher tries safer settings. Nothing has been written yet.
        std::process::exit(EXIT_WEB_PROCESS);
    }
    let mut last = last_death.get();
    let next = after_death(&mut last, Instant::now());
    last_death.set(last);
    match next {
        AfterDeath::Reload => view.reload(),
        AfterDeath::Tell => dialog(
            "The window stopped working twice within a minute.\n\nYour unsaved pack changes are still held by \
             the application. Restart it with 'wh3mm --safe-graphics' if this keeps happening.",
        ),
    }
}

/// SIGTERM ends the app the way quitting does (`ExitRequested`, then `Exit`, where the window state is saved). The
/// handler stays, so a second SIGTERM during a slow quit does not cut it off.
pub(crate) fn quit_on_sigterm(app: tauri::AppHandle) {
    const SIGTERM: c_int = 15;
    /// Runs on the main loop, not in the signal handler. 1: the handler stays.
    unsafe extern "C" fn quit(app: *mut c_void) -> c_int {
        // SAFETY: the pointer is the box leaked below, which lives as long as the process.
        unsafe { (*app.cast::<tauri::AppHandle>()).exit(0) };
        1
    }
    let app = Box::into_raw(Box::new(app));
    // SAFETY: `quit` matches `GSourceFunc`, and its data is never freed.
    unsafe { g_unix_signal_add(SIGTERM, quit, app.cast()) };
}

/// Watches the web process of every window. Staged edits live in Rust, so a reloaded window still has them.
pub fn plugin() -> tauri::plugin::TauriPlugin<tauri::Wry> {
    tauri::plugin::Builder::new("whmm-linux")
        .on_webview_ready(|webview| {
            let label = webview.label().to_owned();
            let watch = webview.with_webview(move |platform| {
                let last_death = Cell::new(None);
                platform.inner().connect_web_process_terminated(move |view, reason| {
                    web_process_gone(view, reason, &label, &last_death);
                });
            });
            if let Err(error) = watch {
                log::warn!("The web process of a window is not watched: {error}");
            }
        })
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_death_within_a_minute_is_not_reloaded() {
        let start = Instant::now();
        let mut last = None;
        assert_eq!(after_death(&mut last, start), AfterDeath::Reload);
        assert_eq!(
            after_death(&mut last, start + Duration::from_secs(59)),
            AfterDeath::Tell
        );
        assert_eq!(
            after_death(&mut last, start + Duration::from_secs(200)),
            AfterDeath::Reload
        );
    }
}
