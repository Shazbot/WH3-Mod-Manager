//! Index confirmation (`src/vanillaPackIndex/main.ts`: `resolveMainVanillaPackIndex`,
//! `getConfirmedMainVanillaPackIndexNumber`): resolving a captured request to the vanilla pack index argument a build
//! passes, and the synchronous "is this file still the one that was confirmed" check degraded models ask.
//!
//! A resolve ensures the index (Rust builds and publishes it), opens it, and records the file's stamp from before the open
//! as the confirmation of this game. The record is trusted only while the capture belongs to the same request generation,
//! the manifest and pack count are those of the identity, the file is at the expected path and has the recorded stamp.
use std::path::Path;

use serde::Serialize;

use super::capture::IndexRequest;
use super::inputs::Ops;
use super::Stamp;
use crate::app::folders::{node_join, node_resolve};
use crate::app::state::AppState;
use crate::vanilla_pack_cache::{PackIndexIdentityArgs, VanillaPackIndexArg, VanillaPackIndexEnsureArgs};

/// What a resolve answers: the `vanillaPackIndex` argument of a build (`null` when no index can exist; identity and no
/// path when it could not be confirmed) and the confirmation number behind its path.
#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct IndexResolution {
    pub arg: Option<VanillaPackIndexArg>,
    #[specta(type = Option<f64>)]
    pub confirmation: Option<u64>,
}

impl IndexResolution {
    pub(crate) fn none() -> Self {
        Self { arg: None, confirmation: None }
    }

    fn unconfirmed(identity: Option<PackIndexIdentityArgs>) -> Self {
        Self { arg: identity.map(|identity| VanillaPackIndexArg { identity, path: None }), confirmation: None }
    }
}

/// The record a resolve leaves for `confirmed_number`.
#[derive(Clone)]
pub(crate) struct Confirmed {
    identity: PackIndexIdentityArgs,
    generation: u64,
    path: String,
    stamp: Stamp,
    confirmation: u64,
}

/// `computeVanillaPackPaths`: the paths of `pack_names` in `data_folder` that exist, in the order given.
pub(crate) fn compute_vanilla_pack_paths(data_folder: &str, pack_names: &[String]) -> Vec<String> {
    pack_names.iter().map(|name| node_join(&[data_folder, name])).filter(|path| Path::new(path).exists()).collect()
}

/// `stampOf`: size and `mtimeMs` of the file, `None` when it is not there.
pub(crate) fn stamp_of(path: &str) -> Option<Stamp> {
    let metadata = std::fs::metadata(path).ok()?;
    Some(Stamp { size: metadata.len(), mtime_ms: whmm_core::js::node_mtime_ms(metadata.modified().ok()?)? })
}

/// `request.identity()`: one manifest stat stands in for all the packs. `None`: no data folder, no packs or no manifest.
pub(crate) fn request_identity(request: &IndexRequest) -> Option<PackIndexIdentityArgs> {
    let data_folder = request.data_folder.as_deref()?;
    let pack_count = compute_vanilla_pack_paths(data_folder, &request.pack_names).len();
    if pack_count == 0 {
        return None;
    }
    let manifest = stamp_of(&node_join(&[data_folder, "manifest.txt"]))?;
    Some(PackIndexIdentityArgs {
        game: request.game.clone(),
        data_folder: data_folder.to_owned(),
        manifest_size: manifest.size as f64,
        manifest_mtime_ms: manifest.mtime_ms,
        pack_count: pack_count as f64,
    })
}

impl AppState {
    /// `resolveMainVanillaPackIndex`. Never fails: any error leaves the captured identity without a path, so the caller uses
    /// the DB pack.
    pub(crate) async fn resolve_index(&self, ops: &dyn Ops, request: &IndexRequest, retry_failed_save: bool) -> IndexResolution {
        let Some(data_folder) = request.data_folder.clone() else { return IndexResolution::none() };
        match self.try_resolve_index(ops, request, data_folder, retry_failed_save).await {
            Ok(resolution) => resolution,
            Err(error) => {
                log::warn!("vanilla pack index: native ensure failed; callers use the db pack: {error}");
                IndexResolution::unconfirmed(request_identity(request))
            }
        }
    }

    async fn try_resolve_index(
        &self,
        ops: &dyn Ops,
        request: &IndexRequest,
        data_folder: String,
        retry_failed_save: bool,
    ) -> Result<IndexResolution, String> {
        let ensured = ops
            .index_ensure(VanillaPackIndexEnsureArgs {
                game: request.game.clone(),
                data_folder,
                pack_names: request.pack_names.clone(),
                user_data_path: request.user_data_path.clone(),
                generation: request.generation,
                retry_failed_save,
            })
            .await
            .map_err(|error| error.message)?;
        let (Some(identity), Some(path), Some(confirmation)) = (ensured.identity.clone(), ensured.path.clone(), ensured.confirmation) else {
            return Ok(IndexResolution::unconfirmed(ensured.identity));
        };
        let before = stamp_of(&path);
        let ready = ops.index_open(&path, &identity).await.map_err(|error| error.message)?;
        let after = stamp_of(&path);
        let stamp = match (ready, before, after) {
            (true, Some(before), Some(after)) if before == after => after,
            _ => return Ok(IndexResolution::unconfirmed(Some(identity))),
        };
        self.feature.record_confirmed(
            &request.game,
            Confirmed { identity: identity.clone(), generation: request.generation, path: path.clone(), stamp, confirmation },
        );
        Ok(IndexResolution { arg: Some(VanillaPackIndexArg { identity, path: Some(path) }), confirmation: Some(confirmation) })
    }

    /// `getConfirmedMainVanillaPackIndexNumber`: synchronous, stats only. Never ensures, builds or opens anything.
    pub(crate) fn confirmed_index_number(&self, request: &IndexRequest) -> Option<u64> {
        let record = self.feature.confirmed_of(&request.game)?;
        if record.generation != request.generation {
            return None;
        }
        let data_folder = request.data_folder.as_deref()?;
        if record.identity.game != request.game || record.identity.data_folder != data_folder {
            return None;
        }
        let manifest = stamp_of(&node_join(&[data_folder, "manifest.txt"]))?;
        if record.identity.manifest_size != manifest.size as f64 || record.identity.manifest_mtime_ms != manifest.mtime_ms {
            return None;
        }
        if record.identity.pack_count != compute_vanilla_pack_paths(data_folder, &request.pack_names).len() as f64 {
            return None;
        }
        let expected = node_join(&[&request.user_data_path, &format!("vanilla-pack-index-{}.bin", request.game)]);
        if node_resolve(&expected).to_lowercase() != node_resolve(&record.path).to_lowercase() {
            return None;
        }
        if stamp_of(&record.path) != Some(record.stamp) {
            self.feature.forget_confirmed(&request.game);
            return None;
        }
        Some(record.confirmation)
    }

    /// `getConfirmedMainVanillaPackIndexNumber()` without a request: captures the current one first.
    pub(crate) fn confirmed_index_number_now(&self) -> Option<u64> {
        let request = self.capture_index_request().ok()?;
        self.confirmed_index_number(&request)
    }
}
