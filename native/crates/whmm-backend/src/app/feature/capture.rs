//! The one synchronous read of everything a feature build takes from the app state (`captureFeatureInputs` and
//! `captureVanillaPackIndexRequest`, `src/backend/featureInputs.ts` and `src/vanillaPackIndex`). It is ONE
//! [`AppState::read`] (a sync closure under the state lock), so the game, folder, language, pack names, mods and index
//! request generation cannot belong to two games, and nothing can be awaited between the reads. Everything later
//! (`prepare`, the handles of T3c) works from the capture alone.
use serde::{Deserialize, Serialize};
use whmm_core::json::Json;

use super::tables;
use crate::app::folders::node_join;
use crate::app::games;
use crate::app::state::{AppState, Inner};

/// The mods a feature is asked for, in `sortByNameAndLoadOrder` order (the caller sorts; Rust trusts the order). The five
/// fields any build reads.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ModArg {
    pub path: String,
    #[serde(default)]
    #[specta(optional)]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub human_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub load_order: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub last_changed_local: Option<f64>,
}

/// Which feature a capture is for: its table list and its core cache folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum Feature {
    Skills,
    Tech,
    UnitViewer,
    Buildings,
    Ancillaries,
}

impl Feature {
    /// `<feature>CoreCacheRelativePath`: the folder under userData that holds the feature's core cache.
    pub(crate) fn cache_folder(self) -> &'static str {
        match self {
            Feature::Skills => "skills",
            Feature::Tech => "technology",
            Feature::UnitViewer => "unit-viewer",
            Feature::Buildings => "buildings",
            Feature::Ancillaries => "ancillaries",
        }
    }

    pub(crate) fn tables(self) -> &'static [&'static str] {
        match self {
            Feature::Skills => tables::SKILLS_TABLE_NAMES,
            Feature::Tech => tables::TECH_TABLE_NAMES,
            Feature::UnitViewer => tables::UNIT_VIEWER_TABLE_NAMES,
            Feature::Buildings => tables::BUILDINGS_TABLES,
            Feature::Ancillaries => tables::ANCILLARIES_TABLE_NAMES,
        }
    }

    /// Skills picks its packs by the bare table list; the others also take every table `resolveTable` pulls in.
    pub(crate) fn resolves_references(self) -> bool {
        self != Feature::Skills
    }
}

/// What one index lookup is about, fixed in the tick of the capture: the game, its data folder and the vanilla pack names
/// of that moment, the generation the capture got and the user data folder the index file lives in.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct IndexRequest {
    pub game: String,
    /// `None`: the game has no data folder (no index can exist).
    pub data_folder: Option<String>,
    pub pack_names: Vec<String>,
    /// Moves when the game, data folder or pack names differ from the previous capture.
    #[specta(type = f64)]
    pub generation: u64,
    pub user_data_path: String,
}

/// Everything `prepare` and the handle of a build need, from one read of the state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FeatureCapture {
    pub feature: Feature,
    pub game: String,
    pub data_folder: String,
    /// `currentLanguage ?? "en"`.
    pub language: String,
    pub current_language: Option<String>,
    pub is_using_english_localizations: bool,
    pub sorted_mods: Vec<ModArg>,
    pub core_cache_path: String,
    pub schema_path: String,
    pub user_data_path: String,
    pub app_version: String,
    pub request: IndexRequest,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FeatureCaptureArgs {
    pub feature: Feature,
    #[serde(default)]
    pub mods: Vec<ModArg>,
}

/// The request-generation counter: a new `[game, dataFolder, packNames]` key moves it, the same key keeps it.
#[derive(Default)]
pub(crate) struct RequestGeneration {
    key: Option<String>,
    last: u64,
}

impl RequestGeneration {
    pub(crate) fn capture(&mut self, game: &str, data_folder: Option<&str>, pack_names: &[String]) -> u64 {
        let key = serde_json::to_string(&(game, data_folder, pack_names)).unwrap_or_default();
        if self.key.as_deref() != Some(key.as_str()) {
            self.key = Some(key);
            self.last += 1;
        }
        self.last
    }
}

pub(super) fn folder_of(inner: &Inner, game: &str) -> Option<String> {
    inner
        .fields
        .get("gamesToGameFolderPaths")
        .and_then(|all| all.get(game))
        .and_then(|paths| paths.get("dataFolder"))
        .and_then(Json::as_str)
        .filter(|folder| !folder.is_empty())
        .map(str::to_owned)
}

pub(super) fn game_of(inner: &Inner) -> String {
    inner.fields.get("currentGame").and_then(Json::as_str).unwrap_or("wh3").to_owned()
}

impl AppState {
    fn user_data_of(inner: &Inner) -> Result<&str, String> {
        inner.facts.as_ref().map(|facts| facts.user_data_dir.as_str()).ok_or_else(|| "The app state is not initialised".to_owned())
    }

    pub(crate) fn index_request_of(&self, inner: &Inner) -> Result<IndexRequest, String> {
        let game = game_of(inner);
        let data_folder = folder_of(inner, &game);
        let pack_names = inner.all_vanilla_pack_names.clone();
        let generation = self.feature.requests().capture(&game, data_folder.as_deref(), &pack_names);
        Ok(IndexRequest { game, data_folder, pack_names, generation, user_data_path: Self::user_data_of(inner)?.to_owned() })
    }

    /// `captureMainVanillaPackIndexRequest`: one read.
    pub(crate) fn capture_index_request(&self) -> Result<IndexRequest, String> {
        self.read(|inner| self.index_request_of(inner))
    }

    /// `captureFeatureInputs`: one read. `Ok(None)` when the current game has no data folder.
    pub(crate) fn capture_feature(&self, args: &FeatureCaptureArgs) -> Result<Option<FeatureCapture>, String> {
        self.read(|inner| {
            let game = game_of(inner);
            let Some(data_folder) = folder_of(inner, &game) else { return Ok(None) };
            let facts = inner.facts.as_ref().ok_or_else(|| "The app state is not initialised".to_owned())?;
            if facts.schema_dir.is_empty() {
                return Err("The schema folder is unknown (the shell did not report one; set WHMM_SCHEMA_DIR)".to_owned());
            }
            let schema_file = games::schema_file_name(&game).ok_or_else(|| format!("Unsupported game {game}"))?;
            let current_language = inner.fields.get("currentLanguage").and_then(Json::as_str).map(str::to_owned);
            let user_data_path = facts.user_data_dir.clone();
            Ok(Some(FeatureCapture {
                feature: args.feature,
                core_cache_path: node_join(&[&user_data_path, args.feature.cache_folder(), &format!("core-cache-{game}.bin")]),
                schema_path: node_join(&[&facts.schema_dir, schema_file]),
                language: current_language.clone().unwrap_or_else(|| "en".to_owned()),
                current_language,
                is_using_english_localizations: inner.fields.get("isUsingEnglishLocalizations").is_some_and(Json::is_truthy),
                sorted_mods: args.mods.clone(),
                app_version: facts.app_version.clone(),
                request: self.index_request_of(inner)?,
                user_data_path,
                data_folder,
                game,
            }))
        })
    }
}
