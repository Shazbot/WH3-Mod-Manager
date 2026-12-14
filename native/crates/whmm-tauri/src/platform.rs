//! Windows start-up checks: the WebView2 runtime must exist, otherwise the app tells the user and exits
//! (the audit's decision). Other platforms have nothing to check yet.

/// True when an Evergreen WebView2 runtime (or a fixed one named by the standard env var) is installed.
#[cfg(windows)]
pub fn webview2_installed() -> bool {
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    use winreg::RegKey;
    if std::env::var_os("WEBVIEW2_BROWSER_EXECUTABLE_FOLDER").is_some_and(|v| !v.is_empty()) {
        return true;
    }
    const CLIENT: &str = r"Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}";
    let versions = [
        (HKEY_LOCAL_MACHINE, format!(r"SOFTWARE\WOW6432Node\{CLIENT}")),
        (HKEY_LOCAL_MACHINE, format!(r"SOFTWARE\{CLIENT}")),
        (HKEY_CURRENT_USER, format!(r"Software\{CLIENT}")),
    ];
    versions.iter().any(|(hive, path)| {
        RegKey::predef(*hive)
            .open_subkey(path)
            .and_then(|key| key.get_value::<String, _>("pv"))
            .is_ok_and(|pv| !pv.is_empty() && pv != "0.0.0.0")
    })
}

#[cfg(not(windows))]
pub fn webview2_installed() -> bool {
    true
}

/// Native error message box (blocks until dismissed). Console text on other platforms.
#[cfg(windows)]
pub fn fatal_message(title: &str, text: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
    let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let (title, text) = (wide(title), wide(text));
    // SAFETY: both buffers are NUL-terminated and outlive the call; a null owner window is allowed.
    unsafe {
        MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_OK | MB_ICONERROR);
    }
}

#[cfg(not(windows))]
pub fn fatal_message(title: &str, text: &str) {
    eprintln!("{title}: {text}");
}

#[cfg(all(test, windows))]
mod tests {
    #[test]
    fn webview2_check_does_not_panic() {
        let _ = super::webview2_installed();
    }
}
