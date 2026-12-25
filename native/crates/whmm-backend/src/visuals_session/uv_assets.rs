//! The Unit Viewer asset reads on Rust (S18-1): the per-session raw-byte cache, the coalescing of in-flight reads,
//! prewarm, the MIME rule and DDS to PNG, behind `unit_viewer_asset` (the `whmm://unit-asset` body) and
//! `unit_viewer_assets_resolve` (details icons with `warm: false`, prewarm with `warm: true`).
//!
//! **Cache.** Per [`UvHelperSession`](super::uv_helpers::UvHelperSession): an insertion-order LRU of raw pack bytes
//! keyed by `normalizePackFilePath(request).toLowerCase()` (the *request*: `x.png` and `x.jpg` are two entries), capped
//! at [`CACHE_MAX_BYTES`] with the TypeScript loop (`while bytes + new > cap && not empty: evict the oldest`, then
//! insert, so an oversized entry is kept until the next insert). A hit moves the entry to the newest end. Misses are not
//! kept. Each key is counted once.
//!
//! **In flight (D-PREWARM-COALESCE).** One map per session serves the protocol command, prewarm and the four helpers: a
//! key being read by anyone is joined (a condvar slot), read once and cached once. A batch claims every key it needs
//! before it reads or waits, so two overlapping batches cannot wait on each other; an owner never waits on anything
//! but I/O. Reads run on the CPU pool (`spawn_cpu`); joiners block a pool thread only until the owner, which is
//! already running, publishes.
//!
//! **Lookup.** The session's pack narrowing and candidate order (`asset_candidates`, `narrowed_pack_paths`): the first
//! pack, in priority order, holding any candidate wins. An unreadable pack, or an entry that cannot be read, is
//! skipped (D-UNREADABLE). A zero-length file is found. A batch walks each pack once for every key still outstanding.
//!
//! **Expired session.** `unit_viewer_assets_resolve` answers `{resolved: [], expired: true}` for an unknown or evicted
//! session; the adapter turns that into `Unit Viewer session expired` (details, prewarm). `unit_viewer_asset` answers
//! `found: false`.
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};

use serde::{Deserialize, Serialize};
use whmm_core::js::lower;
use whmm_features::esf_map::dds::encode_dds_as_png;
use whmm_features::visuals::normalize_pack_file_path;

use super::lock;
use super::uv_helpers::{asset_candidates, session_of, UvHelperSession};
use crate::backend::{Backend, CommandContext};
use crate::error::CommandError;
#[cfg(any(test, feature = "test-harness"))]
use crate::registry::Command;
use crate::vanilla_cache::CacheRegistry;
#[cfg(any(test, feature = "test-harness"))]
use crate::{collect_buffer_commands, collect_commands};

/// `UNIT_VIEWER_ASSET_CACHE_MAX_BYTES`.
pub(crate) const CACHE_MAX_BYTES: usize = 64 * 1024 * 1024;

/// One cached read.
pub(crate) struct CachedAsset {
    pub(crate) bytes: Arc<[u8]>,
    /// The pack's own spelling.
    pub(crate) resolved_path: String,
}

type Found = Option<Arc<CachedAsset>>;

/// A key being read: the owner publishes once, joiners wait.
#[derive(Default)]
struct Slot {
    state: Mutex<Option<Found>>,
    ready: Condvar,
}

impl Slot {
    fn publish(&self, value: Found) {
        let mut state = lock(&self.state);
        if state.is_none() {
            *state = Some(value);
        }
        self.ready.notify_all();
    }

    fn wait(&self) -> Found {
        let mut state = lock(&self.state);
        loop {
            if let Some(value) = state.as_ref() {
                return value.clone();
            }
            state = self.ready.wait(state).unwrap_or_else(|poisoned| poisoned.into_inner());
        }
    }
}

#[derive(Default)]
struct Inner {
    entries: HashMap<String, (Arc<CachedAsset>, u64)>,
    /// `entries` by age: the first is the oldest.
    order: BTreeMap<u64, String>,
    next: u64,
    bytes: usize,
    pending: HashMap<String, Arc<Slot>>,
}

impl Inner {
    /// A hit, moved to the newest end.
    fn take(&mut self, key: &str) -> Found {
        let (asset, age) = self.entries.get_mut(key)?;
        self.order.remove(age);
        self.next += 1;
        *age = self.next;
        self.order.insert(self.next, key.to_string());
        Some(asset.clone())
    }

