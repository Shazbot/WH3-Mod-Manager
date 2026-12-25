//! Vanilla pack index (`WVPI`) and vanilla pack files cache (`WVFC`) readers (F2b): commands over the readers in
//! `whmm-core` (`vanilla_pack_index`, `vanilla_pack_files_cache`), held in the same open-reader registry as the F2a
//! caches (`vanilla_cache.rs`), so `vanilla_cache_close` releases them and a changed file is reopened.
//!
//! A miss is a result of the `*_open` commands (`{ status: "miss", reason }`), never an error; a read command on a
//! path that is not or no longer usable is `CACHE_MISS`, a pack record that does not decode is `CACHE_INVALID`.
//! Both readers keep the decompressed file in memory like the TypeScript stores do, so unlike the F2a readers they
//! hold no file handle and a publisher does not have to close them before renaming a new file over the old one.
//!
//! Predicates of the TypeScript queries (`includeFile`, `includeBranch`, `matches`) are closures there; here they are
//! declarative lists (see `PathFilter`, `FilesMatching`). Arbitrary predicates (`parseDBTablePath`, regular
//! expressions) stay with the TypeScript queries.
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use whmm_core::vanilla_db_cache::reader::OpenFailure;
#[cfg(any(test, feature = "test-harness"))]
use whmm_core::vanilla_pack_files_cache::{Entry as PackEntry, VanillaPackFilesCache};
use whmm_core::pack::{PackGame, PackReader, DEFAULT_MAX_INDEX_BYTES};
use whmm_core::vanilla_pack_index::{self as pack_index, PackIndexIdentity, VanillaPackIndex};

use crate::backend::CommandContext;
#[cfg(any(test, feature = "test-harness"))]
use crate::collect_commands;
use crate::error::CommandError;
#[cfg(any(test, feature = "test-harness"))]
use crate::registry::Command;
use crate::vanilla_cache::{file_stamp, miss_error, registry_key, CacheRegistry, Entry, FeatureIndex, Reader};

// ---------------------------------------------------------------------------------------------------------------
// Registry access

fn open_failure(path: &str, failure: OpenFailure) -> Result<String, CommandError> {
    match failure {
        OpenFailure::Miss(reason) => Ok(reason),
        OpenFailure::Io(message) => Err(CommandError::internal(format!("Cannot open {path}: {message}"))),
    }
}

/// The open index for a viewer read of `path` (the path-only commands). The viewer's slot keeps the identity its last
/// open asked for (`CacheRegistry::viewer_wanted`): while the file's stamp is the one the reader was opened with the
/// reader is used; a changed file is opened again and must be current for that identity, or the read is an error,
/// every time, until the viewer opens the index again (`vanilla_pack_index_open`). A path whose last open asked for no
/// identity, or that was never opened, is opened unchecked.
pub(crate) fn index_reader(registry: &CacheRegistry, path: &str) -> Result<Arc<VanillaPackIndex>, CommandError> {
    let key = registry_key(path);
    let stamp = file_stamp(Path::new(path));
    let wanted = registry.viewer_wanted(&key);
    if let Some(Entry { reader: Reader::PackIndex(reader), stamp: opened, index_identity, .. }) = registry.get(&key) {
        // The reader must have been opened for the identity the viewer wants NOW: two commands running at once can
        // leave an entry that was opened unchecked, or for another identity, after the wanted one was set.
        if opened == stamp && index_identity == wanted {
            return Ok(reader);
        }
    }
    match open_index(path, wanted.as_ref())? {
        Ok(reader) => {
            let reader = Arc::new(reader);
            registry.insert(key, Entry { reader: Reader::PackIndex(reader.clone()), stamp, identity: None, index_identity: wanted });
            Ok(reader)
        }
        Err(reason) => {
            // Only the reader goes; the wanted identity stays, so the next read is checked as well.
            registry.remove(&key);
            Err(miss_error(path, &reason))
        }
    }
}

fn open_index(path: &str, identity: Option<&PackIndexIdentity>) -> Result<Result<VanillaPackIndex, String>, CommandError> {
    match VanillaPackIndex::open_path(Path::new(path)) {
        Ok(reader) => match identity {
            Some(wanted) if !reader.is_current(wanted) => Ok(Err("the index was built from other inputs (stale identity)".to_string())),
            _ => Ok(Ok(reader)),
        },
        Err(failure) => Ok(Err(open_failure(path, failure)?)),
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The index as the features and DB Clone take it

/// What main hands a feature or DB Clone command about the vanilla pack index (`vanillaPackIndex`; `null` when no index
/// can exist): the identity the index must have been built from and, when main confirmed the file, its path.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaPackIndexArg {
    pub identity: PackIndexIdentityArgs,
    pub path: Option<String>,
}

impl PackIndexIdentityArgs {
    pub(crate) fn to_identity(&self) -> PackIndexIdentity {
        PackIndexIdentity {
            game: self.game.clone(),
            data_folder: self.data_folder.clone(),
            manifest_size: self.manifest_size,
            manifest_mtime_ms: self.manifest_mtime_ms,
            pack_count: self.pack_count,
        }
    }
}

/// The outcome of [`resolve_index`].
#[derive(Clone)]
pub(crate) enum IndexUse {
    /// No index can exist (the argument is null): today's behaviour without an index.
    NotPossible,
    /// The file holds exactly the given identity. `stamp_text` is the file stamp taken before it was opened.
    Confirmed { index: Arc<VanillaPackIndex>, stamp_text: String },
    /// There should be an index but it could not be confirmed (no path, missing or unreadable file, other identity).
    Unconfirmed,
}

impl IndexUse {
    pub(crate) fn index(&self) -> Option<&Arc<VanillaPackIndex>> {
        match self {
            IndexUse::Confirmed { index, .. } => Some(index),
            _ => None,
        }
    }
    pub(crate) fn stamp_text(&self) -> Option<&str> {
        match self {
            IndexUse::Confirmed { stamp_text, .. } => Some(stamp_text),
            _ => None,
        }
    }
    pub(crate) fn is_unconfirmed(&self) -> bool {
        matches!(self, IndexUse::Unconfirmed)
    }
}

#[cfg(test)]
pub(crate) type ResolveHook = Box<dyn Fn() + Send + Sync>;
/// Test hook: called (by path) right after a path has been resolved, to change the file at that point.
#[cfg(test)]
pub(crate) static AFTER_RESOLVE: std::sync::Mutex<Vec<(String, ResolveHook)>> = std::sync::Mutex::new(Vec::new());

/// The one place a feature or DB Clone command turns `vanillaPackIndex` into an index; call it ONCE per command and use
/// the result for the whole command. Never fails: whatever cannot be confirmed (an IO error included) is
/// [`IndexUse::Unconfirmed`], with a warning when a path was given.
///
/// The feature slot is checked against the identity that was given on every call, also when a reader is open already;
/// a reader the viewer holds is shared only for the same stamp and an exactly matching identity. A failed lookup
/// touches the feature slot only.
pub(crate) fn resolve_index(registry: &CacheRegistry, arg: Option<&VanillaPackIndexArg>) -> IndexUse {
    let Some(arg) = arg else { return IndexUse::NotPossible };
    let Some(path) = arg.path.as_deref() else { return IndexUse::Unconfirmed };
    let used = resolve_path(registry, path, &arg.identity.to_identity());
    #[cfg(test)]
    {
        let hooks = AFTER_RESOLVE.lock().expect("resolve hooks");
        for (hooked, run) in hooks.iter() {
            if hooked == path {
                run();
            }
        }
    }
    used
}

fn resolve_path(registry: &CacheRegistry, path: &str, identity: &PackIndexIdentity) -> IndexUse {
    let key = registry_key(path);
    // The stamp comes first: a file replaced after this point can only make a stale stamp, never a stamp that fits
    // other contents than the ones opened.
    let Some((stamp, stamp_text)) = stamp_of(path) else {
        log::warn!("vanilla pack index {path} cannot be read; using the fallback");
        registry.remove_feature_index(&key);
        return IndexUse::Unconfirmed;
    };
    if let Some(slot) = registry.feature_index(&key) {
        if slot.stamp == stamp && slot.reader.is_current(identity) {
            return IndexUse::Confirmed { index: slot.reader, stamp_text: slot.stamp_text };
        }
    }
    if let Some(Entry { reader: Reader::PackIndex(reader), stamp: opened, .. }) = registry.get(&key) {
        if opened == stamp && reader.is_current(identity) {
            registry.set_feature_index(key, FeatureIndex { reader: reader.clone(), stamp, stamp_text: stamp_text.clone() });
            return IndexUse::Confirmed { index: reader, stamp_text };
        }
    }
    match VanillaPackIndex::open_path(Path::new(path)) {
        Ok(reader) if reader.is_current(identity) => {
            let reader = Arc::new(reader);
            registry.set_feature_index(key, FeatureIndex { reader: reader.clone(), stamp, stamp_text: stamp_text.clone() });
            IndexUse::Confirmed { index: reader, stamp_text }
        }
        Ok(_) => {
            log::warn!("vanilla pack index {path} was built from other inputs than the expected identity; using the fallback");
            registry.remove_feature_index(&key);
            IndexUse::Unconfirmed
        }
        Err(failure) => {
            log::warn!("vanilla pack index {path} cannot be opened ({failure:?}); using the fallback");
            registry.remove_feature_index(&key);
            IndexUse::Unconfirmed
        }
    }
}

/// The identity a model was built for when the index was unconfirmed (a degraded model), else `None`. A call whose
/// argument is null (no index can exist) builds a normal model.
pub(crate) fn degraded_for(arg: Option<&VanillaPackIndexArg>, used: &IndexUse) -> Option<PackIndexIdentity> {
    match (arg, used) {
        (Some(arg), IndexUse::Unconfirmed) => Some(arg.identity.to_identity()),
        _ => None,
    }
}

/// Whether a degraded in-memory model (built for `built_for`) answers this call: only a call that is not `cacheOnly`,
/// asks for the same identity and is itself unconfirmed. Resolves the index (once; the value is kept in `resolved` for
/// the build that follows when this is a miss).
pub(crate) fn degraded_model_hits(
    registry: &CacheRegistry,
    built_for: &PackIndexIdentity,
    arg: Option<&VanillaPackIndexArg>,
    cache_only: bool,
    resolved: &mut Option<IndexUse>,
) -> bool {
    let Some(arg) = arg else { return false };
    if cache_only || arg.identity.to_identity() != *built_for {
        return false;
    }
    resolved.get_or_insert_with(|| resolve_index(registry, Some(arg))).is_unconfirmed()
}

/// The file's stamp as the registry keeps it, and the same stamp as text, from one `metadata` call.
fn stamp_of(path: &str) -> Option<(Option<(u64, Option<SystemTime>)>, String)> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta.modified().ok()?;
    let text = whmm_features::cache::stamp_text(meta.len(), modified)?;
    Some((Some((meta.len(), Some(modified))), text))
}

