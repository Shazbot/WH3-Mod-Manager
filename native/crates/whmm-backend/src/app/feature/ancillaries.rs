//! App-owned Ancillaries handle orchestration (T3d). The table/model engine remains in `ancillaries.rs`.
use super::capture::{Feature, FeatureCapture, FeatureCaptureArgs, ModArg};
use super::buildings::TableSchemaCommands;
use super::env::{monotonic_ms, RealEnv};
use super::handles::{DegradedState, FeatureHandle, Stored};
use super::inputs::{Fut, PreparedInputs};
use crate::ancillaries::{
    self as model, AncillariesBuildArgs, AncillariesBuildResult, AncillariesCatalogArgs, AncillariesDetailArgs, AncillariesModArg,
};
use crate::app::state::AppState;
use crate::error::CommandError;
use crate::registry::json_text;
use whmm_core::json::Json;
use whmm_features::ancillaries::pending::AncillariesPendingRows;

#[derive(Debug, Clone)]
pub(crate) struct AncillariesHandle {
    pub key: String,
    pub signature: String,
    pub icon_generation: u32,
    pub degraded: DegradedState,
}
impl FeatureHandle for AncillariesHandle {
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
/// The commands the Ancillaries members use. A `String` answer is the JSON the renderer parses, serialised here once.
pub(crate) trait AncillariesCommands: TableSchemaCommands {
    fn ancillaries_build(&self, args: AncillariesBuildArgs) -> Fut<'_, Result<AncillariesBuildResult, CommandError>>;
    fn ancillaries_catalog(&self, args: AncillariesCatalogArgs) -> Fut<'_, Result<String, CommandError>>;
    fn ancillaries_detail(&self, args: AncillariesDetailArgs) -> Fut<'_, Result<String, CommandError>>;
    /// The one thing needed from the Skills members: [`Skills::ancillary_tooltips`](super::skills::Skills).
    fn ability_tooltips<'a>(
        &'a self,
        state: &'a AppState,
        mods: &'a [ModArg],
        effect_keys: &'a [String],
    ) -> Fut<'a, Result<Option<String>, CommandError>>;
}

impl AncillariesCommands for RealEnv {
    fn ancillaries_build(&self, args: AncillariesBuildArgs) -> Fut<'_, Result<AncillariesBuildResult, CommandError>> {
        Box::pin(self.backend.run(None, |ctx| model::ancillaries_build(ctx, args)))
    }

    fn ancillaries_catalog(&self, args: AncillariesCatalogArgs) -> Fut<'_, Result<String, CommandError>> {
        Box::pin(self.backend.run(None, |ctx| async move { json_text(&model::ancillaries_catalog(ctx, args).await?) }))
    }

    fn ancillaries_detail(&self, args: AncillariesDetailArgs) -> Fut<'_, Result<String, CommandError>> {
        Box::pin(self.backend.run(None, |ctx| async move { json_text(&model::ancillaries_detail(ctx, args).await?) }))
    }

    fn ability_tooltips<'a>(
        &'a self,
        state: &'a AppState,
        mods: &'a [ModArg],
        effect_keys: &'a [String],
    ) -> Fut<'a, Result<Option<String>, CommandError>> {
        Box::pin(async move { super::skills::Skills { state, env: self }.ancillary_tooltips(mods, effect_keys).await })
    }
}

