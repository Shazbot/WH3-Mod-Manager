//! The Technology handle and the technology members (T8b), for both shells. The model engine is `crate::tech`; the saves
//! are `app/tech_save.rs`.
use std::future::Future;

use serde_json::json;

use super::capture::{Feature, FeatureCapture, FeatureCaptureArgs, ModArg};
use super::env::{monotonic_ms, AppEnv, RealEnv};
use super::handles::{DegradedState, FeatureHandle, Stored};
use super::inputs::{Fut, PreparedInputs};
use crate::app::state::AppState;
use crate::error::CommandError;
use crate::registry::json_text;
use crate::tech::{self as model, TechBuildArgs, TechBuildResult, TechCatalogArgs, TechModArg, TechSignatureArgs, TechTreeArgs};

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

/// The model commands the Technology members use. A `String` answer is the JSON the renderer parses, serialised here once.
pub(crate) trait TechCommands: AppEnv {
    fn tech_build(&self, args: TechBuildArgs) -> Fut<'_, Result<TechBuildResult, CommandError>>;
    fn tech_node_sets(&self, args: TechSignatureArgs) -> Fut<'_, Result<String, CommandError>>;
    fn tech_tree(&self, args: TechTreeArgs) -> Fut<'_, Result<String, CommandError>>;
    fn tech_catalog(&self, args: TechCatalogArgs) -> Fut<'_, Result<String, CommandError>>;
}

impl TechCommands for RealEnv {
    fn tech_build(&self, args: TechBuildArgs) -> Fut<'_, Result<TechBuildResult, CommandError>> {
        Box::pin(self.backend.run(None, |ctx| model::tech_build(ctx, args)))
    }

    fn tech_node_sets(&self, args: TechSignatureArgs) -> Fut<'_, Result<String, CommandError>> {
        Box::pin(self.backend.run(None, |ctx| async move { json_text(&model::tech_node_sets(ctx, args).await?) }))
    }

    fn tech_tree(&self, args: TechTreeArgs) -> Fut<'_, Result<String, CommandError>> {
        Box::pin(self.backend.run(None, |ctx| async move { json_text(&model::tech_tree(ctx, args).await?) }))
    }

    fn tech_catalog(&self, args: TechCatalogArgs) -> Fut<'_, Result<String, CommandError>> {
        Box::pin(self.backend.run(None, |ctx| async move { json_text(&model::tech_catalog(ctx, args).await?) }))
    }
}

/// The arguments of a build from the prepared inputs and the mods (the reverse of the sorted order).
fn build_args(inputs: PreparedInputs, sorted_mods: &[ModArg], use_english_localizations: bool) -> TechBuildArgs {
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
    TechBuildArgs {
        game,
        language,
        use_english_localizations,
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
            .map(|m| TechModArg { path: m.path.clone(), load_order: m.load_order, last_changed_local: m.last_changed_local })
            .collect(),
        cache_path,
        app_version,
    }
}

fn model_gone(error: &CommandError) -> bool {
    error.code == "TECH_MODEL_MISSING" || error.code == "TECH_MODEL_STALE"
}

pub(crate) struct Tech<'a> {
    pub state: &'a AppState,
    pub env: &'a dyn TechCommands,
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
        let confirmation = prepared.confirmation;
        let args = build_args(prepared.inputs, &capture.sorted_mods, capture.is_using_english_localizations);
        let answer = self.env.tech_build(args).await?;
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
            degraded: DegradedState::of(answer.degraded, confirmation, monotonic_ms()),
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
                self.env.tech_node_sets(TechSignatureArgs { signature: handle.handle.signature })
            })
            .await?;
        Ok(text.unwrap_or_else(|| "[]".to_owned()))
    }

    pub(crate) async fn tree(&self, mods: &[ModArg], set_key: &str) -> Result<Option<String>, CommandError> {
        self.run(mods, |handle| {
            self.env.tech_tree(TechTreeArgs {
                signature: handle.handle.signature,
                set_key: set_key.to_owned(),
                icon_generation: handle.handle.icon_generation,
            })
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
            self.env.tech_catalog(TechCatalogArgs {
                signature: handle.handle.signature,
                icon_generation: handle.handle.icon_generation,
            })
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