#[cfg(any(test, feature = "test-harness"))]
fn files_cache_reader(registry: &CacheRegistry, path: &str) -> Result<Arc<VanillaPackFilesCache>, CommandError> {
    let key = registry_key(path);
    let stamp = file_stamp(Path::new(path));
    if let Some(Entry { reader: Reader::PackFiles(reader), stamp: opened, .. }) = registry.get(&key) {
        if opened == stamp {
            return Ok(reader);
        }
    }
    match VanillaPackFilesCache::open_path(Path::new(path)) {
        Ok(reader) => {
            let reader = Arc::new(reader);
            registry.insert(key, Entry { reader: Reader::PackFiles(reader.clone()), stamp, identity: None, index_identity: None });
            Ok(reader)
        }
        Err(failure) => {
            registry.remove(&key);
            let reason = open_failure(path, failure)?;
            Err(miss_error(path, &reason))
        }
    }
}

/// Runs `work` on the backend rayon pool with the registry.
async fn on_pool<T: Send + 'static>(
    ctx: CommandContext,
    work: impl FnOnce(&CacheRegistry) -> Result<T, CommandError> + Send + 'static,
) -> Result<T, CommandError> {
    let backend = ctx.backend().clone();
    let state = backend.clone();
    backend.spawn_cpu(move || work(&state.shared.caches)).await?
}

