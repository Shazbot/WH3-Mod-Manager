//! The app's side of the Linux package (docs/NATIVE.md, "Tauri package for Linux"): what `whmm-launcher` asks for at
//! start, the report that the main page is ready, and what happens when a web process dies.
use std::ffi::{c_char, c_int, c_ulong, c_void, CString};
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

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

#[link(name = "gobject-2.0")]
extern "C" {
    fn g_signal_connect_data(
        instance: *mut c_void,
        signal: *const c_char,
        handler: unsafe extern "C" fn(*mut c_void, c_int, *mut c_void),
        data: *mut c_void,
        destroy: *const c_void,
        flags: c_int,
    ) -> c_ulong;
}

#[link(name = "webkit2gtk-4.1")]
extern "C" {
    fn webkit_web_view_reload(view: *mut c_void);
}

extern "C" {
    fn dup3(old: c_int, new: c_int, flags: c_int) -> c_int;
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

struct Watched {
    label: String,
    last_death: Option<Instant>,
}

unsafe extern "C" fn web_process_gone(view: *mut c_void, reason: c_int, data: *mut c_void) {
    // SAFETY: the box `watch` leaked for this view, used on the main thread only.
    let watched = unsafe { &mut *data.cast::<Watched>() };
    let message = format!(
        "The web process of window '{}' ended (reason {reason})",
        watched.label
    );
    eprintln!("whmm-tauri: {message}");
    log::error!("{message}");
    if !MAIN_PAGE_READY.load(Ordering::SeqCst) {
        // The start failed: the launcher tries safer settings. Nothing has been written yet.
        std::process::exit(EXIT_WEB_PROCESS);
    }
    match after_death(&mut watched.last_death, Instant::now()) {
        // SAFETY: the view that raised the signal.
        AfterDeath::Reload => unsafe { webkit_web_view_reload(view) },
        AfterDeath::Tell => dialog(
            "The window stopped working twice within a minute.\n\nYour unsaved pack changes are still held by \
             the application. Restart it with 'wh3mm --safe-graphics' if this keeps happening.",
        ),
    }
}

/// Watches the web process of every window. Staged edits live in Rust, so a reloaded window still has them.
pub fn plugin() -> tauri::plugin::TauriPlugin<tauri::Wry> {
    tauri::plugin::Builder::new("whmm-linux")
        .on_webview_ready(|webview| {
            let label = webview.label().to_owned();
            let watch = webview.with_webview(move |platform| {
                let view = platform.inner();
                // A gtk-rs object is one pointer to the GObject; a direct `webkit2gtk` dependency is not needed for it.
                assert_eq!(
                    std::mem::size_of_val(&view),
                    std::mem::size_of::<*mut c_void>()
                );
                // SAFETY: the size is checked above; the pointer is used while the view is alive.
                let raw: *mut c_void = unsafe { std::mem::transmute_copy(&view) };
                let data = Box::into_raw(Box::new(Watched {
                    label,
                    last_death: None,
                }));
                // SAFETY: a live WebKitWebView, a handler of the signal's signature, data that is never freed.
                unsafe {
                    g_signal_connect_data(
                        raw,
                        c"web-process-terminated".as_ptr(),
                        web_process_gone,
                        data.cast(),
                        std::ptr::null(),
                        0,
                    );
                }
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
