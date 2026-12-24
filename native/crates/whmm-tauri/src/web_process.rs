//! Windows: writes failures of the WebView2 processes to the app log, as Electron did for its renderer. WebView2 itself
//! shows an error page with a reload button when a page's process ended, so nothing is reloaded here.
use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_PROCESS_FAILED_KIND, COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED,
    COREWEBVIEW2_PROCESS_FAILED_KIND_FRAME_RENDER_PROCESS_EXITED, COREWEBVIEW2_PROCESS_FAILED_KIND_GPU_PROCESS_EXITED,
    COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED,
    COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE, COREWEBVIEW2_PROCESS_FAILED_KIND_UTILITY_PROCESS_EXITED,
};
use webview2_com::ProcessFailedEventHandler;

#[allow(non_upper_case_globals)]
fn describe(kind: COREWEBVIEW2_PROCESS_FAILED_KIND) -> String {
    match kind {
        COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED => "the browser process ended".into(),
        COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED => "the page's process ended".into(),
        COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE => "the page does not respond".into(),
        COREWEBVIEW2_PROCESS_FAILED_KIND_FRAME_RENDER_PROCESS_EXITED => "the process of a frame ended".into(),
        COREWEBVIEW2_PROCESS_FAILED_KIND_GPU_PROCESS_EXITED => "the GPU process ended".into(),
        COREWEBVIEW2_PROCESS_FAILED_KIND_UTILITY_PROCESS_EXITED => "a utility process ended".into(),
        other => format!("a helper process ended (kind {})", other.0),
    }
}

/// Watches the processes of every window.
pub fn plugin() -> tauri::plugin::TauriPlugin<tauri::Wry> {
    tauri::plugin::Builder::new("whmm-web-process")
        .on_webview_ready(|webview| {
            let label = webview.label().to_owned();
            let watch = webview.with_webview(move |platform| {
                let window = label.clone();
                let handler = ProcessFailedEventHandler::create(Box::new(move |_, args| {
                    let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                    if let Some(args) = args {
                        // SAFETY: called on the UI thread with a valid out pointer.
                        unsafe { args.ProcessFailedKind(&mut kind) }?;
                    }
                    log::error!("WebView2 failure in window '{window}': {}", describe(kind));
                    Ok(())
                }));
                let mut token = 0;
                // SAFETY: `with_webview` runs this on the UI thread. The webview keeps the handler for its lifetime.
                let added = unsafe {
                    platform.controller().CoreWebView2().and_then(|core| core.add_ProcessFailed(&handler, &mut token))
                };
                if let Err(error) = added {
                    log::warn!("The WebView2 processes of window '{label}' are not watched: {error}");
                }
            });
            if let Err(error) = watch {
                log::warn!("The WebView2 processes of a window are not watched: {error}");
            }
        })
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failures_are_named_and_unknown_kinds_keep_their_number() {
        assert_eq!(describe(COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE), "the page does not respond");
        assert_eq!(describe(COREWEBVIEW2_PROCESS_FAILED_KIND(99)), "a helper process ended (kind 99)");
    }
}
