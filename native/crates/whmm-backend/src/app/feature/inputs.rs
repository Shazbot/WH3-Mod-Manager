//! `prepareFeatureInputs` (`src/backend/featureInputs.ts`): the inputs of a feature build from a capture. Same order, same
//! invariants: the DB cache path is left out when the captured game is no longer the current one (before or after the
//! cache was awaited); the loc cache is always asked for; `cache_only` does NO index work (no stat, no resolve) and passes
//! `vanillaPackIndex: null`; otherwise the index is resolved ONCE and the vanilla table packs, the index argument and the
//! confirmation number all come from that one resolve.
//!
//! The cache and index work itself sits behind [`Ops`], so the orchestration is tested without building real caches.
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::AppApi;
use super::capture::FeatureCapture;
use super::confirm::{compute_vanilla_pack_paths, IndexResolution};
use super::tables;
use crate::app::folders::node_join;
use crate::app::games;
use crate::app::state::AppState;
use crate::backend::Backend;
use crate::error::CommandError;
use crate::vanilla_cache::{VanillaDbCacheEnsureArgs, VanillaDbCacheEnsureResult, VanillaDbCacheEnsureStatus};
use crate::vanilla_loc_store::{
    LocFileOrder, VanillaLocCacheEnsureArgs, VanillaLocCacheEnsureResult, VanillaLocCacheEnsureStatus,
};
use crate::vanilla_pack_cache::{
    PackIndexIdentityArgs, VanillaPackIndexArg, VanillaPackIndexEnsureArgs, VanillaPackIndexEnsureResult,
    VanillaPackIndexOpenArgs, VanillaPackIndexOpenResult, VanillaPackIndexSelectTablesArgs,
};

pub(crate) type Fut<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// The cache and index operations a prepare is made of.
pub(crate) trait Ops: Send + Sync {
    fn db_cache(&self, args: VanillaDbCacheEnsureArgs) -> Fut<'_, Result<VanillaDbCacheEnsureResult, CommandError>>;
    fn loc_cache(&self, args: VanillaLocCacheEnsureArgs) -> Fut<'_, Result<VanillaLocCacheEnsureResult, CommandError>>;
    fn index_ensure(&self, args: VanillaPackIndexEnsureArgs) -> Fut<'_, Result<VanillaPackIndexEnsureResult, CommandError>>;
    /// Whether the index file opened as `ready` for exactly this identity.
    fn index_open(&self, path: &str, identity: &PackIndexIdentityArgs) -> Fut<'_, Result<bool, CommandError>>;
    fn select_tables(&self, path: &str, prefixes: Vec<String>, pack_paths: Vec<String>) -> Fut<'_, Result<Vec<String>, CommandError>>;
    /// The `db\<table>\` prefixes of the capture's feature (`resolveTable` over the captured game's schema).
    fn table_prefixes(&self, capture: &FeatureCapture) -> Fut<'_, Vec<String>>;
}

/// What a feature build (`skills_build` and the others) takes, except the mods (the caller adds its own list).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PreparedInputs {
    pub game: String,
    pub language: String,
    pub schema_path: String,
    pub db_pack_path: String,
    /// The packs the SAME index says hold the tables; empty reads `db.pack` alone.
    pub vanilla_table_pack_paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub vanilla_db_cache_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub vanilla_loc_cache_path: Option<String>,
    pub vanilla_pack_index: Option<VanillaPackIndexArg>,
    pub vanilla_pack_paths: Vec<String>,
    pub cache_path: String,
    pub app_version: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PreparedFeature {
    pub inputs: PreparedInputs,
    /// The confirmation number behind the index path of this build, if it was confirmed.
    #[specta(type = Option<f64>)]
    pub confirmation: Option<u64>,
}

