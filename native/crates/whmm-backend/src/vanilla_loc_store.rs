//! WLCC store (S9-4 step 2): the vanilla localisation cache `vanilla-loc-cache-<game>-<16 hex>.bin` and its stamp
//! `<file>.id`, written only by Rust. Port of `src/vanillaLocCache/{packs,identity,exactSource,store}.ts` and the
//! publish half of `src/vanillaCacheFiles.ts`. The WDBC half (statics, generation, `GuardedRename`) lives in
//! `vanilla_cache.rs` and is reused here; the format and the builder are `whmm_core::vanilla_loc_cache`.
//!
//! Behaviour kept from TypeScript: `abandoned` has no counter (one failed build blocks the key for the session), a
//! reader once confirmed for an identity is returned until the registry drops it, the `.bin` is published before its
//! `.bin.id`, and the loc store reports no progress. Differences: the whole-file SHA-256 of `openIfCurrent` runs on the
//! pool thread (the whole ensure does), and a generation (`buildGeneration`) supersedes older requests.
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use whmm_core::json::{obj, Json};
use whmm_core::pack::{PackGame, PackReader, DEFAULT_MAX_INDEX_BYTES};
use whmm_core::vanilla_loc_cache::reader::VanillaLocCache;
use whmm_core::vanilla_loc_cache::{build_vanilla_loc_cache, LocBuildError, LocPackSpec};
use whmm_core::{js::{self, js_trim}, sha1::sha1_hex, sha256::sha256_hex};

use crate::backend::CommandContext;
#[cfg(any(test, feature = "test-harness"))]
use crate::collect_commands;
use crate::error::CommandError;
use crate::file_identity::{canonical_file_identity, canonical_path, node_resolve};
#[cfg(any(test, feature = "test-harness"))]
use crate::registry::Command;
use crate::vanilla_cache::{
    file_stamp, registry_key, wdbc_generation_current, wdbc_register_generation, wdbc_state, CacheRegistry, Entry,
    GuardedRename, Reader, CANCEL_POLL, COLLATION_UNSUPPORTED,
};

/// `VANILLA_LOC_CACHE_EXACT_SOURCE_FORMAT` and `VANILLA_LOC_CACHE_DECODER_REVISION` (`format.ts`).
pub const LOC_SOURCE_FORMAT: &str = "packCore-exact-loc";
pub const LOC_DECODER_REVISION: &str = "packCore-loc-v2";
/// A pack of the set cannot be indexed, or a loc entry name is invalid or duplicated (TypeScript throws).
pub const LOC_SOURCE_INVALID: &str = "LOC_SOURCE_INVALID";

// ---------------------------------------------------------------------------------------------------------------
// Pack set (`packs.ts`)

/// `GAME_PACK_CODES_BY_LANGUAGE`: only the codes that differ from the app's are listed.
fn game_pack_codes(language: &str) -> Vec<&str> {
    match language {
        "de" => vec!["ge"],
        "es" => vec!["sp"],
        "ko" => vec!["kr"],
        "pt" => vec!["br"],
        "ja" => vec!["ja", "jp"],
        other => vec![other],
    }
}

/// `getVanillaLocalisationPackNames`: `local_<code>*` of the vanilla pack names, English first, then the language's
/// packs, each group in default (UTF-16) sort order.
pub fn localisation_pack_names(all_names: &[String], language: Option<&str>, use_english: bool) -> Vec<String> {
    let packs_for_code = |code: &str| {
        let prefix = format!("local_{code}");
        let mut found: Vec<String> = all_names.iter().filter(|name| name.starts_with(&prefix)).cloned().collect();
        found.sort_by(|a, b| js::cmp_utf16(a, b));
        found
    };
    let language = if use_english { "en" } else { language.filter(|l| !l.is_empty()).unwrap_or("en") };
    let mut packs = packs_for_code("en");
    if language == "en" {
        return packs;
    }
    for code in game_pack_codes(language) {
        packs.extend(packs_for_code(code));
    }
    packs
}

// ---------------------------------------------------------------------------------------------------------------
// Identity and file name (`identity.ts`)

fn json_text(game: &str, items: Vec<Json>) -> String {
    Json::Arr(vec![Json::Str(game.to_string()), Json::Arr(items)]).to_json_string()
}

