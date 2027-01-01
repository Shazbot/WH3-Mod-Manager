//! What the feature members use from outside the feature layer, behind traits so the cargo tests can replace the backend
//! commands and the helper session store: [`AppEnv`] (the cache and index [`Ops`], the Unit Viewer sessions) and, in each
//! feature module, a trait over it with the typed backend commands of that feature.
use std::time::Instant;
use std::sync::OnceLock;

use serde_json::Value;

use super::capture::ModArg;
use super::inputs::{Ops, RealOps};
use crate::backend::Backend;
use crate::error::CommandError;
use crate::visuals_session::{open_helper_session, UnitViewerHelperSessionOpenArgs};

pub(crate) trait AppEnv: Send + Sync {
    fn ops(&self) -> &dyn Ops;

    /// Opens the Unit Viewer helper session of a catalog (the oldest of more than two is evicted).
    fn open_uv_session(&self, open: UnitViewerHelperSessionOpenArgs, mods: Vec<ModArg>) -> Result<(), CommandError>;
    /// Opens a side session of the session `parent` over other packs; `false`: the parent expired.
    fn open_uv_child_session(&self, _parent: &str, _child: &str, _asset_pack_paths: Vec<String>, _mods: Vec<ModArg>) -> bool {
        false
    }
    /// The mods of an open Unit Viewer session; `None`: it expired.
    fn uv_session_mods(&self, session_id: &str) -> Option<Vec<ModArg>>;
}

/// The real environment: the backend itself, its commands run without a request id.
pub(crate) struct RealEnv {
    pub(crate) backend: Backend,
    pub(crate) ops: RealOps,
}

impl RealEnv {
    pub(crate) fn new(backend: &Backend) -> Self {
        Self { backend: backend.clone(), ops: RealOps { backend: backend.clone(), token: None } }
    }
}

impl AppEnv for RealEnv {
    fn ops(&self) -> &dyn Ops {
        &self.ops
    }

    fn open_uv_session(&self, open: UnitViewerHelperSessionOpenArgs, mods: Vec<ModArg>) -> Result<(), CommandError> {
        open_helper_session(&self.backend.shared.uv_helper_sessions, open, mods)
    }

    fn open_uv_child_session(&self, parent: &str, child: &str, asset_pack_paths: Vec<String>, mods: Vec<ModArg>) -> bool {
        self.backend.shared.uv_helper_sessions.open_child(parent, child, asset_pack_paths, mods)
    }

    fn uv_session_mods(&self, session_id: &str) -> Option<Vec<ModArg>> {
        self.backend.shared.uv_helper_sessions.get(session_id).map(|session| session.enabled_mods.clone())
    }
}

/// Monotonic milliseconds (`performance.now()`): what the degraded handles measure their retry delay in.
pub(crate) fn monotonic_ms() -> f64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f64() * 1000.0
}

/// `{"success":false,"error":<message>}`.
pub(crate) fn failure_text(message: &str) -> String {
    format!(r#"{{"success":false,"error":{}}}"#, serde_json::to_string(message).unwrap_or_else(|_| "\"\"".to_owned()))
}

/// `withBackendJsonFields(text, fields)`: `head` is the spliced object without its closing brace (`{"success":true`); a
/// backend answer `{...}` gets the members in front, an empty one only the head.
pub(crate) fn with_fields(head: &str, text: &str) -> String {
    let text = text.trim();
    if text == "{}" {
        format!("{head}}}")
    } else {
        format!("{head},{}", text.get(1..).unwrap_or(""))
    }
}

/// `forwardJson`: a success is forwarded as it is; anything else becomes `{success:false,error}` with the backend's own text
/// or the fallback.
pub(crate) fn forward_json(text: String, fallback: &str) -> String {
    if text.starts_with(r#"{"success":true"#) {
        return text;
    }
    let error = serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|parsed| parsed.get("error").and_then(Value::as_str).filter(|error| !error.is_empty()).map(str::to_owned));
    failure_text(error.as_deref().unwrap_or(fallback))
}

/// The `{ error }` text of a backend failure result, or the fallback (`failure(parsed, fallback)` in `visualsSession.ts`).
pub(crate) fn error_of(parsed: &Value, fallback: &str) -> String {
    parsed.get("error").and_then(Value::as_str).filter(|error| !error.is_empty()).unwrap_or(fallback).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fields_are_spliced_in_front_of_the_backend_answer() {
        assert_eq!(with_fields(r#"{"success":true"#, r#"{"units":{}}"#), r#"{"success":true,"units":{}}"#);
        assert_eq!(with_fields(r#"{"success":true"#, "{}"), r#"{"success":true}"#);
        assert_eq!(with_fields(r#"{"success":true,"sessionId":"a""#, r#"{"groups":[]}"#), r#"{"success":true,"sessionId":"a","groups":[]}"#);
    }

    #[test]
    fn forward_json_keeps_a_success_and_turns_anything_else_into_the_failure_shape() {
        assert_eq!(forward_json(r#"{"success":true,"total":1}"#.into(), "x"), r#"{"success":true,"total":1}"#);
        assert_eq!(forward_json(r#"{"success":false,"error":"gone"}"#.into(), "x"), failure_text("gone"));
        assert_eq!(forward_json(r#"{"success":false,"error":""}"#.into(), "fallback"), failure_text("fallback"));
        assert_eq!(failure_text("a \"q\""), r#"{"success":false,"error":"a \"q\""}"#);
    }
}
