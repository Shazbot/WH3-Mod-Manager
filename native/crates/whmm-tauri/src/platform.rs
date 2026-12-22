//! Windows start-up: whether the WebView2 runtime is there, and the native message boxes used before any window
//! exists (`webview2.rs` decides what is shown). Other platforms have nothing to check yet.

/// True when the WebView2 loader finds a runtime for this process: the same call the window creation depends on. It
/// covers the per-machine and per-user registry entries Microsoft documents and `WEBVIEW2_BROWSER_EXECUTABLE_FOLDER`.
#[cfg(windows)]
pub fn webview2_installed() -> bool {
    tauri::webview_version().is_ok_and(|version| !version.is_empty() && version != "0.0.0.0")
}

#[cfg(not(windows))]
pub fn webview2_installed() -> bool {
    true
}

/// A box in front of everything: it may be shown with no window of ours and after an update, when the process has no
/// right to take the foreground.
#[cfg(windows)]
fn message_box(title: &str, text: &str, kind: u32) -> i32 {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_SETFOREGROUND, MB_TOPMOST};
    let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let (title, text) = (wide(title), wide(text));
    // SAFETY: both buffers are NUL-terminated and outlive the call; a null owner window is allowed.
    unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), kind | MB_SETFOREGROUND | MB_TOPMOST) }
}

/// Native error message box (blocks until dismissed). Console text on other platforms.
#[cfg(windows)]
pub fn fatal_message(title: &str, text: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK};
    message_box(title, text, MB_OK | MB_ICONERROR);
}

#[cfg(not(windows))]
pub fn fatal_message(title: &str, text: &str) {
    eprintln!("{title}: {text}");
}

/// Native Yes/No question; true for Yes.
#[cfg(windows)]
pub fn ask_yes_no(title: &str, text: &str) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{IDYES, MB_ICONQUESTION, MB_YESNO};
    message_box(title, text, MB_YESNO | MB_ICONQUESTION) == IDYES
}

#[cfg(all(test, windows))]
mod tests {
    /// The check runs before anything else at every start. Run with `--nocapture` to see the time.
    #[test]
    fn webview2_check_answers_quickly() {
        let started = std::time::Instant::now();
        let installed = super::webview2_installed();
        println!("webview2_installed() = {installed} in {:?}", started.elapsed());
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
    }
}
