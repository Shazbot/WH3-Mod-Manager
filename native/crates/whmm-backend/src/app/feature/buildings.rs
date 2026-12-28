//! App-owned Buildings handle orchestration (T3d). The table/model engine remains in `buildings.rs`.
use std::future::ready;

use serde::Deserialize;
use serde_json::{json, Value};
use whmm_features::buildings::derive::{BuildingsLandmarksQuery, BuildingsRegionQuery};
use whmm_features::buildings::icons::DiplomacyIcon;
use whmm_features::buildings::pending::BuildingsPendingRows;

use super::capture::{Feature, FeatureCapture, FeatureCaptureArgs, ModArg};
use super::env::{monotonic_ms, AppEnv, RealEnv};
use super::handles::{DegradedState, FeatureHandle, Stored};
use super::inputs::{Fut, PreparedInputs};
use crate::app::folders::node_join;
use crate::app::state::AppState;
use crate::buildings::{
    self as model, BuildingsBuildArgs, BuildingsBuildResult, BuildingsCaiRowsArgs, BuildingsCatalogArgs, BuildingsModArg,
    BuildingsLandmarksArgs, BuildingsRegionViewArgs,
};
use crate::error::CommandError;
use crate::esf_map::{self, EsfMapArgs, EsfMapBuildArgs, EsfMapDiplomacyIcon, EsfMapModArg, EsfMapResult};
use crate::registry::json_text;
use crate::schema_cache::{self, TableSchemasArgs};

#[derive(Debug, Clone)]
pub(crate) struct BuildingsHandle {
    pub key: String,
    pub signature: String,
    pub icon_generation: u32,
    pub degraded: DegradedState,
    pub diplomacy_icons: Vec<DiplomacyIcon>,
}
impl FeatureHandle for BuildingsHandle {
    fn key(&self) -> &str {
        &self.key
    }
    fn degraded_state(&self) -> &DegradedState {
        &self.degraded
    }
    fn degraded_state_mut(&mut self) -> &mut DegradedState {
        &mut self.degraded
    }
}

/// The schema command the Buildings and Ancillaries catalogs share.
pub(crate) trait TableSchemaCommands: AppEnv {
    /// The schemas as JSON text (`TableSchemasResult.schemas`).
    fn table_schemas(&self, args: TableSchemasArgs) -> Fut<'_, Result<String, CommandError>>;
}

impl TableSchemaCommands for RealEnv {
    fn table_schemas(&self, args: TableSchemasArgs) -> Fut<'_, Result<String, CommandError>> {
        Box::pin(self.backend.run(None, |ctx| async move { Ok(schema_cache::table_schemas(ctx, args).await?.schemas.to_json_string()) }))
    }
}

/// The model commands the Buildings members use. A `String` answer is the JSON the renderer parses, serialised here once.
pub(crate) trait BuildingsCommands: TableSchemaCommands {
    fn buildings_build(&self, args: BuildingsBuildArgs) -> Fut<'_, Result<BuildingsBuildResult, CommandError>>;
    fn buildings_catalog(&self, args: BuildingsCatalogArgs) -> Fut<'_, Result<String, CommandError>>;
    fn buildings_region_view(&self, args: BuildingsRegionViewArgs) -> Fut<'_, Result<String, CommandError>>;
    fn buildings_landmarks(&self, args: BuildingsLandmarksArgs) -> Fut<'_, Result<String, CommandError>>;
    fn buildings_cai_rows(&self, args: BuildingsCaiRowsArgs) -> Fut<'_, Result<String, CommandError>>;
    fn esf_map(&self, args: EsfMapArgs) -> Fut<'_, Result<EsfMapResult, CommandError>>;
}

impl BuildingsCommands for RealEnv {
    fn buildings_build(&self, args: BuildingsBuildArgs) -> Fut<'_, Result<BuildingsBuildResult, CommandError>> {
        Box::pin(self.backend.run(None, |ctx| model::buildings_build(ctx, args)))
    }

    fn buildings_catalog(&self, args: BuildingsCatalogArgs) -> Fut<'_, Result<String, CommandError>> {
        Box::pin(self.backend.run(None, |ctx| async move { json_text(&model::buildings_catalog(ctx, args).await?) }))
    }

    fn buildings_region_view(&self, args: BuildingsRegionViewArgs) -> Fut<'_, Result<String, CommandError>> {
        Box::pin(self.backend.run(None, |ctx| async move { json_text(&model::buildings_region_view(ctx, args).await?) }))
    }

    fn buildings_landmarks(&self, args: BuildingsLandmarksArgs) -> Fut<'_, Result<String, CommandError>> {
        Box::pin(self.backend.run(None, |ctx| async move { json_text(&model::buildings_landmarks(ctx, args).await?) }))
    }

    fn buildings_cai_rows(&self, args: BuildingsCaiRowsArgs) -> Fut<'_, Result<String, CommandError>> {
        Box::pin(self.backend.run(None, |ctx| async move { json_text(&model::buildings_cai_rows(ctx, args).await?) }))
    }

    fn esf_map(&self, args: EsfMapArgs) -> Fut<'_, Result<EsfMapResult, CommandError>> {
        Box::pin(self.backend.run(None, |ctx| esf_map::esf_map(ctx, args)))
    }
}