// ---------------------------------------------------------------------------------------------------------------
// WVPI wire types

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackIndexIdentityArgs {
    pub game: String,
    pub data_folder: String,
    pub manifest_size: f64,
    pub manifest_mtime_ms: f64,
    pub pack_count: f64,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaPackIndexEnsureArgs {
    pub game: String,
    pub data_folder: String,
    pub pack_names: Vec<String>,
    pub user_data_path: String,
    #[specta(type = f64)]
    pub generation: u64,
    #[serde(default = "retry_pack_index_save")]
    pub retry_failed_save: bool,
}

fn retry_pack_index_save() -> bool { true }

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaPackIndexEnsureResult {
    pub identity: Option<PackIndexIdentityArgs>,
    pub path: Option<String>,
    #[specta(type = f64)]
    pub confirmation: Option<u64>,
}

static PACK_INDEX_STORE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static PACK_INDEX_GENERATIONS: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();
static PACK_INDEX_CONFIRMATIONS: OnceLock<Mutex<HashMap<String, (String, u64, Option<SystemTime>, u64)>>> = OnceLock::new();
static PACK_INDEX_FAILED_SAVES: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
static NEXT_PACK_INDEX_CONFIRMATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn pack_index_identity(args: &VanillaPackIndexEnsureArgs, existing: &[String]) -> Option<PackIndexIdentity> {
    if existing.is_empty() { return None; }
    let manifest = Path::new(&args.data_folder).join("manifest.txt");
    let metadata = std::fs::metadata(manifest).ok()?;
    let modified = metadata.modified().ok()?;
    Some(PackIndexIdentity {
        game: args.game.clone(),
        data_folder: args.data_folder.clone(),
        manifest_size: metadata.len() as f64,
        manifest_mtime_ms: whmm_core::js::node_mtime_ms(modified)?,
        pack_count: existing.len() as f64,
    })
}

fn pack_stamp(path: &str) -> Option<(u64, Option<SystemTime>)> {
    let metadata = std::fs::metadata(path).ok()?;
    Some((metadata.len(), metadata.modified().ok()))
}

fn pack_index_confirm(path: &str, identity: &PackIndexIdentity) -> Option<u64> {
    let stamp = pack_stamp(path)?;
    let key = format!("{}\n{}", path, identity.game);
    let identity_key = serde_json::to_string(identity).ok()?;
    let mut records = PACK_INDEX_CONFIRMATIONS.get_or_init(|| Mutex::new(HashMap::new())).lock().ok()?;
    if let Some((known_identity, size, modified, confirmation)) = records.get(&key) {
        if known_identity == &identity_key && *size == stamp.0 && *modified == stamp.1 {
            return Some(*confirmation);
        }
    }
    let confirmation = NEXT_PACK_INDEX_CONFIRMATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    records.insert(key, (identity_key, stamp.0, stamp.1, confirmation));
    Some(confirmation)
}

fn ensure_pack_index_inner(
    args: VanillaPackIndexEnsureArgs,
    registry: &CacheRegistry,
    mut report: impl FnMut(&str, f64, &str, Option<String>),
    mut cancelled: impl FnMut() -> bool,
) -> Result<VanillaPackIndexEnsureResult, CommandError> {
    let game = PackGame::from_id(&args.game).ok_or_else(|| CommandError::invalid_args(format!("Unsupported game {}", args.game)))?;
    let data = Path::new(&args.data_folder);
    let existing: Vec<String> = args.pack_names.iter().map(|name| data.join(name)).filter(|path| path.exists())
        .map(|path| path.to_string_lossy().into_owned()).collect();
    let Some(identity) = pack_index_identity(&args, &existing) else {
        return Ok(VanillaPackIndexEnsureResult { identity: None, path: None, confirmation: None });
    };
    let identity_args = PackIndexIdentityArgs {
        game: identity.game.clone(), data_folder: identity.data_folder.clone(), manifest_size: identity.manifest_size,
        manifest_mtime_ms: identity.manifest_mtime_ms, pack_count: identity.pack_count,
    };
    let cache_path = Path::new(&args.user_data_path).join(format!("vanilla-pack-index-{}.bin", args.game));
    let cache_path_string = cache_path.to_string_lossy().into_owned();
    let cache_arg = VanillaPackIndexArg { identity: identity_args.clone(), path: Some(cache_path_string.clone()) };

    // Explicit generations reject work that became stale while it waited for the global writer.
    // One captured app request generation spans all games under this userData root.
    let generation_key = args.user_data_path.clone();
    {
        let mut generations = PACK_INDEX_GENERATIONS.get_or_init(|| Mutex::new(HashMap::new())).lock()
            .map_err(|_| CommandError::internal("WVPI generation lock poisoned"))?;
        let latest = generations.entry(generation_key.clone()).or_default();
        *latest = (*latest).max(args.generation);
    }
    let _writer = PACK_INDEX_STORE_LOCK.get_or_init(|| Mutex::new(())).lock()
        .map_err(|_| CommandError::internal("WVPI store lock poisoned"))?;
    let latest_generation = || PACK_INDEX_GENERATIONS.get_or_init(|| Mutex::new(HashMap::new())).lock()
        .ok().and_then(|generations| generations.get(&generation_key).copied()).unwrap_or(args.generation);
    if latest_generation() > args.generation {
        return Ok(VanillaPackIndexEnsureResult { identity: Some(identity_args), path: None, confirmation: None });
    }
    if resolve_index(registry, Some(&cache_arg)).index().is_some() {
        let confirmation = pack_index_confirm(&cache_path_string, &identity);
        return Ok(VanillaPackIndexEnsureResult { identity: Some(identity_args), path: confirmation.map(|_| cache_path_string), confirmation });
    }
    let identity_key = format!("{}\n{}", cache_path_string, serde_json::to_string(&identity).map_err(|error| CommandError::internal(error.to_string()))?);
    let failed_before = PACK_INDEX_FAILED_SAVES.get_or_init(|| Mutex::new(HashSet::new())).lock()
        .map_err(|_| CommandError::internal("WVPI save-failure lock poisoned"))?.contains(&identity_key);
    if latest_generation() > args.generation || (failed_before && !args.retry_failed_save) {
        return Ok(VanillaPackIndexEnsureResult { identity: Some(identity_args), path: None, confirmation: None });
    }

    let source_stamps: Vec<_> = existing.iter().map(|path| pack_stamp(path)).collect();
    let mut packs = Vec::new();
    report("reading-packs", 5.0, "running", None);
    for (index, path) in existing.iter().enumerate() {
        if cancelled() {
            report("complete", 0.0, "cancelled", Some("WVPI build cancelled".into()));
            return Err(CommandError::cancelled());
        }
        if let Ok(reader) = PackReader::open(path, game, DEFAULT_MAX_INDEX_BYTES) {
            let name = Path::new(path).file_name().and_then(|name| name.to_str()).unwrap_or_default().to_string();
            packs.push((name, reader.index().entries.iter().map(|entry| entry.name.clone()).collect()));
        }
        report("reading-packs", 5.0 + ((index + 1) as f64 / existing.len() as f64) * 65.0, "running", Path::new(path).file_name().map(|name| name.to_string_lossy().into_owned()));
    }
    if latest_generation() > args.generation
        || cancelled()
        || pack_index_identity(&args, &existing).as_ref() != Some(&identity)
        || source_stamps.iter().zip(&existing).any(|(before, path)| *before != pack_stamp(path))
    {
        let is_cancelled = cancelled();
        report("complete", 0.0, if is_cancelled { "cancelled" } else { "failed" }, Some(if is_cancelled { "WVPI build cancelled" } else { "WVPI inputs changed during the build" }.into()));
        if is_cancelled { return Err(CommandError::cancelled()); }
        return Ok(VanillaPackIndexEnsureResult { identity: Some(identity_args), path: None, confirmation: None });
    }
    report("encoding", 70.0, "running", None);
    let bytes = match whmm_core::vanilla_pack_index::build::build_bytes(&identity, &packs) {
        Ok(bytes) => bytes,
        Err(error) => {
            report("complete", 0.0, "failed", Some(error.clone()));
            return Err(CommandError::internal(error));
        }
    };
    let compressed = match whmm_core::zstd_codec::compress(&bytes, 1) {
        Ok(compressed) => compressed,
        Err(error) => {
            report("complete", 0.0, "failed", Some(error.clone()));
            return Err(CommandError::internal(error));
        }
    };
    if latest_generation() > args.generation
        || cancelled()
        || pack_index_identity(&args, &existing).as_ref() != Some(&identity)
        || source_stamps.iter().zip(&existing).any(|(before, path)| *before != pack_stamp(path))
    {
        let is_cancelled = cancelled();
        report("complete", 0.0, if is_cancelled { "cancelled" } else { "failed" }, Some(if is_cancelled { "WVPI build cancelled" } else { "WVPI inputs changed before publish" }.into()));
        if is_cancelled { return Err(CommandError::cancelled()); }
        return Ok(VanillaPackIndexEnsureResult { identity: Some(identity_args), path: None, confirmation: None });
    }
    if let Err(error) = std::fs::create_dir_all(&args.user_data_path) {
        PACK_INDEX_FAILED_SAVES.get_or_init(|| Mutex::new(HashSet::new())).lock()
            .map_err(|_| CommandError::internal("WVPI save-failure lock poisoned"))?.insert(identity_key);
        log::warn!("Cannot create WVPI cache directory {}: {error}", args.user_data_path);
        report("complete", 0.0, "failed", Some(error.to_string()));
        return Ok(VanillaPackIndexEnsureResult { identity: Some(identity_args), path: None, confirmation: None });
    }
    report("writing", 90.0, "running", None);
    let generations = PACK_INDEX_GENERATIONS.get_or_init(|| Mutex::new(HashMap::new())).lock()
        .map_err(|_| CommandError::internal("WVPI generation lock poisoned"))?;
    let cancelled_now = cancelled();
    if cancelled_now || generations.get(&generation_key).copied().unwrap_or(args.generation) > args.generation
        || pack_index_identity(&args, &existing).as_ref() != Some(&identity)
        || source_stamps.iter().zip(&existing).any(|(before, path)| *before != pack_stamp(path))
    {
        report("complete", 0.0, if cancelled_now { "cancelled" } else { "failed" }, Some(if cancelled_now { "WVPI build cancelled" } else { "WVPI inputs changed before publish" }.into()));
        if cancelled_now { return Err(CommandError::cancelled()); }
        return Ok(VanillaPackIndexEnsureResult { identity: Some(identity_args), path: None, confirmation: None });
    }
    if let Err(error) = whmm_core::fs_safe::write_file_safely(&cache_path, &compressed) {
        drop(generations);
        PACK_INDEX_FAILED_SAVES.get_or_init(|| Mutex::new(HashSet::new())).lock()
            .map_err(|_| CommandError::internal("WVPI save-failure lock poisoned"))?.insert(identity_key);
        log::warn!("Cannot publish WVPI {}: {error}", cache_path.display());
        report("complete", 0.0, "failed", Some(error.to_string()));
        return Ok(VanillaPackIndexEnsureResult { identity: Some(identity_args), path: None, confirmation: None });
    }
    PACK_INDEX_FAILED_SAVES.get_or_init(|| Mutex::new(HashSet::new())).lock()
        .map_err(|_| CommandError::internal("WVPI save-failure lock poisoned"))?.remove(&identity_key);
    drop(generations);
    if latest_generation() > args.generation || resolve_index(registry, Some(&cache_arg)).index().is_none() {
        report("complete", 0.0, "failed", Some("Published WVPI did not confirm the requested identity".into()));
        return Ok(VanillaPackIndexEnsureResult { identity: Some(identity_args), path: None, confirmation: None });
    }
    report("complete", 100.0, "complete", None);
    let confirmation = pack_index_confirm(&cache_path_string, &identity);
    Ok(VanillaPackIndexEnsureResult { identity: Some(identity_args), path: confirmation.map(|_| cache_path_string), confirmation })
}

/// Ensures a compatible WVPI v2 file for one captured game/data/manifest snapshot. Every filesystem operation runs on
/// the backend CPU pool; an existing current TypeScript or Rust file is returned without rewriting it.
#[specta::specta]
pub async fn vanilla_pack_index_ensure(
    ctx: CommandContext,
    args: VanillaPackIndexEnsureArgs,
) -> Result<VanillaPackIndexEnsureResult, CommandError> {
    let backend = ctx.backend().clone();
    let state = backend.clone();
    let game = args.game.clone();
    let build_id = ctx.request_id().map(str::to_string).unwrap_or_else(|| format!("{}-packIndex-{}", game, args.generation));
    let request_id = ctx.request_id().map(str::to_string);
    backend.spawn_heavy(move || ensure_pack_index_inner(args, &state.shared.caches, |phase, percent, status, detail| {
        ctx.emit(&crate::events::VanillaPackIndexBuildProgress {
            request_id: request_id.clone(), build_id: build_id.clone(), game: game.clone(), phase: phase.into(), percent,
            status: status.into(), detail,
        });
    }, || ctx.is_cancelled())).await?
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaPackIndexOpenArgs {
    pub path: String,
    /// When given, the index must have been built from exactly this identity (`isVanillaPackIndexCurrent`).
    #[serde(default)]
    #[specta(optional)]
    pub identity: Option<PackIndexIdentityArgs>,
}

/// The identity stored in the file; a field the file lacks (or holds with another type) is `null`.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackIndexIdentityInfo {
    pub game: Option<String>,
    pub data_folder: Option<String>,
    pub manifest_size: Option<f64>,
    pub manifest_mtime_ms: Option<f64>,
    pub pack_count: Option<f64>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaPackIndexSummary {
    /// Distinct vanilla file paths.
    pub file_count: u32,
    /// Pack file names in load order (a bigger id loads later).
    pub pack_names: Vec<String>,
    pub pack_count: u32,
    pub identity: PackIndexIdentityInfo,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum VanillaPackIndexOpenResult {
    Ready(Box<VanillaPackIndexSummary>),
    Miss { reason: String },
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaPackIndexFindArgs {
    pub path: String,
    pub files: Vec<String>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaPackIndexFound {
    /// One per requested file: the winning pack's file name, `null` when no vanilla pack holds it.
    pub packs: Vec<Option<String>>,
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaPackIndexPrefixArgs {
    pub path: String,
    pub prefix: String,
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaPackIndexFile {
    /// The index path (lower case, `\` separated).
    pub path: String,
    pub pack_name: String,
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaPackIndexFiles {
    /// In index order; a path appears once.
    pub files: Vec<VanillaPackIndexFile>,
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaPackIndexPacks {
    pub packs: Vec<String>,
}

/// The declarative stand-in for `includeFile` / `includeBranch`. Values are normalised like paths (`/` as `\`, lower
/// case); empty entries are ignored.
#[derive(Debug, Clone, Default, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PathFilter {
    /// A file is left out when its path starts with one of these (`["db\\"]` hides the tables).
    #[serde(default)]
    #[specta(optional)]
    pub exclude_file_prefixes: Option<Vec<String>>,
    /// A folder is left out when its path equals one of these (`["db", "unusedtables"]`).
    #[serde(default)]
    #[specta(optional)]
    pub exclude_branches: Option<Vec<String>>,
    /// Exclude paths recognized by the pack viewer's DB/LOC table parser. LOC paths require a folder.
    #[serde(default)]
    #[specta(optional)]
    pub exclude_viewer_tables: Option<bool>,
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaPackIndexTreeArgs {
    pub path: String,
    pub prefix: String,
    /// First child of the page; 0 when absent (`NaN` in TypeScript also means 0).
    #[serde(default)]
    #[specta(optional)]
    pub offset: Option<f64>,
    /// Children per page; 1000 when absent.
    #[serde(default)]
    #[specta(optional)]
    pub limit: Option<f64>,
    #[serde(default)]
    #[specta(optional)]
    pub filter: Option<PathFilter>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaPackIndexTreeAllArgs {
    pub path: String,
    pub prefix: String,
    #[serde(default)]
    #[specta(optional)]
    pub filter: Option<PathFilter>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaPackIndexTreeChild {
    pub path: String,
    pub is_branch: bool,
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaPackIndexTreePage {
    pub children: Vec<VanillaPackIndexTreeChild>,
    pub has_more: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub next_offset: Option<f64>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaPackIndexTreeChildren {
    pub children: Vec<VanillaPackIndexTreeChild>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaPackIndexSearchArgs {
    pub path: String,
    pub query: String,
    /// 1000 when absent.
    #[serde(default)]
    #[specta(optional)]
    pub max_results: Option<f64>,
    /// Only `excludeFilePrefixes` applies.
    #[serde(default)]
    #[specta(optional)]
    pub filter: Option<PathFilter>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaPackIndexSearchResult {
    pub file_paths: Vec<String>,
    pub folder_paths: Vec<String>,
    pub truncated: bool,
}

#[cfg(any(test, feature = "test-harness"))]
/// A path matches when ANY of the non-empty lists hits. No list at all matches nothing.
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaPackIndexMatchingArgs {
    pub path: String,
    /// The path starts with one of these.
    #[serde(default)]
    #[specta(optional)]
    pub prefixes: Option<Vec<String>>,
    /// The path ends with one of these (`[".rigid_model_v2"]`).
    #[serde(default)]
    #[specta(optional)]
    pub suffixes: Option<Vec<String>>,
    /// The last path segment equals one of these.
    #[serde(default)]
    #[specta(optional)]
    pub file_names: Option<Vec<String>>,
    /// The path contains one of these.
    #[serde(default)]
    #[specta(optional)]
    pub contains: Option<Vec<String>>,
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaPackIndexSelectFilesArgs {
    pub path: String,
    pub files: Vec<String>,
    /// Pack paths in load order (or priority order for `select_search`).
    pub pack_paths: Vec<String>,
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaPackIndexSelectSearchArgs {
    pub path: String,
    pub files: Vec<String>,
    pub pack_paths_by_priority: Vec<String>,
    /// Lower-cased vanilla pack file names.
    pub vanilla_pack_names: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaPackIndexSelectTablesArgs {
    pub path: String,
    pub prefixes: Vec<String>,
    pub pack_paths: Vec<String>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaPackIndexSelected {
    pub pack_paths: Vec<String>,
}

// ---------------------------------------------------------------------------------------------------------------
// WVPI helpers

fn normalised_list(list: &Option<Vec<String>>) -> Vec<Vec<u16>> {
    list.iter().flatten().filter(|s| !s.is_empty()).map(|s| pack_index::normalize_path(s)).collect()
}

fn text(units: &[u16]) -> String {
    pack_index::units_to_string(units)
}

fn tree_child(child: pack_index::TreeChild) -> VanillaPackIndexTreeChild {
    VanillaPackIndexTreeChild { path: text(&child.path), is_branch: child.is_branch }
}

#[cfg(any(test, feature = "test-harness"))]
fn file_list(files: Vec<(Vec<u16>, &str)>) -> VanillaPackIndexFiles {
    VanillaPackIndexFiles { files: files.into_iter().map(|(path, pack)| VanillaPackIndexFile { path: text(&path), pack_name: pack.to_string() }).collect() }
}

fn summary(index: &VanillaPackIndex) -> VanillaPackIndexSummary {
    let stored = index.identity_json();
    let string = |key: &str| stored.get(key).and_then(|v| v.as_str()).map(String::from);
    let number = |key: &str| stored.get(key).and_then(|v| v.as_f64());
    VanillaPackIndexSummary {
        file_count: index.file_count() as u32,
        pack_names: index.pack_names().to_vec(),
        pack_count: index.pack_names().len() as u32,
        identity: PackIndexIdentityInfo {
            game: string("game"),
            data_folder: string("dataFolder"),
            manifest_size: number("manifestSize"),
            manifest_mtime_ms: number("manifestMtimeMs"),
            pack_count: number("packCount"),
        },
    }
}

// ---------------------------------------------------------------------------------------------------------------
// WVPI commands

fn promote_feature_index(
    registry: &CacheRegistry,
    key: &str,
    stamp: Option<(u64, Option<std::time::SystemTime>)>,
    identity: &PackIndexIdentity,
) -> Option<Arc<VanillaPackIndex>> {
    let stamp = stamp?;
    let feature = registry.feature_index(key)?;
    if feature.stamp != Some(stamp) || !feature.reader.is_current(identity) { return None; }
    let reader = feature.reader.clone();
    registry.insert(key.to_string(), Entry {
        reader: Reader::PackIndex(reader.clone()), stamp: Some(stamp), identity: None,
        index_identity: Some(identity.clone()),
    });
    Some(reader)
}

/// Opens (or reuses) the vanilla pack index at `path` (the zstd file the store writes) and keeps it open. Reuse
/// requires the same file stamp and identity. `{ status: "miss" }` for any file `decodeVanillaPackIndex` rejects or
/// whose identity is not current (`isVanillaPackIndexCurrent`), and for a file that does not exist.
#[specta::specta]
pub async fn vanilla_pack_index_open(
    ctx: CommandContext,
    args: VanillaPackIndexOpenArgs,
) -> Result<VanillaPackIndexOpenResult, CommandError> {
    on_pool(ctx, move |registry| {
        let key = registry_key(&args.path);
        let identity: Option<PackIndexIdentity> = args.identity.as_ref().map(PackIndexIdentityArgs::to_identity);
        // From now on the viewer's path reads are checked against this (or unchecked, when none was given).
        registry.set_viewer_wanted(&key, identity.clone());
        let stamp = file_stamp(Path::new(&args.path));
        if let Some(Entry { reader: Reader::PackIndex(reader), stamp: opened, index_identity, .. }) = registry.get(&key) {
            if opened == stamp && index_identity == identity {
                return Ok(VanillaPackIndexOpenResult::Ready(Box::new(summary(&reader))));
            }
        }
        // Ensure already opened and validated this exact file for feature/DB Clone reads. Promote that same reader
        // into the viewer slot rather than decompressing the WVPI a second time on the first viewer query.
        if let Some(identity) = identity.as_ref() {
            if let Some(reader) = promote_feature_index(registry, &key, stamp, identity) {
                return Ok(VanillaPackIndexOpenResult::Ready(Box::new(summary(&reader))));
            }
        }
        match open_index(&args.path, identity.as_ref())? {
            Ok(reader) => {
                let result = VanillaPackIndexOpenResult::Ready(Box::new(summary(&reader)));
                registry.insert(key, Entry { reader: Reader::PackIndex(Arc::new(reader)), stamp, identity: None, index_identity: identity });
                Ok(result)
            }
            Err(reason) => {
                registry.remove(&key);
                Ok(VanillaPackIndexOpenResult::Miss { reason })
            }
        }
    })
    .await
}

/// `findVanillaPackContaining` for each file.
#[specta::specta]
pub async fn vanilla_pack_index_find(ctx: CommandContext, args: VanillaPackIndexFindArgs) -> Result<VanillaPackIndexFound, CommandError> {
    on_pool(ctx, move |registry| {
        let index = index_reader(registry, &args.path)?;
        Ok(VanillaPackIndexFound {
            packs: args.files.iter().map(|file| pack_index::find_pack_containing(&index, file).map(String::from)).collect(),
        })
    })
    .await
}

#[cfg(any(test, feature = "test-harness"))]
/// `collectVanillaFilesUnderPrefix`.
#[specta::specta]
pub async fn vanilla_pack_index_files_under_prefix(
    ctx: CommandContext,
    args: VanillaPackIndexPrefixArgs,
) -> Result<VanillaPackIndexFiles, CommandError> {
    on_pool(ctx, move |registry| {
        let index = index_reader(registry, &args.path)?;
        Ok(file_list(pack_index::files_under_prefix(&index, &args.prefix)))
    })
    .await
}

fn tree_predicates(filter: &Option<PathFilter>) -> (impl Fn(&[u16]) -> bool, impl Fn(&[u16]) -> bool) {
    let filter = filter.clone().unwrap_or_default();
    let files = normalised_list(&filter.exclude_file_prefixes);
    let branches = normalised_list(&filter.exclude_branches);
    let exclude_viewer_tables = filter.exclude_viewer_tables.unwrap_or(false);
    let unusedtables = "unusedtables\\".encode_utf16().collect::<Vec<_>>();
    (
        move |path: &[u16]| {
            if files.iter().any(|prefix| path.starts_with(prefix)) { return false; }
            if !exclude_viewer_tables { return true; }
            let db_root = path.starts_with(&[b'd' as u16, b'b' as u16, b'\\' as u16])
                || path.starts_with(&unusedtables);
            let loc_suffix = path.len() >= 4 && path[path.len() - 4..].iter().zip(b".loc")
                .all(|(actual, expected)| (*actual | 0x20) == *expected as u16);
            if loc_suffix {
                if path.iter().rposition(|unit| *unit == b'\\' as u16 || *unit == b'/' as u16).is_some_and(|separator| separator > 0) {
                    return false;
                }
            }
            if db_root {
                let name = String::from_utf16_lossy(path);
                return crate::packs::parse_db_table_path(&name).is_none();
            }
            true
        },
        move |folder: &[u16]| !branches.iter().any(|branch| folder == branch.as_slice()),
    )
}

#[cfg(any(test, feature = "test-harness"))]
/// `collectVanillaPackTreeChildrenPageFromFlat`: one page of a folder's immediate children.
#[specta::specta]
pub async fn vanilla_pack_index_tree_children(
    ctx: CommandContext,
    args: VanillaPackIndexTreeArgs,
) -> Result<VanillaPackIndexTreePage, CommandError> {
    on_pool(ctx, move |registry| {
        let index = index_reader(registry, &args.path)?;
        let (include_file, include_branch) = tree_predicates(&args.filter);
        let page = pack_index::tree_children_page(
            &index,
            &args.prefix,
            args.offset.unwrap_or(0.0),
            args.limit.unwrap_or(1000.0),
            &include_file,
            &include_branch,
        );
        Ok(VanillaPackIndexTreePage {
            children: page.children.into_iter().map(tree_child).collect(),
            has_more: page.has_more,
            next_offset: page.next_offset.map(|n| n as f64),
        })
    })
    .await
}

/// `collectVanillaPackTreeChildren`: every immediate child of a folder, no paging.
#[specta::specta]
pub async fn vanilla_pack_index_tree_children_all(
    ctx: CommandContext,
    args: VanillaPackIndexTreeAllArgs,
) -> Result<VanillaPackIndexTreeChildren, CommandError> {
    on_pool(ctx, move |registry| {
        let index = index_reader(registry, &args.path)?;
        let (include_file, include_branch) = tree_predicates(&args.filter);
        let children = pack_index::tree_children(&index, &args.prefix, &include_file, &include_branch);
        Ok(VanillaPackIndexTreeChildren { children: children.into_iter().map(tree_child).collect() })
    })
    .await
}

/// `searchVanillaPackFileTree`.
#[specta::specta]
pub async fn vanilla_pack_index_search(
    ctx: CommandContext,
    args: VanillaPackIndexSearchArgs,
) -> Result<VanillaPackIndexSearchResult, CommandError> {
    on_pool(ctx, move |registry| {
        let index = index_reader(registry, &args.path)?;
        let (include_file, _) = tree_predicates(&args.filter);
        let found = pack_index::search_file_tree(&index, &args.query, args.max_results.unwrap_or(1000.0), &include_file);
        Ok(VanillaPackIndexSearchResult {
            file_paths: found.file_paths.iter().map(|p| text(p)).collect(),
            folder_paths: found.folder_paths.iter().map(|p| text(p)).collect(),
            truncated: found.truncated,
        })
    })
    .await
}

#[cfg(any(test, feature = "test-harness"))]
/// `findVanillaPacksUnderPrefix`: the distinct winning packs under a folder, in load order.
#[specta::specta]
pub async fn vanilla_pack_index_packs_under_prefix(
    ctx: CommandContext,
    args: VanillaPackIndexPrefixArgs,
) -> Result<VanillaPackIndexPacks, CommandError> {
    on_pool(ctx, move |registry| {
        let index = index_reader(registry, &args.path)?;
        Ok(VanillaPackIndexPacks { packs: pack_index::packs_under_prefix(&index, &args.prefix).into_iter().map(String::from).collect() })
    })
    .await
}

#[cfg(any(test, feature = "test-harness"))]
/// `collectVanillaFilesMatching` with declarative matchers; walks every path.
#[specta::specta]
pub async fn vanilla_pack_index_files_matching(
    ctx: CommandContext,
    args: VanillaPackIndexMatchingArgs,
) -> Result<VanillaPackIndexFiles, CommandError> {
    on_pool(ctx, move |registry| {
        let index = index_reader(registry, &args.path)?;
        let prefixes = normalised_list(&args.prefixes);
        let suffixes = normalised_list(&args.suffixes);
        let names = normalised_list(&args.file_names);
        let contains = normalised_list(&args.contains);
        let matches = |path: &[u16]| {
            prefixes.iter().any(|p| path.starts_with(p))
                || suffixes.iter().any(|s| path.ends_with(s))
                || (!names.is_empty() && {
                    let name = path.rsplit(|&u| u == 0x5c).next().unwrap_or(path);
                    names.iter().any(|n| n.as_slice() == name)
                })
                || contains.iter().any(|c| path.windows(c.len()).any(|w| w == c.as_slice()))
        };
        Ok(file_list(pack_index::files_matching(&index, matches)))
    })
    .await
}

#[cfg(any(test, feature = "test-harness"))]
/// `selectVanillaPacksHoldingFiles`.
#[specta::specta]
pub async fn vanilla_pack_index_select_packs_holding_files(
    ctx: CommandContext,
    args: VanillaPackIndexSelectFilesArgs,
) -> Result<VanillaPackIndexSelected, CommandError> {
    on_pool(ctx, move |registry| {
        let index = index_reader(registry, &args.path)?;
        Ok(VanillaPackIndexSelected { pack_paths: pack_index::select_packs_holding_files(&index, &args.files, &args.pack_paths) })
    })
    .await
}

#[cfg(any(test, feature = "test-harness"))]
/// `selectPackPathsToSearch`.
#[specta::specta]
pub async fn vanilla_pack_index_select_pack_paths_to_search(
    ctx: CommandContext,
    args: VanillaPackIndexSelectSearchArgs,
) -> Result<VanillaPackIndexSelected, CommandError> {
    on_pool(ctx, move |registry| {
        let index = index_reader(registry, &args.path)?;
        let names: HashSet<String> = args.vanilla_pack_names.into_iter().collect();
        Ok(VanillaPackIndexSelected {
            pack_paths: pack_index::select_pack_paths_to_search(&index, &args.files, &args.pack_paths_by_priority, &names),
        })
    })
    .await
}

/// `selectVanillaPacksHoldingTables`.
#[specta::specta]
pub async fn vanilla_pack_index_select_packs_holding_tables(
    ctx: CommandContext,
    args: VanillaPackIndexSelectTablesArgs,
) -> Result<VanillaPackIndexSelected, CommandError> {
    on_pool(ctx, move |registry| {
        let index = index_reader(registry, &args.path)?;
        Ok(VanillaPackIndexSelected { pack_paths: pack_index::select_packs_holding_tables(&index, &args.prefixes, &args.pack_paths) })
    })
    .await
}

// ---------------------------------------------------------------------------------------------------------------
// WVFC wire types

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaPackFilesCachePathArgs {
    pub path: String,
}

#[cfg(any(test, feature = "test-harness"))]
/// One directory entry (`VanillaPackFilesCacheMetadataEntry` plus its pack path).
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaPackFilesCachePack {
    pub pack_path: String,
    pub size: f64,
    /// Milliseconds as a JS number (a double in the file).
    pub last_changed_local: f64,
    pub has_expanded_index: bool,
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(tag = "status", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum VanillaPackFilesCacheOpenResult {
    Ready { pack_count: u32, total_file_count: f64, packs: Vec<VanillaPackFilesCachePack> },
    Miss { reason: String },
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaPackFilesCacheInspect {
    /// `inspectVanillaPackFilesCache`, in directory order.
    pub packs: Vec<VanillaPackFilesCachePack>,
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaPackFilesCachePackArgs {
    pub path: String,
    /// The pack path as stored in the cache; a path that differs only in case or slashes finds the first such record.
    pub pack_path: String,
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaCachedPackedFile {
    pub name: String,
    pub file_size: u32,
    /// Offset of the file in the pack (a JS number: contiguous from the first file's start).
    pub start_pos: f64,
    pub is_compressed: bool,
}

#[cfg(any(test, feature = "test-harness"))]
/// The decoded record (`VanillaPackFilesCacheEntry`): expanded with header and file index, or legacy names only.
/// `header` and `headerBuffer` are byte arrays (the `Buffer`s of `VanillaCachedPackHeader`).
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum VanillaPackFilesCacheRecord {
    Expanded {
        pack_path: String,
        size: f64,
        last_changed_local: f64,
        header: Vec<u8>,
        byte_mask: i32,
        ref_file_count: u32,
        pack_file_index_size: u32,
        pack_file_count: u32,
        header_buffer: Vec<u8>,
        dependency_packs: Vec<String>,
        packed_files: Vec<VanillaCachedPackedFile>,
    },
    NamesOnly {
        pack_path: String,
        size: f64,
        last_changed_local: f64,
        packed_file_names: Vec<String>,
    },
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaPackFilesCacheValidation {
    /// `decodeVanillaPackFilesCache` returned a cache (every record decodes, shared file-count limit holds).
    pub valid: bool,
    /// Distinct pack paths and the packed files or names they carry; 0 when not valid.
    pub entry_count: u32,
    pub file_count: f64,
}

#[cfg(any(test, feature = "test-harness"))]
fn pack_info(record: &whmm_core::vanilla_pack_files_cache::RecordMeta) -> VanillaPackFilesCachePack {
    VanillaPackFilesCachePack {
        pack_path: record.pack_path.clone(),
        size: record.size,
        last_changed_local: record.last_changed_local,
        has_expanded_index: record.has_expanded_index,
    }
}

// ---------------------------------------------------------------------------------------------------------------
// WVFC commands

#[cfg(any(test, feature = "test-harness"))]
/// Opens (or reuses) the vanilla pack files cache at `path` (the zstd file the store writes), reading the record
/// directory once. `{ status: "miss" }` for any file `indexVanillaPackFilesCache` rejects, and a missing file.
#[specta::specta]
pub async fn vanilla_pack_files_cache_open(
    ctx: CommandContext,
    args: VanillaPackFilesCachePathArgs,
) -> Result<VanillaPackFilesCacheOpenResult, CommandError> {
    on_pool(ctx, move |registry| {
        let ready = |reader: &VanillaPackFilesCache| VanillaPackFilesCacheOpenResult::Ready {
            pack_count: reader.records().len() as u32,
            total_file_count: reader.total_file_count() as f64,
            packs: reader.records().iter().map(pack_info).collect(),
        };
        let key = registry_key(&args.path);
        let stamp = file_stamp(Path::new(&args.path));
        if let Some(Entry { reader: Reader::PackFiles(reader), stamp: opened, .. }) = registry.get(&key) {
            if opened == stamp {
                return Ok(ready(&reader));
            }
        }
        match VanillaPackFilesCache::open_path(Path::new(&args.path)) {
            Ok(reader) => {
                let result = ready(&reader);
                registry.insert(key, Entry { reader: Reader::PackFiles(Arc::new(reader)), stamp, identity: None, index_identity: None });
                Ok(result)
            }
            Err(failure) => {
                registry.remove(&key);
                Ok(VanillaPackFilesCacheOpenResult::Miss { reason: open_failure(&args.path, failure)? })
            }
        }
    })
    .await
}

#[cfg(any(test, feature = "test-harness"))]
/// `inspectVanillaPackFilesCache`: the directory without decoding any record.
#[specta::specta]
pub async fn vanilla_pack_files_cache_inspect(
    ctx: CommandContext,
    args: VanillaPackFilesCachePathArgs,
) -> Result<VanillaPackFilesCacheInspect, CommandError> {
    on_pool(ctx, move |registry| {
        let reader = files_cache_reader(registry, &args.path)?;
        Ok(VanillaPackFilesCacheInspect { packs: reader.records().iter().map(pack_info).collect() })
    })
    .await
}

#[cfg(any(test, feature = "test-harness"))]
/// `decodeVanillaPackFilesCacheRecord` for one pack. `CACHE_MISS` when the pack is not in the cache, `CACHE_INVALID`
/// when its record is malformed.
#[specta::specta]
pub async fn vanilla_pack_files_cache_pack(
    ctx: CommandContext,
    args: VanillaPackFilesCachePackArgs,
) -> Result<VanillaPackFilesCacheRecord, CommandError> {
    on_pool(ctx, move |registry| {
        let reader = files_cache_reader(registry, &args.path)?;
        let record = reader.find_record(&args.pack_path).ok_or_else(|| {
            CommandError::new(crate::error::CACHE_MISS, format!("{} is not in the vanilla pack files cache", args.pack_path))
        })?;
        let entry = reader.decode_record(record).map_err(|message| CommandError::new(crate::error::CACHE_INVALID, message))?;
        let pack_path = record.pack_path.clone();
        Ok(match entry {
            PackEntry::Expanded(e) => VanillaPackFilesCacheRecord::Expanded {
                pack_path,
                size: e.size,
                last_changed_local: e.last_changed_local,
                header: e.header,
                byte_mask: e.byte_mask,
                ref_file_count: e.ref_file_count,
                pack_file_index_size: e.pack_file_index_size,
                pack_file_count: e.pack_file_count,
                header_buffer: e.header_buffer,
                dependency_packs: e.dependency_packs,
                packed_files: e
                    .packed_files
                    .into_iter()
                    .map(|f| VanillaCachedPackedFile { name: f.name, file_size: f.file_size, start_pos: f.start_pos, is_compressed: f.is_compressed })
                    .collect(),
            },
            PackEntry::NamesOnly(e) => VanillaPackFilesCacheRecord::NamesOnly {
                pack_path,
                size: e.size,
                last_changed_local: e.last_changed_local,
                packed_file_names: e.packed_file_names,
            },
        })
    })
    .await
}

#[cfg(any(test, feature = "test-harness"))]
/// `decodeVanillaPackFilesCache` as a verdict: decodes every record (nothing is returned) and reports whether the
/// whole cache is valid, with its totals.
#[specta::specta]
pub async fn vanilla_pack_files_cache_validate(
    ctx: CommandContext,
    args: VanillaPackFilesCachePathArgs,
) -> Result<VanillaPackFilesCacheValidation, CommandError> {
    on_pool(ctx, move |registry| {
        let reader = files_cache_reader(registry, &args.path)?;
        Ok(match reader.decode_all() {
            None => VanillaPackFilesCacheValidation { valid: false, entry_count: 0, file_count: 0.0 },
            Some(entries) => VanillaPackFilesCacheValidation {
                valid: true,
                entry_count: entries.len() as u32,
                // fold, not sum: an empty f64 sum is -0.0
                file_count: entries.iter().fold(0.0, |total, (_, e)| {
                    total
                        + match e {
                            PackEntry::Expanded(e) => e.packed_files.len(),
                            PackEntry::NamesOnly(e) => e.packed_file_names.len(),
                        } as f64
                }),
            },
        })
    })
    .await
}

#[cfg(any(test, feature = "test-harness"))]
pub fn commands() -> Vec<Command> {
    collect_commands![
        vanilla_pack_index_ensure,
        vanilla_pack_index_open,
        vanilla_pack_index_find,
        vanilla_pack_index_files_under_prefix,
        vanilla_pack_index_tree_children,
        vanilla_pack_index_tree_children_all,
        vanilla_pack_index_search,
        vanilla_pack_index_packs_under_prefix,
        vanilla_pack_index_files_matching,
        vanilla_pack_index_select_packs_holding_files,
        vanilla_pack_index_select_pack_paths_to_search,
        vanilla_pack_index_select_packs_holding_tables,
        vanilla_pack_files_cache_open,
        vanilla_pack_files_cache_inspect,
        vanilla_pack_files_cache_pack,
        vanilla_pack_files_cache_validate,
    ]
}

#[cfg(test)]
mod viewer_filter_tests {
    use super::{tree_predicates, PathFilter};

    fn units(path: &str) -> Vec<u16> {
        path.encode_utf16().collect()
    }

    #[test]
    fn viewer_table_filter_matches_db_and_loc_path_rules() {
        let filter = Some(PathFilter {
            exclude_branches: Some(vec!["db".into(), "unusedtables".into()]),
            exclude_viewer_tables: Some(true),
            ..Default::default()
        });
        let (include_file, include_branch) = tree_predicates(&filter);
        for path in ["db\\units_tables\\data__", "unusedtables\\units_tables\\spare", "text\\db\\mymod.loc", "\\\\folder\\\\sample.loc"] {
            assert!(!include_file(&units(path)), "{path}");
        }
        assert!(include_file(&units("loose.loc")));
        assert!(!include_branch(&units("db")));
        assert!(!include_branch(&units("unusedtables")));
        assert!(include_branch(&units("other")));
    }
}

#[cfg(test)]
mod ensure_tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use whmm_core::pack_write::{write_raw_pack, PackWriteEntry, PackWriteMetadata};

    static NEXT_DIR: AtomicU64 = AtomicU64::new(1);

    fn temp_dir() -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("whmm-wvpi-store-{}-{}", std::process::id(), NEXT_DIR.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    fn write_pack(path: &Path, names: &[&str]) {
        let metadata = PackWriteMetadata {
            game: PackGame::Wh3,
            byte_mask: 3,
            ref_file_count: 0,
            header_buffer: [0; 4],
            dependencies: vec![],
            dependency_bytes: None,
            trailing_bytes: None,
            pack_type: None,
        };
        let entries = names.iter().map(|name| PackWriteEntry::buffer(*name, vec![1, 2, 3], false)).collect::<Vec<_>>();
        write_raw_pack(path.to_str().unwrap(), &entries, &metadata).unwrap();
    }

    fn args(root: &Path, names: Vec<&str>, generation: u64) -> VanillaPackIndexEnsureArgs {
        VanillaPackIndexEnsureArgs {
            game: "wh3".into(),
            data_folder: root.join("data").to_string_lossy().into_owned(),
            pack_names: names.into_iter().map(str::to_string).collect(),
            user_data_path: root.join("userData").to_string_lossy().into_owned(),
            generation,
            retry_failed_save: true,
        }
    }

    #[test]
    fn cold_build_skips_bad_and_missing_packs_and_warm_hit_does_not_rewrite() {
        let root = temp_dir();
        let data = root.join("data");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("manifest.txt"), b"first.pack\nsecond.pack\nbroken.pack\nempty.pack\nmissing.pack\n").unwrap();
        write_pack(&data.join("first.pack"), &["DB/alpha.bin", "db/shared.bin"]);
        write_pack(&data.join("second.pack"), &["db/shared.bin"]);
        std::fs::write(data.join("broken.pack"), b"malformed").unwrap();
        write_pack(&data.join("empty.pack"), &[]);

        let registry = CacheRegistry::default();
        let cold = ensure_pack_index_inner(args(&root, vec!["first.pack", "second.pack", "broken.pack", "empty.pack", "missing.pack"], 10), &registry, |_, _, _, _| {}, || false).unwrap();
        let path = cold.path.expect("confirmed output path");
        let identity = cold.identity.unwrap().to_identity();
        assert_eq!(identity.pack_count, 4.0);
        let index = VanillaPackIndex::open_path(Path::new(&path)).unwrap();
        assert_eq!(index.pack_names(), ["first.pack", "second.pack", "empty.pack"]);
        assert_eq!(pack_index::find_pack_containing(&index, "db/alpha.bin"), Some("first.pack"));
        assert_eq!(pack_index::find_pack_containing(&index, "db/shared.bin"), Some("second.pack"));
        let before = pack_stamp(&path).unwrap();
        let warm = ensure_pack_index_inner(args(&root, vec!["first.pack", "second.pack", "broken.pack", "empty.pack", "missing.pack"], 10), &registry, |_, _, _, _| {}, || false).unwrap();
        assert_eq!(warm.path.as_deref(), Some(path.as_str()));
        assert_eq!(warm.confirmation, cold.confirmation);
        assert_eq!(pack_stamp(&path).unwrap(), before);
        std::fs::remove_dir_all(root).unwrap();
    }

    /// `vanillaPackIndex/indexFile`: a file of another identity is never handed out, and a deleted file is written again.
    #[test]
    fn a_patched_game_or_a_deleted_file_is_written_again_with_a_new_confirmation() {
        let root = temp_dir();
        let data = root.join("data");
        std::fs::create_dir_all(&data).unwrap();
        write_pack(&data.join("vanilla.pack"), &["db/example.bin"]);
        let registry = CacheRegistry::default();
        let ensure = |generation| {
            ensure_pack_index_inner(args(&root, vec!["vanilla.pack"], generation), &registry, |_, _, _, _| {}, || false).unwrap()
        };
        // No manifest: no index can exist.
        let none = ensure(40);
        assert!(none.identity.is_none() && none.path.is_none());

        std::fs::write(data.join("manifest.txt"), b"vanilla.pack\n").unwrap();
        let first = ensure(40);
        let path = first.path.clone().unwrap();
        let old = first.identity.unwrap().to_identity();

        std::fs::write(data.join("manifest.txt"), b"vanilla.pack\n# patched\n").unwrap();
        write_pack(&data.join("vanilla.pack"), &["db/patched.bin"]);
        let patched = ensure(41);
        let new = patched.identity.unwrap().to_identity();
        assert!(patched.path.is_some() && patched.confirmation > first.confirmation);
        assert!(open_index(&path, Some(&new)).unwrap().is_ok());
        assert!(open_index(&path, Some(&old)).unwrap().is_err());

        std::fs::remove_file(&path).unwrap();
        let rewritten = ensure(41);
        assert_eq!(rewritten.path.as_deref(), Some(path.as_str()));
        assert!(rewritten.confirmation > patched.confirmation);
        assert!(open_index(&path, Some(&new)).unwrap().is_ok());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn existing_v2_cache_is_accepted_without_rewrite() {
        let root = temp_dir();
        let data = root.join("data");
        let user_data = root.join("userData");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&user_data).unwrap();
        std::fs::write(data.join("manifest.txt"), b"vanilla.pack\n").unwrap();
        write_pack(&data.join("vanilla.pack"), &["db/example.bin"]);
        let input = args(&root, vec!["vanilla.pack"], 20);
        let existing = vec![data.join("vanilla.pack").to_string_lossy().into_owned()];
        let identity = pack_index_identity(&input, &existing).unwrap();
        let encoded = whmm_core::vanilla_pack_index::build::build_bytes(
            &identity,
            &[("vanilla.pack".into(), vec!["db/example.bin".into()])],
        )
        .unwrap();
        let compressed = whmm_core::zstd_codec::compress(&encoded, 1).unwrap();
        let cache_path = user_data.join("vanilla-pack-index-wh3.bin");
        std::fs::write(&cache_path, compressed).unwrap();
        let before = pack_stamp(cache_path.to_str().unwrap()).unwrap();

        let result = ensure_pack_index_inner(input, &CacheRegistry::default(), |_, _, _, _| {}, || false).unwrap();
        assert_eq!(result.path.as_deref(), cache_path.to_str());
        assert!(result.confirmation.is_some());
        assert_eq!(pack_stamp(cache_path.to_str().unwrap()).unwrap(), before);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn ensured_feature_reader_is_reused_by_first_viewer_open() {
        let root = temp_dir();
        let data = root.join("data");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("manifest.txt"), b"vanilla.pack\n").unwrap();
        write_pack(&data.join("vanilla.pack"), &["db/example.bin"]);
        let registry = CacheRegistry::default();
        let ensured = ensure_pack_index_inner(args(&root, vec!["vanilla.pack"], 25), &registry, |_, _, _, _| {}, || false).unwrap();
        let path = ensured.path.unwrap();
        let identity = ensured.identity.unwrap().to_identity();
        let key = registry_key(&path);
        let feature_reader = registry.feature_index(&key).expect("ensure retains feature reader").reader;
        let promoted = promote_feature_index(&registry, &key, pack_stamp(&path), &identity).expect("viewer promotion");
        assert!(Arc::ptr_eq(&feature_reader, &promoted));
        let viewer = registry.get(&key).expect("viewer registry entry");
        let Reader::PackIndex(viewer_reader) = viewer.reader else { panic!("expected WVPI reader") };
        assert!(Arc::ptr_eq(&feature_reader, &viewer_reader));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn retry_flag_only_suppresses_retry_after_a_failed_cold_save() {
        let root = temp_dir();
        let data = root.join("data");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("manifest.txt"), b"vanilla.pack\n").unwrap();
        write_pack(&data.join("vanilla.pack"), &["db/example.bin"]);
        let mut input = args(&root, vec!["vanilla.pack"], 30);
        input.retry_failed_save = false;
        let first = ensure_pack_index_inner(input.clone(), &CacheRegistry::default(), |_, _, _, _| {}, || false).unwrap();
        assert!(first.path.is_some(), "retryFailedSave=false must allow an initial cold build");

        input.user_data_path = root.join("blockedUserData").to_string_lossy().into_owned();
        std::fs::write(&input.user_data_path, b"not a directory").unwrap();
        input.retry_failed_save = true;
        let failed = ensure_pack_index_inner(input.clone(), &CacheRegistry::default(), |_, _, _, _| {}, || false).unwrap();
        assert!(failed.path.is_none());
        input.retry_failed_save = false;
        let skipped = ensure_pack_index_inner(input, &CacheRegistry::default(), |_, _, _, _| {}, || false).unwrap();
        assert!(skipped.path.is_none());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn cancelled_build_emits_terminal_progress() {
        let root = temp_dir();
        let data = root.join("data");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("manifest.txt"), b"vanilla.pack\n").unwrap();
        write_pack(&data.join("vanilla.pack"), &["db/example.bin"]);
        let mut events = Vec::new();
        let result = ensure_pack_index_inner(
            args(&root, vec!["vanilla.pack"], 40),
            &CacheRegistry::default(),
            |phase, percent, status, _| events.push((phase.to_string(), percent, status.to_string())),
            || true,
        );
        assert_eq!(result.unwrap_err().code, crate::error::CANCELLED);
        assert_eq!(events.first().unwrap().1, 5.0);
        assert_eq!(events.last().unwrap().0, "complete");
        assert_eq!(events.last().unwrap().2, "cancelled");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn concurrent_ensure_requests_share_one_build_and_confirmation() {
        let root = temp_dir();
        let data = root.join("data");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("manifest.txt"), b"vanilla.pack\n").unwrap();
        write_pack(&data.join("vanilla.pack"), &["db/example.bin"]);
        let input = args(&root, vec!["vanilla.pack"], 50);
        let registry = Arc::new(CacheRegistry::default());
        let start = Arc::new(std::sync::Barrier::new(3));
        let builds_started = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let tasks = (0..2).map(|_| {
            let input = input.clone();
            let registry = registry.clone();
            let start = start.clone();
            let builds_started = builds_started.clone();
            std::thread::spawn(move || {
                start.wait();
                ensure_pack_index_inner(input, &registry, |phase, percent, _, _| {
                    if phase == "reading-packs" && percent == 5.0 { builds_started.fetch_add(1, Ordering::Relaxed); }
                }, || false).unwrap()
            })
        }).collect::<Vec<_>>();
        start.wait();
        let first = tasks.into_iter().map(|task| task.join().unwrap()).collect::<Vec<_>>();
        assert_eq!(builds_started.load(Ordering::Relaxed), 1);
        assert_eq!(first[0].path, first[1].path);
        assert_eq!(first[0].confirmation, first[1].confirmation);
        std::fs::remove_dir_all(root).unwrap();
    }
}
