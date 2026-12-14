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
    }
}