/// The schema version each of `tables` is written with, as JSON text.
pub(crate) async fn table_schemas<E: TableSchemaCommands + ?Sized>(
    env: &E,
    capture: &FeatureCapture,
    tables: &[&str],
) -> Result<String, CommandError> {
    let db_pack_path = node_join(&[&capture.data_folder, crate::app::games::db_pack_name("wh3").unwrap_or("db.pack")]);
    env.table_schemas(TableSchemasArgs {
        game: capture.game.clone(),
        schema_path: capture.schema_path.clone(),
        db_pack_path: Some(db_pack_path),
        user_data_path: capture.user_data_path.clone(),
        tables: tables.iter().map(|table| (*table).to_owned()).collect(),
    })
    .await
}

/// The renderer's region query as its typed form. The text parsed is the start of the argument object, so an invalid query
/// is refused with the same message (and column) as an argument of the command.
fn region_query(query: &Value, icon_generation: u32) -> Result<BuildingsRegionQuery, CommandError> {
    #[derive(Deserialize)]
    struct Args {
        query: BuildingsRegionQuery,
    }
    serde_json::from_str::<Args>(&json!({ "iconGeneration": icon_generation, "query": query }).to_string())
        .map(|args| args.query)
        .map_err(|error| CommandError::invalid_args(error.to_string()))
}

/// The arguments of a build from the prepared inputs; `cache_only` is the quick lookup.
fn build_args(
    inputs: PreparedInputs,
    capture: &FeatureCapture,
    user_data: &str,
    cache_only: bool,
) -> BuildingsBuildArgs {
    let PreparedInputs {
        game,
        language,
        schema_path,
        db_pack_path,
        vanilla_table_pack_paths,
        vanilla_db_cache_path,
        vanilla_loc_cache_path,
        vanilla_pack_index,
        mut vanilla_pack_paths,
        cache_path,
        app_version,
    } = inputs;
    if cache_only {
        // The frame pack (ui2.pack) is part of the signature, so the lookup needs the pack list too.
        vanilla_pack_paths = super::confirm::compute_vanilla_pack_paths(&capture.data_folder, &capture.request.pack_names);
    }
    BuildingsBuildArgs {
        game,
        language,
        schema_path,
        db_pack_path,
        vanilla_table_pack_paths,
        vanilla_db_cache_path,
        vanilla_loc_cache_path,
        vanilla_pack_index,
        vanilla_pack_paths,
        mods: capture
            .sorted_mods
            .iter()
            .rev()
            .map(|m| BuildingsModArg { path: m.path.clone(), load_order: m.load_order, last_changed_local: m.last_changed_local })
            .collect(),
        startpos_slot_template_rows: None,
        data_folder: Some(capture.data_folder.clone()),
        startpos_slot_template_cache_path: Some(node_join(&[user_data, "startpos-slot-templates.bin"])),
        model_cache_path: node_join(&[user_data, "buildings", &format!("model-cache-{}.bin", capture.game)]),
        cache_only: cache_only.then_some(true),
        cache_path,
        app_version,
    }
}

