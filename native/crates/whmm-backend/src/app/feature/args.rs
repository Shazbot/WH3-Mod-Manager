//! The argument shapes of the Tauri shell's Buildings, Ancillaries, Skills and Technology commands.
use serde::Deserialize;
use specta_typescript::Unknown;
use whmm_features::{
    ancillaries::pending::AncillariesPendingRows, buildings::derive::BuildingsLandmarksQuery, buildings::pending::BuildingsPendingRows,
};

use super::capture::ModArg;

/// The pending rows travel as the engines' ordered `JsObject`s, and the row issues follow their table order. The renderer's
/// own order is already lost: Tauri reads the invoke body into a `serde_json::Value`, which sorts object keys.
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppBuildingsCatalogArgs {
    pub mods: Vec<ModArg>,
    #[serde(default)]
    #[specta(optional)]
    pub pending_rows: Option<BuildingsPendingRows>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppAncillariesCatalogArgs {
    pub mods: Vec<ModArg>,
    #[serde(default)]
    #[specta(optional)]
    pub pending_rows: Option<AncillariesPendingRows>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppBuildingsRegionArgs {
    pub mods: Vec<ModArg>,
    #[specta(type = Unknown)]
    pub query: serde_json::Value,
    #[serde(default)]
    #[specta(optional)]
    pub pending_rows: Option<BuildingsPendingRows>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppBuildingsLandmarksArgs {
    pub mods: Vec<ModArg>,
    pub query: BuildingsLandmarksQuery,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppBuildingsCaiArgs {
    pub mods: Vec<ModArg>,
    pub chain_key: String,
    #[serde(default)]
    #[specta(optional)]
    pub pending_rows: Option<BuildingsPendingRows>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppAncillariesDetailArgs {
    pub mods: Vec<ModArg>,
    pub key: String,
    #[serde(default)]
    #[specta(optional)]
    pub pending_rows: Option<AncillariesPendingRows>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppSubtypeArgs {
    pub subtype: String,
    pub subtype_index: u32,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppSkillsForSubtypeArgs {
    pub subtype: String,
    pub subtype_index: u32,
    #[serde(default)]
    #[specta(optional)]
    pub request_id: Option<String>,
    /// The sorted enabled mods a model is built for when there is none; absent: the app state's.
    #[serde(default)]
    #[specta(optional)]
    pub enabled_mods: Option<Vec<ModArg>>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppSkillsCreateTreeArgs {
    pub subtype: String,
    #[serde(default)]
    #[specta(optional)]
    pub enabled_mods: Option<Vec<ModArg>>,
}

#[derive(Debug, Clone, Default, Deserialize, specta::Type)]
pub struct AppTechArgs {
    #[serde(default)]
    #[specta(optional)]
    pub mods: Option<Vec<ModArg>>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppTechTreeArgs {
    pub set_key: String,
    #[serde(default)]
    #[specta(optional)]
    pub mods: Option<Vec<ModArg>>,
}