/// `path.dirname` of the first pack path, `""` without one (`ensureNativeVanillaLocCache`).
fn dirname_of_first(paths: &[String]) -> String {
    let Some(first) = paths.first() else { return String::new() };
    match first.rfind(['\\', '/']) {
        Some(0) => first[..1].to_owned(),
        Some(at) => first[..at].to_owned(),
        None => ".".to_owned(),
    }
}

fn confirmed_db(result: &VanillaDbCacheEnsureResult) -> Option<String> {
    let confirmed = matches!(result.status, VanillaDbCacheEnsureStatus::Opened | VanillaDbCacheEnsureStatus::Built);
    result.path.clone().filter(|_| confirmed)
}

fn confirmed_loc(result: &VanillaLocCacheEnsureResult) -> Option<String> {
    let confirmed = matches!(result.status, VanillaLocCacheEnsureStatus::Opened | VanillaLocCacheEnsureStatus::Built);
    result.path.clone().filter(|_| confirmed)
}

impl AppState {
    /// `ensureNativeVanillaDbCache` for explicit inputs: the confirmed cache path (`opened` or `built`; `None` for every
    /// other status) and the raw result. The path is `None` too when a game switch (a moved cache generation, or another
    /// current game) happened while it ran: the answer is then for the old game. The generation is the one at the start of
    /// the call, as in TypeScript.
    pub(crate) async fn ensure_db_cache(
        &self,
        ops: &dyn Ops,
        game: &str,
        data_folder: &str,
        schema_path: &str,
        user_data_path: &str,
    ) -> Result<(Option<String>, VanillaDbCacheEnsureResult), CommandError> {
        let Some(db_pack_name) = games::db_pack_name(game).filter(|_| !data_folder.is_empty()) else {
            return Ok((None, VanillaDbCacheEnsureResult::unavailable()));
        };
        let generation = self.feature.cache_generation();
        let result = ops
            .db_cache(VanillaDbCacheEnsureArgs {
                game: game.to_owned(),
                data_folder: data_folder.to_owned(),
                db_pack_name: db_pack_name.to_owned(),
                schema_path: schema_path.to_owned(),
                user_data_path: user_data_path.to_owned(),
                generation,
            })
            .await?;
        let current = self.feature.cache_generation() == generation && self.current_game() == game;
        Ok((confirmed_db(&result).filter(|_| current), result))
    }

    /// `ensureNativeVanillaLocCache`: `path` only for a confirmed file while the cache generation did not move.
    pub(crate) async fn ensure_loc_cache(
        &self,
        ops: &dyn Ops,
        game: &str,
        pack_paths: Vec<String>,
        order: LocFileOrder,
        user_data_path: &str,
    ) -> Result<VanillaLocCacheEnsureResult, CommandError> {
        let generation = self.feature.cache_generation();
        let mut result = ops
            .loc_cache(VanillaLocCacheEnsureArgs {
                game: game.to_owned(),
                data_folder: dirname_of_first(&pack_paths),
                pack_names: Vec::new(),
                language: None,
                use_english_localizations: None,
                pack_paths: Some(pack_paths),
                order,
                user_data_path: user_data_path.to_owned(),
                generation,
            })
            .await?;
        if self.feature.cache_generation() != generation || confirmed_loc(&result).is_none() {
            result.path = None;
        }
        Ok(result)
    }

    /// `getFeatureDbCachePath`: the DB cache path of the capture's game, only while the current game is still that game
    /// (the reader belongs to the current game; for another one Rust reads the packs instead, same results).
    async fn feature_db_cache_path(&self, ops: &dyn Ops, capture: &FeatureCapture) -> Result<Option<String>, CommandError> {
        if self.current_game() != capture.game {
            return Ok(None);
        }
        let (path, _) =
            self.ensure_db_cache(ops, &capture.game, &capture.data_folder, &capture.schema_path, &capture.user_data_path).await?;
        Ok(path.filter(|_| self.current_game() == capture.game))
    }

