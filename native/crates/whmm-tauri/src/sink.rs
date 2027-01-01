//! `EventSink` for Tauri: every backend event becomes one `backend_event` event to all webviews, carrying
//! `{ name, payload }`. The payload is the JSON the backend serialised, embedded unchanged (not re-encoded).
//! Window channels (`emit_window`) are sent to their window with `emit_to` instead.
use serde::Serialize;
use serde_json::value::RawValue;
use tauri::{AppHandle, Emitter, Manager, Runtime};
use whmm_backend::{EventSink, WindowTarget};

/// Name of the Tauri event all backend events travel on.
pub const BACKEND_EVENT: &str = "backend_event";

/// Name of the event that tells every page a pack's staged edits changed (`tauriApi.ts`).
pub const PACK_STAGING_CHANNEL: &str = "packStagingChanged";

#[derive(Debug, Clone, Serialize)]
pub struct BackendEventMessage {
    pub name: String,
    pub payload: Box<RawValue>,
}

impl BackendEventMessage {
    /// `None` when `payload_json` is not valid JSON (a backend bug; the event is dropped with a warning).
    pub fn new(name: &str, payload_json: String) -> Option<Self> {
        let payload = RawValue::from_string(payload_json).ok()?;
        Some(Self { name: name.to_string(), payload })
    }
}

pub struct TauriEventSink<R: Runtime = tauri::Wry> {
    app: AppHandle<R>,
}

impl<R: Runtime> TauriEventSink<R> {
    pub fn new(app: AppHandle<R>) -> Self {
        Self { app }
    }
}

impl<R: Runtime> EventSink for TauriEventSink<R> {
    fn emit(&self, name: &str, payload_json: String) {
        // Asset host events are for the shell; what a page gets of them arrives on its own window channel.
        if name.starts_with("asset_host_") {
            crate::asset_host::handle_event(&self.app, name, &payload_json);
            return;
        }
        let Some(message) = BackendEventMessage::new(name, payload_json) else {
            log::warn!("backend event {name} dropped: payload is not valid JSON");
            return;
        };
        if let Err(error) = self.app.emit(BACKEND_EVENT, message) {
            log::warn!("backend event {name} not delivered: {error}");
        }
    }

    fn emit_window(&self, target: WindowTarget, channel: &str, payload_json: String) {
        self.send_channel(target, channel, payload_json);
    }

    fn pack_staging_changed(&self, report_json: String) {
        self.send_channel(WindowTarget::All, PACK_STAGING_CHANNEL, report_json);
    }

    fn exit_requested(&self) {
        self.app.exit(0);
    }
}

impl<R: Runtime> TauriEventSink<R> {
    /// Name of the event a legacy window channel travels on: the channel itself (`setIsDev`...), payload = its argument.
    fn send_channel(&self, target: WindowTarget, channel: &str, payload_json: String) {
        let Ok(payload) = RawValue::from_string(payload_json) else {
            log::warn!("window event {channel} dropped: payload is not valid JSON");
            return;
        };
        let result = match target.label() {
            // Every viewer window, not only the shared one.
            Some(_) if target == WindowTarget::Viewer => self
                .app
                .webview_windows()
                .keys()
                .filter(|label| crate::commands::is_viewer_label(label))
                .try_for_each(|label| self.app.emit_to(label.as_str(), channel, payload.clone())),
            Some(label) => self.app.emit_to(label, channel, payload),
            None => self.app.emit(channel, payload),
        };
        if let Err(error) = result {
            log::warn!("window event {channel} not delivered: {error}");
        }
        // A tree sent to the skills window brings it to the front, as in Electron.
        if target == WindowTarget::Skills && channel == "setSkillsData" {
            if let Some(window) = self.app.get_webview_window("skills") {
                let _ = window.set_focus();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_keeps_payload_text_unchanged() {
        let m = BackendEventMessage::new("dev_tick", r#"{"n":1,"big":12345678901234567890}"#.into()).unwrap();
        assert_eq!(
            serde_json::to_string(&m).unwrap(),
            r#"{"name":"dev_tick","payload":{"n":1,"big":12345678901234567890}}"#
        );
    }

    #[test]
    fn invalid_payload_is_rejected() {
        assert!(BackendEventMessage::new("x", "{nope".into()).is_none());
    }
}
