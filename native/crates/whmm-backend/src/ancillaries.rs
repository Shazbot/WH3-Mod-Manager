//! The Ancillaries tab data on Rust (S3d-1): a model kept in backend state keyed by its signature, and the commands that
//! build and query it. The builders live in `whmm-features` (`ancillaries::*`); this module is the adapter: argument
//! mapping, the vanilla readers from the F2 registry, the vanilla core disk cache, the finished model cache, the icon
//! plan and cancellation.
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use whmm_core::pack::PackGame;
use whmm_core::vanilla_pack_index::{FirstPackPathByName, PackIndexIdentity};
use whmm_features::ancillaries::assemble::{build_data, merge, tables_of, AncillariesData, Merged};
use whmm_features::ancillaries::cache as core_cache;
use whmm_features::ancillaries::extract::{Source, ANCILLARY_TABLE_SPECS};
use whmm_features::ancillaries::model_cache::{self, IconBytes, PackedTables};
use whmm_features::ancillaries::pending::{apply_pending, validate_rows, AncillariesPendingRows, AncillariesRowIssue};
use whmm_features::ancillaries::view::{build_catalog, build_detail, wanted_icon_paths, AncillariesCatalog, AncillaryDetail, IconUrls};
use whmm_features::cache::{schema_hash, PackIdentity};
use whmm_features::icons::{normalize_icon_path, IconLoad, IconLocator, ModIconFiles};
use whmm_features::input::{read_pack_locs, read_pack_locs_exact, read_tables, SortedPack};
use whmm_features::skills::cache::CoreKey;
use whmm_features::unit_viewer::extract::Chunk;

use crate::visuals_session::mime_type;
use crate::backend::CommandContext;
#[cfg(any(test, feature = "test-harness"))]
use crate::collect_commands;
use crate::compat::load_schema;
use crate::error::CommandError;
#[cfg(any(test, feature = "test-harness"))]
use crate::registry::Command;
use crate::unit_viewer::ui_files;
use crate::vanilla_cache::{db_reader, loc_reader};
use crate::vanilla_pack_cache::{degraded_for, degraded_model_hits, resolve_index, VanillaPackIndexArg};

/// No model was built yet.
pub const ANCILLARIES_MODEL_MISSING: &str = "ANCILLARIES_MODEL_MISSING";
/// The model in memory was built for another signature than the one asked for.
pub const ANCILLARIES_MODEL_STALE: &str = "ANCILLARIES_MODEL_STALE";

/// What the backend keeps between commands: the latest model only.
#[derive(Default)]
pub(crate) struct AncillariesState {
    model: Mutex<Option<Arc<AncillariesModel>>>,
}

impl AncillariesState {
    /// Drops the model (the next build starts empty).
    pub(crate) fn clear(&self) {
        *self.model.lock().expect("model lock") = None;
    }
}

/// The merged table files: in memory after a build, still compressed after a model cache hit (only pending rows need
/// them).
struct LazyTables {
    cell: OnceLock<Option<Vec<Vec<Chunk>>>>,
    packed: Option<PackedTables>,
}

impl LazyTables {
    fn built(tables: Vec<Vec<Chunk>>) -> Self {
        let cell = OnceLock::new();
        let _ = cell.set(Some(tables));
        LazyTables { cell, packed: None }
    }

    fn packed(packed: PackedTables) -> Self {
        LazyTables { cell: OnceLock::new(), packed: Some(packed) }
    }

    fn get(&self) -> Option<&Vec<Vec<Chunk>>> {
        self.cell.get_or_init(|| self.packed.as_ref().and_then(PackedTables::decode)).as_ref()
    }
}

pub(crate) struct AncillariesModel {
    signature: String,
    data: AncillariesData,
    /// The base texts the data was built with (the captured entries of every source).
    localizations: HashMap<String, String>,
    origins: HashMap<String, String>,
    tables: LazyTables,
    /// The icons that were loaded (normalised paths).
    loaded: HashSet<String>,
    icons: Vec<IconBytes>,
    /// The identity (size and mtime) each pack of the icon plan had when its icons were read, by pack path. A later
    /// build reuses the bytes of an icon whose pack path is the same and whose pack has the same identity.
    icon_pack_ids: HashMap<String, PackIdentity>,
    build: AncillariesBuildResult,
    /// The index identity this model was built for while it was unconfirmed (a degraded model).
    degraded_for: Option<PackIndexIdentity>,
}

/// The bytes of the icons of `plan` that `previous` already holds: the same normalised path, read out of the same pack
/// path, whose pack identity did not change since (a pack no longer on disk never matches). Keyed by normalised path.
fn reusable_icons(
    previous: Option<&AncillariesModel>,
    plan: &[IconLoad],
    now: &HashMap<String, Option<PackIdentity>>,
) -> HashMap<String, Arc<[u8]>> {
    let Some(previous) = previous else { return HashMap::new() };
    let old_pack: HashMap<String, &str> =
        previous.build.icon_load_plan.iter().map(|l| (normalize_icon_path(&l.path), l.pack_path.as_str())).collect();
    let old_bytes: HashMap<String, &Arc<[u8]>> = previous.icons.iter().map(|i| (normalize_icon_path(&i.path), &i.bytes)).collect();
    let mut out = HashMap::new();
    for load in plan {
        let key = normalize_icon_path(&load.path);
        let (Some(&pack), Some(&bytes)) = (old_pack.get(&key), old_bytes.get(&key)) else { continue };
        let unchanged = pack == load.pack_path
            && matches!((previous.icon_pack_ids.get(pack), now.get(pack)), (Some(old), Some(Some(new))) if old == new);
        if unchanged {
            out.insert(key, bytes.clone());
        }
    }
    out
}

/// The identity of every pack the plan reads from.
fn identities_of_plan(plan: &[IconLoad]) -> HashMap<String, Option<PackIdentity>> {
    let mut ids: HashMap<String, Option<PackIdentity>> = HashMap::new();
    for load in plan {
        if !ids.contains_key(&load.pack_path) {
            ids.insert(load.pack_path.clone(), PackIdentity::of(&load.pack_path));
        }
    }
    ids
}

fn known_identities(ids: HashMap<String, Option<PackIdentity>>) -> HashMap<String, PackIdentity> {
    ids.into_iter().filter_map(|(path, id)| id.map(|id| (path, id))).collect()
}

/// Model cache writes in flight (they run off the build's path; tests wait for them).
pub(crate) static PENDING_MODEL_SAVES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Writes the finished model to its cache file on a thread of its own, unless a newer build replaced it meanwhile.
fn save_model_in_background(backend: &crate::backend::Backend, model: Arc<AncillariesModel>, path: String, app_version: String) {
    use std::sync::atomic::Ordering;
    // A degraded model (built without the index it should have had) is never written.
    if model.degraded_for.is_some() {
        return;
    }
    PENDING_MODEL_SAVES.fetch_add(1, Ordering::SeqCst);
    let backend = backend.clone();
    std::thread::spawn(move || {
        let current = backend.shared.ancillaries.model.lock().expect("ancillaries lock").as_ref().map(|m| m.signature.clone());
        if current.as_deref() == Some(model.signature.as_str()) {
            if let Some(tables) = model.tables.get() {
                if let Err(e) = model_cache::save(
                    &path,
                    &model.signature,
                    &app_version,
                    &model.data,
                    &model.localizations,
                    &model.origins,
                    tables,
                    &model.build.icon_load_plan,
                    &model.icons,
                ) {
                    log::warn!("ancillaries: cannot write {path}: {e}");
                }
            }
        }
        PENDING_MODEL_SAVES.fetch_sub(1, Ordering::SeqCst);
        crate::backend::collect_allocator_later();
    });
}