    /// `getFeatureLocCachePath`: the vanilla loc cache the feature texts come from, made current here and passed by path.
    /// A throw (`LOC_SOURCE_INVALID`, `COLLATION_UNSUPPORTED`) is logged and the caller uses the live path.
    async fn feature_loc_cache_path(&self, ops: &dyn Ops, capture: &FeatureCapture) -> Option<String> {
        let pack_paths: Vec<String> = crate::vanilla_loc_store::localisation_pack_names(
            &capture.request.pack_names,
            capture.current_language.as_deref(),
            capture.is_using_english_localizations,
        )
        .iter()
        .map(|name| node_join(&[&capture.data_folder, name]))
        .collect();
        match self.ensure_loc_cache(ops, &capture.game, pack_paths, LocFileOrder::Gui, &capture.user_data_path).await {
            Ok(result) => result.path,
            Err(error) => {
                if error.code != "CANCELLED" {
                    log::info!("vanilla loc cache: exact source unavailable {}", error.message);
                }
                None
            }
        }
    }

    /// `prepareFeatureInputs`.
    pub(crate) async fn prepare_feature(
        &self,
        ops: &dyn Ops,
        capture: &FeatureCapture,
        cache_only: bool,
    ) -> Result<PreparedFeature, CommandError> {
        let db_pack = games::db_pack_name(&capture.game).unwrap_or("db.pack");
        let db_pack_path = node_join(&[&capture.data_folder, db_pack]);
        let vanilla_db_cache_path = if cache_only { None } else { self.feature_db_cache_path(ops, capture).await? };
        let vanilla_loc_cache_path = self.feature_loc_cache_path(ops, capture).await;
        let resolved: Option<IndexResolution> =
            if cache_only { None } else { Some(self.resolve_index(ops, &capture.request, true).await) };
        let vanilla_pack_paths = if cache_only { Vec::new() } else { compute_vanilla_pack_paths(&capture.data_folder, &capture.request.pack_names) };
        let vanilla_table_pack_paths = match &resolved {
            None => Vec::new(),
            Some(resolution) => match resolution.arg.as_ref().and_then(|arg| arg.path.as_deref()) {
                None => vanilla_pack_paths.clone(),
                Some(path) => {
                    let prefixes = ops.table_prefixes(capture).await;
                    ops.select_tables(path, prefixes, vanilla_pack_paths.clone()).await.unwrap_or_else(|_| vanilla_pack_paths.clone())
                }
            },
        };
        Ok(PreparedFeature {
            inputs: PreparedInputs {
                game: capture.game.clone(),
                language: capture.language.clone(),
                schema_path: capture.schema_path.clone(),
                db_pack_path,
                vanilla_table_pack_paths,
                vanilla_db_cache_path,
                vanilla_loc_cache_path,
                vanilla_pack_index: resolved.as_ref().and_then(|resolution| resolution.arg.clone()),
                vanilla_pack_paths,
                cache_path: capture.core_cache_path.clone(),
                app_version: capture.app_version.clone(),
            },
            confirmation: resolved.and_then(|resolution| resolution.confirmation),
        })
    }
}

impl AppApi<'_> {
    /// Gets the English vanilla localisation cache used by DB Clone from the same captured pack catalogue as its
    /// schema and index request. This mirrors `getVanillaLocCache([dataFolder/local_en.pack])` while using the app's
    /// cache generation and confirmation rules.
    pub(crate) async fn db_clone_english_loc_cache_path(
        &self,
        capture: &FeatureCapture,
    ) -> Option<String> {
        if self.state().current_game() != capture.game {
            return None;
        }
        let pack_paths = vec![node_join(&[&capture.data_folder, "local_en.pack"])];
        let result = self
            .state()
            .ensure_loc_cache(
                &RealOps {
                    backend: self.backend.clone(),
                    token: None,
                },
                &capture.game,
                pack_paths,
                LocFileOrder::Gui,
                &capture.user_data_path,
            )
            .await
            .ok()?;
        confirmed_loc(&result).filter(|_| self.state().current_game() == capture.game)
    }
}

