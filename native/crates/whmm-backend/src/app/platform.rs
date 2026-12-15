//! Process facts that were `NET SESSION` and a registry read in `index.ts`: whether the app is elevated and whether it
//! may create symbolic links. Both are known synchronously, so the start-up handshake no longer races them.

/// `IsUserAnAdmin`: true for an elevated process. Unix-like systems need no elevation for symbolic links, so true there
/// (the TypeScript did the same).
pub fn is_admin() -> bool {
    #[cfg(windows)]
    {
        // SAFETY: no arguments, no pointers.
        unsafe { windows_sys::Win32::UI::Shell::IsUserAnAdmin() != 0 }
    }
    #[cfg(not(windows))]
    {
        true
    }
}

#[cfg(windows)]
const DEVELOPER_MODE_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\AppModelUnlock";
#[cfg(windows)]
const DEVELOPER_MODE_VALUE: &str = "AllowDevelopmentWithoutDevLicense";

/// The Windows Developer Mode switch (`HKLM\...\AppModelUnlock\AllowDevelopmentWithoutDevLicense` is 1). Any read
/// failure counts as off; other platforms count as on.
pub fn developer_mode_enabled() -> bool {
    #[cfg(windows)]
    {
        use winreg::enums::HKEY_LOCAL_MACHINE;
        use winreg::RegKey;
        let key = match RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(DEVELOPER_MODE_KEY) {
            Ok(key) => key,
            Err(_) => return false,
        };
        key.get_value::<u32, _>(DEVELOPER_MODE_VALUE).map(|value| value == 1).unwrap_or(false)
    }
    #[cfg(not(windows))]
    {
        true
    }
}

/// The OS UI language (`en-US`): `GetUserPreferredUILanguages` on Windows, the locale variables elsewhere.
pub fn os_locale() -> Option<String> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Globalization::{GetUserPreferredUILanguages, MUI_LANGUAGE_NAME};
        let mut count = 0u32;
        let mut length = 0u32;
        // SAFETY: the first call only asks for the buffer length.
        let sized = unsafe { GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, std::ptr::null_mut(), &mut length) };
        if sized == 0 || length == 0 {
            return None;
        }
        let mut buffer = vec![0u16; length as usize];
        // SAFETY: `buffer` holds `length` UTF-16 units.
        let read = unsafe { GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, buffer.as_mut_ptr(), &mut length) };
        if read == 0 {
            return None;
        }
        // A double-NUL terminated list; the first entry is the preferred language.
        let first = buffer.split(|unit| *unit == 0).next()?;
        let text = String::from_utf16_lossy(first);
        (!text.is_empty()).then_some(text)
    }
    #[cfg(not(windows))]
    {
        ["LC_ALL", "LC_MESSAGES", "LANG"].iter().find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()))
    }
}

/// An elevated process can always create links; otherwise Developer Mode decides (read only when needed).
pub fn can_create_symbolic_links(is_admin: bool, developer_mode: impl FnOnce() -> bool) -> bool {
    is_admin || developer_mode()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admin_skips_the_developer_mode_read() {
        assert!(can_create_symbolic_links(true, || panic!("must not be read")));
    }

    #[test]
    fn developer_mode_decides_for_a_normal_process() {
        assert!(can_create_symbolic_links(false, || true));
        assert!(!can_create_symbolic_links(false, || false));
    }

    #[test]
    fn probes_do_not_panic() {
        let _ = is_admin();
        let _ = developer_mode_enabled();
        let _ = os_locale();
    }
}