/// `getVanillaLocCachePackSetKey`: SHA-1 hex of `JSON.stringify([game, packPaths.map(path.resolve)])`.
pub fn pack_set_key(game: &str, pack_paths: &[String]) -> String {
    sha1_hex(json_text(game, pack_paths.iter().map(|p| Json::Str(node_resolve(p))).collect()).as_bytes())
}

/// `getVanillaLocCacheFileName`.
pub fn cache_file_name(game: &str, pack_set_key: &str) -> String {
    format!("vanilla-loc-cache-{game}-{}.bin", &pack_set_key[..16])
}

/// `getVanillaLocCacheIdentity`: each part is `canonicalPath:size:mtimeNs:ctimeNs:dev:ino` (decimal) or
/// `<resolved>:missing`; the order of packs is part of it.
pub fn loc_cache_identity(game: &str, pack_paths: &[String]) -> String {
    let parts = pack_paths
        .iter()
        .map(|pack_path| {
            Json::Str(match canonical_file_identity(pack_path) {
                Some(f) => format!(
                    "{}:{}:{}:{}:{}:{}",
                    f.path, f.stat.size, f.stat.mtime_ns, f.stat.ctime_ns, f.stat.dev, f.stat.ino
                ),
                None => format!("{}:missing", node_resolve(pack_path)),
            })
        })
        .collect();
    sha1_hex(json_text(game, parts).as_bytes())
}

/// The stamp text: `JSON.stringify({identity, contentSha256, sourceFormat, decoderRevision, orderFingerprint})`.
pub fn stamp_text(identity: &str, content_sha256: &str, source_format: &str, decoder_revision: &str, fingerprint: &str) -> String {
    obj([
        ("identity", Json::Str(identity.into())),
        ("contentSha256", Json::Str(content_sha256.into())),
        ("sourceFormat", Json::Str(source_format.into())),
        ("decoderRevision", Json::Str(decoder_revision.into())),
        ("orderFingerprint", Json::Str(fingerprint.into())),
    ])
    .to_json_string()
}

// ---------------------------------------------------------------------------------------------------------------
// Exact source (`exactSource.ts`)

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, specta::Type)]
pub enum LocFileOrder {
    #[serde(rename = "gui")]
    Gui,
    #[serde(rename = "packIndex")]
    PackIndex,
}

#[derive(Debug)]
pub struct ExactLocPackSet {
    pub order_fingerprint: String,
    pub packs: Vec<LocPackSpec>,
}

/// `normalizePackFilePath`: `/` to `\`, runs of `\` collapsed, leading `\` dropped, trimmed.
fn normalize_pack_file_path(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        let c = if c == '/' { '\\' } else { c };
        if c == '\\' && out.ends_with('\\') {
            continue;
        }
        out.push(c);
    }
    js_trim(out.trim_start_matches('\\')).to_string()
}

fn invalid_loc_path(kind: &str, name: &str, pack_path: &str) -> CommandError {
    CommandError::new(
        LOC_SOURCE_INVALID,
        format!("{kind} LOC path {} in {pack_path}", Json::Str(name.to_string()).to_json_string()),
    )
}

