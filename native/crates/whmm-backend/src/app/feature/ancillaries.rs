//! App-owned Ancillaries handle orchestration (T3d). The table/model engine remains in `ancillaries.rs`.
use super::capture::{Feature, FeatureCapture, FeatureCaptureArgs, ModArg};
use super::env::{monotonic_ms, AppEnv};
use super::handles::{DegradedState, FeatureHandle, Stored};
use super::inputs::PreparedInputs;
use crate::app::state::AppState;
use crate::error::CommandError;
use serde::Deserialize;
use serde_json::{json, Value};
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
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BuildAnswer {
    ready: bool,
    signature: String,
    icon_generation: u32,
    degraded: bool,
}
/// The pending rows as JSON text in the renderer's table order (a `Value` would sort the tables).
fn raw_pending(pending: &Option<AncillariesPendingRows>) -> Result<Vec<(&'static str, String)>, CommandError> {
    Ok(match pending {
        Some(rows) => vec![(
            "pendingRows",
            serde_json::to_string(rows).map_err(|e| CommandError::invalid_args(e.to_string()))?,
        )],
        None => Vec::new(),
    })
}
pub(crate) struct Ancillaries<'a> {
    pub state: &'a AppState,
    pub env: &'a dyn AppEnv,
}
impl Ancillaries<'_> {
    async fn build(&self, key: String, c: FeatureCapture) -> Result<AncillariesHandle, CommandError> {
        let quick = self.state.prepare_feature(self.env.ops(), &c, true).await?;
        let mut answer = self.run_build(&quick.inputs, &c, true).await?;
        let mut confirmation = None;
        if !answer.ready {
            let full = self.state.prepare_feature(self.env.ops(), &c, false).await?;
            confirmation = full.confirmation;
            answer = self.run_build(&full.inputs, &c, false).await?;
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
        inputs: &PreparedInputs,
        c: &FeatureCapture,
        cache_only: bool,
    ) -> Result<BuildAnswer, CommandError> {
        let mut a = serde_json::to_value(inputs).unwrap_or(Value::Null);
        let mods = c
            .sorted_mods
            .iter()
            .rev()
            .map(|m| json!({"path":m.path,"loadOrder":m.load_order,"lastChangedLocal":m.last_changed_local}))
            .collect::<Vec<_>>();
        let u = self.state.facts().map(|f| f.user_data_dir).unwrap_or_default();
        let obj = a
            .as_object_mut()
            .ok_or_else(|| CommandError::internal("Invalid prepared Ancillaries inputs"))?;
        obj.insert("mods".into(), Value::Array(mods));
        obj.insert(
            "modelCachePath".into(),
            json!(crate::app::folders::node_join(&[
                &u,
                "ancillaries",
                &format!("model-cache-{}.bin", c.game)
            ])),
        );
        if cache_only {
            obj.insert("cacheOnly".into(), json!(true));
        }
        let text = self.env.call("ancillaries_build", a).await?;
        serde_json::from_str(&text)
            .map_err(|e| CommandError::internal(format!("ancillaries_build answered something unexpected: {e}")))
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
        let raw = match raw_pending(&pending) {
            Ok(r) => r,
            Err(e) => return super::env::failure_text(&e.message),
        };
        let result = async {
            let h = self.ensure_capture(captured.clone()).await?;
            let args = json!({"signature":h.handle.signature,"iconGeneration":h.handle.icon_generation});
            match self.env.call_raw("ancillaries_catalog", args, raw.clone()).await {
                Err(e) if e.code == "ANCILLARIES_MODEL_MISSING" || e.code == "ANCILLARIES_MODEL_STALE" => {
                    self.state.feature.ancillaries.drop_if(h.serial);
                    let next = self.ensure_capture(captured.clone()).await?;
                    self.env
                        .call_raw(
                            "ancillaries_catalog",
                            json!({"signature":next.handle.signature,"iconGeneration":next.handle.icon_generation}),
                            raw.clone(),
                        )
                        .await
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
        let buildings = super::buildings::Buildings { state: self.state, env: self.env };
        let schemas = match buildings.table_schemas(&captured, super::tables::ANCILLARIES_TABLE_NAMES).await {
            Ok(schemas) => schemas,
            Err(e) => return super::env::failure_text(&e.message),
        };
        super::shared::catalog_text(self.state, &captured, schemas.as_str().unwrap_or("{}"), &text)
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
        let skills = super::skills::Skills { state: self.state, env: self.env };
        match skills.ancillary_tooltips(mods, &effect_keys).await {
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
        let raw = match raw_pending(&pending) {
            Ok(r) => r,
            Err(e) => return super::env::failure_text(&e.message),
        };
        let call = |signature: &str, generation: u32| {
            self.env.call_raw(
                "ancillaries_detail",
                json!({"signature":signature,"iconGeneration":generation,"key":key}),
                raw.clone(),
            )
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
