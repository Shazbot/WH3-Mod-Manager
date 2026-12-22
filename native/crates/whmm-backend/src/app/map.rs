//! Shared campaign-map files and cancellable ESF requests. The shell presents the dialogs.
use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use serde_json::json;

use super::AppApi;
use crate::backend::{CancelToken, CommandContext};
use crate::campaign_save::{
    campaign_save_read, campaign_save_write, CampaignSaveReadArgs, CampaignSaveWriteArgs,
};
use crate::error::CommandError;

const READ_TIMEOUT: Duration = Duration::from_secs(60);
const WRITE_TIMEOUT: Duration = Duration::from_secs(120);
const SAME_SAVE: &str = "Choose a different file; the source save is never overwritten";
const INVALID_SOURCE: &str = "The source save is no longer available";

#[derive(Default)]
pub(crate) struct EsfRequests {
    next_id: AtomicU64,
    active: Mutex<HashMap<u64, CancelToken>>,
}

struct RunningEsfRequest<'a> {
    requests: &'a EsfRequests,
    id: u64,
    token: CancelToken,
}

impl Drop for RunningEsfRequest<'_> {
    fn drop(&mut self) {
        self.token.cancel();
        self.requests
            .active
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.id);
    }
}

impl EsfRequests {
    fn register(&self, token: CancelToken) -> RunningEsfRequest<'_> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        self.active
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id, token.clone());
        RunningEsfRequest {
            requests: self,
            id,
            token,
        }
    }

    fn cancel_all(&self) {
        for token in self
            .active
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
        {
            token.cancel();
        }
    }
}

fn failure(message: &str) -> String {
    json!({ "success": false, "error": message }).to_string()
}

fn append_suffix(path: &str, suffix: &str) -> String {
    if path.to_ascii_lowercase().ends_with(suffix) {
        path.to_owned()
    } else {
        format!("{path}{suffix}")
    }
}

fn is_save(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".save")
}

fn valid_save_name(name: &str) -> bool {
    is_save(name) && Path::new(name).file_name().and_then(|part| part.to_str()) == Some(name)
}

fn same_save(source: &str, target: &str) -> bool {
    let source_path = super::folders::node_resolve(source);
    let target_path = super::folders::node_resolve(target);
    if source_path.to_lowercase() == target_path.to_lowercase() {
        return true;
    }
    std::fs::canonicalize(source_path)
        .ok()
        .zip(std::fs::canonicalize(target_path).ok())
        .is_some_and(|(source, target)| source == target)
}