    /// `cacheUnitViewerAsset`.
    fn insert(&mut self, key: &str, asset: Arc<CachedAsset>, cap: usize) {
        if let Some((old, age)) = self.entries.remove(key) {
            self.order.remove(&age);
            self.bytes -= old.bytes.len();
        }
        while self.bytes + asset.bytes.len() > cap && !self.entries.is_empty() {
            let Some((_, oldest)) = self.order.pop_first() else { break };
            if let Some((evicted, _)) = self.entries.remove(&oldest) {
                self.bytes -= evicted.bytes.len();
            }
        }
        self.next += 1;
        self.bytes += asset.bytes.len();
        self.order.insert(self.next, key.to_string());
        self.entries.insert(key.to_string(), (asset, self.next));
    }
}

/// The asset cache and in-flight map of a session.
pub(crate) struct AssetStore {
    inner: Mutex<Inner>,
    cap: AtomicUsize,
    /// Payload reads started (tests).
    #[cfg(test)]
    pub(crate) reads: AtomicUsize,
    /// `<pack file name>|<entry name>` of each payload read (tests).
    #[cfg(test)]
    pub(crate) read_log: Mutex<Vec<String>>,
    /// A pause in the owner after claiming, so concurrent callers overlap (tests).
    #[cfg(test)]
    pub(crate) delay_ms: AtomicUsize,
}

impl Default for AssetStore {
    fn default() -> Self {
        AssetStore {
            inner: Mutex::default(),
            cap: AtomicUsize::new(CACHE_MAX_BYTES),
            #[cfg(test)]
            reads: AtomicUsize::new(0),
            #[cfg(test)]
            read_log: Mutex::default(),
            #[cfg(test)]
            delay_ms: AtomicUsize::new(0),
        }
    }
}

impl AssetStore {
    #[cfg(test)]
    pub(crate) fn set_cap(&self, cap: usize) {
        self.cap.store(cap, Ordering::SeqCst);
    }

    /// Cached keys, oldest first (tests).
    #[cfg(test)]
    pub(crate) fn keys(&self) -> Vec<String> {
        lock(&self.inner).order.values().cloned().collect()
    }

    #[cfg(test)]
    pub(crate) fn cached_bytes(&self) -> usize {
        lock(&self.inner).bytes
    }

    #[cfg(test)]
    pub(crate) fn read_count(&self) -> usize {
        self.reads.load(Ordering::SeqCst)
    }
}

/// The keys one fetch owns. Whatever is not finished (a panic) is published as a miss, so no joiner waits forever.
struct Claims<'a> {
    store: &'a AssetStore,
    open: Vec<(String, Arc<Slot>)>,
}

impl Claims<'_> {
    fn finish(&mut self, key: &str, value: Found) {
        let Some(position) = self.open.iter().position(|(open, _)| open == key) else { return };
        let (key, slot) = self.open.swap_remove(position);
        self.release(&key, &slot, value);
    }

    fn release(&self, key: &str, slot: &Arc<Slot>, value: Found) {
        {
            let mut inner = lock(&self.store.inner);
            if let Some(asset) = &value {
                inner.insert(key, asset.clone(), self.store.cap.load(Ordering::SeqCst));
            }
            if inner.pending.get(key).is_some_and(|pending| Arc::ptr_eq(pending, slot)) {
                inner.pending.remove(key);
            }
        }
        slot.publish(value);
    }
}

impl Drop for Claims<'_> {
    fn drop(&mut self) {
        for (key, slot) in std::mem::take(&mut self.open) {
            self.release(&key, &slot, None);
        }
    }
}

impl UvHelperSession {
    /// The assets of `requested` paths, in order: from the cache, from a read in flight, or read now (one walk over
    /// the packs for everything this call owns). `None` for a miss.
    pub(super) fn fetch(&self, registry: &CacheRegistry, requested: &[String]) -> Vec<Found> {
        let keys: Vec<String> = requested.iter().map(|path| lower(&normalize_pack_file_path(path))).collect();
        let mut outcome: HashMap<&str, Found> = HashMap::new();
        let mut joined: Vec<(&str, Arc<Slot>)> = Vec::new();
        let mut claimed: Vec<(String, Arc<Slot>)> = Vec::new();
        {
            let mut inner = lock(&self.assets.inner);
            let mut seen: HashSet<&str> = HashSet::new();
            for key in &keys {
                if !seen.insert(key) {
                    continue;
                }
                if let Some(hit) = inner.take(key) {
                    outcome.insert(key, Some(hit));
                } else if let Some(slot) = inner.pending.get(key) {
                    joined.push((key, slot.clone()));
                } else {
                    let slot = Arc::new(Slot::default());
                    inner.pending.insert(key.clone(), slot.clone());
                    claimed.push((key.clone(), slot));
                }
            }
        }
        let owned: Vec<String> = claimed.iter().map(|(key, _)| key.clone()).collect();
        let mut claims = Claims { store: &self.assets, open: claimed };
        if !owned.is_empty() {
            #[cfg(test)]
            {
                let delay = self.assets.delay_ms.load(Ordering::SeqCst);
                if delay > 0 {
                    std::thread::sleep(std::time::Duration::from_millis(delay as u64));
                }
            }
            let mut found = self.walk(registry, &owned);
            for key in &owned {
                let value = found.remove(key).map(Arc::new);
                outcome.insert(key, value.clone());
                claims.finish(key, value);
            }
        }
        drop(claims);
        for (key, slot) in joined {
            outcome.insert(key, slot.wait());
        }
        keys.iter().map(|key| outcome.get(key.as_str()).cloned().flatten()).collect()
    }

