//! The feature layer of the app (T3a): what the Skills, Technology, Unit Viewer, Ancillaries and Buildings builds, the
//! map, global search, DB Clone, flows and the pack viewer take from the app state and from the vanilla caches.
//!
//! - [`capture`]: one synchronous read of the state (`captureFeatureInputs`, `captureVanillaPackIndexRequest`).
//! - [`inputs`]: `prepareFeatureInputs`: the cache paths, ONE index resolve and the table packs, from a capture.
//! - [`confirm`]: index confirmations, stamps and the cache generation that replaced `vanillaCacheGeneration`.
//! - [`tables`]: the table lists and the prefixes the vanilla packs are chosen by.
//!
//! The TypeScript that still needs these (Skills and Technology until T8, global search, DB Clone, flows, compat, the
//! viewer, the optimizer) keeps its function names as thin adapters over the commands and napi calls in [`commands`].
pub mod assets;
pub(crate) mod capture;
pub(crate) mod commands;
pub(crate) mod confirm;
pub(crate) mod icons;
pub(crate) mod inputs;
pub(crate) mod tables;

#[cfg(test)]
mod asset_tests;
#[cfg(test)]
mod feature_tests;

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

use super::AppApi;
use crate::backend::CancelToken;
use crate::error::CommandError;
pub use capture::{Feature, FeatureCapture, FeatureCaptureArgs, IndexRequest, ModArg};
use capture::RequestGeneration;
use confirm::Confirmed;
pub use confirm::IndexResolution;
use inputs::RealOps;
pub use inputs::{PreparedFeature, PreparedInputs};

/// Size and modification time of a file, as `fs.statSync` reports them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Stamp {
    pub size: u64,
    pub mtime_ms: f64,
}

/// The state of the feature layer, owned by `AppState`.
#[derive(Default)]
pub(crate) struct FeatureHost {
    /// Replaces `vanillaCacheGeneration`: one counter for the DB, loc and pack-files caches, moved by every game switch.
    generation: AtomicU64,
    requests: Mutex<RequestGeneration>,
    /// The index file each game's last resolve confirmed.
    confirmed: Mutex<HashMap<String, Confirmed>>,
    /// The cache ensures that a game switch cancels.
    inflight: Mutex<HashMap<u64, CancelToken>>,
    next_inflight: AtomicU64,
    /// The icons the `whmm://icon` host serves, and their generation (T3b).
    pub(crate) icons: icons::IconRegistry,
}

/// Removes a registered in-flight ensure when the work ends, however it ends.
pub(crate) struct InflightGuard<'a> {
    host: &'a FeatureHost,
    id: u64,
}

impl Drop for InflightGuard<'_> {
    fn drop(&mut self) {
        self.host.inflight.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).remove(&self.id);
    }
}

impl FeatureHost {
    pub(crate) fn requests(&self) -> MutexGuard<'_, RequestGeneration> {
        self.requests.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(crate) fn cache_generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }

    /// `vanillaCacheGeneration.invalidate()`: work that started before is stale.
    pub(crate) fn invalidate_cache_generation(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
    }

    /// The Rust half of `closeHandles`: a game switch moves the generation and cancels the ensures in flight (Rust sees a
    /// generation only on a newer call or a cancel).
    pub(crate) fn close_handles(&self) {
        self.invalidate_cache_generation();
        let tokens: Vec<CancelToken> =
            self.inflight.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).values().cloned().collect();
        for token in tokens {
            token.cancel();
        }
    }

    pub(crate) fn register_inflight(&self, token: CancelToken) -> InflightGuard<'_> {
        let id = self.next_inflight.fetch_add(1, Ordering::SeqCst);
        self.inflight.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).insert(id, token);
        InflightGuard { host: self, id }
    }

    pub(crate) fn record_confirmed(&self, game: &str, record: Confirmed) {
        self.confirmed.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).insert(game.to_owned(), record);
    }

    pub(crate) fn confirmed_of(&self, game: &str) -> Option<Confirmed> {
        self.confirmed.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).get(game).cloned()
    }

    pub(crate) fn forget_confirmed(&self, game: &str) {
        self.confirmed.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).remove(game);
    }
}

fn invalid(message: impl Into<String>) -> CommandError {
    CommandError::invalid_args(message)
}

impl AppApi<'_> {
    fn real_ops(&self, token: Option<CancelToken>) -> RealOps {
        RealOps { backend: self.backend.clone(), token }
    }

    /// `captureFeatureInputs` (synchronous napi `appCaptureFeature`): `{ feature, mods }` in, the capture JSON out, or
    /// `null` when the current game has no data folder.
    pub fn capture_feature_json(&self, args_json: &str) -> Result<String, CommandError> {
        let args: FeatureCaptureArgs = serde_json::from_str(args_json).map_err(|e| invalid(format!("invalid feature capture arguments: {e}")))?;
        let capture = self.state().capture_feature(&args).map_err(CommandError::internal)?;
        serde_json::to_string(&capture).map_err(|e| CommandError::internal(e.to_string()))
    }

    /// `captureMainVanillaPackIndexRequest` (synchronous napi `appCaptureIndexRequest`).
    pub fn capture_index_request_json(&self) -> Result<String, CommandError> {
        let request = self.state().capture_index_request().map_err(CommandError::internal)?;
        serde_json::to_string(&request).map_err(|e| CommandError::internal(e.to_string()))
    }

    /// `getConfirmedMainVanillaPackIndexNumber` (synchronous napi `appConfirmedIndexNumber`): the request JSON, or none to
    /// capture the current one first.
    pub fn confirmed_index_number(&self, request_json: Option<&str>) -> Result<Option<u64>, CommandError> {
        match request_json {
            Some(text) => {
                let request: IndexRequest = serde_json::from_str(text).map_err(|e| invalid(format!("invalid index request: {e}")))?;
                Ok(self.state().confirmed_index_number(&request))
            }
            None => Ok(self.state().confirmed_index_number_now()),
        }
    }

    /// `vanillaCacheGeneration.capture()` (synchronous napi `appCacheGeneration`).
    pub fn cache_generation(&self) -> u64 {
        self.state().feature.cache_generation()
    }

    /// `vanillaCacheGeneration.invalidate()` (synchronous napi `appInvalidateCacheGeneration`).
    pub fn invalidate_cache_generation(&self) {
        self.state().feature.invalidate_cache_generation();
    }

    /// `resolveMainVanillaPackIndex`.
    pub async fn resolve_vanilla_index(&self, request: &IndexRequest, retry_failed_save: bool) -> IndexResolution {
        self.state().resolve_index(&self.real_ops(None), request, retry_failed_save).await
    }

    /// `prepareFeatureInputs`.
    pub async fn prepare_feature(&self, capture: &FeatureCapture, cache_only: bool) -> Result<PreparedFeature, CommandError> {
        self.state().prepare_feature(&self.real_ops(None), capture, cache_only).await
    }
}
