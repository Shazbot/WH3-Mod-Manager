//! The JSON shapes the golden and member tests send (the others are in `args`); each test turns them into a call of the typed `AppApi` method.
use serde::Deserialize;
use super::capture::ModArg;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AppModsArgs {
    pub mods: Vec<ModArg>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AppUnitViewerDetailsArgs {
    pub session_id: String,
    pub unit_key: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AppPrewarmArgs {
    pub session_id: String,
    pub asset_paths: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AppSaveSkillsArgs {
    pub data_json: String,
    pub now_ms: f64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AppSaveTechnologyArgs {
    pub data_json: String,
    pub now_ms: f64,
    #[serde(default)]
    pub mods: Option<Vec<ModArg>>,
}
