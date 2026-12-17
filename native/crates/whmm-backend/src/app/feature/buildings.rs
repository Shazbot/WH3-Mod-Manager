//! App-owned Buildings handle orchestration (T3d). The table/model engine remains in `buildings.rs`.
use serde::Deserialize;
use serde_json::{json, Value};
use whmm_features::buildings::pending::BuildingsPendingRows;

use super::capture::{Feature, FeatureCapture, FeatureCaptureArgs, ModArg};
use super::env::{monotonic_ms, AppEnv};
use super::handles::{DegradedState, FeatureHandle, Stored};
use super::inputs::PreparedInputs;
use crate::app::folders::node_join;
use crate::app::state::AppState;
use crate::error::CommandError;

#[derive(Debug, Clone)]
pub(crate) struct BuildingsHandle {
    pub key: String,
    pub signature: String,
    pub icon_generation: u32,
    pub degraded: DegradedState,
    pub diplomacy_icons: Vec<DiplomacyIcon>,
}
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DiplomacyIcon {
    pub key: String,
    pub path: String,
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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BuildAnswer {
    ready: bool,
    signature: String,
    icon_generation: u32,
    degraded: bool,
    #[serde(default)]
    diplomacy_icons: Vec<DiplomacyIcon>,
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
    pub env: &'a dyn AppEnv,
}
struct RebuildGuard<'a>(&'a AppState);
impl Drop for RebuildGuard<'_> {
    fn drop(&mut self) {
        self.0.txn(|tx| tx.send_main("buildingsDataRebuild", &false));
    }
}
impl Buildings<'_> {
    /// The schema version each of `tables` is written with, as JSON text (`TableSchemasResult.schemas`).
    pub(crate) async fn table_schemas(&self, capture: &FeatureCapture, tables: &[&str]) -> Result<Value, CommandError> {
        let db_pack_path = node_join(&[&capture.data_folder, crate::app::games::db_pack_name("wh3").unwrap_or("db.pack")]);
        let text = self
            .env
            .call(
                "table_schemas",
                json!({
                    "game": capture.game, "schemaPath": capture.schema_path, "dbPackPath": db_pack_path,
                    "userDataPath": capture.user_data_path, "tables": tables,
                }),
            )
            .await?;
        let answer = whmm_core::json::Json::parse(&text)
            .map_err(|e| CommandError::internal(format!("table_schemas answered something unexpected: {e}")))?;
        let schemas = answer.get("schemas").ok_or_else(|| CommandError::internal("table_schemas omitted schemas"))?;
        Ok(Value::String(schemas.to_json_string()))
    }

    /// One query against the model of `capture`; a model the backend lost is rebuilt once and the call repeated.
    async fn operation(
        &self,
        capture: FeatureCapture,
        name: &'static str,
        mut args: Value,
        pending: Option<BuildingsPendingRows>,
    ) -> String {
        let result = async {
            let handle = self.ensure_capture(capture.clone()).await?;
            let object = args
                .as_object_mut()
                .ok_or_else(|| CommandError::invalid_args("Invalid Buildings request"))?;
            object.insert("signature".into(), json!(handle.handle.signature));
            object.insert("iconGeneration".into(), json!(handle.handle.icon_generation));
            // The tables keep the order the renderer wrote them in (it decides the order of the row issues).
            let raw: Vec<(&'static str, String)> = match &pending {
                Some(rows) => vec![(
                    "pendingRows",
                    serde_json::to_string(rows).map_err(|e| CommandError::invalid_args(e.to_string()))?,
                )],
                None => Vec::new(),
            };
            match self.env.call_raw(name, args.clone(), raw.clone()).await {
                Err(error) if error.code == "BUILDINGS_MODEL_MISSING" || error.code == "BUILDINGS_MODEL_STALE" => {
                    self.state.feature.buildings.drop_if(handle.serial);
                    let retry = self.ensure_capture(capture).await?;
                    let object = args.as_object_mut().expect("validated args");
                    object.insert("signature".into(), json!(retry.handle.signature));
                    object.insert("iconGeneration".into(), json!(retry.handle.icon_generation));
                    self.env.call_raw(name, args, raw).await
                }
                result => result,
            }
        }
        .await;
        result.unwrap_or_else(|error| super::env::failure_text(&error.message))
    }

    async fn build(&self, key: String, capture: FeatureCapture) -> Result<BuildingsHandle, CommandError> {
        let quick = self.state.prepare_feature(self.env.ops(), &capture, true).await?;
        let mut answer = self.run_build(&quick.inputs, &capture, true).await?;
        let mut confirmation = None;
        if !answer.ready {
            // As the TypeScript handler: the event wraps only the full build, after its inputs were prepared.
            let full = self.state.prepare_feature(self.env.ops(), &capture, false).await?;
            confirmation = full.confirmation;
            self.state.txn(|tx| tx.send_main("buildingsDataRebuild", &true));
            let _rebuild_guard = RebuildGuard(self.state);
            answer = self.run_build(&full.inputs, &capture, false).await?;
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
        inputs: &PreparedInputs,
        capture: &FeatureCapture,
        cache_only: bool,
    ) -> Result<BuildAnswer, CommandError> {
        let mut args = serde_json::to_value(inputs).unwrap_or(Value::Null);
        let mods = capture
            .sorted_mods
            .iter()
            .rev()
            .map(|m| json!({"path":m.path,"loadOrder":m.load_order,"lastChangedLocal":m.last_changed_local}))
            .collect::<Vec<_>>();
        let user_data = self.state.facts().map(|f| f.user_data_dir).unwrap_or_default();
        let data_folder = capture.data_folder.clone();
        let model_cache_path =
            crate::app::folders::node_join(&[&user_data, "buildings", &format!("model-cache-{}.bin", capture.game)]);
        let startpos_cache = crate::app::folders::node_join(&[&user_data, "startpos-slot-templates.bin"]);
        let obj = args
            .as_object_mut()
            .ok_or_else(|| CommandError::internal("Invalid prepared Buildings inputs"))?;
        obj.insert("mods".into(), Value::Array(mods));
        obj.insert("modelCachePath".into(), json!(model_cache_path));
        obj.insert("dataFolder".into(), json!(data_folder));
        obj.insert("startposSlotTemplateCachePath".into(), json!(startpos_cache));
        if cache_only {
            obj.insert("cacheOnly".into(), json!(true));
            // The frame pack (ui2.pack) is part of the signature, so the lookup needs the pack list too.
            obj.insert(
                "vanillaPackPaths".into(),
                json!(super::confirm::compute_vanilla_pack_paths(
                    &capture.data_folder,
                    &capture.request.pack_names
                )),
            );
        }
        let text = self.env.call("buildings_build", args).await?;
        serde_json::from_str(&text)
            .map_err(|e| CommandError::internal(format!("buildings_build answered something unexpected: {e}")))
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
            .operation(capture.clone(), "buildings_catalog", json!({}), pending)
            .await;
        if text.starts_with(r#"{"success":false"#) {
            return text;
        }
        // The same capture as the query: one call describes one game state.
        let schemas = match self.table_schemas(&capture, super::tables::BUILDINGS_TABLES).await {
            Ok(schemas) => schemas,
            Err(error) => return super::env::failure_text(&error.message),
        };
        super::shared::catalog_text(self.state, &capture, schemas.as_str().unwrap_or("{}"), &text)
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
            .operation(capture, "buildings_region_view", json!({ "query": query }), pending)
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
            .operation(capture, "buildings_cai_rows", json!({ "chainKey": chain_key }), pending)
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
            let mods_json: Vec<Value> = capture.sorted_mods.iter().map(|m| json!({ "path": m.path })).collect();
            let user_data = &capture.user_data_path;
            let campaign = campaign.filter(|name| !name.is_empty());
            let args_for = |handle: &Stored<BuildingsHandle>| {
                let generation = handle.handle.icon_generation;
                let icon_urls: Vec<Value> = handle
                    .handle
                    .diplomacy_icons
                    .iter()
                    .map(|icon| json!({ "key": icon.key, "url": whmm_features::asset_url::icon_asset_url(generation, &icon.path) }))
                    .collect();
                json!({
                    "build": {
                        "game": capture.game, "dataFolder": capture.data_folder, "vanillaPackPaths": vanilla_paths,
                        "englishLocalizationPackPaths": english_paths, "vanillaPackIndex": resolution.arg,
                        "mods": mods_json, "campaign": campaign,
                    },
                    "buildingsSignature": handle.handle.signature, "iconGeneration": generation, "diplomacyIconUrls": icon_urls,
                    "appVersion": capture.app_version,
                    "cachePath": node_join(&[user_data, "esf-map-payload-cache.bin"]),
                    "imageDir": node_join(&[user_data, "esf-map-images"]),
                })
            };
            // A model the backend lost is rebuilt once and the call repeated (as `runBuildingsCall`).
            let text = match self.env.call("esf_map", args_for(&handle)).await {
                Err(error) if error.code == "BUILDINGS_MODEL_MISSING" || error.code == "BUILDINGS_MODEL_STALE" => {
                    self.state.feature.buildings.drop_if(handle.serial);
                    let retry = self.ensure_capture(capture.clone()).await?;
                    self.env.call("esf_map", args_for(&retry)).await?
                }
                other => other?,
            };
            let answer: Value = serde_json::from_str(&text)
                .map_err(|e| CommandError::internal(format!("esf_map answered something unexpected: {e}")))?;
            let payload = answer
                .get("payloadJson")
                .and_then(Value::as_str)
                .ok_or_else(|| CommandError::internal("esf_map answer did not include payloadJson"))?;
            Ok::<_, CommandError>(payload.to_owned())
        }
        .await;
        match result {
            Ok(payload) => format!(r#"{{"success":true,"map":{payload}}}"#),
            Err(error) => super::env::failure_text(&error.message),
        }
    }
}
