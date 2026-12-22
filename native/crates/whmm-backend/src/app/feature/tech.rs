//! The Technology handle and the technology members (T8b), for both shells. The model engine is `crate::tech`; the saves
//! are `app/tech_save.rs`.
use std::future::Future;

use serde::Deserialize;
use serde_json::{json, Value};
use whmm_features::icons::IconLoad;

use super::capture::{Feature, FeatureCapture, FeatureCaptureArgs, ModArg};
use super::env::{monotonic_ms, AppEnv};
use super::handles::{DegradedState, FeatureHandle, Stored};
use crate::app::state::AppState;
use crate::error::CommandError;

#[derive(Debug, Clone)]
pub(crate) struct TechHandle {
    pub key: String,
    pub signature: String,
    pub icon_generation: u32,
    pub degraded: DegradedState,
}

impl FeatureHandle for TechHandle {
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
    signature: String,
    #[serde(default)]
    icon_load_plan: Vec<IconLoad>,
    degraded: bool,
}

fn model_gone(error: &CommandError) -> bool {
    error.code == "TECH_MODEL_MISSING" || error.code == "TECH_MODEL_STALE"
}

pub(crate) struct Tech<'a> {
    pub state: &'a AppState,
    pub env: &'a dyn AppEnv,
}

impl Tech<'_> {
    /// The handle for the current game, language, English option, folder and `mods`; `None` without a data folder.
    async fn ensure(&self, mods: &[ModArg]) -> Result<Option<Stored<TechHandle>>, CommandError> {
        let Some(capture) = self
            .state
            .capture_feature(&FeatureCaptureArgs { feature: Feature::Tech, mods: mods.to_vec() })
            .map_err(CommandError::internal)?
        else {
            return Ok(None);
        };
        let key = json!([super::unit_viewer::handle_key(&capture), capture.is_using_english_localizations]).to_string();
        super::shared::ensure_keyed(self.state, &self.state.feature.tech, key, capture, |key, capture| {
            self.build(key, capture)
        })
        .await
        .map(Some)
    }

    async fn build(&self, key: String, capture: FeatureCapture) -> Result<TechHandle, CommandError> {
        let prepared = self.state.prepare_feature(self.env.ops(), &capture, false).await?;
        let mods: Vec<Value> = capture
            .sorted_mods
            .iter()
            .rev()
            .map(|m| json!({"path": m.path, "loadOrder": m.load_order, "lastChangedLocal": m.last_changed_local}))
            .collect();
        let mut args = serde_json::to_value(&prepared.inputs).unwrap_or(Value::Null);
        let object = args.as_object_mut().ok_or_else(|| CommandError::internal("Invalid prepared Technology inputs"))?;
        object.insert("mods".into(), Value::Array(mods));
        object.insert("useEnglishLocalizations".into(), json!(capture.is_using_english_localizations));
        let text = self.env.call("tech_build", args).await?;
        let answer: BuildAnswer = serde_json::from_str(&text)
            .map_err(|error| CommandError::internal(format!("tech_build answered something unexpected: {error}")))?;
        let icon_generation =
            match super::icon_reads::read_icon_loads(self.state, answer.icon_load_plan, &capture.game).await {
                Ok(generation) => generation.unwrap_or(0),
                Err(error) => {
                    log::warn!("Could not load technology build icons: {error}");
                    0
                }
            };
        Ok(TechHandle {
            key,
            signature: answer.signature,
            icon_generation,
            degraded: DegradedState::of(answer.degraded, prepared.confirmation, monotonic_ms()),
        })
    }

    /// Runs `call` against the current model; a model the backend lost is rebuilt once and the call repeated. `None`:
    /// there is no data folder.
    async fn run<T, Fut>(
        &self,
        mods: &[ModArg],
        call: impl Fn(Stored<TechHandle>) -> Fut,
    ) -> Result<Option<T>, CommandError>
    where
        Fut: Future<Output = Result<T, CommandError>>,
    {
        let Some(handle) = self.ensure(mods).await? else { return Ok(None) };
        let serial = handle.serial;
        match call(handle).await {
            Err(error) if model_gone(&error) => {
                self.state.feature.tech.drop_if(serial);
                match self.ensure(mods).await? {
                    Some(rebuilt) => call(rebuilt).await.map(Some),
                    None => Ok(None),
                }
            }
            other => other.map(Some),
        }
    }

    /// The three reads answer the backend's JSON text, which the renderer parses.
    pub(crate) async fn node_sets(&self, mods: &[ModArg]) -> Result<String, CommandError> {
        let text = self
            .run(mods, |handle| {
                self.env.call("tech_node_sets", json!({"signature": handle.handle.signature}))
            })
            .await?;
        Ok(text.unwrap_or_else(|| "[]".to_owned()))
    }

    pub(crate) async fn tree(&self, mods: &[ModArg], set_key: &str) -> Result<Option<String>, CommandError> {
        self.run(mods, |handle| {
            let args = json!({
                "signature": handle.handle.signature, "setKey": set_key,
                "iconGeneration": handle.handle.icon_generation,
            });
            self.env.call("tech_tree", args)
        })
        .await
    }

    /// Identifies the model the tree and catalog requests are answered from.
    pub(crate) async fn model_key(&self, mods: &[ModArg]) -> Result<Option<String>, CommandError> {
        self.run(mods, |stored| async move {
            Ok(format!("{}:{}", stored.handle.signature, stored.handle.icon_generation))
        })
        .await
    }

    pub(crate) async fn catalog(&self, mods: &[ModArg]) -> Result<Option<String>, CommandError> {
        self.run(mods, |handle| {
            let args =
                json!({"signature": handle.handle.signature, "iconGeneration": handle.handle.icon_generation});
            self.env.call("tech_catalog", args)
        })
        .await
    }

    /// Runs a save against one model: the build turn is held, so no build replaces it meanwhile. A handle that changed
    /// before the turn, or a model the backend lost (rejected before anything is written), takes the one retry.
    pub(crate) async fn save<T, Fut>(
        &self,
        mods: &[ModArg],
        save: impl Fn(String) -> Fut,
    ) -> Result<Option<T>, CommandError>
    where
        Fut: Future<Output = Result<T, CommandError>>,
    {
        let host = &self.state.feature.tech;
        let save = &save;
        self.run(mods, |stored| async move {
            let _turn = host.hold_turn().await;
            if host.current().is_none_or(|current| current.serial != stored.serial) {
                return Err(CommandError::new("TECH_MODEL_STALE", "Technology model changed before save read"));
            }
            save(stored.handle.signature).await
        })
        .await
    }

    /// After a successful save.
    pub(crate) fn invalidate(&self) {
        self.state.feature.tech.drop_current();
    }
}
