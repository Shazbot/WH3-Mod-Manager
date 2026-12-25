//! The parts of the Electron main handlers (`src/ipcMainListeners.ts`) that the Tauri shell has no TypeScript for:
//! the startup staging cleanup, the rules of a saved pack, the optimizer cache and report, and the window title.
use std::future::Future;

use serde::Serialize;
use serde_json::{Value, json};
use whmm_core::json::Json;
use whmm_core::pack::PackGame;

use super::{AppApi, games, load_order_rules};
use crate::backend::CommandContext;
use crate::error::CommandError;
use crate::registry::args_from_json;
use crate::shell_open::shell_open;
use crate::workshop_optimizer::background::store::{workshop_optimizer_run_report_load, ReportLoadArgs};
use crate::workshop_optimizer::optimizer::{
    workshop_optimizer_cache_clear, workshop_optimizer_cache_info, WorkshopOptimizerCacheArgs,
};

const LOAD_ORDER_RULES_FILE: &str = "whmm\\load_order.whmm";

fn is_rules_file(name: &str) -> bool {
    name.trim().replace('/', "\\").to_lowercase() == LOAD_ORDER_RULES_FILE
}

fn path_key(path: &str) -> String {
    path.replace('/', "\\").to_lowercase()
}

impl AppApi<'_> {
    /// The `configRead` hook of Electron, once per config read.
    pub(crate) async fn check_staging_cleanup_after_config_read(&self) {
        let Some((enabled, game_path)) =
            self.state().txn(|tx| tx.inner.staging_cleanup_check.take())
        else {
            return;
        };
        if let Err(error) = self
            .check_workshop_staging_cleanup_on_startup(enabled, game_path.as_deref())
            .await
        {
            let message = self.translated(
                "automaticWorkshopStagingCleanupFailed",
                &[("error", error.message)],
            );
            log::error!("{message}");
            self.state().report_config_problem(&[message]);
        }
    }

    /// `updateSavedPackLoadOrderRules`: after a save that added, changed or removed the pack's load order rules file,
    /// the rules of the saved pack replace what the app holds. `staging_json` is the staging as it was before the save;
    /// `fallback_name` names a pack that is not a listed mod.
    pub fn update_saved_pack_load_order_rules(
        &self,
        saved_path: &str,
        staging_json: &str,
        fallback_name: Option<&str>,
    ) {
        let staging: Value = serde_json::from_str(staging_json).unwrap_or_default();
        let listed = |key: &str| staging[key].as_array().cloned().unwrap_or_default();
        let touched = listed("upserts")
            .iter()
            .any(|file| file["name"].as_str().is_some_and(is_rules_file))
            || listed("deleted")
                .iter()
                .any(|name| name.as_str().is_some_and(is_rules_file));
        if !touched {
            return;
        }
        let state = self.state();
        let wanted = path_key(saved_path);
        let mod_name = state.read(|inner| {
            inner
                .fields
                .get("allMods")
                .and_then(Json::as_arr)?
                .iter()
                .find(|mod_| {
                    mod_.get("path")
                        .and_then(Json::as_str)
                        .is_some_and(|path| path_key(path) == wanted)
                })?
                .get("name")?
                .as_str()
                .map(str::to_owned)
        });
        let Some(name) = mod_name.or_else(|| fallback_name.map(str::to_owned)) else {
            return;
        };
        let key = load_order_rules::pack_key(&name);
        if key.is_empty() {
            return;
        }
        let rules = PackGame::from_id(&state.current_game())
            .map(|game| crate::pack_headers::saved_pack_load_order_rules(saved_path, game))
            .unwrap_or_default();
        let next = state.read(|inner| {
            let mut next = whmm_core::json::JsonObject::new();
            if let Some(current) = inner.fields.get("modLoadOrderRules").and_then(Json::as_obj) {
                for (pack, rules) in current.iter() {
                    if load_order_rules::pack_key(pack) != key {
                        next.insert(pack, rules.clone());
                    }
                }
            }
            next
        });
        let mut next = next;
        if let Some(rules) = serde_json::to_string(&rules)
            .ok()
            .filter(|_| !rules.is_empty())
            .and_then(|text| Json::parse(&text).ok())
        {
            next.insert(&name, rules);
        }
        let next = Json::Obj(next);
        state.set_mod_load_order_rules(next.clone());
        state.send_to_main("setModLoadOrderRules", &next);
    }

    /// `getWorkshopOptimizerCacheInfo`.
    pub async fn optimizer_cache_info(&self) -> Value {
        let mut result = match self
            .current_game_folder_path()
            .filter(|path| !path.is_empty())
        {
            None => json!({ "success": true, "size": 0, "hasContents": false }),
            Some(game_path) => match self
                .optimizer_cache_command(workshop_optimizer_cache_info, &game_path)
                .await
            {
                Ok(info) => {
                    let mut result = json!({ "success": true });
                    if let (Some(result), Some(info)) = (result.as_object_mut(), info.as_object()) {
                        result.extend(info.clone());
                    }
                    result
                }
                Err(error) => {
                    return json!({ "success": false, "size": 0, "hasContents": false, "error": error });
                }
            },
        };
        if let Some(last_run) = self.last_optimizer_run_text() {
            result["lastRun"] = last_run.into();
        }
        result
    }

    /// `clearWorkshopOptimizerCache`. `stop_background`: leaving copy mode, wait until the background job has ended.
    pub async fn clear_optimizer_cache(&self, stop_background: bool) -> Value {
        if stop_background {
            let _ = self.workshop_optimizer_background_stop().await;
        }
        let running = self
            .workshop_optimizer_background_status()
            .await
            .is_ok_and(|status| status.status.state == "running");
        if running || self.game_is_running() || self.workshop_staging_is_active() {
            let message = self.translated("workshopOptimizerCacheBusy", &[]);
            return json!({ "success": false, "code": "STAGING_ACTIVE", "error": message });
        }
        if let Some(game_path) = self
            .current_game_folder_path()
            .filter(|path| !path.is_empty())
        {
            if let Err(error) = self
                .optimizer_cache_command(workshop_optimizer_cache_clear, &game_path)
                .await
            {
                let message =
                    self.translated("workshopOptimizerCacheClearFailed", &[("error", error)]);
                return json!({ "success": false, "code": "CLEAR_FAILED", "error": message });
            }
        }
        let _ = self.workshop_optimizer_background_mark_stale().await;
        self.clear_last_optimizer_run_text();
        json!({ "success": true })
    }

    async fn optimizer_cache_command<R, Fut>(
        &self,
        command: impl FnOnce(CommandContext, WorkshopOptimizerCacheArgs) -> Fut,
        game_path: &str,
    ) -> Result<Value, String>
    where
        R: Serialize,
        Fut: Future<Output = Result<R, CommandError>> + Send + 'static,
    {
        let args = WorkshopOptimizerCacheArgs {
            game_folder_units: game_path.encode_utf16().collect(),
            cache_root_units: None,
        };
        let reply = self.backend.run(None, |ctx| command(ctx, args)).await.map_err(|error| error.message)?;
        serde_json::to_value(reply).map_err(|error| error.to_string())
    }

    /// The saved report of the last optimizer run.
    pub async fn optimizer_run_report(&self) -> Result<Option<String>, CommandError> {
        let args = ReportLoadArgs { user_data_dir: self.user_data_dir().unwrap_or_default() };
        self.backend.run(None, |ctx| workshop_optimizer_run_report_load(ctx, args)).await
    }

    /// Opens a path, reveals it or opens a URL, as `kind` says. `Err` holds the message for the renderer.
    pub async fn open_shell_target(&self, kind: &str, target: &str) -> Result<(), String> {
        let args = args_from_json(&json!({ "kind": kind, "target": target }).to_string()).map_err(|error| error.message)?;
        let result = self.backend.run(None, |ctx| shell_open(ctx, args)).await.map_err(|error| error.message)?;
        if result.ok {
            Ok(())
        } else {
            Err(result.error.unwrap_or_else(|| "Could not open the requested target".to_owned()))
        }
    }

    /// The optimizer report of `mod_name`. `Err` holds the message, which was also shown as a toast.
    pub fn optimizer_report_path(&self, mod_name: &str) -> Result<String, String> {
        let name = std::path::Path::new(mod_name)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        self.current_game_folder_path()
            .filter(|path| !path.is_empty())
            .map(|game_path| {
                std::path::Path::new(&game_path)
                    .join("whmm_optimized_mods")
                    .join("reports")
                    .join(format!("{name}.report.txt"))
            })
            .filter(|path| path.is_file())
            .map(|path| path.to_string_lossy().into_owned())
            .ok_or_else(|| {
                let message = self.translated("workshopOptimizerReportMissing", &[]);
                self.info_toast(&message);
                message
            })
    }

    pub fn info_toast(&self, message: &str) {
        let toast =
            json!({ "type": "info", "messages": [message], "startTime": super::log::now_ms() });
        self.state().send_to_main("addToast", &toast);
    }

    /// The main window's title after a save of the config: version, enabled mods (and how many of them are hidden), game.
    pub fn main_window_title(&self, payload_json: &str, version: &str) -> String {
        let payload: Value = serde_json::from_str(payload_json).unwrap_or_default();
        let hidden: Vec<&str> = payload["config"]["hiddenModNames"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let (names, game) = self.state().read(|inner| {
            let names: Vec<String> = inner
                .fields
                .get("enabledMods")
                .and_then(Json::as_arr)
                .into_iter()
                .flatten()
                .map(|mod_| {
                    mod_.get("name")
                        .and_then(Json::as_str)
                        .unwrap_or_default()
                        .to_owned()
                })
                .collect();
            let game = inner
                .fields
                .get("currentGame")
                .and_then(Json::as_str)
                .unwrap_or("wh3")
                .to_owned();
            (names, game)
        });
        let hidden_enabled = names
            .iter()
            .filter(|name| hidden.contains(&name.as_str()))
            .count();
        let hidden_part = if hidden_enabled > 0 {
            format!(" ({hidden_enabled} of those hidden)")
        } else {
            String::new()
        };
        format!(
            "WH3 Mod Manager v{version}: {} mods enabled{hidden_part} for {}",
            names.len(),
            games::display_name(&game)
        )
    }
}