    /// `loadUnitViewerAssets` for the keys this call owns: each pack, in priority order, is asked for every key still
    /// outstanding and all its hits are read.
    fn walk(&self, registry: &CacheRegistry, keys: &[String]) -> HashMap<String, CachedAsset> {
        let mut outstanding: Vec<(&String, Vec<String>)> = keys.iter().map(|key| (key, asset_candidates(key))).collect();
        let mut found = HashMap::new();
        for pack_path in self.narrowed_pack_paths(registry, keys) {
            if outstanding.is_empty() {
                break;
            }
            let Some(pack) = self.pack_index(&pack_path) else { continue };
            outstanding.retain(|(key, candidates)| {
                let Some(entry) = candidates.iter().find_map(|candidate| pack.find(candidate)) else { return true };
                #[cfg(test)]
                {
                    self.assets.reads.fetch_add(1, Ordering::SeqCst);
                    let file = pack_path.rsplit(['\\', '/']).next().unwrap_or(&pack_path);
                    lock(&self.assets.read_log).push(format!("{file}|{}", pack.name(entry)));
                }
                match pack.read(entry) {
                    Ok(bytes) => {
                        let asset = CachedAsset { bytes: bytes.into(), resolved_path: pack.name(entry).to_string() };
                        found.insert((*key).clone(), asset);
                        false
                    }
                    Err(message) => {
                        log::warn!("Unit Viewer assets cannot read {} from {pack_path}: {message}", pack.name(entry));
                        true
                    }
                }
            });
        }
        found
    }

    /// Whether each request resolves, by index lookups only (no payload is read or cached). A cached key resolves.
    fn resolves(&self, registry: &CacheRegistry, requested: &[String]) -> Vec<bool> {
        let keys: Vec<String> = requested.iter().map(|path| lower(&normalize_pack_file_path(path))).collect();
        let mut resolved: HashSet<&str> = HashSet::new();
        {
            let mut inner = lock(&self.assets.inner);
            for key in &keys {
                if inner.take(key).is_some() {
                    resolved.insert(key);
                }
            }
        }
        let wanted: Vec<String> = {
            let mut seen = HashSet::new();
            keys.iter().filter(|key| !resolved.contains(key.as_str()) && seen.insert(key.as_str())).cloned().collect()
        };
        let mut outstanding: Vec<(&String, Vec<String>)> = wanted.iter().map(|key| (key, asset_candidates(key))).collect();
        let mut hits: HashSet<&str> = HashSet::new();
        if !outstanding.is_empty() {
            for pack_path in self.narrowed_pack_paths(registry, &wanted) {
                if outstanding.is_empty() {
                    break;
                }
                let Some(pack) = self.pack_index(&pack_path) else { continue };
                outstanding.retain(|(key, candidates)| {
                    let found = candidates.iter().any(|candidate| pack.find(candidate).is_some());
                    if found {
                        hits.insert(key.as_str());
                    }
                    !found
                });
            }
        }
        keys.iter().map(|key| resolved.contains(key.as_str()) || hits.contains(key.as_str())).collect()
    }
}

/// `getPackedFileMimeType(name) || "image/png"`: the extension is everything from the last `.` of the resolved name.
pub(crate) fn mime_type(resolved_path: &str) -> &'static str {
    let lowered = lower(resolved_path);
    match lowered.rfind('.').map_or("", |dot| &lowered[dot..]) {
        ".jpg" | ".jpeg" => "image/jpeg",
        ".webp" => "image/webp",
        ".gif" => "image/gif",
        ".bmp" => "image/bmp",
        ".svg" => "image/svg+xml",
        _ => "image/png",
    }
}

fn is_dds(resolved_path: &str) -> bool {
    lower(resolved_path).ends_with(".dds")
}