/// `indexExactVanillaLocPackSet`: loc entries per pack (validated), `gui` order sorted by the collator and `packIndex`
/// order kept as in the file, and the order fingerprint. A non-ASCII loc name under `gui` order is a typed refusal.
pub fn index_exact_loc_pack_set(
    pack_paths: &[String],
    game: PackGame,
    order: LocFileOrder,
) -> Result<ExactLocPackSet, CommandError> {
    let mut packs = Vec::new();
    let mut fingerprint_parts = Vec::new();
    for pack_path in pack_paths {
        let canonical = canonical_path(pack_path);
        let reader = PackReader::open(&canonical, game, DEFAULT_MAX_INDEX_BYTES)
            .map_err(|e| CommandError::new(LOC_SOURCE_INVALID, e.0))?;
        let mut names: Vec<String> = reader
            .index()
            .entries
            .iter()
            .filter(|entry| match order {
                LocFileOrder::Gui => entry.name.ends_with(".loc"),
                LocFileOrder::PackIndex => js::lower(&entry.name).ends_with(".loc"),
            })
            .map(|entry| entry.name.clone())
            .collect();
        let mut seen = HashSet::new();
        for name in &names {
            let normalized = normalize_pack_file_path(name);
            let bytes = normalized.as_bytes();
            if normalized.is_empty()
                || name.starts_with('\\')
                || name.starts_with('/')
                || (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
                || normalized.split('\\').any(|segment| segment == "..")
            {
                return Err(invalid_loc_path("Invalid", name, pack_path));
            }
            if !seen.insert(js::lower(&normalized)) {
                return Err(invalid_loc_path("Duplicate", name, pack_path));
            }
        }
        if order == LocFileOrder::Gui {
            if let Some(name) = names.iter().find(|name| !name.is_ascii()) {
                return Err(CommandError::new(
                    COLLATION_UNSUPPORTED,
                    format!("The LOC name {name:?} has a non-ASCII character; its collation order is not reproduced in Rust"),
                ));
            }
            names.sort_by(|a, b| whmm_core::collation::compare(a, b));
        }
        fingerprint_parts.push(Json::Arr(vec![
            Json::Str(canonical.clone()),
            Json::Arr(names.iter().map(|n| Json::Str(n.clone())).collect()),
        ]));
        packs.push(LocPackSpec { path: reader.index().path.clone(), entries: names });
    }
    Ok(ExactLocPackSet {
        order_fingerprint: sha256_hex(Json::Arr(fingerprint_parts).to_json_string().as_bytes()),
        packs,
    })
}

// ---------------------------------------------------------------------------------------------------------------
// Store

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaLocCacheEnsureArgs {
    pub game: String,
    pub data_folder: String,
    /// The game's vanilla pack names (`allVanillaPackNames`); the localisation packs are chosen from them.
    pub pack_names: Vec<String>,
    /// The app's language code; absent or empty means English.
    #[serde(default)]
    #[specta(optional)]
    pub language: Option<String>,
    /// Read the English strings whatever the language is (`isUsingEnglishLocalizations`).
    #[serde(default)]
    #[specta(optional)]
    pub use_english_localizations: Option<bool>,
    /// Explicit pack paths in load order, instead of choosing from `packNames` (the path-taking callers).
    #[serde(default)]
    #[specta(optional)]
    pub pack_paths: Option<Vec<String>>,
    pub order: LocFileOrder,
    pub user_data_path: String,
    /// The captured app request generation (`buildGeneration`): a newer call supersedes older ones per userData root.
    #[specta(type = f64)]
    pub generation: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum VanillaLocCacheEnsureStatus {
    /// An existing current file (or the one confirmed earlier for this identity).
    Opened,
    Built,
    /// No data folder to take the localisation packs from.
    Unavailable,
    /// A failed build or a rejected file blocked this identity for the session.
    Abandoned,
    Cancelled,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaLocCacheEnsureResult {
    pub status: VanillaLocCacheEnsureStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub path: Option<String>,
    /// `getVanillaLocCacheIdentity` of the pack set.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub identity: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub order_fingerprint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub detail: Option<String>,
}

type Status = VanillaLocCacheEnsureStatus;
type FlagFn<'a> = &'a (dyn Fn() -> bool + Sync);

#[derive(Default)]
struct LocFlight {
    outcome: Mutex<Option<VanillaLocCacheEnsureResult>>,
    ready: Condvar,
}

#[derive(Default)]
struct LocState {
    /// `readerByIdentity`: the confirmed `.bin` path per reader key.
    confirmed: HashMap<String, String>,
    /// `abandoned`: reader keys whose build or open failed; no counter.
    abandoned: HashSet<String>,
    /// `buildsInFlight`.
    flights: HashMap<String, Arc<LocFlight>>,
}

static LOC_STATE: OnceLock<Mutex<LocState>> = OnceLock::new();

fn loc_state() -> std::sync::MutexGuard<'static, LocState> {
    LOC_STATE.get_or_init(Default::default).lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// `JSON.stringify([identity, sourceFormat, decoderRevision, orderFingerprint])`, plus the userData root (the TypeScript
/// module serves one).
fn reader_key(user_data: &str, identity: &str, fingerprint: &str) -> String {
    Json::Arr(
        [user_data, identity, LOC_SOURCE_FORMAT, LOC_DECODER_REVISION, fingerprint].map(|s| Json::Str(s.into())).to_vec(),
    )
    .to_json_string()
}

fn result(status: Status, identity: Option<&str>, fingerprint: Option<&str>, detail: Option<String>) -> VanillaLocCacheEnsureResult {
    VanillaLocCacheEnsureResult {
        status,
        path: None,
        identity: identity.map(str::to_string),
        order_fingerprint: fingerprint.map(str::to_string),
        detail,
    }
}

fn confirmed(path: &str, status: Status, identity: &str, fingerprint: &str) -> VanillaLocCacheEnsureResult {
    VanillaLocCacheEnsureResult {
        path: Some(path.to_string()),
        ..result(status, Some(identity), Some(fingerprint), None)
    }
}

/// `openIfCurrent`: the stamp matches, `contentSha256` is 64 lower-case hex and equals the SHA-256 of the whole file,
/// and the file opens. Any failure is a miss.
fn open_if_current(bin: &str, stamp: &str, identity: &str, fingerprint: &str) -> Option<VanillaLocCache> {
    let stamp: serde_json::Value = serde_json::from_slice(&std::fs::read(stamp).ok()?).ok()?;
    let field = |name: &str| stamp.get(name).and_then(|v| v.as_str());
    let content = field("contentSha256")?;
    if field("identity") != Some(identity)
        || field("sourceFormat") != Some(LOC_SOURCE_FORMAT)
        || field("decoderRevision") != Some(LOC_DECODER_REVISION)
        || field("orderFingerprint") != Some(fingerprint)
        || content.len() != 64
        || !content.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return None;
    }
    if sha256_hex(&std::fs::read(bin).ok()?) != content {
        return None;
    }
    VanillaLocCache::open_path(Path::new(bin)).ok()
}

fn confirm(registry: &CacheRegistry, bin: &str, reader: VanillaLocCache, key: &str) {
    registry.insert(
        registry_key(bin),
        Entry { reader: Reader::Loc(Arc::new(reader)), stamp: file_stamp(Path::new(bin)), identity: None, index_identity: None },
    );
    loc_state().confirmed.insert(key.to_string(), bin.to_string());
}

/// What a build ended as.
enum Built {
    Reader(VanillaLocCache),
    Cancelled,
    Failed(String),
}

#[allow(clippy::too_many_arguments)]
fn build_and_publish(
    args: &VanillaLocCacheEnsureArgs,
    game: PackGame,
    pack_set: &ExactLocPackSet,
    pack_paths: &[String],
    identity: &str,
    bin: &str,
    stamp: &str,
    registry: &CacheRegistry,
    cancelled: FlagFn,
) -> Built {
    let generation_ok = || !cancelled() && wdbc_generation_current(&args.user_data_path, args.generation);
    let stopped = || !generation_ok() || loc_cache_identity(&args.game, pack_paths) != identity;
    if stopped() {
        return Built::Cancelled;
    }
    let cancel_flag = std::sync::atomic::AtomicBool::new(false);
    let finished = std::sync::atomic::AtomicBool::new(false);
    let built = std::thread::scope(|scope| {
        // `buildVanillaLocCacheExact`: poll every 100 ms and cancel the native build once it is superseded or a pack changed.
        scope.spawn(|| {
            let mut waited = std::time::Duration::ZERO;
            while !finished.load(std::sync::atomic::Ordering::Relaxed) {
                std::thread::sleep(std::time::Duration::from_millis(5));
                waited += std::time::Duration::from_millis(5);
                if waited >= CANCEL_POLL {
                    waited = std::time::Duration::ZERO;
                    if stopped() {
                        cancel_flag.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                }
            }
        });
        let built = build_vanilla_loc_cache(game, &pack_set.packs, None, &cancel_flag);
        finished.store(true, std::sync::atomic::Ordering::Relaxed);
        built
    });
    let output = match built {
        Ok(output) => output,
        Err(LocBuildError::Canceled) => return Built::Cancelled,
        Err(LocBuildError::Failed(message)) => return if stopped() { Built::Cancelled } else { Built::Failed(message) },
    };
    if stopped() {
        return Built::Cancelled;
    }
    let bytes = output.bytes;
    let stamp_bytes =
        stamp_text(identity, &sha256_hex(&bytes), LOC_SOURCE_FORMAT, LOC_DECODER_REVISION, &pack_set.order_fingerprint);

    if let Some(parent) = Path::new(bin).parent() {
        if let Err(error) = std::fs::create_dir_all(parent) {
            return Built::Failed(format!("Cannot create {}: {error}", parent.display()));
        }
    }
    // `publishCacheFiles`: the `.bin` first (its registry handle closed, the build still current under the state lock),
    // then the `.bin.id`.
    let declined = std::cell::Cell::new(false);
    let mut fs = GuardedRename(|from: &Path, to: &Path| {
        // Windows will not rename over a handle that does not share DELETE; the registry may hold the old file.
        registry.release(&registry_key(bin));
        let state = wdbc_state();
        let current = !cancelled()
            && state.latest.get(&args.user_data_path).is_none_or(|latest| *latest <= args.generation)
            && loc_cache_identity(&args.game, pack_paths) == identity;
        if !current {
            declined.set(true);
            return Err(std::io::Error::other("publish declined"));
        }
        let renamed = std::fs::rename(from, to);
        drop(state);
        renamed
    });
    // As the TypeScript store: no fsync. A torn file fails the whole-file hash and is rebuilt.
    match whmm_core::fs_safe::write_file_streaming_opt_with(&mut fs, Path::new(bin), false, |sink| sink(&bytes)) {
        Ok(()) => {}
        Err(_) if declined.get() => return Built::Cancelled,
        Err(error) => return Built::Failed(format!("Cannot publish {bin}: {error}")),
    }
    if let Err(error) =
        whmm_core::fs_safe::write_file_streaming_opt_with(&mut whmm_core::fs_safe::RealFs, Path::new(stamp), false, |sink| {
            sink(stamp_bytes.as_bytes())
        })
    {
        return Built::Failed(format!("Cannot publish {stamp}: {error}"));
    }
    match VanillaLocCache::open_path(Path::new(bin)) {
        Ok(reader) => Built::Reader(reader),
        Err(_) => {
            // The builder and reader disagree about the format; building it again cannot help.
            log::info!("vanilla loc cache: rejected the file it had just written");
            Built::Failed("The cache was rejected right after it was written".to_string())
        }
    }
}

/// Removes the flight when the leader ends, however it ends, and wakes its followers.
struct LeaderGuard<'a> {
    key: &'a str,
    flight: Arc<LocFlight>,
}

impl Drop for LeaderGuard<'_> {
    fn drop(&mut self) {
        {
            let mut state = loc_state();
            if state.flights.get(self.key).is_some_and(|flight| Arc::ptr_eq(flight, &self.flight)) {
                state.flights.remove(self.key);
            }
        }
        let mut outcome = self.flight.outcome.lock().unwrap_or_else(|p| p.into_inner());
        if outcome.is_none() {
            *outcome = Some(result(Status::Failed, None, None, Some("The cache build did not finish".into())));
        }
        drop(outcome);
        self.flight.ready.notify_all();
    }
}

/// `openOrBuildVanillaLocCache`, returning the confirmed path and identity. Rust is the only writer of the `.bin` and
/// its `.bin.id`.
pub(crate) fn ensure_loc_cache(
    args: &VanillaLocCacheEnsureArgs,
    registry: &CacheRegistry,
    cancelled: FlagFn,
) -> Result<VanillaLocCacheEnsureResult, CommandError> {
    let game = PackGame::from_id(&args.game)
        .ok_or_else(|| CommandError::invalid_args(format!("Unsupported game {}", args.game)))?;
    wdbc_register_generation(&args.user_data_path, args.generation);
    let superseded = |detail: &str| result(Status::Cancelled, None, None, Some(detail.to_string()));
    if cancelled() {
        return Ok(superseded("Cancelled"));
    }

    let pack_paths: Vec<String> = match &args.pack_paths {
        Some(paths) => paths.clone(),
        None => {
            if args.data_folder.is_empty() {
                return Ok(result(Status::Unavailable, None, None, None));
            }
            localisation_pack_names(&args.pack_names, args.language.as_deref(), args.use_english_localizations == Some(true))
                .iter()
                .map(|name| node_resolve(&format!("{}{}{name}", args.data_folder, std::path::MAIN_SEPARATOR)))
                .collect()
        }
    };
    let pack_set = index_exact_loc_pack_set(&pack_paths, game, args.order)?;
    let fingerprint = pack_set.order_fingerprint.clone();
    let identity = loc_cache_identity(&args.game, &pack_paths);
    let key = reader_key(&args.user_data_path, &identity, &fingerprint);
    let bin = Path::new(&args.user_data_path)
        .join(cache_file_name(&args.game, &pack_set_key(&args.game, &pack_paths)))
        .to_string_lossy()
        .into_owned();
    let stamp = format!("{bin}.id");

    loop {
        if !wdbc_generation_current(&args.user_data_path, args.generation) {
            return Ok(superseded("A newer generation superseded this request"));
        }
        let (flight, leader) = {
            let mut state = loc_state();
            // A reader confirmed earlier is returned while the registry still holds it.
            if let Some(path) = state.confirmed.get(&key).cloned() {
                if registry.get(&registry_key(&path)).is_some_and(|e| matches!(e.reader, Reader::Loc(_))) {
                    return Ok(confirmed(&path, Status::Opened, &identity, &fingerprint));
                }
                state.confirmed.remove(&key);
            }
            if state.abandoned.contains(&key) {
                return Ok(result(Status::Abandoned, Some(&identity), Some(&fingerprint), None));
            }
            match state.flights.get(&key) {
                Some(flight) => (flight.clone(), false),
                None => {
                    let flight = Arc::new(LocFlight::default());
                    state.flights.insert(key.clone(), flight.clone());
                    (flight, true)
                }
            }
        };
        if !leader {
            let mut outcome = flight.outcome.lock().unwrap_or_else(|p| p.into_inner());
            while outcome.is_none() {
                if cancelled() {
                    return Ok(superseded("Cancelled"));
                }
                outcome = flight.ready.wait_timeout(outcome, CANCEL_POLL).unwrap_or_else(|p| p.into_inner()).0;
            }
            let shared = outcome.clone().expect("checked above");
            drop(outcome);
            // A build another generation cancelled says nothing about this request: take it over.
            if shared.status == Status::Cancelled
                && wdbc_generation_current(&args.user_data_path, args.generation)
                && !cancelled()
            {
                continue;
            }
            return Ok(shared);
        }

        let guard = LeaderGuard { key: &key, flight };
        let outcome = lead_loc_cache(args, game, &pack_set, &pack_paths, &identity, &key, &bin, &stamp, registry, cancelled);
        *guard.flight.outcome.lock().unwrap_or_else(|p| p.into_inner()) = Some(outcome.clone());
        return Ok(outcome);
    }
}

#[allow(clippy::too_many_arguments)]
fn lead_loc_cache(
    args: &VanillaLocCacheEnsureArgs,
    game: PackGame,
    pack_set: &ExactLocPackSet,
    pack_paths: &[String],
    identity: &str,
    key: &str,
    bin: &str,
    stamp: &str,
    registry: &CacheRegistry,
    cancelled: FlagFn,
) -> VanillaLocCacheEnsureResult {
    let fingerprint = pack_set.order_fingerprint.as_str();
    if let Some(reader) = open_if_current(bin, stamp, identity, fingerprint) {
        confirm(registry, bin, reader, key);
        return confirmed(bin, Status::Opened, identity, fingerprint);
    }
    match build_and_publish(args, game, pack_set, pack_paths, identity, bin, stamp, registry, cancelled) {
        Built::Reader(reader) => {
            // A cancel after the publish still leaves a current file; it is only not confirmed.
            if cancelled() || !wdbc_generation_current(&args.user_data_path, args.generation) {
                return result(Status::Cancelled, Some(identity), Some(fingerprint), None);
            }
            confirm(registry, bin, reader, key);
            confirmed(bin, Status::Built, identity, fingerprint)
        }
        Built::Cancelled => result(Status::Cancelled, Some(identity), Some(fingerprint), None),
        Built::Failed(message) => {
            log::info!("vanilla loc cache: could not build: {message}");
            loc_state().abandoned.insert(key.to_string());
            result(Status::Failed, Some(identity), Some(fingerprint), Some(message))
        }
    }
}

/// Ensures the vanilla localisation cache (`WLCC` v4) for a pack set and returns the confirmed path and identity. Rust
/// is the only writer of the `.bin` and its `.bin.id`. No progress events (the TypeScript store reports none). Cancel
/// the request (or send a newer generation) to stop it.
#[specta::specta]
pub async fn vanilla_loc_cache_ensure(
    ctx: CommandContext,
    args: VanillaLocCacheEnsureArgs,
) -> Result<VanillaLocCacheEnsureResult, CommandError> {
    let backend = ctx.backend().clone();
    let state = backend.clone();
    backend.spawn_heavy(move || ensure_loc_cache(&args, &state.shared.caches, &|| ctx.is_cancelled())).await?
}

#[cfg(any(test, feature = "test-harness"))]
pub fn commands() -> Vec<Command> {
    collect_commands![vanilla_loc_cache_ensure]
}