impl AppApi<'_> {
    pub fn map_dialog_game_path(&self) -> Option<String> {
        self.state().read(|inner| {
            let game = inner.fields.get("currentGame")?.as_str()?;
            inner
                .fields
                .get("gamesToGameFolderPaths")?
                .get(game)?
                .get("gamePath")?
                .as_str()
                .filter(|path| !path.is_empty())
                .map(str::to_owned)
        })
    }

    pub fn cancel_esf_requests(&self) {
        self.state().esf_requests.cancel_all();
    }

    async fn campaign_request<T, F>(
        &self,
        timeout: Duration,
        timeout_message: &str,
        run: impl FnOnce(CommandContext) -> F,
    ) -> Result<T, CommandError>
    where
        F: Future<Output = Result<T, CommandError>>,
    {
        let (context, _) = self.backend.begin(None)?;
        let _request = self.state().esf_requests.register(context.cancel_token());
        tokio::select! {
            result = run(context) => result,
            _ = tokio::time::sleep(timeout) => Err(CommandError::internal(timeout_message)),
        }
    }

    pub async fn write_region_ownership_text(&self, path: &str, json: String) -> String {
        let target = append_suffix(path, ".json");
        match self.write_text_file(&target, json).await {
            Ok(()) => json!({ "success": true, "savedPath": target }).to_string(),
            Err(error) => {
                json!({ "success": false, "savedPath": target, "error": error }).to_string()
            }
        }
    }

    pub async fn read_region_ownership_file_text(&self, path: &str) -> String {
        if is_save(path) || path.to_ascii_lowercase().ends_with(".esf") {
            return self.read_save(path).await;
        }
        let source = PathBuf::from(path);
        match self.backend.spawn_cpu(move || std::fs::read(source)).await {
            Ok(Ok(bytes)) => json!({ "success": true, "text": String::from_utf8_lossy(&bytes), "filePath": path }).to_string(),
            Ok(Err(error)) => failure(&error.to_string()),
            Err(error) => failure(&error.message),
        }
    }

    pub async fn read_region_ownership_save_text(&self, name: &str) -> String {
        if !valid_save_name(name) {
            return failure("Invalid save name");
        }
        let folder = self.saves_folder().await;
        let path = super::folders::node_join(&[&folder, name]);
        self.read_save(&path).await
    }

    async fn read_save(&self, path: &str) -> String {
        let args = CampaignSaveReadArgs {
            file_path: path.to_owned(),
            buildings_signature: self
                .state()
                .feature
                .buildings
                .current()
                .map(|stored| stored.handle.signature),
        };
        match self
            .campaign_request(READ_TIMEOUT, "Timed out reading the save file", |context| {
                campaign_save_read(context, args)
            })
            .await
        {
            Ok(saved) => json!({
                "success": true, "text": saved.text, "filePath": path,
                "campaignKey": saved.campaign_key, "warnings": saved.warnings,
            })
            .to_string(),
            Err(error) => failure(&error.message),
        }
    }

    pub async fn prepare_campaign_save_export(&self, source: &str) -> Result<String, String> {
        let path = PathBuf::from(source);
        if !is_save(source)
            || !self
                .backend
                .spawn_cpu(move || path.is_file())
                .await
                .map_err(|error| error.message)?
        {
            return Err(INVALID_SOURCE.to_owned());
        }
        let file_name = Path::new(source)
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
        let source_name = &file_name[..file_name.len() - ".save".len()];
        Ok(super::folders::node_join(&[
            &self.saves_folder().await,
            &format!("{source_name}_edited.save"),
        ]))
    }

    pub async fn write_campaign_save_text(
        &self,
        source: &str,
        output: &str,
        edits_json: String,
    ) -> String {
        let saved_path = append_suffix(output, ".save");
        let (source_check, target_check) = (source.to_owned(), saved_path.clone());
        match self
            .backend
            .spawn_cpu(move || same_save(&source_check, &target_check))
            .await
        {
            Ok(true) => return failure(SAME_SAVE),
            Ok(false) => {}
            Err(error) => return failure(&error.message),
        }
        let args = CampaignSaveWriteArgs {
            source_path: source.to_owned(),
            output_path: saved_path.clone(),
            edits_json,
        };
        match self.campaign_request(WRITE_TIMEOUT, "Timed out writing the save file", |context| campaign_save_write(context, args)).await {
            Ok(written) => json!({
                "success": true, "savedPath": saved_path, "applied": written.applied, "skipped": written.skipped,
            }).to_string(),
            Err(error) => failure(&error.message),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::Backend;
    use crate::events::NullSink;
    use std::sync::Arc;

    #[test]
    fn suffix_appends_without_replacing_the_existing_extension() {
        assert_eq!(
            append_suffix("ownership.local", ".json"),
            "ownership.local.json"
        );
        assert_eq!(append_suffix("ownership.JSON", ".json"), "ownership.JSON");
        assert_eq!(append_suffix("copy.local", ".save"), "copy.local.save");
    }

    #[test]
    fn named_import_stays_in_the_saves_folder_and_same_paths_are_refused() {
        assert!(valid_save_name("campaign.SAVE"));
        assert!(!valid_save_name("../campaign.save"));
        assert!(!valid_save_name("campaign.esf"));
        assert!(same_save("campaign.save", "./letter/../CAMPAIGN.save"));
        assert!(!same_save("campaign.save", "./campaign-copy.save"));
    }

    #[tokio::test]
    async fn timeout_cancels_the_native_request_token() {
        let backend = Backend::new("test", Arc::new(NullSink));
        let mut token = None;
        let error = backend
            .app()
            .campaign_request(Duration::ZERO, "timed out", |context| {
                token = Some(context.cancel_token());
                std::future::pending::<Result<(), CommandError>>()
            })
            .await
            .unwrap_err();
        assert_eq!(error.message, "timed out");
        assert!(token.unwrap().is_cancelled());
        assert!(backend
            .app()
            .state()
            .esf_requests
            .active
            .lock()
            .unwrap()
            .is_empty());
    }

    const MINI_SAVE: &[u8] = include_bytes!("../../../whmm-esf/tests/fixtures/mini_campaign.esf");

    fn temp(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("whmm-map-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn parse(text: &str) -> serde_json::Value {
        serde_json::from_str(text).unwrap_or_else(|e| panic!("not JSON ({e}): {text}"))
    }

    #[tokio::test]
    async fn region_ownership_is_written_with_a_json_suffix_and_a_failure_names_the_path() {
        let dir = temp("write");
        let backend = Backend::new("test", Arc::new(NullSink));
        let app = backend.app();
        let answer = parse(&app.write_region_ownership_text(&dir.join("map").to_string_lossy(), "{\"a\":1}".into()).await);
        let saved = dir.join("map.json");
        assert_eq!(answer, json!({ "success": true, "savedPath": saved.to_string_lossy() }));
        assert_eq!(std::fs::read_to_string(&saved).unwrap(), "{\"a\":1}");
        let missing = dir.join("no-dir").join("map.JSON");
        let failed = parse(&app.write_region_ownership_text(&missing.to_string_lossy(), "{}".into()).await);
        assert_eq!(failed["success"], false);
        assert_eq!(failed["savedPath"], missing.to_string_lossy().as_ref());
        assert!(failed["error"].as_str().is_some_and(|error| !error.is_empty()));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn a_named_import_refuses_names_outside_the_saves_folder_and_other_extensions() {
        let backend = Backend::new("test", Arc::new(NullSink));
        let app = backend.app();
        // A backslash is an ordinary file name character off Windows.
        let nested = format!("sub{}x.save", std::path::MAIN_SEPARATOR);
        for name in ["", "../x.save", &nested, "x.esf", "x.json", ".."] {
            assert_eq!(parse(&app.read_region_ownership_save_text(name).await), json!({ "success": false, "error": "Invalid save name" }), "{name:?}");
        }
    }

    #[tokio::test]
    async fn an_imported_file_is_read_as_text_or_as_a_save_with_and_without_a_buildings_handle() {
        let dir = temp("read");
        let backend = Backend::new("test", Arc::new(NullSink));
        let app = backend.app();
        let json_file = dir.join("own.json");
        std::fs::write(&json_file, "{\"regions\":[]}\u{feff}").unwrap();
        let answer = parse(&app.read_region_ownership_file_text(&json_file.to_string_lossy()).await);
        assert_eq!(answer["text"], "{\"regions\":[]}\u{feff}");
        assert_eq!(answer["filePath"], json_file.to_string_lossy().as_ref());
        let save = dir.join("mini.SAVE");
        std::fs::write(&save, MINI_SAVE).unwrap();
        let plain = parse(&app.read_region_ownership_file_text(&save.to_string_lossy()).await);
        assert_eq!(plain["success"], true, "{plain}");
        assert!(plain["text"].as_str().is_some_and(|text| text.starts_with('{')));
        assert!(plain.get("campaignKey").is_some() && plain["warnings"].is_array());
        app.state().feature.buildings.set_for_test(crate::app::feature::buildings_handle_for_test("unknown-signature"));
        let with_handle = parse(&app.read_region_ownership_file_text(&save.to_string_lossy()).await);
        assert_eq!(with_handle["success"], true, "an unknown signature reads without the slot template resources: {with_handle}");
        assert_eq!(with_handle["text"], plain["text"]);
        let missing = parse(&app.read_region_ownership_file_text(&dir.join("gone.save").to_string_lossy()).await);
        assert_eq!(missing["success"], false);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn the_export_source_must_be_an_existing_save_and_the_default_name_gets_the_edited_suffix() {
        let dir = temp("export");
        let backend = Backend::new("test", Arc::new(NullSink));
        let app = backend.app();
        let source = dir.join("My Campaign.save");
        for bad in [dir.join("x.json").to_string_lossy().into_owned(), source.to_string_lossy().into_owned()] {
            assert_eq!(app.prepare_campaign_save_export(&bad).await, Err(INVALID_SOURCE.to_owned()), "{bad}");
        }
        std::fs::write(&source, MINI_SAVE).unwrap();
        let default = app.prepare_campaign_save_export(&source.to_string_lossy()).await.unwrap();
        assert!(default.ends_with("My Campaign_edited.save"), "{default}");
        // The same file (also in another spelling) is refused and stays byte-identical.
        for output in [source.to_string_lossy().into_owned(), source.to_string_lossy().to_lowercase(), dir.join(".").join("My Campaign").to_string_lossy().into_owned()] {
            let answer = parse(&app.write_campaign_save_text(&source.to_string_lossy(), &output, "{\"actions\":[]}".into()).await);
            assert_eq!(answer, json!({ "success": false, "error": SAME_SAVE }), "{output}");
        }
        assert_eq!(std::fs::read(&source).unwrap(), MINI_SAVE);
        // Another name gets the `.save` suffix and the source is unchanged.
        let written = parse(&app.write_campaign_save_text(&source.to_string_lossy(), &dir.join("copy").to_string_lossy(), "{\"actions\":[]}".into()).await);
        assert_eq!(written["success"], true, "{written}");
        assert_eq!(written["savedPath"], dir.join("copy.save").to_string_lossy().as_ref());
        assert!(dir.join("copy.save").is_file());
        assert_eq!(std::fs::read(&source).unwrap(), MINI_SAVE);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn quitting_cancels_every_running_request() {
        let backend = Backend::new("test", Arc::new(NullSink));
        let app = backend.app();
        let token = Arc::new(Mutex::new(None));
        let seen = token.clone();
        let running = app.campaign_request(Duration::from_secs(60), "timed out", move |context| {
            *seen.lock().unwrap() = Some(context.cancel_token());
            std::future::pending::<Result<(), CommandError>>()
        });
        tokio::pin!(running);
        tokio::select! {
            _ = &mut running => panic!("pending request finished"),
            _ = tokio::time::sleep(Duration::from_millis(50)) => {}
        }
        let token = token.lock().unwrap().clone().unwrap();
        assert!(!token.is_cancelled());
        app.cancel_esf_requests();
        assert!(token.is_cancelled());
    }
}
