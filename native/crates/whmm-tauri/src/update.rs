//! `getUpdateData` and `downloadAndInstallUpdate`: the updater of `whmm-backend`, with this shell's question and exit.
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, State, WebviewWindow};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use whmm_backend::Backend;
use whmm_backend::app::{AppUpdateData, UpdateTexts};

use crate::commands::SmokeState;

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct UpdateInstallResult {
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub error: Option<String>,
}

#[tauri::command]
#[specta::specta]
pub async fn app_get_update_data(
    backend: State<'_, Backend>,
    smoke: State<'_, Arc<SmokeState>>,
) -> Result<AppUpdateData, String> {
    // The smoke run stays off the network and away from the temp folder.
    if smoke.enabled() {
        return Ok(AppUpdateData::default());
    }
    backend.app().update_check().await.map_err(|error| error.message)
}

#[tauri::command]
#[specta::specta]
pub async fn app_download_and_install_update(
    app: AppHandle,
    window: WebviewWindow,
    backend: State<'_, Backend>,
    url: String,
) -> Result<UpdateInstallResult, String> {
    log::info!("downloadAndInstallUpdate: {url}");
    let backend = backend.inner().clone();
    let texts = backend.app().update_texts();
    let outcome = install(&app, &window, &backend, &texts, &url).await;
    Ok(match outcome {
        Ok(None) => UpdateInstallResult {
            success: true,
            error: None,
        },
        Ok(Some(refused)) => UpdateInstallResult {
            success: false,
            error: Some(refused),
        },
        Err(error) => {
            log::error!("Update download/install failed: {error}");
            let dialog = app
                .dialog()
                .message(format!("{} {error}", texts.failed_message))
                .title(texts.failed.clone())
                .kind(MessageDialogKind::Error)
                .parent(&window);
            let _ = tauri::async_runtime::spawn_blocking(move || dialog.blocking_show()).await;
            UpdateInstallResult {
                success: false,
                error: Some(error),
            }
        }
    })
}

/// `Some`: refused, without an error box.
async fn install(
    app: &AppHandle,
    window: &WebviewWindow,
    backend: &Backend,
    texts: &UpdateTexts,
    url: &str,
) -> Result<Option<String>, String> {
    let prepared = backend.app().update_prepare(url).await.map_err(|error| error.message)?;
    if prepared.refused.is_some() {
        return Ok(prepared.refused);
    }
    let question = app
        .dialog()
        .message(texts.ready_message.clone())
        .title(texts.ready.clone())
        .kind(MessageDialogKind::Info)
        .buttons(MessageDialogButtons::OkCancelCustom(
            texts.now.clone(),
            texts.cancel.clone(),
        ))
        .parent(window);
    let accepted = tauri::async_runtime::spawn_blocking(move || question.blocking_show()).await;
    if !matches!(accepted, Ok(true)) {
        backend.app().update_cancel();
        return Ok(None);
    }
    let applying = backend.clone();
    tauri::async_runtime::spawn_blocking(move || applying.app().update_apply())
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.message)?;
    // After the answer has reached the page. `ExitRequested` stops everything and flushes the config.
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_millis(250)).await;
        app.exit(0);
    });
    Ok(None)
}
