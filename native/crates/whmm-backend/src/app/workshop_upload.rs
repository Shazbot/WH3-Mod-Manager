//! `uploadMod` and `updateMod` for shells without the TypeScript main process (Tauri, T7). The pack, its folder and its
//! thumbnail come from main's own mod list, as in Electron; the upload goes through a `whmm_uploads_<id>` folder of
//! hard links beside the pack.
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use whmm_core::json::{Json, JsonObject};

use super::scan::text;
use super::state::AppState;
use crate::mod_files::{self, DeleteRootsArgs, ModFilesResult, RemoveFolderArgs};
use crate::shell_open::{shell_open, ShellOpenArgs, ShellOpenKind};

const THUMBNAIL_LIMIT: u64 = 1024 * 1024;

/// The renderer's mod: `workshop_id` is absent for a new Workshop item (`uploadMod`), else the item to update.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkshopPublish {
    pub path: String,
    pub name: String,
    pub img_path: String,
    pub tags: Vec<String>,
    pub workshop_id: Option<String>,
}

/// `normalizePathForCompare` for the lexical equality of paths main listed itself.
fn path_key(path: &str) -> String {
    let path = path.strip_prefix(r"\\?\").unwrap_or(path);
    if cfg!(windows) {
        path.replace('/', "\\").trim_end_matches('\\').to_lowercase()
    } else {
        path.trim_end_matches('/').to_owned()
    }
}

fn parent_key(path: &str) -> Option<String> {
    Path::new(path).parent().map(|parent| path_key(&parent.to_string_lossy()))
}

/// Removes only an earlier upload folder (or a link of that name); a plain file is left alone.
fn reset_upload_folder(folder: &Path, roots: &DeleteRootsArgs) -> io::Result<()> {
    let args = RemoveFolderArgs { path_units: folder.to_string_lossy().encode_utf16().collect() };
    match mod_files::remove_upload_folder_protecting(&args, Some(roots))? {
        ModFilesResult::Removed => Ok(()),
        ModFilesResult::Refused { reason } => Err(io::Error::other(reason)),
    }
}

fn link_upload_folder(folder: &Path, pack: &Path, pack_name: &str, thumbnail: &Path) -> io::Result<()> {
    std::fs::create_dir_all(folder)?;
    std::fs::hard_link(pack, folder.join(pack_name))?;
    let thumbnail_name = thumbnail.file_name().ok_or_else(|| io::Error::other("the thumbnail has no file name"))?;
    std::fs::hard_link(thumbnail, folder.join(thumbnail_name))
}

impl AppState {
    fn thumbnail_is_valid(&self, path: &str) -> bool {
        let metadata = if path.is_empty() { None } else { std::fs::metadata(path).ok() };
        let problem = match metadata {
            None => "loc:missingModThumbnail",
            Some(metadata) if metadata.len() > THUMBNAIL_LIMIT => "loc:thumbnailTooBig",
            Some(_) => return true,
        };
        self.workshop_toast("warning", vec![problem.to_owned()]);
        false
    }

    /// `findListedPack`: the listed, not deleted mod with this pack path.
    fn find_listed_pack(&self, path: &str) -> Option<JsonObject> {
        if path.is_empty() {
            return None;
        }
        let key = path_key(path);
        self.read(|inner| {
            inner.fields.get("allMods").and_then(Json::as_arr)?.iter().find_map(|listed| {
                let Json::Obj(listed) = listed else { return None };
                let own = text(listed.get("path"));
                let deleted = matches!(listed.get("isDeleted"), Some(Json::Bool(true)));
                (!deleted && !own.is_empty() && path_key(&own) == key).then(|| listed.clone())
            })
        })
    }

    /// `isInScannedModFolder`: data, data/modding, a custom mod folder or a folder directly in one.
    fn is_in_scanned_folder(&self, game: &str, pack_path: &str) -> bool {
        let Some(folder) = parent_key(pack_path) else { return false };
        let (data, custom) = self.read(|inner| {
            let folders = inner.fields.get("gamesToGameFolderPaths").and_then(|all| all.get(game));
            let custom: Vec<String> = folders
                .and_then(|folders| folders.get("customModFolders"))
                .and_then(Json::as_arr)
                .map(|list| list.iter().map(|folder| text(folder.get("path"))).collect())
                .unwrap_or_default();
            (text(folders.and_then(|folders| folders.get("dataFolder"))), custom)
        });
        if !data.is_empty()
            && (folder == path_key(&data) || folder == path_key(&Path::new(&data).join("modding").to_string_lossy()))
        {
            return true;
        }
        custom.iter().filter(|root| !root.is_empty()).any(|root| {
            let root = path_key(root);
            folder == root || parent_key(&folder).is_some_and(|parent| parent == root)
        })
    }

    /// The request with the thumbnail a scan would find now: the watchers only watch packs, so an image created since
    /// the last one is unknown to the renderer. Only a listed pack in a scanned folder is looked up on disk, and a
    /// request's thumbnail stays when there is none (a data mod can carry its Workshop copy's).
    async fn with_current_thumbnail(self: &Arc<Self>, game: &str, mut request: WorkshopPublish) -> WorkshopPublish {
        let pack = self
            .find_listed_pack(&request.path)
            .map(|listed| text(listed.get("path")))
            .filter(|pack| self.is_in_scanned_folder(game, pack));
        let Some(pack) = pack else { return request };
        let built = self.build_mod_object(&pack).await;
        if let Some(image) = built.map(|built| text(built.get("imgPath"))).filter(|image| !image.is_empty()) {
            request.img_path = image;
        }
        request
    }

    /// The thumbnail `updateMod` may use: none, the listed mod's own, or one a scan produced.
    fn listed_thumbnail(&self, listed: &JsonObject, requested: &str) -> Option<String> {
        if requested.is_empty() {
            return Some(String::new());
        }
        let own = text(listed.get("imgPath"));
        if !own.is_empty() && path_key(&own) == path_key(requested) {
            return Some(own);
        }
        self.is_mod_thumbnail(requested).then(|| requested.to_owned())
    }

    /// The `compressModsOnUpload` step: compresses the pack in place with a backup. `false` stops the upload.
    async fn compress_before_upload(self: &Arc<Self>, game: &str, pack_path: &str, mod_name: &str) -> bool {
        let (enabled, rigid, game_folder, language) = self.read(|inner| {
            let flag = |key: &str| matches!(inner.fields.get(key), Some(Json::Bool(true)));
            (
                flag("compressModsOnUpload"),
                flag("isRigidModelV2CompressionEnabled"),
                text(inner.fields.get("gamesToGameFolderPaths").and_then(|all| all.get("wh3")).and_then(|folders| folders.get("gamePath"))),
                text(inner.fields.get("currentLanguage")),
            )
        });
        if !enabled || game != "wh3" {
            return true;
        }
        let Some(backend) = self.workshop.backend() else { return true };
        let result = if game_folder.is_empty() {
            Err("Set the Warhammer 3 game folder before compressing packs.".to_owned())
        } else {
            super::compression::compress_for_upload(backend, pack_path, rigid, &game_folder).await
        };
        match result {
            Ok(()) => true,
            Err(error) => {
                let language = if language.is_empty() { "en" } else { &language };
                let message = super::launch_i18n::translate(
                    language,
                    "compressModsOnUploadFailed",
                    None,
                    &[("mod", mod_name.to_owned()), ("error", error)],
                );
                self.workshop_log(message.clone());
                self.workshop_toast("warning", vec![message]);
                false
            }
        }
    }

    fn upload_toasts(&self, message: &str, response: &Value) {
        self.workshop_toast("success", vec![message.to_owned()]);
        if response["needsToAcceptAgreement"] == true {
            self.workshop_toast("info", vec!["loc:needsToAcceptSteamWorkshopAgreement".to_owned()]);
        }
    }

    /// `uploadMod` (no Workshop id: creates the item, then updates it) and `updateMod`.
    pub(crate) fn publish_mod(self: &Arc<Self>, request: WorkshopPublish) {
        let game = self.current_game();
        let state = self.clone();
        tokio::spawn(async move {
            let request = state.with_current_thumbnail(&game, request).await;
            let Some(workshop_id) = request.workshop_id.clone() else {
                state.create_item(&game, request).await;
                return;
            };
            state.update_item(&game, &request, &workshop_id, None).await;
        });
    }

    async fn create_item(self: &Arc<Self>, game: &str, request: WorkshopPublish) {
        if !self.thumbnail_is_valid(&request.img_path) {
            return;
        }
        let Ok(Some(response)) = self.steam_first_message(game, vec!["upload".to_owned()]).await else { return };
        match response["type"].as_str() {
            Some("success") => {
                self.upload_toasts("loc:modCreated", &response);
                let id = response["workshopId"].as_str().unwrap_or_default().to_owned();
                self.update_item(game, &request, &id, Some(&request.name)).await;
            }
            Some("error") => self.workshop_toast("warning", vec!["loc:failedUploadingMod".to_owned()]),
            _ => {}
        }
    }

    /// `updateMod`; `title` is set for a just created item, which is then opened in Steam.
    async fn update_item(self: &Arc<Self>, game: &str, request: &WorkshopPublish, workshop_id: &str, title: Option<&str>) {
        let numeric = !workshop_id.is_empty() && workshop_id.bytes().all(|byte| byte.is_ascii_digit());
        let listed = self.find_listed_pack(&request.path).filter(|listed| {
            numeric && self.is_in_scanned_folder(game, &text(listed.get("path")))
        });
        let Some(listed) = listed else {
            self.report_refused("Upload folder", &request.name, "the mod is not in the current mod list or the Workshop id is not numeric");
            return;
        };
        let pack = PathBuf::from(text(listed.get("path")));
        let Some(folder) = pack.parent().map(|parent| parent.join(format!("whmm_uploads_{workshop_id}"))) else { return };
        let Some(thumbnail) = self.listed_thumbnail(&listed, &request.img_path) else {
            self.report_refused("Upload folder", &request.name, "the thumbnail is not the mod's own thumbnail");
            return;
        };
        if !self.thumbnail_is_valid(&thumbnail) || !self.compress_before_upload(game, &pack.to_string_lossy(), &request.name).await {
            return;
        }
        let roots = self.delete_roots_of(&self.folders_of(game));
        if let Err(error) = reset_upload_folder(&folder, &roots) {
            self.report_refused("Upload folder", &request.name, &error.to_string());
            return;
        }
        if let Err(error) = link_upload_folder(&folder, &pack, &text(listed.get("name")), Path::new(&thumbnail)) {
            self.send_to_main("handleLog", &format!("Upload folder failed: {error}"));
            self.workshop_toast("warning", vec!["Upload folder failed for 1 file(s).".to_owned()]);
            return;
        }
        let folder_text = folder.to_string_lossy().into_owned();
        let mut args = vec![
            "update".to_owned(),
            workshop_id.to_owned(),
            folder_text.clone(),
            thumbnail,
            request.tags.join(";"),
        ];
        args.extend(title.filter(|title| !title.is_empty()).map(str::to_owned));
        let mut finished: Option<bool> = None;
        let result = self
            .steam_stream(
                game,
                args,
                |response| match response["type"].as_str() {
                    Some("success") => {
                        self.upload_toasts("loc:modUpdated", &response);
                        finished = Some(true);
                    }
                    Some("error") => {
                        self.workshop_toast("warning", vec!["loc:failedUpdatingMod".to_owned()]);
                        log::warn!("Workshop update failed: {}", response["err"]);
                        finished = Some(false);
                    }
                    Some("progress") => {
                        let total = response["total"].as_f64().unwrap_or(0.0);
                        if total > 0.0 {
                            let percent = (response["progress"].as_f64().unwrap_or(0.0) / total * 100.0).round();
                            self.send_to_main(
                                "addToast",
                                &json!({
                                    "type": "info",
                                    "messages": ["loc:uploadingMod", format!("{percent}%")],
                                    "startTime": super::log::now_ms(),
                                    "staticToastId": folder_text,
                                }),
                            );
                        }
                    }
                    _ => {}
                },
                std::future::pending::<()>(),
            )
            .await;
        if let Err(error) = result {
            log::warn!("Steam worker failed: {}", error.message);
        }
        let Some(updated) = finished else { return };
        if let Err(error) = reset_upload_folder(&folder, &roots) {
            log::warn!("upload folder cleanup failed: {error}");
        }
        if updated && title.is_some() {
            self.open_in_steam(&format!("https://steamcommunity.com/sharedfiles/filedetails/?id={workshop_id}")).await;
        }
    }

    async fn open_in_steam(&self, url: &str) {
        let Some(backend) = self.workshop.backend() else { return };
        let args = ShellOpenArgs { kind: ShellOpenKind::Url, target: format!("steam://openurl/{url}") };
        if let Err(error) = backend.run(None, |ctx| shell_open(ctx, args)).await {
            self.workshop_log(format!("Failed to open Steam URL: {url} ({})", error.message));
        }
    }
}
