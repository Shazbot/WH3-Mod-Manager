//! Help when the WebView2 runtime is missing (T10d): ask, run Microsoft's Evergreen Bootstrapper that the zip ships in
//! `resources`, check again and start. The decisions are here, behind [`System`]; the Windows calls are in `windows`.
//! At most one question per start, and at most one restart (marked by [`RETRIED_ENV`]).

use std::path::PathBuf;

/// Where the user can get the runtime by hand.
pub const DOWNLOAD_ADDRESS: &str = "https://developer.microsoft.com/microsoft-edge/webview2/";
/// Asked with the question: Microsoft wants the user to accept its terms.
const INSTALL_QUESTION: &str = "Install it now? This needs an internet connection.\n\n\
     By choosing Yes you accept Microsoft's licence terms for the WebView2 Runtime:\n\
     https://developer.microsoft.com/microsoft-edge/api/eula/webview2\n\
     The Runtime may send information about its use to Microsoft: https://aka.ms/privacy";
/// Set for the one restart after an installation; that process asks nothing.
#[cfg_attr(not(windows), allow(dead_code))]
pub const RETRIED_ENV: &str = "WHMM_WEBVIEW2_RETRIED";
/// The bootstrapper, relative to the folder of the executable (`scripts/package-tauri.cjs` puts it there).
#[cfg_attr(not(windows), allow(dead_code))]
pub const BOOTSTRAPPER: &str = "resources/MicrosoftEdgeWebview2Setup.exe";

/// What `run` does next.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Start,
    /// End the process with this code. A restart, if any, has already been started.
    Exit(i32),
}

pub trait System {
    fn installed(&self) -> bool;
    /// Waits for an installation that has ended with success to become visible.
    fn wait_until_installed(&self) -> bool;
    /// Yes/No box.
    fn ask(&self, text: &str) -> bool;
    /// Message box with OK.
    fn tell(&self, text: &str);
    /// The bootstrapper, checked to be Microsoft's, or why it cannot be used.
    fn bootstrapper(&self) -> Result<PathBuf, String>;
    /// Runs it with its own progress window and waits: its exit code, or why it did not start.
    fn install(&self, bootstrapper: &std::path::Path) -> Result<i32, String>;
    /// Starts this program again with [`RETRIED_ENV`] set.
    fn restart(&self) -> Result<(), String>;
}

fn manual() -> String {
    format!("You can install it from {DOWNLOAD_ADDRESS} and then start WH3 Mod Manager again.")
}

fn give_up(system: &dyn System, reason: &str) -> Outcome {
    system.tell(&format!("{reason}\n\n{}", manual()));
    Outcome::Exit(1)
}

/// Runs the bootstrapper. `Ok(true)`: the runtime is there now. `Ok(false)`: the installer reported success, but this
/// process does not see the runtime.
fn install(system: &dyn System) -> Result<bool, String> {
    let bootstrapper = system
        .bootstrapper()
        .map_err(|reason| format!("The WebView2 installer cannot be used: {reason}"))?;
    let code = system
        .install(&bootstrapper)
        .map_err(|reason| format!("The WebView2 installer could not be run: {reason}"))?;
    if code == 0 {
        Ok(system.wait_until_installed())
    } else if system.installed() {
        Ok(true)
    } else {
        Err(format!(
            "The WebView2 installation failed or was cancelled (exit code {code}, 0x{:08X}). It needs an internet \
             connection.",
            code as u32
        ))
    }
}

fn restart(system: &dyn System) -> Outcome {
    match system.restart() {
        Ok(()) => Outcome::Exit(0),
        Err(error) => give_up(system, &format!("WH3 Mod Manager could not restart itself: {error}")),
    }
}

/// Before the first window.
pub fn ensure_runtime(system: &dyn System, retried: bool) -> Outcome {
    if system.installed() {
        return Outcome::Start;
    }
    const MISSING: &str = "WH3 Mod Manager needs the Microsoft Edge WebView2 Runtime, which is not installed.";
    if retried {
        return give_up(system, &format!("{MISSING} It is still not found after the installation."));
    }
    if !system.ask(&format!("{MISSING}\n\n{INSTALL_QUESTION}")) {
        return give_up(system, MISSING);
    }
    match install(system) {
        Ok(true) => Outcome::Start,
        Ok(false) => restart(system),
        Err(reason) => give_up(system, &reason),
    }
}

/// The check passed, but the first window could not be made because of WebView2.
pub fn window_failed(system: &dyn System, error: &str, retried: bool) -> Outcome {
    let failed = format!(
        "WH3 Mod Manager could not open its window. The Microsoft Edge WebView2 Runtime may be missing or damaged.\n\n\
         ({error})"
    );
    if retried || !system.ask(&format!("{failed}\n\n{INSTALL_QUESTION}")) {
        return give_up(system, &failed);
    }
    // Either way a new process: this one has already loaded the runtime that failed.
    match install(system) {
        Ok(_) => restart(system),
        Err(reason) => give_up(system, &reason),
    }
}

