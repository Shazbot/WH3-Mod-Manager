//! Ctrl+C and termination cancel the running operation instead of ending the process.
#![allow(unsafe_code)]
use std::sync::OnceLock;

use whmm_automation::CancelToken;

static TOKEN: OnceLock<CancelToken> = OnceLock::new();

// An atomic load and store, which both a signal handler and a console handler may do.
fn cancel() {
    if let Some(token) = TOKEN.get() {
        token.cancel();
    }
}

#[cfg(unix)]
pub fn install(token: CancelToken) {
    extern "C" fn handler(signal: libc::c_int) {
        cancel();
        // A second signal ends the process, as it does in Node once its one-time listener is gone.
        // SAFETY: `signal` is async-signal-safe.
        unsafe {
            libc::signal(signal, libc::SIG_DFL);
        }
    }
    let _ = TOKEN.set(token);
    for signal in [libc::SIGINT, libc::SIGTERM] {
        // SAFETY: the handler only touches atomics.
        unsafe {
            libc::signal(
                signal,
                handler as extern "C" fn(libc::c_int) as libc::sighandler_t,
            );
        }
    }
}

#[cfg(windows)]
pub fn install(token: CancelToken) {
    use std::sync::atomic::{AtomicBool, Ordering};
    use windows_sys::Win32::System::Console::{
        SetConsoleCtrlHandler, CTRL_BREAK_EVENT, CTRL_C_EVENT,
    };

    static SEEN: AtomicBool = AtomicBool::new(false);
    unsafe extern "system" fn handler(event: u32) -> i32 {
        if (event == CTRL_C_EVENT || event == CTRL_BREAK_EVENT)
            && !SEEN.swap(true, Ordering::SeqCst)
        {
            cancel();
            return 1;
        }
        0
    }
    let _ = TOKEN.set(token);
    // SAFETY: the handler lives as long as the program.
    unsafe {
        SetConsoleCtrlHandler(Some(handler), 1);
    }
}
