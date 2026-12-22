//! What the Buildings and Ancillaries handles share (T3d): the ensure wiring and the catalog text.
use std::future::Future;

use super::capture::FeatureCapture;
use super::env::{monotonic_ms, with_fields};
use super::handles::{EnsureEnv, FeatureHandle, HandleHost, Stored};
use super::unit_viewer::handle_key;
use crate::app::folders::node_join;
use crate::app::state::AppState;
use crate::error::CommandError;

/// The handle for `capture`'s key, built by `build(key, capture)` when needed. A degraded handle is rebuilt once the index
/// request the caller captured has a confirmation it did not have (and only while its game is still current).
pub(crate) async fn ensure_captured<H, Fut>(
    state: &AppState,
    host: &HandleHost<H>,
    capture: FeatureCapture,
    build: impl FnOnce(String, FeatureCapture) -> Fut,
) -> Result<Stored<H>, CommandError>
where
    H: FeatureHandle,
    Fut: Future<Output = Result<H, CommandError>>,
{
    let key = handle_key(&capture);
    ensure_keyed(state, host, key, capture, build).await
}

/// `ensure_captured` for a feature with its own handle key (Skills, Technology).
pub(crate) async fn ensure_keyed<H, Fut>(
    state: &AppState,
    host: &HandleHost<H>,
    key: String,
    capture: FeatureCapture,
    build: impl FnOnce(String, FeatureCapture) -> Fut,
) -> Result<Stored<H>, CommandError>
where
    H: FeatureHandle,
    Fut: Future<Output = Result<H, CommandError>>,
{
    let captured = capture.clone();
    let now = || state.confirmed_index_number_now();
    let captured_confirmed = || confirmed_for(state, &captured);
    let env = EnsureEnv {
        now: &monotonic_ms,
        confirmed_now: &now,
        confirmed_captured: &captured_confirmed,
    };
    let build_key = key.clone();
    host.ensure(&key, &env, capture, move |capture| build(build_key, capture))
        .await
}

/// The confirmation number of the captured index request; `None` once its game or folder is no longer current.
pub(crate) fn confirmed_for(state: &AppState, captured: &FeatureCapture) -> Option<u64> {
    let (game, folder) = state.read(|inner| {
        (
            super::capture::game_of(inner),
            super::capture::folder_of(inner, &captured.game),
        )
    });
    if game == captured.game && folder.as_deref() == Some(captured.data_folder.as_str()) {
        state.confirmed_index_number(&captured.request)
    } else {
        None
    }
}

/// `{"success":true,"catalog":{dbPackPath,tableSchemas,moddersPrefix,<the backend's fields>}}`. The data folder comes from the
/// capture of the same call; `moddersPrefix` is read now, when the answer is assembled (as the TypeScript handler did).
pub(crate) fn catalog_text(
    state: &AppState,
    capture: &FeatureCapture,
    table_schemas: &str,
    backend_text: &str,
) -> String {
    let prefix = state.read(|inner| {
        inner
            .fields
            .get("moddersPrefix")
            .and_then(whmm_core::json::Json::as_str)
            .unwrap_or_default()
            .to_owned()
    });
    let db_pack_path = node_join(&[&capture.data_folder, "db.pack"]);
    let head = format!(
        r#"{{"success":true,"catalog":{{"dbPackPath":{},"tableSchemas":{},"moddersPrefix":{}"#,
        serde_json::Value::String(db_pack_path),
        table_schemas,
        serde_json::Value::String(prefix),
    );
    format!("{}}}", with_fields(&head, backend_text))
}