/// Whether building a window failed in the webview, not in the window itself.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn is_webview_error(error: &tauri::Error) -> bool {
    let text = format!("{error:?}");
    text.contains("CreateWebview") || text.contains("WebviewRuntimeNotInstalled")
}

#[cfg(windows)]
pub mod windows {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
    use windows_sys::Win32::Security::Cryptography::{CertGetNameStringW, CERT_NAME_SIMPLE_DISPLAY_TYPE};
    use windows_sys::Win32::Security::WinTrust::{
        WTHelperGetProvCertFromChain, WTHelperGetProvSignerFromChain, WTHelperProvDataFromStateData, WinVerifyTrust,
        WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_FILE_INFO, WTD_CACHE_ONLY_URL_RETRIEVAL,
        WTD_CHOICE_FILE, WTD_REVOKE_NONE, WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY, WTD_UI_NONE,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AllowSetForegroundWindow, DispatchMessageW, MsgWaitForMultipleObjects, PeekMessageW, TranslateMessage, MSG,
        PM_REMOVE, QS_ALLINPUT,
    };

    const PUBLISHER: &str = "Microsoft Corporation";

    /// The real calls. `before_restart` releases what would turn the new process away (the single-instance lock).
    pub struct Windows<'a> {
        pub before_restart: &'a dyn Fn(),
    }

    impl super::System for Windows<'_> {
        fn installed(&self) -> bool {
            crate::platform::webview2_installed()
        }

        fn wait_until_installed(&self) -> bool {
            let deadline = Instant::now() + Duration::from_secs(20);
            loop {
                if self.installed() {
                    return true;
                }
                if Instant::now() >= deadline {
                    return false;
                }
                pump_for(Duration::from_millis(500));
            }
        }

        fn ask(&self, text: &str) -> bool {
            crate::platform::ask_yes_no("WH3 Mod Manager", text)
        }

        fn tell(&self, text: &str) {
            crate::platform::fatal_message("WH3 Mod Manager", text);
        }

        fn bootstrapper(&self) -> Result<PathBuf, String> {
            let path = std::env::current_exe()
                .ok()
                .and_then(|exe| exe.parent().map(|dir| super::BOOTSTRAPPER.split('/').fold(dir.to_path_buf(), |path, part| path.join(part))))
                .ok_or("the program folder is unknown")?;
            if !path.is_file() {
                return Err(format!("{} is missing.", path.display()));
            }
            Ok(path)
        }

        fn install(&self, bootstrapper: &Path) -> Result<i32, String> {
            // Held until the program runs, so the file that was checked cannot be replaced in between.
            const FILE_SHARE_READ: u32 = 1;
            let _held = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ)
                .open(bootstrapper)
                .map_err(|error| error.to_string())?;
            if !signed_by(bootstrapper, PUBLISHER) {
                return Err(format!("{} has no valid signature of {PUBLISHER}.", bootstrapper.display()));
            }
            // No "runas": without elevation the runtime is installed for this user.
            let mut child = std::process::Command::new(bootstrapper)
                .arg("/install")
                .spawn()
                .map_err(|error| error.to_string())?;
            // SAFETY: a process id; the call only passes on the right to come to the front.
            unsafe { AllowSetForegroundWindow(child.id()) };
            let handle = child.as_raw_handle();
            // Messages are pumped while waiting, so Windows never takes the process for hung.
            loop {
                // SAFETY: one valid process handle, owned by `child`.
                let woken = unsafe { MsgWaitForMultipleObjects(1, &handle, 0, u32::MAX, QS_ALLINPUT) };
                if woken == WAIT_OBJECT_0 + 1 {
                    pump();
                    continue;
                }
                let status = child.wait().map_err(|error| error.to_string())?;
                return Ok(status.code().unwrap_or(-1));
            }
        }

        fn restart(&self) -> Result<(), String> {
            let exe = std::env::current_exe().map_err(|error| error.to_string())?;
            (self.before_restart)();
            std::process::Command::new(exe)
                .args(std::env::args_os().skip(1))
                .env(super::RETRIED_ENV, "1")
                .spawn()
                .map(|_| ())
                .map_err(|error| error.to_string())
        }
    }

    fn pump() {
        // SAFETY: `message` is a plain struct the calls fill; a null window means every window of this thread.
        unsafe {
            let mut message: MSG = std::mem::zeroed();
            while PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }

    fn pump_for(time: Duration) {
        pump();
        std::thread::sleep(time);
    }

    /// A valid Authenticode signature (WinVerifyTrust, without network) whose signer's certificate is `publisher`'s.
    pub fn signed_by(path: &Path, publisher: &str) -> bool {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        // SAFETY: zero is a valid value of both structs; every pointer set below outlives the two calls.
        unsafe {
            let mut file: WINTRUST_FILE_INFO = std::mem::zeroed();
            file.cbStruct = size_of::<WINTRUST_FILE_INFO>() as u32;
            file.pcwszFilePath = wide.as_ptr();
            let mut data: WINTRUST_DATA = std::mem::zeroed();
            data.cbStruct = size_of::<WINTRUST_DATA>() as u32;
            data.dwUIChoice = WTD_UI_NONE;
            data.fdwRevocationChecks = WTD_REVOKE_NONE;
            data.dwUnionChoice = WTD_CHOICE_FILE;
            data.Anonymous.pFile = &mut file;
            data.dwStateAction = WTD_STATEACTION_VERIFY;
            data.dwProvFlags = WTD_CACHE_ONLY_URL_RETRIEVAL;
            let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
            // Only through this pointer from here on: the calls write into the struct.
            let state = &raw mut data;
            let trusted = WinVerifyTrust(std::ptr::null_mut(), &mut action, state.cast::<c_void>()) == 0;
            let matches = trusted && signer_name(&*state).as_deref() == Some(publisher);
            (*state).dwStateAction = WTD_STATEACTION_CLOSE;
            WinVerifyTrust(std::ptr::null_mut(), &mut action, state.cast::<c_void>());
            matches
        }
    }

    /// # Safety
    /// `data` holds the state of a successful `WTD_STATEACTION_VERIFY` that is not closed yet.
    unsafe fn signer_name(data: &WINTRUST_DATA) -> Option<String> {
        // SAFETY: the helpers return null or pointers into the state, which the caller keeps open.
        unsafe {
            let provider = WTHelperProvDataFromStateData(data.hWVTStateData);
            if provider.is_null() {
                return None;
            }
            let signer = WTHelperGetProvSignerFromChain(provider, 0, 0, 0);
            if signer.is_null() {
                return None;
            }
            let certificate = WTHelperGetProvCertFromChain(signer, 0);
            if certificate.is_null() {
                return None;
            }
            let mut name = [0u16; 256];
            let length = CertGetNameStringW(
                (*certificate).pCert,
                CERT_NAME_SIMPLE_DISPLAY_TYPE,
                0,
                std::ptr::null(),
                name.as_mut_ptr(),
                name.len() as u32,
            );
            // The length counts the terminating zero; 1 means no name.
            (length > 1).then(|| String::from_utf16_lossy(&name[..length as usize - 1]))
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// Windows' own signed programs verify; this test executable and a changed copy do not.
        #[test]
        fn only_a_valid_signature_of_the_publisher_passes() {
            let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
            // Signed inside the file, not through a catalog, unlike most of System32.
            let signed = system.join("explorer.exe");
            let publisher = "Microsoft Windows";
            assert!(signed_by(&signed, publisher));
            assert!(!signed_by(&signed, "Microsoft Corporation"));
            assert!(!signed_by(&std::env::current_exe().unwrap(), publisher));
            let changed = std::env::temp_dir().join(format!("whmm-signature-{}.exe", std::process::id()));
            let mut bytes = std::fs::read(&signed).unwrap();
            let middle = bytes.len() / 2;
            bytes[middle] ^= 1;
            std::fs::write(&changed, bytes).unwrap();
            assert!(!signed_by(&changed, publisher));
            std::fs::remove_file(changed).unwrap();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    struct Fake {
        /// Answers of `installed` before and after the installer ran.
        before: bool,
        after: bool,
        yes: bool,
        bootstrapper: Result<PathBuf, String>,
        install: Result<i32, String>,
        restart: Result<(), String>,
        ran: Cell<u32>,
        restarted: Cell<u32>,
        questions: Cell<u32>,
        messages: RefCell<Vec<String>>,
    }

    impl Default for Fake {
        fn default() -> Self {
            Fake {
                before: false,
                after: true,
                yes: true,
                bootstrapper: Ok(PathBuf::from("setup.exe")),
                install: Ok(0),
                restart: Ok(()),
                ran: Cell::new(0),
                restarted: Cell::new(0),
                questions: Cell::new(0),
                messages: RefCell::default(),
            }
        }
    }

    impl System for Fake {
        fn installed(&self) -> bool {
            if self.ran.get() > 0 { self.after } else { self.before }
        }
        fn wait_until_installed(&self) -> bool {
            self.installed()
        }
        fn ask(&self, _: &str) -> bool {
            self.questions.set(self.questions.get() + 1);
            self.yes
        }
        fn tell(&self, text: &str) {
            self.messages.borrow_mut().push(text.to_owned());
        }
        fn bootstrapper(&self) -> Result<PathBuf, String> {
            self.bootstrapper.clone()
        }
        fn install(&self, _: &std::path::Path) -> Result<i32, String> {
            self.ran.set(self.ran.get() + 1);
            self.install.clone()
        }
        fn restart(&self) -> Result<(), String> {
            self.restarted.set(self.restarted.get() + 1);
            self.restart.clone()
        }
    }

    impl Fake {
        /// The one message shown, which must name the download address.
        fn message(&self) -> String {
            let messages = self.messages.borrow();
            assert_eq!(messages.len(), 1, "{messages:?}");
            assert!(messages[0].contains(DOWNLOAD_ADDRESS), "{messages:?}");
            messages[0].clone()
        }
        fn counts(&self) -> (u32, u32, u32) {
            (self.questions.get(), self.ran.get(), self.restarted.get())
        }
    }

    #[test]
    fn installed_starts_without_a_question() {
        let fake = Fake { before: true, ..Fake::default() };
        assert_eq!(ensure_runtime(&fake, false), Outcome::Start);
        assert_eq!(fake.counts(), (0, 0, 0));
    }

    #[test]
    fn no_shows_the_address_and_exits() {
        let fake = Fake { yes: false, ..Fake::default() };
        assert_eq!(ensure_runtime(&fake, false), Outcome::Exit(1));
        assert_eq!(fake.counts(), (1, 0, 0));
        fake.message();
    }

    #[test]
    fn yes_and_success_starts_in_the_same_process() {
        let fake = Fake::default();
        assert_eq!(ensure_runtime(&fake, false), Outcome::Start);
        assert_eq!(fake.counts(), (1, 1, 0));
        assert!(fake.messages.borrow().is_empty());
    }

    #[test]
    fn success_that_is_not_seen_restarts_once_and_never_asks_again() {
        let fake = Fake { after: false, ..Fake::default() };
        assert_eq!(ensure_runtime(&fake, false), Outcome::Exit(0));
        assert_eq!(fake.counts(), (1, 1, 1));

        let second = Fake::default();
        assert_eq!(ensure_runtime(&second, true), Outcome::Exit(1));
        assert_eq!(second.counts(), (0, 0, 0));
        assert!(second.message().contains("still not found"));
    }

    #[test]
    fn a_restart_that_fails_is_reported() {
        let fake = Fake { after: false, restart: Err("denied".into()), ..Fake::default() };
        assert_eq!(ensure_runtime(&fake, false), Outcome::Exit(1));
        assert!(fake.message().contains("denied"));
    }

    #[test]
    fn a_missing_or_unsigned_bootstrapper_is_reported() {
        let missing = Fake { bootstrapper: Err("setup.exe is missing.".into()), ..Fake::default() };
        assert_eq!(ensure_runtime(&missing, false), Outcome::Exit(1));
        assert_eq!(missing.counts(), (1, 0, 0));
        assert!(missing.message().contains("setup.exe is missing."));

        let unsigned = Fake {
            install: Err("setup.exe has no valid signature.".into()),
            after: false,
            ..Fake::default()
        };
        assert_eq!(ensure_runtime(&unsigned, false), Outcome::Exit(1));
        assert!(unsigned.message().contains("no valid signature"));
    }

    #[test]
    fn a_failed_installer_is_reported_with_its_exit_code() {
        let fake = Fake { install: Ok(-2147012889), after: false, ..Fake::default() };
        assert_eq!(ensure_runtime(&fake, false), Outcome::Exit(1));
        assert_eq!(fake.counts(), (1, 1, 0));
        assert!(fake.message().contains("exit code -2147012889, 0x80072EE7"));

        // A code that is not 0 although the runtime is there now (installed by someone else meanwhile).
        let there = Fake { install: Ok(1), ..Fake::default() };
        assert_eq!(ensure_runtime(&there, false), Outcome::Start);
    }

    #[test]
    fn a_failed_window_asks_once_and_restarts() {
        let fake = Fake { before: true, ..Fake::default() };
        assert_eq!(window_failed(&fake, "no webview", false), Outcome::Exit(0));
        assert_eq!(fake.counts(), (1, 1, 1));

        let no = Fake { before: true, yes: false, ..Fake::default() };
        assert_eq!(window_failed(&no, "no webview", false), Outcome::Exit(1));
        assert_eq!(no.counts(), (1, 0, 0));
        assert!(no.message().contains("no webview"));

        let again = Fake { before: true, ..Fake::default() };
        assert_eq!(window_failed(&again, "no webview", true), Outcome::Exit(1));
        assert_eq!(again.counts(), (0, 0, 0));
        again.message();
    }
}