/// The backend's answer with `success:true` in front, or its failure text as it is.
fn success_wrapped(text: String) -> String {
    if text.starts_with(r#"{"success":false"#) {
        text
    } else {
        super::env::with_fields(r#"{"success":true"#, &text)
    }
}

pub(crate) struct Buildings<'a> {
    pub state: &'a AppState,
    pub env: &'a dyn BuildingsCommands,
}
struct RebuildGuard<'a>(&'a AppState);
impl Drop for RebuildGuard<'_> {
    fn drop(&mut self) {
        self.0.txn(|tx| tx.send_main("buildingsDataRebuild", &false));
    }
}
impl Buildings<'_> {
    /// One query against the model of `capture`; a model the backend lost is rebuilt once and the call repeated.
    async fn operation<'q>(
        &'q self,
        capture: FeatureCapture,
        query: impl Fn(&BuildingsHandle) -> Fut<'q, Result<String, CommandError>>,
    ) -> String {
        let result = async {
            let handle = self.ensure_capture(capture.clone()).await?;
            match query(&handle.handle).await {
                Err(error) if error.code == "BUILDINGS_MODEL_MISSING" || error.code == "BUILDINGS_MODEL_STALE" => {
                    self.state.feature.buildings.drop_if(handle.serial);
                    let retry = self.ensure_capture(capture).await?;
                    query(&retry.handle).await
                }
                result => result,
            }
        }
        .await;
        result.unwrap_or_else(|error| super::env::failure_text(&error.message))
    }

    async fn build(&self, key: String, capture: FeatureCapture) -> Result<BuildingsHandle, CommandError> {
        let quick = self.state.prepare_feature(self.env.ops(), &capture, true).await?;
        let mut answer = self.run_build(quick.inputs, &capture, true).await?;
        let mut confirmation = None;
        if !answer.ready {
            // As the TypeScript handler: the event wraps only the full build, after its inputs were prepared.
            let full = self.state.prepare_feature(self.env.ops(), &capture, false).await?;
            confirmation = full.confirmation;
            self.state.txn(|tx| tx.send_main("buildingsDataRebuild", &true));
            let _rebuild_guard = RebuildGuard(self.state);
            answer = self.run_build(full.inputs, &capture, false).await?;
        }
        Ok(BuildingsHandle {
            key,
            signature: answer.signature,
            icon_generation: answer.icon_generation,
            diplomacy_icons: answer.diplomacy_icons,
            degraded: DegradedState::of(answer.degraded, confirmation, monotonic_ms()),
        })
    }
    async fn run_build(
        &self,
        inputs: PreparedInputs,
        capture: &FeatureCapture,
        cache_only: bool,
    ) -> Result<BuildingsBuildResult, CommandError> {
        let user_data = self.state.facts().map(|f| f.user_data_dir).unwrap_or_default();
        self.env.buildings_build(build_args(inputs, capture, &user_data, cache_only)).await
    }
    fn capture(&self, mods: &[ModArg]) -> Result<FeatureCapture, CommandError> {
        let capture = self
            .state
            .capture_feature(&FeatureCaptureArgs {
                feature: Feature::Buildings,
                mods: mods.to_vec(),
            })
            .map_err(CommandError::internal)?
            .ok_or_else(|| CommandError::internal("Warhammer 3 data folder is not configured"))?;
        if capture.game != "wh3" {
            return Err(CommandError::internal("Buildings are available only for Warhammer 3"));
        }
        Ok(capture)
    }
    async fn ensure_capture(&self, capture: FeatureCapture) -> Result<Stored<BuildingsHandle>, CommandError> {
        super::shared::ensure_captured(self.state, &self.state.feature.buildings, capture, |key, capture| {
            self.build(key, capture)
        })
        .await
    }

    pub(crate) async fn catalog(&self, mods: Vec<ModArg>, pending: Option<BuildingsPendingRows>) -> String {
        let capture = match self.capture(&mods) {
            Ok(capture) => capture,
            Err(error) => return super::env::failure_text(&error.message),
        };
        let text = self
            .operation(capture.clone(), |handle| {
                self.env.buildings_catalog(BuildingsCatalogArgs {
                    signature: handle.signature.clone(),
                    icon_generation: handle.icon_generation,
                    pending_rows: pending.clone(),
                })
            })
            .await;
        if text.starts_with(r#"{"success":false"#) {
            return text;
        }
        // The same capture as the query: one call describes one game state.
        let schemas = match table_schemas(self.env, &capture, super::tables::BUILDINGS_TABLES).await {
            Ok(schemas) => schemas,
            Err(error) => return super::env::failure_text(&error.message),
        };
        super::shared::catalog_text(self.state, &capture, &schemas, &text)
    }

    pub(crate) async fn region_view(
        &self,
        mods: Vec<ModArg>,
        query: Value,
        pending: Option<BuildingsPendingRows>,
    ) -> String {
        let capture = match self.capture(&mods) {
            Ok(capture) => capture,
            Err(error) => return super::env::failure_text(&error.message),
        };
        let text = self
            .operation(capture, |handle| match region_query(&query, handle.icon_generation) {
                Ok(query) => self.env.buildings_region_view(BuildingsRegionViewArgs {
                    signature: handle.signature.clone(),
                    icon_generation: handle.icon_generation,
                    query,
                    pending_rows: pending.clone(),
                }),
                Err(error) => Box::pin(ready(Err(error))),
            })
            .await;
        success_wrapped(text)
    }

    pub(crate) async fn landmarks(&self, mods: Vec<ModArg>, query: BuildingsLandmarksQuery) -> String {
        let capture = match self.capture(&mods) {
            Ok(capture) => capture,
            Err(error) => return super::env::failure_text(&error.message),
        };
        let text = self
            .operation(capture, |handle| {
                self.env.buildings_landmarks(BuildingsLandmarksArgs {
                    signature: handle.signature.clone(),
                    icon_generation: handle.icon_generation,
                    query: query.clone(),
                })
            })
            .await;
        success_wrapped(text)
    }

    pub(crate) async fn cai_rows(
        &self,
        mods: Vec<ModArg>,
        chain_key: &str,
        pending: Option<BuildingsPendingRows>,
    ) -> String {
        let capture = match self.capture(&mods) {
            Ok(capture) => capture,
            Err(error) => return super::env::failure_text(&error.message),
        };
        let text = self
            .operation(capture, |handle| {
                self.env.buildings_cai_rows(BuildingsCaiRowsArgs {
                    signature: handle.signature.clone(),
                    chain_key: chain_key.to_owned(),
                    pending_rows: pending.clone(),
                })
            })
            .await;
        success_wrapped(text)
    }

    pub(crate) async fn esf_map(&self, mods: Vec<ModArg>, campaign: Option<String>) -> String {
        let result = async {
            let capture = self
                .state
                .capture_feature(&FeatureCaptureArgs { feature: Feature::Buildings, mods })
                .map_err(CommandError::internal)?
                .ok_or_else(|| CommandError::internal("The Warhammer 3 data folder is not configured."))?;
            if capture.game != "wh3" {
                return Err(CommandError::internal("Buildings are available only for Warhammer 3"));
            }
            // The map and its Buildings model come from this one capture; the index is resolved once for its request.
            let handle = self.ensure_capture(capture.clone()).await?;
            let resolution = self.state.resolve_index(self.env.ops(), &capture.request, true).await;
            let vanilla_paths = super::confirm::compute_vanilla_pack_paths(&capture.data_folder, &capture.request.pack_names);
            let english_paths: Vec<String> = crate::vanilla_loc_store::localisation_pack_names(
                &capture.request.pack_names,
                capture.current_language.as_deref(),
                true,
            )
            .iter()
            .map(|name| node_join(&[&capture.data_folder, name]))
            .collect();
            let user_data = &capture.user_data_path;
            let campaign = campaign.filter(|name| !name.is_empty());
            let args_for = |handle: &Stored<BuildingsHandle>| {
                let generation = handle.handle.icon_generation;
                let diplomacy_icon_urls = handle
                    .handle
                    .diplomacy_icons
                    .iter()
                    .map(|icon| EsfMapDiplomacyIcon {
                        key: icon.key.clone(),
                        url: whmm_features::asset_url::icon_asset_url(generation, &icon.path),
                    })
                    .collect();
                EsfMapArgs {
                    build: EsfMapBuildArgs {
                        game: capture.game.clone(),
                        data_folder: capture.data_folder.clone(),
                        vanilla_pack_paths: vanilla_paths.clone(),
                        english_localization_pack_paths: english_paths.clone(),
                        vanilla_pack_index: resolution.arg.clone(),
                        mods: capture.sorted_mods.iter().map(|m| EsfMapModArg { path: m.path.clone() }).collect(),
                        campaign: campaign.clone(),
                    },
                    buildings_signature: handle.handle.signature.clone(),
                    icon_generation: generation,
                    diplomacy_icon_urls,
                    app_version: capture.app_version.clone(),
                    cache_path: node_join(&[user_data, "esf-map-payload-cache.bin"]),
                    image_dir: node_join(&[user_data, "esf-map-images"]),
                }
            };
            // A model the backend lost is rebuilt once and the call repeated (as `runBuildingsCall`).
            let answer = match self.env.esf_map(args_for(&handle)).await {
                Err(error) if error.code == "BUILDINGS_MODEL_MISSING" || error.code == "BUILDINGS_MODEL_STALE" => {
                    self.state.feature.buildings.drop_if(handle.serial);
                    let retry = self.ensure_capture(capture.clone()).await?;
                    self.env.esf_map(args_for(&retry)).await?
                }
                other => other?,
            };
            Ok::<_, CommandError>(answer.payload_json)
        }
        .await;
        match result {
            Ok(payload) => format!(r#"{{"success":true,"map":{payload}}}"#),
            Err(error) => super::env::failure_text(&error.message),
        }
    }
}