/// The real operations: the Rust commands themselves, run in the backend's pool under a context that a game switch cancels.
pub(crate) struct RealOps {
    pub(crate) backend: Backend,
    /// The token of the command that runs the work (its request id cancels it), if any.
    pub(crate) token: Option<crate::backend::CancelToken>,
}

impl RealOps {
    fn state(&self) -> &Arc<AppState> {
        &self.backend.shared.app
    }

    /// A context whose token is registered, so `close_handles` cancels the work (a game switch).
    fn cancellable(&self) -> (crate::backend::CommandContext, super::InflightGuard<'_>) {
        let token = self.token.clone().unwrap_or_else(crate::backend::CancelToken::new);
        let guard = self.state().feature.register_inflight(token.clone());
        (self.backend.standalone_context().with_cancel_token(token), guard)
    }
}

impl Ops for RealOps {
    fn db_cache(&self, args: VanillaDbCacheEnsureArgs) -> Fut<'_, Result<VanillaDbCacheEnsureResult, CommandError>> {
        Box::pin(async move {
            let (ctx, _guard) = self.cancellable();
            crate::vanilla_cache::vanilla_db_cache_ensure(ctx, args).await
        })
    }

    fn loc_cache(&self, args: VanillaLocCacheEnsureArgs) -> Fut<'_, Result<VanillaLocCacheEnsureResult, CommandError>> {
        Box::pin(async move {
            let (ctx, _guard) = self.cancellable();
            crate::vanilla_loc_store::vanilla_loc_cache_ensure(ctx, args).await
        })
    }

    fn index_ensure(&self, args: VanillaPackIndexEnsureArgs) -> Fut<'_, Result<VanillaPackIndexEnsureResult, CommandError>> {
        Box::pin(async move { crate::vanilla_pack_cache::vanilla_pack_index_ensure(self.backend.standalone_context(), args).await })
    }

    fn index_open(&self, path: &str, identity: &PackIndexIdentityArgs) -> Fut<'_, Result<bool, CommandError>> {
        let args = VanillaPackIndexOpenArgs { path: path.to_owned(), identity: Some(identity.clone()) };
        Box::pin(async move {
            let opened = crate::vanilla_pack_cache::vanilla_pack_index_open(self.backend.standalone_context(), args).await?;
            Ok(matches!(opened, VanillaPackIndexOpenResult::Ready(_)))
        })
    }

    fn select_tables(&self, path: &str, prefixes: Vec<String>, pack_paths: Vec<String>) -> Fut<'_, Result<Vec<String>, CommandError>> {
        let args = VanillaPackIndexSelectTablesArgs { path: path.to_owned(), prefixes, pack_paths };
        Box::pin(async move {
            let selected =
                crate::vanilla_pack_cache::vanilla_pack_index_select_packs_holding_tables(self.backend.standalone_context(), args).await?;
            Ok(selected.pack_paths)
        })
    }

    fn table_prefixes(&self, capture: &FeatureCapture) -> Fut<'_, Vec<String>> {
        let feature = capture.feature;
        let schema_path = capture.schema_path.clone();
        Box::pin(async move {
            let tables = feature.tables();
            if !feature.resolves_references() {
                return tables::path_prefixes(tables, None);
            }
            let computed = self
                .backend
                .spawn_cpu(move || {
                    let schema = crate::packs::view_schema(&schema_path)?;
                    Ok::<_, CommandError>(tables::path_prefixes(tables, Some(schema.refs().that_reference())))
                })
                .await;
            match computed {
                Ok(Ok(prefixes)) => prefixes,
                // The schema cannot be read: the bare tables, as TypeScript did before the schema was loaded.
                Ok(Err(error)) | Err(error) => {
                    log::warn!("feature table prefixes: the schema could not be read ({}); using the bare tables", error.message);
                    tables::path_prefixes(tables, None)
                }
            }
        })
    }
}