/// The arguments of a build from the prepared inputs and the mods (the reverse of the sorted order).
fn build_args(inputs: PreparedInputs, sorted_mods: &[ModArg], model_cache_path: String, cache_only: bool) -> AncillariesBuildArgs {
    let PreparedInputs {
        game,
        language,
        schema_path,
        db_pack_path,
        vanilla_table_pack_paths,
        vanilla_db_cache_path,
        vanilla_loc_cache_path,
        vanilla_pack_index,
        vanilla_pack_paths,
        cache_path,
        app_version,
    } = inputs;
    AncillariesBuildArgs {
        game,
        language,
        schema_path,
        db_pack_path,
        vanilla_table_pack_paths,
        vanilla_db_cache_path,
        vanilla_loc_cache_path,
        vanilla_pack_index,
        vanilla_pack_paths,
        mods: sorted_mods
            .iter()
            .rev()
            .map(|m| AncillariesModArg { path: m.path.clone(), load_order: m.load_order, last_changed_local: m.last_changed_local })
            .collect(),
        model_cache_path,
        cache_only: cache_only.then_some(true),
        cache_path,
        app_version,
    }
}
pub(crate) struct Ancillaries<'a> {
    pub state: &'a AppState,
    pub env: &'a dyn AncillariesCommands,
}
impl Ancillaries<'_> {
    async fn build(&self, key: String, c: FeatureCapture) -> Result<AncillariesHandle, CommandError> {
        let quick = self.state.prepare_feature(self.env.ops(), &c, true).await?;
        let mut answer = self.run_build(quick.inputs, &c, true).await?;
        let mut confirmation = None;
        if !answer.ready {
            let full = self.state.prepare_feature(self.env.ops(), &c, false).await?;
            confirmation = full.confirmation;
            answer = self.run_build(full.inputs, &c, false).await?;
        }
        Ok(AncillariesHandle {
            key,
            signature: answer.signature,
            icon_generation: answer.icon_generation,
            degraded: DegradedState::of(answer.degraded, confirmation, monotonic_ms()),
        })
    }
    async fn run_build(
        &self,
        inputs: PreparedInputs,
        c: &FeatureCapture,
        cache_only: bool,
    ) -> Result<AncillariesBuildResult, CommandError> {
        let u = self.state.facts().map(|f| f.user_data_dir).unwrap_or_default();
        let model_cache_path =
            crate::app::folders::node_join(&[&u, "ancillaries", &format!("model-cache-{}.bin", c.game)]);
        self.env.ancillaries_build(build_args(inputs, &c.sorted_mods, model_cache_path, cache_only)).await
    }
    fn capture(&self, mods: &[ModArg]) -> Result<FeatureCapture, CommandError> {
        let c = self
            .state
            .capture_feature(&FeatureCaptureArgs {
                feature: Feature::Ancillaries,
                mods: mods.to_vec(),
            })
            .map_err(CommandError::internal)?
            .ok_or_else(|| CommandError::internal("Warhammer 3 data folder is not configured"))?;
        if c.game != "wh3" {
            return Err(CommandError::internal("Ancillaries are available only for Warhammer 3"));
        }
        Ok(c)
    }
    async fn ensure_capture(&self, capture: FeatureCapture) -> Result<Stored<AncillariesHandle>, CommandError> {
        super::shared::ensure_captured(self.state, &self.state.feature.ancillaries, capture, |key, capture| {
            self.build(key, capture)
        })
        .await
    }
    pub(crate) async fn catalog(&self, mods: Vec<ModArg>, pending: Option<AncillariesPendingRows>) -> String {
        let captured = match self.capture(&mods) {
            Ok(c) => c,
            Err(e) => return super::env::failure_text(&e.message),
        };
        let result = async {
            let h = self.ensure_capture(captured.clone()).await?;
            let query = |handle: &AncillariesHandle| {
                self.env.ancillaries_catalog(AncillariesCatalogArgs {
                    signature: handle.signature.clone(),
                    icon_generation: handle.icon_generation,
                    pending_rows: pending.clone(),
                })
            };
            match query(&h.handle).await {
                Err(e) if e.code == "ANCILLARIES_MODEL_MISSING" || e.code == "ANCILLARIES_MODEL_STALE" => {
                    self.state.feature.ancillaries.drop_if(h.serial);
                    let next = self.ensure_capture(captured.clone()).await?;
                    query(&next.handle).await
                }
                other => other,
            }
        }
        .await;
        let text = match result {
            Ok(t) => t,
            Err(e) => return super::env::failure_text(&e.message),
        };
        // The same capture as the query: one call describes one game state.
        let tables = super::tables::ANCILLARIES_TABLE_NAMES;
        let schemas = match super::buildings::table_schemas(self.env, &captured, tables).await {
            Ok(schemas) => schemas,
            Err(e) => return super::env::failure_text(&e.message),
        };
        super::shared::catalog_text(self.state, &captured, &schemas, &text)
    }
    /// The detail with `abilityTooltips` added from the skills model, when its effects grant abilities. A failure there
    /// answers the detail without them.
    async fn with_ability_tooltips(&self, mods: &[ModArg], text: String) -> String {
        let Ok(mut answer) = Json::parse(&text) else { return text };
        let Json::Obj(response) = &mut answer else { return text };
        let Some(Json::Obj(detail)) = response.get("detail").cloned() else { return text };
        let Some(Json::Arr(effects)) = detail.get("effects") else { return text };
        let effect_keys: Vec<String> =
            effects.iter().filter_map(|effect| effect.get("effectKey")?.as_str().map(str::to_owned)).collect();
        match self.env.ability_tooltips(self.state, mods, &effect_keys).await {
            Ok(Some(tooltips)) => match Json::parse(&tooltips) {
                Ok(tooltips) if tooltips != Json::Null => {
                    let mut detail = detail;
                    detail.insert("abilityTooltips", tooltips);
                    response.insert("detail", Json::Obj(detail));
                    answer.to_json_string()
                }
                _ => text,
            },
            Ok(None) => text,
            Err(error) => {
                log::warn!("getAncillaryAbilityTooltips failed: {error}");
                text
            }
        }
    }

    pub(crate) async fn detail(&self, mods: Vec<ModArg>, key: &str, pending: Option<AncillariesPendingRows>) -> String {
        let captured = match self.capture(&mods) {
            Ok(c) => c,
            Err(e) => return super::env::failure_text(&e.message),
        };
        let stored = match self.ensure_capture(captured.clone()).await {
            Ok(h) => h,
            Err(e) => return super::env::failure_text(&e.message),
        };
        let call = |signature: &str, generation: u32| {
            self.env.ancillaries_detail(AncillariesDetailArgs {
                signature: signature.to_owned(),
                icon_generation: generation,
                key: key.to_owned(),
                pending_rows: pending.clone(),
            })
        };
        let result = call(&stored.handle.signature, stored.handle.icon_generation).await;
        let result = match result {
            Err(e) if e.code == "ANCILLARIES_MODEL_MISSING" || e.code == "ANCILLARIES_MODEL_STALE" => {
                self.state.feature.ancillaries.drop_if(stored.serial);
                match self.ensure_capture(captured).await {
                    Ok(next) => call(&next.handle.signature, next.handle.icon_generation).await,
                    Err(e) => Err(e),
                }
            }
            other => other,
        };
        match result {
            Ok(text) => {
                let text = super::env::with_fields(r#"{"success":true"#, &without_null_detail(text));
                self.with_ability_tooltips(&mods, text).await
            }
            Err(e) => super::env::failure_text(&e.message),
        }
    }
}

/// An unknown key answers `detail: null` in the engine; the answer of the Electron handler had no `detail` then.
fn without_null_detail(text: String) -> String {
    match text.strip_prefix(r#"{"detail":null"#) {
        Some(rest) => match rest.strip_prefix(',') {
            Some(more) => format!("{{{more}"),
            None => "{}".to_owned(),
        },
        None => text,
    }
}