// ---------------------------------------------------------------------------------------------------------------
// unit_viewer_asset

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UnitViewerAssetArgs {
    pub session_id: String,
    /// The path as the URL carried it (any spelling).
    pub path: String,
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UnitViewerAssetResult {
    /// True: attachment 0 is the body. False: the adapter answers 404 (no session, empty path, not found).
    pub found: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub mime_type: Option<String>,
}

/// `resolveUnitViewerAsset`: the body and mime type of one image of a session (a DDS as PNG, anything else raw), or `None`
/// for an unknown session, a blank path or a path that does not resolve. A DDS that cannot be encoded (a zero-length one
/// included) is an error. Shared by the `whmm://unit-asset` host and the `unit_viewer_asset` command.
pub(crate) async fn unit_viewer_asset_inner(
    backend: &Backend,
    session_id: &str,
    path: &str,
) -> Result<Option<(Vec<u8>, &'static str)>, CommandError> {
    let Some(session) = backend.shared.uv_helper_sessions.get(session_id) else { return Ok(None) };
    if path.trim().is_empty() {
        return Ok(None);
    }
    let backend = backend.clone();
    let path = path.to_owned();
    backend
        .clone()
        .spawn_cpu(move || {
            let Some(asset) = session.fetch(&backend.shared.caches, &[path]).pop().flatten() else {
                return Ok(None);
            };
            if is_dds(&asset.resolved_path) {
                let encoded = encode_dds_as_png(&asset.bytes, None, None).map_err(CommandError::internal)?;
                return Ok(Some((encoded.png, "image/png")));
            }
            Ok(Some((asset.bytes.to_vec(), mime_type(&asset.resolved_path))))
        })
        .await?
}

#[cfg(any(test, feature = "test-harness"))]
/// `resolveUnitViewerAsset`. A buffer command: call it through `commandWithBuffers`; the bytes are `buffers[0]` (a
/// DDS as PNG, anything else raw). A DDS that cannot be encoded (a zero-length one included) is an error: the adapter
/// answers 500.
pub async fn unit_viewer_asset(
    ctx: CommandContext,
    args: UnitViewerAssetArgs,
    _buffers: Vec<Vec<u8>>,
) -> Result<(UnitViewerAssetResult, Vec<Vec<u8>>), CommandError> {
    Ok(match unit_viewer_asset_inner(ctx.backend(), &args.session_id, &args.path).await? {
        None => (UnitViewerAssetResult { found: false, mime_type: None }, Vec::new()),
        Some((bytes, mime)) => (UnitViewerAssetResult { found: true, mime_type: Some(mime.to_string()) }, vec![bytes]),
    })
}

// ---------------------------------------------------------------------------------------------------------------
// unit_viewer_assets_resolve

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UnitViewerAssetsResolveArgs {
    pub session_id: String,
    pub paths: Vec<String>,
    /// True loads the bytes into the cache (prewarm); false only resolves (details icons).
    pub warm: bool,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UnitViewerAssetsResolveResult {
    /// The requested spellings that resolve, in input order, without exact duplicates.
    pub resolved: Vec<String>,
    /// True for an unknown or evicted session: the adapter answers `Unit Viewer session expired`.
    pub expired: bool,
}

/// `loadUnitViewerAssets(session, paths, false)`: prewarm (`warm`) and the details icons.
#[specta::specta]
pub async fn unit_viewer_assets_resolve(
    ctx: CommandContext,
    args: UnitViewerAssetsResolveArgs,
) -> Result<UnitViewerAssetsResolveResult, CommandError> {
    let Some(session) = session_of(&ctx, &args.session_id) else {
        return Ok(UnitViewerAssetsResolveResult { resolved: Vec::new(), expired: true });
    };
    let backend = ctx.backend().clone();
    backend
        .clone()
        .spawn_cpu(move || {
            let mut seen = HashSet::new();
            let paths: Vec<String> = args.paths.into_iter().filter(|path| seen.insert(path.clone())).collect();
            let registry = &backend.shared.caches;
            let found: Vec<bool> = if args.warm {
                session.fetch(registry, &paths).iter().map(Option::is_some).collect()
            } else {
                session.resolves(registry, &paths)
            };
            let resolved = paths.into_iter().zip(found).filter_map(|(path, found)| found.then_some(path)).collect();
            UnitViewerAssetsResolveResult { resolved, expired: false }
        })
        .await
}

#[cfg(any(test, feature = "test-harness"))]
pub(super) fn buffer_commands() -> Vec<Command> {
    collect_buffer_commands![unit_viewer_asset]
}

#[cfg(any(test, feature = "test-harness"))]
pub(super) fn commands() -> Vec<Command> {
    collect_commands![unit_viewer_assets_resolve]
}