fn model_for(ctx: &CommandContext, signature: &str) -> Result<Arc<AncillariesModel>, CommandError> {
    let model = ctx.backend().shared.ancillaries.model.lock().expect("ancillaries lock").clone();
    match model {
        None => Err(CommandError::new(ANCILLARIES_MODEL_MISSING, "The ancillaries data was not built yet")),
        Some(m) if m.signature != signature => Err(CommandError::new(
            ANCILLARIES_MODEL_STALE,
            "The ancillaries data was rebuilt for other mods; build it again",
        )),
        Some(m) => Ok(m),
    }
}

// ---------------------------------------------------------------------------------------------------------------
// ancillaries_build

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AncillariesModArg {
    pub path: String,
    #[serde(default)]
    #[specta(optional)]
    pub load_order: Option<f64>,
    #[serde(default)]
    #[specta(optional)]
    pub last_changed_local: Option<f64>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AncillariesBuildArgs {
    /// Game id (`wh3`, `wh2`, ...).
    pub game: String,
    /// Part of the signature: the loc language the texts come from.
    pub language: String,
    /// `schema_<game>.json.zst`.
    pub schema_path: String,
    /// The game's `db.pack`.
    pub db_pack_path: String,
    /// The vanilla packs the tables are read from, in load order; `db.pack` alone when empty.
    #[serde(default)]
    pub vanilla_table_pack_paths: Vec<String>,
    #[serde(default)]
    #[specta(optional)]
    pub vanilla_db_cache_path: Option<String>,
    /// The vanilla loc cache (`WLCC`); without it only the mods' texts exist. Its identity is part of the signature.
    #[serde(default)]
    #[specta(optional)]
    pub vanilla_loc_cache_path: Option<String>,
    /// The vanilla pack index (`WVPI`) the icons are located with: null when none can exist; with an identity but no
    /// confirmed file (or one that does not hold that identity) the vanilla UI packs are scanned and the model is
    /// "degraded".
    pub vanilla_pack_index: Option<VanillaPackIndexArg>,
    /// Every vanilla pack path in load order (the WVPI answers with pack names, these give the paths).
    #[serde(default)]
    pub vanilla_pack_paths: Vec<String>,
    /// Enabled mods in the REVERSE of `sortByNameAndLoadOrder` (the order the TypeScript build used): rows and texts
    /// are applied in this order and the last listed wins, so the first sorted mod wins everything.
    pub mods: Vec<AncillariesModArg>,
    /// The finished model cache file (one entry, the latest signature).
    pub model_cache_path: String,
    /// Answer only from memory or the model cache: a miss answers `ready: false` without any table work.
    #[serde(default)]
    #[specta(optional)]
    pub cache_only: Option<bool>,
    /// The vanilla core cache file.
    pub cache_path: String,
    /// Stored in the cache keys; a cache of another app version is ignored.
    pub app_version: String,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AncillariesBuildResult {
    /// Identifies the model; every other command passes it back.
    pub signature: String,
    /// `false` only for a `cacheOnly` build that missed: nothing was built and `signature` is empty.
    pub ready: bool,
    /// Whether the finished model came from its disk cache (no table was read).
    pub model_from_cache: bool,
    /// Whether the vanilla core came from the disk cache.
    pub core_from_cache: bool,
    /// The icons that exist: read each `path` out of `packPath` (the last pack holding it wins).
    pub icon_load_plan: Vec<IconLoad>,
    /// The icon registry generation the icon URLs of this build carry. The backend registers the bytes of the icons the
    /// plan names that could be read (a model cache hit opens no pack) before it answers.
    pub icon_generation: u32,
    /// Built while the vanilla pack index was unconfirmed (never saved to the model cache; false for a model loaded
    /// from disk and for a not-ready `cacheOnly` result).
    pub degraded: bool,
}

struct ModRead {
    source: Source,
    ui_files: Vec<String>,
}

fn signature_of(
    args: &AncillariesBuildArgs,
    schema_hash: &str,
    db: &PackIdentity,
    loc: Option<&PackIdentity>,
    mods: &[Option<PackIdentity>],
) -> String {
    let mods: Vec<serde_json::Value> = args
        .mods
        .iter()
        .zip(mods)
        .map(|(m, id)| {
            serde_json::json!({
                "path": m.path,
                "loadOrder": m.load_order,
                "lastChangedLocal": m.last_changed_local,
                "size": id.as_ref().map(|i| i.size),
                "mtimeMs": id.as_ref().map(|i| i.mtime_ms),
            })
        })
        .collect();
    serde_json::json!({
        "feature": "ancillaries",
        "game": args.game,
        "language": args.language,
        "schema": schema_hash,
        "db": { "size": db.size, "mtimeMs": db.mtime_ms },
        "loc": loc.map(|l| serde_json::json!({ "size": l.size, "mtimeMs": l.mtime_ms })),
        "mods": mods,
    })
    .to_string()
}

fn not_ready() -> AncillariesBuildResult {
    AncillariesBuildResult {
        signature: String::new(),
        ready: false,
        model_from_cache: false,
        core_from_cache: false,
        icon_load_plan: Vec::new(),
        icon_generation: 0,
        degraded: false,
    }
}

/// Builds the ancillaries model (vanilla core from the disk cache or the vanilla packs, then the mods in order) and
/// keeps it as the current one. A build for the signature that is already current is answered from memory.
pub async fn ancillaries_build(ctx: CommandContext, args: AncillariesBuildArgs) -> Result<AncillariesBuildResult, CommandError> {
    let mut result = ancillaries_build_inner(ctx.clone(), args).await?;
    if result.ready {
        let model = ctx.backend().shared.ancillaries.model.lock().expect("ancillaries lock").clone();
        let icons = model
            .filter(|model| model.signature == result.signature)
            .map(|model| model.icons.iter().map(|icon| (icon.path.clone(), icon.bytes.clone(), mime_type(&icon.path).to_owned())).collect())
            .unwrap_or_default();
        result.icon_generation = ctx.backend().app().register_icons(icons);
    }
    Ok(result)
}

async fn ancillaries_build_inner(ctx: CommandContext, args: AncillariesBuildArgs) -> Result<AncillariesBuildResult, CommandError> {
    let game = PackGame::from_id(&args.game)
        .ok_or_else(|| CommandError::invalid_args(format!("Unknown game {}", args.game)))?;
    let backend = ctx.backend().clone();
    backend
        .spawn_heavy(move || {
            let registry = &ctx.backend().shared.caches;
            let db_identity = PackIdentity::of(&args.db_pack_path)
                .ok_or_else(|| CommandError::internal(format!("Cannot read {}", args.db_pack_path)))?;
            // The loc cache is identified by its file name (it carries the language and a content hash), size and mtime,
            // not its folder: a moved or copied user data folder keeps the core and model caches valid.
            let loc_identity = args.vanilla_loc_cache_path.as_deref().and_then(PackIdentity::of).map(|mut identity| {
                identity.key = std::path::Path::new(&identity.key)
                    .file_name()
                    .map(|name| format!("loc-cache:{}", name.to_string_lossy()))
                    .unwrap_or(identity.key);
                identity
            });
            let mod_identities: Vec<Option<PackIdentity>> = args.mods.iter().map(|m| PackIdentity::of(&m.path)).collect();
            let schema_bytes = std::fs::read(&args.schema_path)
                .map_err(|e| CommandError::invalid_args(format!("Cannot read schema {}: {e}", args.schema_path)))?;
            let hash = schema_hash(&schema_bytes);
            let signature = signature_of(&args, &hash, &db_identity, loc_identity.as_ref(), &mod_identities);
            let previous: Option<Arc<AncillariesModel>> = ctx.backend().shared.ancillaries.model.lock().expect("ancillaries lock").clone();
            let arg = args.vanilla_pack_index.as_ref();
            let cache_only = args.cache_only == Some(true);
            let mut resolved = None;
            // A good model answers every call; a degraded one is looked at only after the disk model.
            let mut degraded_model = None;
            if let Some(model) = previous.as_ref().filter(|m| m.signature == signature) {
                match model.degraded_for {
                    None => return Ok(model.build.clone()),
                    Some(_) => degraded_model = Some(model.clone()),
                }
            }
            // The finished model on disk: no table, schema or vanilla reader is touched on a hit.
            if let Some(cached) = model_cache::load(&args.model_cache_path, &signature, &args.app_version) {
                let icon_pack_ids = known_identities(identities_of_plan(&cached.icon_load_plan));
                let result = AncillariesBuildResult {
                    signature: signature.clone(),
                    ready: true,
                    model_from_cache: true,
                    core_from_cache: false,
                    icon_load_plan: cached.icon_load_plan,
                    icon_generation: 0,
                    degraded: false,
                };
                let model = AncillariesModel {
                    signature,
                    icon_pack_ids,
                    data: cached.data,
                    localizations: cached.localizations,
                    origins: cached.origins,
                    tables: LazyTables::packed(cached.tables),
                    loaded: cached.icons.iter().map(|i| normalize_icon_path(&i.path)).collect(),
                    icons: cached.icons,
                    build: result.clone(),
                    degraded_for: None,
                };
                ctx.check_cancelled()?;
                *ctx.backend().shared.ancillaries.model.lock().expect("ancillaries lock") = Some(Arc::new(model));
                return Ok(result);
            }
            if let Some(model) = &degraded_model {
                let built_for = model.degraded_for.as_ref().expect("degraded model");
                if degraded_model_hits(registry, built_for, arg, cache_only, &mut resolved) {
                    return Ok(model.build.clone());
                }
            }
            if cache_only {
                return Ok(not_ready());
            }
            let schema = load_schema(&args.schema_path)?;
            let vanilla_db = args.vanilla_db_cache_path.as_deref().and_then(|p| db_reader(registry, p).ok());
            let vanilla_loc = args.vanilla_loc_cache_path.as_deref().and_then(|p| loc_reader(registry, p).ok());
            let used = resolved.unwrap_or_else(|| resolve_index(registry, arg));
            let degraded = degraded_for(arg, &used);
            let index = used.index().cloned();

            // The vanilla core: disk cache, else the vanilla packs and the vanilla loc.
            let table_packs: Vec<String> = if args.vanilla_table_pack_paths.is_empty() {
                vec![args.db_pack_path.clone()]
            } else {
                args.vanilla_table_pack_paths.clone()
            };
            let identities: Option<Vec<PackIdentity>> = table_packs
                .iter()
                .map(|p| PackIdentity::of(p))
                .chain(args.vanilla_loc_cache_path.as_ref().map(|_| loc_identity.clone()))
                .collect();
            let key = identities.as_ref().map(|ids| CoreKey::new(&args.game, &args.app_version, &hash, ids));
            let cached = key.as_ref().and_then(|k| core_cache::load(&args.cache_path, k));
            let core_from_cache = cached.is_some();
            let vanilla_source: Source = match cached {
                Some(core) => core,
                None => {
                    let mut source = Source::default();
                    for path in &table_packs {
                        ctx.check_cancelled()?;
                        let pack = SortedPack::open(path, game)
                            .map_err(|e| CommandError::internal(format!("Failed to read the vanilla ancillary tables: {e}")))?;
                        source.apply_pack(read_tables(&pack, &ANCILLARY_TABLE_SPECS, &schema, vanilla_db.as_deref()), None);
                    }
                    // an empty vanilla text is kept: the TypeScript's `trie.get` returns it and the detail's
                    // `explanation` / `colourText` serialise as `""` (real data: 2,469 explanations in vanilla)
                    let get = |key: &str| vanilla_loc.as_ref().and_then(|v| v.get(key).ok().flatten());
                    source.capture(&get, None);
                    if let Some(key) = &key {
                        if let Err(e) = core_cache::save(&args.cache_path, key, &source) {
                            log::warn!("ancillaries: cannot write {}: {e}", args.cache_path);
                        }
                    }
                    source
                }
            };
            ctx.check_cancelled()?;

            // The mods, read in parallel; each captures the texts its own rows and loc table can need.
            let reads: Vec<Result<ModRead, CommandError>> = args
                .mods
                .par_iter()
                .map(|m| {
                    if ctx.is_cancelled() {
                        return Err(CommandError::cancelled());
                    }
                    Ok(match SortedPack::open(&m.path, game) {
                        Ok(pack) => {
                            let mut source = Source::default();
                            source.apply_pack(read_tables(&pack, &ANCILLARY_TABLE_SPECS, &schema, None), Some(&m.path));
                            let exact = read_pack_locs_exact(&pack);
                            let entries = read_pack_locs(&pack);
                            // `getLoc` of a mod is its own trie: a stored empty text is returned
                            source.capture(&|key: &str| exact.get(key).cloned(), Some(&entries));
                            ModRead { source, ui_files: ui_files(&pack) }
                        }
                        Err(message) => {
                            // like `readPack`: an unreadable pack is an empty one
                            log::warn!("ancillaries: {message}");
                            ModRead { source: Source::default(), ui_files: Vec::new() }
                        }
                    })
                })
                .collect();
            let mut mod_icons: Vec<ModIconFiles> = Vec::new();
            if index.is_none() {
                // No vanilla pack index: look through the packs that can hold UI icons (lowest priority, so the mods
                // still win), like the skills, tech and unit viewer builds.
                for path in &args.vanilla_pack_paths {
                    let name = std::path::Path::new(path)
                        .file_name()
                        .map(|n| n.to_string_lossy().to_lowercase())
                        .unwrap_or_default();
                    let skipped = ["audio_", "models", "movies", "tile", "variants", "warmachines", "terrain"]
                        .iter()
                        .any(|prefix| name.starts_with(prefix))
                        || (name.starts_with("local_") && !name.starts_with("local_en"));
                    if skipped {
                        continue;
                    }
                    if let Ok(pack) = SortedPack::open(path, game) {
                        let files = ui_files(&pack);
                        mod_icons.push(ModIconFiles::new(path, files.iter().map(String::as_str)));
                    }
                }
            }
            let mut mod_sources: Vec<Source> = Vec::new();
            for (m, read) in args.mods.iter().zip(reads) {
                let read = read?;
                mod_icons.push(ModIconFiles::new(&m.path, read.ui_files.iter().map(String::as_str)));
                mod_sources.push(read.source);
            }
            let merged = merge(vanilla_source, mod_sources);
            let data = {
                let get = |key: &str| merged.localizations.get(key).cloned();
                build_data(&tables_of(&merged.tables), &get, &merged.origins)
            };
            ctx.check_cancelled()?;

            // The icon plan (the last pack holding a path wins, mods after vanilla) and the bytes.
            let wanted = wanted_icon_paths(&data);
            let by_name = FirstPackPathByName::new(&args.vanilla_pack_paths);
            let vanilla_lookup = |path: &str| by_name.first_pack_holding(index.as_ref()?, path);
            let locator = IconLocator { vanilla: &vanilla_lookup, mods: &mod_icons };
            let plan = locator.plan(&wanted);
            // Icons the previous model holds out of an unchanged pack are not read again; only the rest is.
            let pack_ids = identities_of_plan(&plan);
            let mut bytes_of = reusable_icons(previous.as_deref(), &plan, &pack_ids);
            let mut by_pack: Vec<(String, Vec<&IconLoad>)> = Vec::new();
            let mut pack_slot: HashMap<&str, usize> = HashMap::new();
            for load in plan.iter().filter(|l| !bytes_of.contains_key(&normalize_icon_path(&l.path))) {
                let slot = *pack_slot.entry(load.pack_path.as_str()).or_insert_with(|| {
                    by_pack.push((load.pack_path.clone(), Vec::new()));
                    by_pack.len() - 1
                });
                by_pack[slot].1.push(load);
            }
            for (pack_path, loads) in &by_pack {
                ctx.check_cancelled()?;
                let Ok(pack) = SortedPack::open(pack_path, game) else { continue };
                let wanted: HashSet<&str> = loads.iter().map(|l| l.path.as_str()).collect();
                bytes_of.extend(pack.read_files_normalized(&wanted).into_iter().map(|(path, bytes)| (path, bytes.into())));
            }
            let mut icons: Vec<IconBytes> = Vec::new();
            for load in &plan {
                if let Some(bytes) = bytes_of.remove(&normalize_icon_path(&load.path)) {
                    icons.push(IconBytes { path: load.path.clone(), bytes });
                }
            }
            let Merged { tables, localizations, origins } = merged;
            let result = AncillariesBuildResult {
                signature: signature.clone(),
                ready: true,
                model_from_cache: false,
                core_from_cache,
                icon_generation: 0,
                icon_load_plan: plan,
                degraded: degraded.is_some(),
            };
            let model = Arc::new(AncillariesModel {
                signature,
                icon_pack_ids: known_identities(pack_ids),
                data,
                localizations,
                origins,
                tables: LazyTables::built(tables),
                loaded: icons.iter().map(|i| normalize_icon_path(&i.path)).collect(),
                icons,
                build: result.clone(),
                degraded_for: degraded,
            });
            ctx.check_cancelled()?;
            *ctx.backend().shared.ancillaries.model.lock().expect("ancillaries lock") = Some(model.clone());
            save_model_in_background(ctx.backend(), model, args.model_cache_path.clone(), args.app_version.clone());
            Ok::<_, CommandError>(result)
        })
        .await?
}

// ---------------------------------------------------------------------------------------------------------------
// ancillaries_catalog, ancillaries_detail

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AncillariesCatalogArgs {
    pub signature: String,
    /// The icon asset generation the URLs carry (a cache buster owned by the caller).
    pub icon_generation: u32,
    /// The rows the user has added or edited, by table (see `docs/NATIVE.md`); the model itself is never changed.
    #[serde(default)]
    #[specta(optional)]
    pub pending_rows: Option<AncillariesPendingRows>,
}

/// The data the pending rows give (a derived copy), or `None` when the base data applies.
fn derived(model: &AncillariesModel, pending: Option<&AncillariesPendingRows>) -> Result<Option<AncillariesData>, CommandError> {
    let Some(pending) = pending.filter(|p| !p.0.is_empty()) else { return Ok(None) };
    let tables = model
        .tables
        .get()
        .ok_or_else(|| CommandError::internal("The cached ancillaries model holds damaged tables"))?;
    Ok(apply_pending(&tables_of(tables), &model.localizations, &model.origins, pending))
}

/// `getAncillariesCatalog` without the session fields main adds (`dbPackPath`, `tableSchemas`, `moddersPrefix`).
pub async fn ancillaries_catalog(ctx: CommandContext, args: AncillariesCatalogArgs) -> Result<AncillariesCatalog, CommandError> {
    let model = model_for(&ctx, &args.signature)?;
    let backend = ctx.backend().clone();
    backend
        .spawn_cpu(move || {
            ctx.check_cancelled()?;
            let data = derived(&model, args.pending_rows.as_ref())?;
            let icons = IconUrls { loaded: &model.loaded, generation: args.icon_generation };
            Ok(build_catalog(data.as_ref().unwrap_or(&model.data), &icons))
        })
        .await?
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AncillariesDetailArgs {
    pub signature: String,
    pub icon_generation: u32,
    pub key: String,
    #[serde(default)]
    #[specta(optional)]
    pub pending_rows: Option<AncillariesPendingRows>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AncillariesDetailResult {
    /// `null` for an unknown key. Without the ability tooltips (main adds them) and without the catalog.
    pub detail: Option<AncillaryDetail>,
    /// Problems with the pending rows, checked against the base data; only when `pendingRows` was passed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub row_issues: Option<Vec<AncillariesRowIssue>>,
}

/// `getAncillariesDetail`: one ancillary with the pending rows applied, and the issues of the pending rows.
pub async fn ancillaries_detail(ctx: CommandContext, args: AncillariesDetailArgs) -> Result<AncillariesDetailResult, CommandError> {
    let model = model_for(&ctx, &args.signature)?;
    let backend = ctx.backend().clone();
    backend
        .spawn_cpu(move || {
            ctx.check_cancelled()?;
            let pending = args.pending_rows.as_ref();
            let data = derived(&model, pending)?;
            let icons = IconUrls { loaded: &model.loaded, generation: args.icon_generation };
            // Validated against the base data: every pending row exists in the derived data by construction.
            let row_issues = pending.map(|p| validate_rows(&model.data, p));
            let detail = build_detail(data.as_ref().unwrap_or(&model.data), &model.localizations, &args.key, pending, &icons);
            Ok(AncillariesDetailResult { detail, row_issues })
        })
        .await?
}

#[cfg(any(test, feature = "test-harness"))]
pub fn commands() -> Vec<Command> {
    collect_commands![ancillaries_build, ancillaries_catalog, ancillaries_detail]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Backend, NullSink};
    use serde_json::Value;
    use std::io::Write;

    struct Entry {
        name: &'static str,
        payload: Vec<u8>,
    }

    fn build_pack(entries: &[Entry]) -> Vec<u8> {
        let mut index = Vec::new();
        for e in entries {
            index.extend_from_slice(&(e.payload.len() as i32).to_le_bytes());
            index.push(0);
            index.extend_from_slice(e.name.as_bytes());
            index.push(0);
        }
        let mut out = Vec::new();
        out.extend_from_slice(b"PFH5");
        for n in [3i32, 0, 0, entries.len() as i32, index.len() as i32] {
            out.extend_from_slice(&n.to_le_bytes());
        }
        out.extend_from_slice(&[0xff, 0xff, 0xff, 0x7f]);
        out.extend_from_slice(&index);
        for e in entries {
            out.extend_from_slice(&e.payload);
        }
        out
    }

    fn table(types: &str, rows: &[&[&str]]) -> Vec<u8> {
        let mut out = vec![1u8];
        out.extend_from_slice(&(rows.len() as u32).to_le_bytes());
        for row in rows {
            for (ty, cell) in types.chars().zip(*row) {
                match ty {
                    'S' => {
                        out.extend_from_slice(&(cell.len() as u16).to_le_bytes());
                        out.extend_from_slice(cell.as_bytes());
                    }
                    _ => out.extend_from_slice(&cell.parse::<i32>().unwrap().to_le_bytes()),
                }
            }
        }
        out
    }

    fn loc_file(rows: &[(&str, &str)]) -> Vec<u8> {
        let units = |s: &str| -> Vec<u8> { s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect() };
        let mut out = vec![0xff, 0xfe, b'L', b'O', b'C', 0, 1, 0, 0, 0];
        out.extend_from_slice(&(rows.len() as u32).to_le_bytes());
        for (key, value) in rows {
            out.extend_from_slice(&(key.encode_utf16().count() as u16).to_le_bytes());
            out.extend_from_slice(&units(key));
            out.extend_from_slice(&(value.encode_utf16().count() as u16).to_le_bytes());
            out.extend_from_slice(&units(value));
            out.push(0);
        }
        out
    }

    const SCHEMA: &[(&str, &[(&str, &str)])] = &[
        (
            "ancillaries_tables",
            &[("key", "StringU8"), ("category", "StringU8"), ("subcategory", "StringU8"), ("type", "StringU8"), ("uniqueness_score", "I32")],
        ),
        ("ancillary_info_tables", &[("ancillary", "StringU8")]),
        ("ancillary_types_tables", &[("type", "StringU8"), ("ui_icon", "StringU8")]),
        ("ancillaries_categories_tables", &[("category", "StringU8"), ("icon_name", "StringU8"), ("sort_order", "I32")]),
        ("ancillary_to_effects_tables", &[("ancillary", "StringU8"), ("effect", "StringU8"), ("effect_scope", "StringU8"), ("value", "I32")]),
        ("effects_tables", &[("effect", "StringU8"), ("icon", "StringU8"), ("is_positive_value_good", "StringU8")]),
    ];

    fn schema_file(dir: &std::path::Path) -> String {
        let mut definitions = serde_json::Map::new();
        for (name, fields) in SCHEMA {
            let fields: Vec<Value> = fields
                .iter()
                .enumerate()
                .map(|(i, (n, t))| serde_json::json!({ "name": n, "field_type": t, "is_key": i == 0 }))
                .collect();
            definitions.insert((*name).to_string(), serde_json::json!([{ "version": 0, "fields": fields }]));
        }
        let json = serde_json::json!({ "definitions": definitions }).to_string();
        let path = dir.join("schema_wh3.json.zst");
        std::fs::write(&path, whmm_core::zstd_codec::compress(json.as_bytes(), 3).unwrap()).unwrap();
        path.to_string_lossy().into_owned()
    }

    fn write(dir: &std::path::Path, name: &str, bytes: &[u8]) -> String {
        let path = dir.join(name);
        std::fs::File::create(&path).unwrap().write_all(bytes).unwrap();
        path.to_string_lossy().into_owned()
    }

    struct World {
        dir: std::path::PathBuf,
        args: AncillariesBuildArgs,
        ui_pack: String,
    }

    /// A mod that changes anc_1 (type, score), adds `anc_new` and names anc_1.
    fn mod_pack(name: &str, new_key: &'static str, anc_1_type: &'static str, icon: Option<u8>) -> Vec<u8> {
        let mut entries = vec![
            Entry {
                name: "db\\ancillaries_tables\\mod__",
                payload: table("SSSSI", &[&["anc_1", "cat", "", anc_1_type, "5"], &[new_key, "cat", "", "t_other", "9"]]),
            },
            Entry { name: "db\\ancillary_info_tables\\mod__", payload: table("S", &[&[new_key]]) },
            Entry { name: "text\\db\\mod.loc", payload: loc_file(&[("ancillaries_onscreen_name_anc_1", name), ("ancillaries_explanation_text_anc_1", "Explained")]) },
        ];
        if let Some(byte) = icon {
            entries.push(Entry { name: "ui\\campaign ui\\ancillaries\\sword.png", payload: vec![byte] });
        }
        build_pack(&entries)
    }

    fn world(tag: &str) -> World {
        let dir = std::env::temp_dir().join(format!("whmm-anc-be-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = build_pack(&[
            Entry { name: "db\\ancillaries_tables\\data__", payload: table("SSSSI", &[&["anc_1", "cat", "", "t_sword", "60"], &["anc_2", "cat", "", "t_other", "10"]]) },
            Entry { name: "db\\ancillary_info_tables\\data__", payload: table("S", &[&["anc_1"], &["anc_2"]]) },
            Entry {
                name: "db\\ancillary_types_tables\\data__",
                payload: table("SS", &[&["t_sword", "ui/campaign ui/ancillaries/sword.png"], &["t_other", "ui/campaign ui/ancillaries/other.png"]]),
            },
            Entry { name: "db\\ancillaries_categories_tables\\data__", payload: table("SSI", &[&["cat", "cat_icon", "1"]]) },
            Entry { name: "db\\effects_tables\\data__", payload: table("SSS", &[&["eff_a", "a.png", "true"], &["eff_gone", "gone.png", "true"]]) },
            Entry { name: "db\\ancillary_to_effects_tables\\data__", payload: table("SSSI", &[&["anc_1", "eff_a", "scope", "3"]]) },
        ]);
        let db_path = write(&dir, "db.pack", &db);
        let ui = build_pack(&[
            Entry { name: "ui\\campaign ui\\ancillaries\\sword.png", payload: vec![1] },
            Entry { name: "ui\\campaign ui\\ancillaries\\other.png", payload: vec![2] },
            Entry { name: "ui\\skins\\default\\cat_icon.png", payload: vec![3] },
            Entry { name: "ui\\campaign ui\\effect_bundles\\a.png", payload: vec![4] },
        ]);
        let ui_pack = write(&dir, "ui.pack", &ui);
        let mod_a = write(&dir, "mod_a.pack", &mod_pack("From A", "anc_a", "t_other", Some(9)));
        let mod_b = write(&dir, "mod_b.pack", &mod_pack("From B", "anc_b", "t_sword", None));
        let args = AncillariesBuildArgs {
            game: "wh3".into(),
            language: "en".into(),
            schema_path: schema_file(&dir),
            db_pack_path: db_path.clone(),
            vanilla_table_pack_paths: Vec::new(),
            vanilla_db_cache_path: None,
            vanilla_loc_cache_path: None,
            vanilla_pack_index: None,
            vanilla_pack_paths: vec![db_path, ui_pack.clone()],
            mods: vec![
                AncillariesModArg { path: mod_a, load_order: None, last_changed_local: Some(1.0) },
                AncillariesModArg { path: mod_b, load_order: None, last_changed_local: Some(2.0) },
            ],
            cache_path: dir.join("anc-core.bin").to_string_lossy().into_owned(),
            model_cache_path: dir.join("anc-model.bin").to_string_lossy().into_owned(),
            cache_only: None,
            app_version: "1.0.0".into(),
        };
        World { dir, args, ui_pack }
    }

    fn backend() -> Backend {
        Backend::new("1.0.0", Arc::new(NullSink))
    }

    async fn call(b: &Backend, name: &str, args: Value) -> Result<Value, CommandError> {
        let answer = b.call(name, &args.to_string(), None).await.map(|s| serde_json::from_str(&s).unwrap());
        if name == "ancillaries_build" {
            // the model cache is written after the answer, on its own thread
            while PENDING_MODEL_SAVES.load(std::sync::atomic::Ordering::SeqCst) > 0 {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        }
        answer
    }

    fn build_args_json(args: &AncillariesBuildArgs) -> Value {
        serde_json::json!({
            "game": args.game, "language": args.language,
            "schemaPath": args.schema_path, "dbPackPath": args.db_pack_path, "vanillaPackPaths": args.vanilla_pack_paths,
            "mods": args.mods.iter().map(|m| serde_json::json!({"path": m.path, "lastChangedLocal": m.last_changed_local})).collect::<Vec<_>>(),
            "cachePath": args.cache_path, "modelCachePath": args.model_cache_path, "appVersion": args.app_version,
        })
    }

    fn names(catalog: &Value) -> Vec<(String, String)> {
        catalog["ancillaries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| (a["key"].as_str().unwrap().to_string(), a["localizedName"].as_str().unwrap().to_string()))
            .collect()
    }

    fn pending_rows() -> Value {
        serde_json::json!({
            "ancillaries_tables": [{"id": "r1", "values": {"key": "anc_p", "category": "cat", "type": "t_other"}, "origin": "newAncillary"}],
            "ancillary_to_effects_tables": [{"id": "r2", "values": {"ancillary": "anc_p", "effect": "eff_a", "effect_scope": "s", "value": "2"}}],
            "__loc__": [{"id": "r3", "values": {"key": "ancillaries_onscreen_name_anc_p", "text": "Pending"}}],
        })
    }

    #[tokio::test]
    async fn build_catalog_detail_icons_and_stale_model() {
        let w = world("full");
        let b = backend();
        let missing = call(&b, "ancillaries_catalog", serde_json::json!({"signature": "x", "iconGeneration": 1})).await.unwrap_err();
        assert_eq!(missing.code, ANCILLARIES_MODEL_MISSING);

        let built = call(&b, "ancillaries_build", build_args_json(&w.args)).await.unwrap();
        assert_eq!((built["ready"].clone(), built["coreFromCache"].clone(), built["modelFromCache"].clone()), (true.into(), false.into(), false.into()));
        let signature = built["signature"].as_str().unwrap().to_string();
        // the plan: sword from mod_a (the only mod holding it), the rest from the ui pack; eff_gone has no icon file
        let plan: Vec<(&str, &str)> = built["iconLoadPlan"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| (l["path"].as_str().unwrap(), l["packPath"].as_str().unwrap()))
            .collect();
        assert_eq!(
            plan,
            [
                ("ui\\campaign ui\\ancillaries\\other.png", w.ui_pack.as_str()),
                ("ui\\campaign ui\\ancillaries\\sword.png", w.args.mods[0].path.as_str()),
                ("ui\\skins\\default\\cat_icon.png", w.ui_pack.as_str()),
                ("ui\\campaign ui\\effect_bundles\\a.png", w.ui_pack.as_str()),
            ]
        );
        let registered = crate::index_test_support::registered_icons(&b, &built);
        let bytes: Vec<(&str, &str)> = registered.iter().map(|(path, bytes)| (path.as_str(), bytes.as_str())).collect();
        assert_eq!(bytes[1], ("ui\\campaign ui\\ancillaries\\sword.png", "CQ=="));
        assert_eq!(bytes[0].1, "Ag==");
        assert_eq!(built["iconGeneration"], b.app().icon_generation());

        // both mods define anc_1: the last listed (mod_b) wins the row and the text
        let catalog = call(&b, "ancillaries_catalog", serde_json::json!({"signature": signature, "iconGeneration": 4})).await.unwrap();
        assert_eq!(
            names(&catalog),
            [("anc_2".into(), "anc_2".into()), ("anc_a".into(), "anc_a".into()), ("anc_b".into(), "anc_b".into()), ("anc_1".into(), "From B".into())]
        );
        let anc_1 = catalog["ancillaries"].as_array().unwrap().iter().find(|a| a["key"] == "anc_1").unwrap();
        assert_eq!(anc_1["type"], "t_sword");
        assert_eq!(anc_1["originPackPath"], w.args.mods[1].path.as_str());
        assert_eq!(anc_1["iconUrl"], "whmm://icon/4/ui%5Ccampaign%20ui%5Cancillaries%5Csword.png");
        assert_eq!(catalog["categories"][0]["iconUrl"], "whmm://icon/4/ui%5Cskins%5Cdefault%5Ccat_icon.png");
        let eff_gone = catalog["effects"].as_array().unwrap().iter().find(|e| e["key"] == "eff_gone").unwrap();
        assert!(eff_gone.get("iconUrl").is_none() && eff_gone["usedByAncillaries"] == false);
        assert_eq!(catalog["effectScopes"], serde_json::json!(["scope"]));
        assert_eq!(catalog["nextNumericIds"], serde_json::json!({}));
        assert!(catalog.get("dbPackPath").is_none() && catalog.get("tableSchemas").is_none());
        assert_eq!(catalog["icons"].as_array().unwrap().len(), 2);

        // detail: no catalog, no rowIssues without pending rows; the effect row and its icon
        let detail = call(&b, "ancillaries_detail", serde_json::json!({"signature": signature, "iconGeneration": 4, "key": "anc_1"})).await.unwrap();
        assert!(detail.get("catalog").is_none() && detail.get("rowIssues").is_none());
        assert_eq!(detail["detail"]["explanation"], "Explained");
        assert_eq!(detail["detail"]["effects"][0]["effectKey"], "eff_a");
        assert_eq!(detail["detail"]["effects"][0]["iconUrl"], "whmm://icon/4/ui%5Ccampaign%20ui%5Ceffect_bundles%5Ca.png");
        assert_eq!(detail["detail"]["rowValues"]["uniqueness_score"], "5");
        assert_eq!(detail["detail"]["hasInfoRow"], true);
        let none = call(&b, "ancillaries_detail", serde_json::json!({"signature": signature, "iconGeneration": 4, "key": "nope"})).await.unwrap();
        assert_eq!(none["detail"], Value::Null);

        // pending rows: applied to a derived copy, the model is untouched
        let with = call(&b, "ancillaries_catalog", serde_json::json!({"signature": signature, "iconGeneration": 4, "pendingRows": pending_rows()})).await.unwrap();
        assert!(names(&with).contains(&("anc_p".into(), "Pending".into())));
        let again = call(&b, "ancillaries_catalog", serde_json::json!({"signature": signature, "iconGeneration": 4})).await.unwrap();
        assert_eq!(again, catalog);
        let detail = call(&b, "ancillaries_detail", serde_json::json!({"signature": signature, "iconGeneration": 4, "key": "anc_p", "pendingRows": pending_rows()})).await.unwrap();
        assert_eq!(detail["detail"]["effects"][0]["isPending"], true);
        assert_eq!(detail["detail"]["effects"][0]["pendingRowId"], "r2");
        let kinds: Vec<&str> = detail["rowIssues"].as_array().unwrap().iter().map(|i| i["kind"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["missingInfoRow"]);
        let empty = call(&b, "ancillaries_detail", serde_json::json!({"signature": signature, "iconGeneration": 4, "key": "anc_1", "pendingRows": {}})).await.unwrap();
        assert_eq!(empty["rowIssues"], serde_json::json!([]));

        // the same build is answered from memory; a changed mod list rebuilds with the vanilla core from the cache
        let same = call(&b, "ancillaries_build", build_args_json(&w.args)).await.unwrap();
        assert_eq!(same["signature"], signature.as_str());
        let mut changed = w.args.clone();
        changed.mods.clear();
        let rebuilt = call(&b, "ancillaries_build", build_args_json(&changed)).await.unwrap();
        assert_eq!(rebuilt["coreFromCache"], true);
        assert_ne!(rebuilt["signature"], signature.as_str());
        let stale = call(&b, "ancillaries_catalog", serde_json::json!({"signature": signature, "iconGeneration": 1})).await.unwrap_err();
        assert_eq!(stale.code, ANCILLARIES_MODEL_STALE);
        let vanilla_only = call(&b, "ancillaries_catalog", serde_json::json!({"signature": rebuilt["signature"], "iconGeneration": 1})).await.unwrap();
        assert_eq!(names(&vanilla_only), [("anc_1".into(), "anc_1".into()), ("anc_2".into(), "anc_2".into())]);
        assert!(vanilla_only["ancillaries"][0].get("originPackPath").is_none());
        assert_eq!(vanilla_only["ancillaries"][0]["iconUrl"], "whmm://icon/1/ui%5Ccampaign%20ui%5Cancillaries%5Csword.png");

        // the order of the mods decides who wins, and it is part of the signature
        let mut reversed = w.args.clone();
        reversed.mods.reverse();
        let flipped = call(&b, "ancillaries_build", build_args_json(&reversed)).await.unwrap();
        assert_ne!(flipped["signature"], signature.as_str());
        let catalog = call(&b, "ancillaries_catalog", serde_json::json!({"signature": flipped["signature"], "iconGeneration": 1})).await.unwrap();
        let anc_1 = catalog["ancillaries"].as_array().unwrap().iter().find(|a| a["key"] == "anc_1").unwrap();
        assert_eq!(anc_1["localizedName"], "From A");
        assert_eq!(anc_1["type"], "t_other");
        // another language is another model
        let mut french = changed.clone();
        french.language = "fr".into();
        let other = call(&b, "ancillaries_build", build_args_json(&french)).await.unwrap();
        assert_ne!(other["signature"], rebuilt["signature"]);
        let _ = std::fs::remove_dir_all(&w.dir);
    }

    fn ui_pack_bytes(values: [u8; 4]) -> Vec<u8> {
        build_pack(&[
            Entry { name: "ui\\campaign ui\\ancillaries\\sword.png", payload: vec![values[0]] },
            Entry { name: "ui\\campaign ui\\ancillaries\\other.png", payload: vec![values[1]] },
            Entry { name: "ui\\skins\\default\\cat_icon.png", payload: vec![values[2]] },
            Entry { name: "ui\\campaign ui\\effect_bundles\\a.png", payload: vec![values[3]] },
        ])
    }

    /// Rewrites a pack with the same size; `keep_mtime` restores its modification time (an unchanged identity).
    fn rewrite(path: &str, bytes: &[u8], keep_mtime: bool) {
        let before = std::fs::metadata(path).unwrap().modified().unwrap();
        std::fs::write(path, bytes).unwrap();
        let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
        file.set_modified(if keep_mtime { before } else { before + std::time::Duration::from_secs(5) }).unwrap();
    }

    fn icon_bytes(backend: &Backend, built: &Value) -> Vec<(String, String)> {
        crate::index_test_support::registered_icons(backend, built)
    }

    #[tokio::test]
    async fn icons_are_reused_from_the_previous_model_only_for_an_unchanged_pack() {
        let w = world("reuse");
        let b = backend();
        let sword = "ui\\campaign ui\\ancillaries\\sword.png";
        let built = call(&b, "ancillaries_build", build_args_json(&w.args)).await.unwrap();
        let first = icon_bytes(&b, &built);
        // other [2], sword [9] from mod_a, cat_icon [3], a.png [4] from the ui pack
        assert_eq!(first.iter().map(|(_, v)| v.as_str()).collect::<Vec<_>>(), ["Ag==", "CQ==", "Aw==", "BA=="]);

        // same identity (size and mtime), other content: the bytes of the previous model are kept for a new signature
        rewrite(&w.ui_pack, &ui_pack_bytes([5, 6, 7, 8]), true);
        rewrite(&w.args.mods[0].path, &mod_pack("From A", "anc_a", "t_other", Some(10)), true);
        let mut args = w.args.clone();
        args.language = "fr".into();
        let reused = call(&b, "ancillaries_build", build_args_json(&args)).await.unwrap();
        assert_ne!(reused["signature"], built["signature"]);
        assert_eq!(icon_bytes(&b, &reused), first);
        assert_eq!(reused["iconLoadPlan"], built["iconLoadPlan"]);

        // a pack whose mtime changed is read again, the other pack keeps its bytes
        rewrite(&w.ui_pack, &ui_pack_bytes([5, 6, 7, 8]), false);
        args.language = "de".into();
        let partly = call(&b, "ancillaries_build", build_args_json(&args)).await.unwrap();
        let partly = icon_bytes(&b, &partly);
        assert_eq!(partly.iter().map(|(_, v)| v.as_str()).collect::<Vec<_>>(), ["Bg==", "CQ==", "Bw==", "CA=="]);
        assert_eq!(partly[1].0, sword);

        // the winning pack of an icon changed (mod_a left): the icon is read out of the ui pack, not reused
        let mut without = args.clone();
        without.language = "es".into();
        without.mods.remove(0);
        let moved = call(&b, "ancillaries_build", build_args_json(&without)).await.unwrap();
        assert_eq!(moved["iconLoadPlan"][1]["path"], sword);
        assert_eq!(moved["iconLoadPlan"][1]["packPath"], w.ui_pack.as_str());
        assert_eq!(icon_bytes(&b, &moved)[1], (sword.to_string(), "BQ==".to_string()));

        // a new backend has no model to take bytes from: everything is read
        let fresh_backend = backend();
        let fresh = call(&fresh_backend, "ancillaries_build", build_args_json(&w.args)).await.unwrap();
        assert_eq!(icon_bytes(&fresh_backend, &fresh).iter().map(|(_, v)| v.as_str()).collect::<Vec<_>>(), ["Bg==", "Cg==", "Bw==", "CA=="]);
        let _ = std::fs::remove_dir_all(&w.dir);
    }

    #[tokio::test]
    async fn the_finished_model_cache_hits_and_misses_per_key_part() {
        let w = world("model");
        let first_backend = backend();
        let first = call(&first_backend, "ancillaries_build", build_args_json(&w.args)).await.unwrap();
        let first_icons = crate::index_test_support::registered_icons(&first_backend, &first);
        assert_eq!(first["modelFromCache"], false);
        let sig = first["signature"].as_str().unwrap().to_string();
        let catalog_of = |b: Backend, sig: String, pending: Option<Value>| async move {
            let mut args = serde_json::json!({"signature": sig, "iconGeneration": 2});
            if let Some(p) = pending {
                args["pendingRows"] = p;
            }
            call(&b, "ancillaries_catalog", args).await.unwrap()
        };

        // a new backend: answered from the file, same signature, same icons, same answers (pending rows included)
        let b = backend();
        let hit = call(&b, "ancillaries_build", build_args_json(&w.args)).await.unwrap();
        assert_eq!((hit["modelFromCache"].clone(), hit["ready"].clone()), (true.into(), true.into()));
        assert_eq!(hit["signature"], sig.as_str());
        assert_eq!(crate::index_test_support::registered_icons(&b, &hit), first_icons);
        assert_eq!(hit["iconLoadPlan"], first["iconLoadPlan"]);
        let cold = backend();
        let mut no_cache = w.args.clone();
        no_cache.model_cache_path = w.dir.join("other-model.bin").to_string_lossy().into_owned();
        call(&cold, "ancillaries_build", build_args_json(&no_cache)).await.unwrap();
        assert_eq!(catalog_of(b.clone(), sig.clone(), None).await, catalog_of(cold.clone(), sig.clone(), None).await);
        assert_eq!(catalog_of(b.clone(), sig.clone(), Some(pending_rows())).await, catalog_of(cold.clone(), sig.clone(), Some(pending_rows())).await);
        let detail_args = serde_json::json!({"signature": sig, "iconGeneration": 2, "key": "anc_1", "pendingRows": pending_rows()});
        assert_eq!(call(&b, "ancillaries_detail", detail_args.clone()).await.unwrap(), call(&cold, "ancillaries_detail", detail_args).await.unwrap());

        // cacheOnly: a hit answers, a miss answers not ready and builds nothing
        let mut only = build_args_json(&w.args);
        only["cacheOnly"] = true.into();
        let ok = call(&backend(), "ancillaries_build", only.clone()).await.unwrap();
        assert_eq!((ok["ready"].clone(), ok["modelFromCache"].clone()), (true.into(), true.into()));
        let mut other = only.clone();
        other["language"] = "fr".into();
        let miss = call(&backend(), "ancillaries_build", other).await.unwrap();
        assert_eq!((miss["ready"].clone(), miss["signature"].clone()), (false.into(), "".into()));
        let nothing = call(&backend(), "ancillaries_catalog", serde_json::json!({"signature": "", "iconGeneration": 1})).await.unwrap_err();
        assert_eq!(nothing.code, ANCILLARIES_MODEL_MISSING, "a missed cacheOnly build keeps no model");

        // each part of the key misses (the file is rewritten by the build that missed, so restore the first model)
        std::fs::copy(&w.args.model_cache_path, w.dir.join("model-first.bin")).unwrap();
        let restore = || std::fs::write(&w.args.model_cache_path, std::fs::read(w.dir.join("model-first.bin")).unwrap()).unwrap();
        let mut variants: Vec<(&str, Value)> = Vec::new();
        let mut v = build_args_json(&w.args);
        v["language"] = "fr".into();
        variants.push(("language", v));
        let mut v = build_args_json(&w.args);
        v["appVersion"] = "2.0.0".into();
        variants.push(("app version", v));
        let mut v = build_args_json(&w.args);
        v["mods"].as_array_mut().unwrap().pop();
        variants.push(("mod list", v));
        let mut v = build_args_json(&w.args);
        v["mods"][0]["lastChangedLocal"] = 99.0.into();
        variants.push(("mod lastChangedLocal", v));
        for (what, args) in variants {
            restore();
            let r = call(&backend(), "ancillaries_build", args).await.unwrap();
            assert_eq!(r["modelFromCache"], false, "{what} must miss");
        }
        restore();
        let mut db = std::fs::read(&w.args.db_pack_path).unwrap();
        db.push(0);
        std::fs::write(&w.args.db_pack_path, db).unwrap();
        let r = call(&backend(), "ancillaries_build", build_args_json(&w.args)).await.map(|r| r["modelFromCache"].clone()).unwrap_or(true.into());
        assert_eq!(r, false, "db.pack");
        restore();
        let modfile = &w.args.mods[0].path;
        let mut bytes = std::fs::read(modfile).unwrap();
        bytes.push(0);
        std::fs::write(modfile, bytes).unwrap();
        let r = call(&backend(), "ancillaries_build", build_args_json(&w.args)).await.map(|r| r["modelFromCache"].clone()).unwrap_or(true.into());
        assert_eq!(r, false, "mod file");

        // a corrupt or foreign file is a miss, not an error
        for junk in [&b"garbage"[..], &b""[..]] {
            std::fs::write(&w.args.model_cache_path, junk).unwrap();
            let r = call(&backend(), "ancillaries_build", build_args_json(&w.args)).await.map(|r| r["modelFromCache"].clone()).unwrap_or(true.into());
            assert_eq!(r, false);
        }
        let _ = std::fs::remove_dir_all(&w.dir);
    }

    #[tokio::test]
    async fn the_core_cache_survives_a_mod_toggle_and_a_damaged_file_is_rebuilt() {
        let w = world("core");
        let first_backend = backend();
        let first = call(&first_backend, "ancillaries_build", build_args_json(&w.args)).await.unwrap();
        assert_eq!(first["coreFromCache"], false);
        // a new Backend has no model: the core comes from the file (the model cache is out of the way)
        std::fs::remove_file(&w.args.model_cache_path).unwrap();
        let second_backend = backend();
        let second = call(&second_backend, "ancillaries_build", build_args_json(&w.args)).await.unwrap();
        assert_eq!(second["coreFromCache"], true);
        assert_eq!(second["signature"], first["signature"]);
        assert_eq!(second["iconLoadPlan"], first["iconLoadPlan"]);
        assert_eq!(
            crate::index_test_support::registered_icons(&second_backend, &second),
            crate::index_test_support::registered_icons(&first_backend, &first)
        );
        std::fs::remove_file(&w.args.model_cache_path).unwrap();
        std::fs::write(&w.args.cache_path, b"garbage").unwrap();
        let third = call(&backend(), "ancillaries_build", build_args_json(&w.args)).await.unwrap();
        assert_eq!(third["coreFromCache"], false);
        std::fs::remove_file(&w.args.model_cache_path).unwrap();
        let mut args = build_args_json(&w.args);
        args["appVersion"] = "2.0.0".into();
        assert_eq!(call(&backend(), "ancillaries_build", args).await.unwrap()["coreFromCache"], false);
        let _ = std::fs::remove_dir_all(&w.dir);
    }

    #[tokio::test]
    async fn build_errors() {
        let w = world("errors");
        let b = backend();
        let mut args = build_args_json(&w.args);
        args["game"] = "nope".into();
        assert_eq!(call(&b, "ancillaries_build", args).await.unwrap_err().code, crate::INVALID_ARGS);
        let mut args = build_args_json(&w.args);
        args["dbPackPath"] = w.dir.join("missing.pack").to_string_lossy().to_string().into();
        assert_eq!(call(&b, "ancillaries_build", args).await.unwrap_err().code, crate::INTERNAL);
        let mut args = build_args_json(&w.args);
        args["schemaPath"] = w.dir.join("missing.zst").to_string_lossy().to_string().into();
        assert_eq!(call(&b, "ancillaries_build", args).await.unwrap_err().code, crate::INVALID_ARGS);
        // an unreadable mod is an empty one
        let mut args = build_args_json(&w.args);
        args["mods"] = serde_json::json!([{"path": w.dir.join("gone.pack").to_string_lossy()}]);
        let r = call(&b, "ancillaries_build", args).await.unwrap();
        assert_eq!(r["ready"], true);
        let _ = std::fs::remove_dir_all(&w.dir);
    }

    /// The index of a call that main could not confirm never reaches the model (see `index_test_support`).
    #[tokio::test]
    async fn an_unconfirmed_vanilla_pack_index_gives_a_degraded_model() {
        const CLAIM: &str = "ui\\campaign ui\\ancillaries\\other.png";
        let w = world("degraded");
        crate::index_test_support::degraded_scenario(crate::index_test_support::Case {
            command: "ancillaries_build",
            base: build_args_json(&w.args),
            dir: w.dir.clone(),
            claim_path: CLAIM,
            model_cache: Some(w.args.model_cache_path.clone()),
            pending_saves: || PENDING_MODEL_SAVES.load(std::sync::atomic::Ordering::SeqCst),
            reached: crate::index_test_support::plan_names_pack(CLAIM, w.args.db_pack_path.clone()),
            scanned: crate::index_test_support::plan_names_pack(CLAIM, w.ui_pack.clone()),
        })
        .await;
    }
}
