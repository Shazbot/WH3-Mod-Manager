//! The Unit Viewer data on Rust (S3c): a model kept in backend state keyed by its signature, and the commands that
//! build and query it. The builders live in `whmm-features` (`unit_viewer::*`); this module is the adapter: argument
//! mapping, the vanilla readers from the F2 registry, the vanilla core disk cache, the stat icon plan and
//! cancellation.
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use whmm_core::db::Schema;
use whmm_core::pack::PackGame;
use whmm_core::vanilla_db_cache::reader::VanillaDbCache;
use whmm_core::vanilla_pack_index::{select_packs_holding_files, PackIndexIdentity};
use whmm_features::cache::{schema_hash, PackIdentity};
use whmm_features::icons::{icon_asset_url, IconLoad, IconLocator, ModIconFiles};
use whmm_features::input::{read_pack_locs_exact, read_tables, SortedPack};
use std::cell::RefCell;
use whmm_features::skills::cache::CoreKey;
use whmm_features::skills::JsObject;
use whmm_features::unit_viewer::assemble::{
    build, origin_pack_paths, AgentSubtypeUnit, Built, CatalogGroup, CharacterExperience, Constants, LordOption, UiGroup,
    UnitModel,
};
use whmm_features::unit_viewer::cache as core_cache;
use whmm_features::unit_viewer::model_cache::{self, PackedUnits, StatIcon};
use whmm_features::unit_viewer::extract::{RawUnits, UNIT_VIEWER_TABLES};
use whmm_features::unit_viewer::parts::{unit_parts, UnitPartsInfo};
use whmm_features::unit_viewer::variants::{mark_mod_changes, UnitVariants, VariantSource};

use crate::visuals_session::mime_type;
use crate::backend::CommandContext;
#[cfg(any(test, feature = "test-harness"))]
use crate::collect_commands;
use crate::compat::load_schema;
use crate::error::CommandError;
#[cfg(any(test, feature = "test-harness"))]
use crate::registry::Command;
use crate::vanilla_cache::{db_reader, loc_reader};
use crate::vanilla_pack_cache::{degraded_for, degraded_model_hits, resolve_index, VanillaPackIndexArg};

#[path = "unit_viewer_look.rs"]
mod look;
pub use look::{
    unit_viewer_look_changes, unit_viewer_look_sides, UnitViewerLookChangesArgs,
    UnitViewerLookSidesArgs,
};

/// No model was built yet.
pub const UNIT_VIEWER_MODEL_MISSING: &str = "UNIT_VIEWER_MODEL_MISSING";
/// The model in memory was built for another signature than the one asked for.
pub const UNIT_VIEWER_MODEL_STALE: &str = "UNIT_VIEWER_MODEL_STALE";
/// The per mod tables are not loaded: repeat the call with the build arguments.
pub const UNIT_VIEWER_VARIANTS_MISSING: &str = "UNIT_VIEWER_VARIANTS_MISSING";

/// What the backend keeps between commands: the latest model, and the tables behind its per mod values.
#[derive(Default)]
pub(crate) struct UnitViewerState {
    model: Mutex<Option<Arc<UnitViewerModel>>>,
    variants: Mutex<VariantSlot>,
    /// Held while the tables load, so that concurrent calls load them once.
    variants_loading: tokio::sync::Mutex<()>,
    /// Held while the look changes are scanned, so that concurrent calls scan once.
    looks_scanning: tokio::sync::Mutex<()>,
}

#[derive(Default)]
struct VariantSlot {
    /// Moved by every drop: a load that was running then is not kept.
    generation: u64,
    /// The model signature it was loaded for, and the source.
    loaded: Option<(String, Arc<VariantSource>)>,
    /// The signature the look changes were scanned for, and the result; dropped with the tables.
    looks: Option<(String, Arc<look::LookChanges>)>,
}

impl UnitViewerState {
    /// Drops the model (the next build starts empty).
    pub(crate) fn clear(&self) {
        *self.model.lock().expect("model lock") = None;
        self.drop_variants();
    }

    pub(crate) fn drop_variants(&self) {
        let mut slot = self.variants.lock().expect("variants lock");
        slot.generation += 1;
        slot.loaded = None;
        slot.looks = None;
    }

    /// Makes `model` the current one; the tables of another signature go, and so does a load still running.
    fn set_model(&self, model: Arc<UnitViewerModel>) {
        let kept = self.variants.lock().expect("variants lock").loaded.as_ref().is_some_and(|(s, _)| *s == model.signature);
        if !kept {
            self.drop_variants();
        }
        *self.model.lock().expect("model lock") = Some(model);
    }
}

pub(crate) struct UnitViewerModel {
    signature: String,
    vanilla_loc_cache_path: Option<String>,
    built: Built,
    build: UnitViewerBuildResult,
    /// The stat icons that exist, as the catalog names them.
    stat_icons: Vec<String>,
    /// The stat icon bytes (what the model cache stores).
    stat_icon_data: Vec<StatIcon>,
    /// From the model cache: `built.units` is empty and the units stay compressed until asked for.
    packed: Option<PackedUnits>,
    /// From the model cache: the part list, kept in the file.
    parts: Option<JsObject<UnitPartsInfo>>,
    /// The index identity this model was built for while it was unconfirmed (a degraded model).
    degraded_for: Option<PackIndexIdentity>,
}

/// Model cache writes in flight (they run off the build's path; tests wait for them).
pub(crate) static PENDING_MODEL_SAVES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Writes the finished model to its cache file on a thread of its own, unless a newer build replaced it meanwhile.
fn save_model_in_background(backend: &crate::backend::Backend, model: Arc<UnitViewerModel>, path: String, app_version: String) {
    use std::sync::atomic::Ordering;
    // A degraded model (built without the index it should have had) is never written.
    if model.degraded_for.is_some() {
        return;
    }
    PENDING_MODEL_SAVES.fetch_add(1, Ordering::SeqCst);
    let backend = backend.clone();
    std::thread::spawn(move || {
        let current = backend.shared.unit_viewer.model.lock().expect("unit viewer lock").as_ref().map(|m| m.signature.clone());
        if current.as_deref() == Some(model.signature.as_str()) {
            let parts = unit_parts(&model.built);
            if let Err(e) =
                model_cache::save(&path, &model.signature, &app_version, &model.built, &parts, &model.build.icon_load_plan, &model.stat_icon_data)
            {
                log::warn!("unit viewer: cannot write {path}: {e}");
            }
        }
        PENDING_MODEL_SAVES.fetch_sub(1, Ordering::SeqCst);
        crate::backend::collect_allocator_later();
    });
}

fn model_for(ctx: &CommandContext, signature: &str) -> Result<Arc<UnitViewerModel>, CommandError> {
    let model = ctx.backend().shared.unit_viewer.model.lock().expect("unit viewer lock").clone();
    match model {
        None => Err(CommandError::new(UNIT_VIEWER_MODEL_MISSING, "The unit viewer data was not built yet")),
        Some(m) if m.signature != signature => Err(CommandError::new(
            UNIT_VIEWER_MODEL_STALE,
            "The unit viewer data was rebuilt for other mods; build it again",
        )),
        Some(m) => Ok(m),
    }
}

// ---------------------------------------------------------------------------------------------------------------
// unit_viewer_build

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UnitViewerModArg {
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
pub struct UnitViewerBuildArgs {
    /// Game id (`wh3`, `wh2`, ...).
    pub game: String,
    /// Part of the signature: the loc language the texts come from.
    pub language: String,
    /// `schema_<game>.json.zst`.
    pub schema_path: String,
    /// The game's `db.pack`.
    pub db_pack_path: String,
    /// The vanilla packs the unit tables are read from, in load order; `db.pack` alone when empty.
    #[serde(default)]
    pub vanilla_table_pack_paths: Vec<String>,
    #[serde(default)]
    #[specta(optional)]
    pub vanilla_db_cache_path: Option<String>,
    /// The vanilla loc cache (`WLCC`); without it only the mods' texts exist. Its identity is part of the signature.
    #[serde(default)]
    #[specta(optional)]
    pub vanilla_loc_cache_path: Option<String>,
    /// The vanilla pack index (`WVPI`) the stat icons are located with: null when none can exist; with an identity but
    /// no confirmed file (or one that does not hold that identity) the model is built without it and is "degraded".
    pub vanilla_pack_index: Option<VanillaPackIndexArg>,
    /// Every vanilla pack path in load order (the WVPI answers with pack names, these give the paths).
    #[serde(default)]
    pub vanilla_pack_paths: Vec<String>,
    /// Enabled mods in the REVERSE of `sortByNameAndLoadOrder` (the order the TypeScript unit viewer build used):
    /// table rows are appended in this order, the last listed row of a key wins, and texts take the last listed mod
    /// first, so the first sorted mod wins everything. Rows and texts are symmetric here (unlike the tech trees).
    pub mods: Vec<UnitViewerModArg>,
    /// The finished model cache file (one entry, the latest signature).
    pub model_cache_path: String,
    /// Answer only from memory or the model cache: a miss answers `ready: false` without any table work, so the
    /// caller can skip preparing the inputs a real build needs.
    #[serde(default)]
    #[specta(optional)]
    pub cache_only: Option<bool>,
    /// The vanilla core cache file.
    pub cache_path: String,
    /// Stored in the cache key; a cache of another app version is ignored.
    pub app_version: String,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UnitViewerBuildResult {
    /// Identifies the model; every other command passes it back.
    pub signature: String,
    /// The stat icons that exist: read each `path` out of `packPath` (the last pack holding it wins).
    pub icon_load_plan: Vec<IconLoad>,
    /// Whether the vanilla core came from the disk cache.
    pub core_from_cache: bool,
    /// Whether the finished model came from its disk cache (no table was read).
    pub model_from_cache: bool,
    /// `false` only for a `cacheOnly` build that missed: nothing was built and `signature` is empty.
    pub ready: bool,
    /// The icon registry generation the stat icon URLs of this build carry. The backend registers the bytes of the icons
    /// the plan names (read here, or taken from the model cache: no pack is opened) before it answers.
    pub icon_generation: u32,
    /// Built while the vanilla pack index was unconfirmed (never saved to the model cache; false for a model loaded
    /// from disk and for a not-ready `cacheOnly` result).
    pub degraded: bool,
}

pub(crate) use whmm_core::db::base64_string as base64;

struct ModRead {
    tables: whmm_features::input::PackTables,
    locs: HashMap<String, String>,
    ui_files: Vec<String>,
}

fn signature_of(
    args: &UnitViewerBuildArgs,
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
        "game": args.game,
        "language": args.language,
        "schema": schema_hash,
        "db": { "size": db.size, "mtimeMs": db.mtime_ms },
        "loc": loc.map(|l| serde_json::json!({ "size": l.size, "mtimeMs": l.mtime_ms })),
        "mods": mods,
    })
    .to_string()
}

pub(crate) fn ui_files(pack: &SortedPack) -> Vec<String> {
    pack.file_names().filter(|n| n.to_lowercase().starts_with("ui\\")).map(str::to_string).collect()
}

struct UnitTables {
    /// The vanilla rows only.
    raw: RawUnits,
    core_from_cache: bool,
    /// In the order of `args.mods`.
    reads: Vec<ModRead>,
}

/// The unit tables of a build: the vanilla core (disk cache, else the vanilla packs) and each mod's, read in parallel.
fn read_unit_tables(
    ctx: &CommandContext,
    args: &UnitViewerBuildArgs,
    game: PackGame,
    schema: &Schema,
    hash: &str,
    vanilla_db: Option<&VanillaDbCache>,
) -> Result<UnitTables, CommandError> {
    // The vanilla core: disk cache, else the vanilla packs.
    let table_packs: Vec<String> = if args.vanilla_table_pack_paths.is_empty() {
        vec![args.db_pack_path.clone()]
    } else {
        args.vanilla_table_pack_paths.clone()
    };
    let identities: Option<Vec<PackIdentity>> = table_packs.iter().map(|p| PackIdentity::of(p)).collect();
    let key = identities.as_ref().map(|ids| CoreKey::new(&args.game, &args.app_version, hash, ids));
    let cached = key.as_ref().and_then(|k| core_cache::load(&args.cache_path, k));
    let core_from_cache = cached.is_some();
    let raw: RawUnits = match cached {
        Some(core) => core,
        None => {
            let mut raw = RawUnits::default();
            for path in &table_packs {
                ctx.check_cancelled()?;
                let pack = SortedPack::open(path, game)
                    .map_err(|e| CommandError::internal(format!("Failed to read the vanilla unit tables: {e}")))?;
                raw.apply_pack(read_tables(&pack, UNIT_VIEWER_TABLES, schema, vanilla_db), None);
            }
            if let Some(key) = &key {
                if let Err(e) = core_cache::save(&args.cache_path, key, &raw) {
                    log::warn!("unit viewer: cannot write {}: {e}", args.cache_path);
                }
            }
            raw
        }
    };
    ctx.check_cancelled()?;

    let reads = args
        .mods
        .par_iter()
        .map(|m| {
            if ctx.is_cancelled() {
                return Err(CommandError::cancelled());
            }
            Ok(match SortedPack::open(&m.path, game) {
                Ok(pack) => ModRead {
                    tables: read_tables(&pack, UNIT_VIEWER_TABLES, schema, None),
                    locs: read_pack_locs_exact(&pack),
                    ui_files: ui_files(&pack),
                },
                Err(message) => {
                    // like `readPack`: an unreadable pack is an empty one
                    log::warn!("unit viewer: {message}");
                    ModRead { tables: Default::default(), locs: HashMap::new(), ui_files: Vec::new() }
                }
            })
        })
        .collect::<Vec<Result<ModRead, CommandError>>>()
        .into_iter()
        .collect::<Result<_, _>>()?;
    Ok(UnitTables { raw, core_from_cache, reads })
}

/// The tables of vanilla and the mods, as the per mod values need them.
fn variant_source(tables: UnitTables, mods: &[UnitViewerModArg]) -> VariantSource {
    let mut raw = tables.raw;
    let mut owners = Vec::new();
    for (m, read) in mods.iter().zip(tables.reads) {
        if read.tables.tables.values().flatten().any(|file| file.row_count > 0) {
            owners.push((m.path.clone(), read.locs));
        }
        raw.apply_pack(read.tables, Some(&m.path));
    }
    VariantSource::new(raw, owners)
}

/// Builds the unit viewer model (vanilla core from the disk cache or the vanilla packs, then the mods in order) and
/// keeps it as the current one. A build for the signature that is already current is answered from memory.
pub async fn unit_viewer_build(ctx: CommandContext, args: UnitViewerBuildArgs) -> Result<UnitViewerBuildResult, CommandError> {
    let mut result = unit_viewer_build_inner(ctx.clone(), args).await?;
    if result.ready {
        let model = ctx.backend().shared.unit_viewer.model.lock().expect("unit viewer lock").clone();
        let icons = model
            .filter(|model| model.signature == result.signature)
            .map(|model| {
                model.stat_icon_data.iter().map(|icon| (icon.path.clone(), icon.bytes.clone(), mime_type(&icon.path).to_owned())).collect()
            })
            .unwrap_or_default();
        result.icon_generation = ctx.backend().app().register_icons(icons);
    }
    Ok(result)
}

async fn unit_viewer_build_inner(ctx: CommandContext, args: UnitViewerBuildArgs) -> Result<UnitViewerBuildResult, CommandError> {
    let game = PackGame::from_id(&args.game)
        .ok_or_else(|| CommandError::invalid_args(format!("Unknown game {}", args.game)))?;
    let backend = ctx.backend().clone();
    backend
        .spawn_heavy(move || {
            let registry = &ctx.backend().shared.caches;
            let db_identity = PackIdentity::of(&args.db_pack_path)
                .ok_or_else(|| CommandError::internal(format!("Cannot read {}", args.db_pack_path)))?;
            let loc_identity = args.vanilla_loc_cache_path.as_deref().and_then(PackIdentity::of);
            let mod_identities: Vec<Option<PackIdentity>> = args.mods.iter().map(|m| PackIdentity::of(&m.path)).collect();
            let schema_bytes = std::fs::read(&args.schema_path)
                .map_err(|e| CommandError::invalid_args(format!("Cannot read schema {}: {e}", args.schema_path)))?;
            let hash = schema_hash(&schema_bytes);
            let signature = signature_of(&args, &hash, &db_identity, loc_identity.as_ref(), &mod_identities);
            let arg = args.vanilla_pack_index.as_ref();
            let cache_only = args.cache_only == Some(true);
            let mut resolved = None;
            let current = ctx.backend().shared.unit_viewer.model.lock().expect("unit viewer lock").clone();
            // A good model answers every call; a degraded one is looked at only after the disk model.
            let mut degraded_model = None;
            if let Some(model) = current.filter(|m| m.signature == signature) {
                match model.degraded_for {
                    None => return Ok(model.build.clone()),
                    Some(_) => degraded_model = Some(model),
                }
            }
            // The finished model on disk: no table, schema or vanilla reader is touched on a hit.
            if let Some(cached) = model_cache::load(&args.model_cache_path, &signature, &args.app_version) {
                let result = UnitViewerBuildResult {
                    signature: signature.clone(),
                    icon_load_plan: cached.icon_load_plan,
                    core_from_cache: false,
                    model_from_cache: true,
                    ready: true,
                    icon_generation: 0,
                    degraded: false,
                };
                let model = UnitViewerModel {
                    signature,
                    vanilla_loc_cache_path: args.vanilla_loc_cache_path.clone(),
                    built: cached.built,
                    stat_icons: result.icon_load_plan.iter().map(|l| l.path.clone()).collect(),
                    stat_icon_data: cached.stat_icons,
                    packed: Some(cached.units),
                    parts: Some(cached.parts),
                    build: result.clone(),
                    degraded_for: None,
                };
                ctx.check_cancelled()?;
                ctx.backend().shared.unit_viewer.set_model(Arc::new(model));
                return Ok(result);
            }
            if let Some(model) = &degraded_model {
                let built_for = model.degraded_for.as_ref().expect("degraded model");
                if degraded_model_hits(registry, built_for, arg, cache_only, &mut resolved) {
                    return Ok(model.build.clone());
                }
            }
            if cache_only {
                return Ok(UnitViewerBuildResult {
                    signature: String::new(),
                    icon_load_plan: Vec::new(),
                    core_from_cache: false,
                    model_from_cache: false,
                    ready: false,
                    icon_generation: 0,
                    degraded: false,
                });
            }
            let schema = load_schema(&args.schema_path)?;
            let vanilla_db = args.vanilla_db_cache_path.as_deref().and_then(|p| db_reader(registry, p).ok());
            let vanilla_loc = args.vanilla_loc_cache_path.as_deref().and_then(|p| loc_reader(registry, p).ok());
            let used = resolved.unwrap_or_else(|| resolve_index(registry, arg));
            let degraded = degraded_for(arg, &used);
            let index = used.index().cloned();

            let UnitTables { mut raw, core_from_cache, reads } =
                read_unit_tables(&ctx, &args, game, &schema, &hash, vanilla_db.as_deref())?;
            let mut mod_locs: Vec<HashMap<String, String>> = Vec::new();
            let mut mod_icons: Vec<ModIconFiles> = Vec::new();
            if index.is_none() {
                // No vanilla pack index: look through the packs that can hold UI icons (lowest priority, so the mods
                // still win), like the skills and tech builds.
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
            let mut origins_by_mod: Vec<(String, whmm_features::input::PackTables)> = Vec::new();
            for (m, read) in args.mods.iter().zip(reads) {
                origins_by_mod.push((m.path.clone(), read.tables));
                mod_icons.push(ModIconFiles::new(&m.path, read.ui_files.iter().map(String::as_str)));
                mod_locs.push(read.locs);
            }
            for (path, tables) in origins_by_mod {
                raw.apply_pack(tables, Some(&path));
            }
            // texts: the last listed mod first
            mod_locs.reverse();

            let origins = origin_pack_paths(&raw);
            let built = {
                let vanilla = |key: &str| vanilla_loc.as_ref().and_then(|v| v.get(key).ok().flatten());
                // `createLocLookup`: the first source holding the key wins, and a mod's empty text shadows the vanilla one
                // (the callers fall back with `||`, so an empty text reads as missing but does not reach vanilla).
                let memo: RefCell<HashMap<String, Option<String>>> = RefCell::new(HashMap::new());
                let lookup = |key: &str| -> Option<String> {
                    if let Some(hit) = memo.borrow().get(key) {
                        return hit.clone();
                    }
                    let found = mod_locs.iter().find_map(|m| m.get(key).cloned()).or_else(|| vanilla(key).filter(|v| !v.is_empty()));
                    memo.borrow_mut().insert(key.to_string(), found.clone());
                    found
                };
                let mut built = build(&raw, &lookup, &origins);
                let mod_paths: Vec<&str> = args.mods.iter().map(|m| m.path.as_str()).collect();
                mark_mod_changes(&mut built, &raw, &mod_paths);
                built
            };
            drop(raw);

            let mut stat_paths: Vec<String> = Vec::new();
            for (_, path) in &built.constants.stat_icon_paths.0 {
                if !stat_paths.contains(path) {
                    stat_paths.push(path.clone());
                }
            }
            let vanilla_lookup = |path: &str| {
                let index = index.as_ref()?;
                select_packs_holding_files(index, &[path.to_string()], &args.vanilla_pack_paths).into_iter().next()
            };
            let locator = IconLocator { vanilla: &vanilla_lookup, mods: &mod_icons };
            let plan = locator.plan(&stat_paths);
            // The stat icon bytes (the last pack holding a path wins, as in the plan): read here so the model cache
            // can carry them and a warm start opens no vanilla pack.
            let mut stat_icons: Vec<StatIcon> = Vec::new();
            let mut by_pack: Vec<(String, Vec<&IconLoad>)> = Vec::new();
            for load in &plan {
                match by_pack.iter_mut().find(|(p, _)| *p == load.pack_path) {
                    Some((_, loads)) => loads.push(load),
                    None => by_pack.push((load.pack_path.clone(), vec![load])),
                }
            }
            let mut bytes_of: HashMap<&str, Vec<u8>> = HashMap::new();
            for (pack_path, loads) in &by_pack {
                ctx.check_cancelled()?;
                let Ok(pack) = SortedPack::open(pack_path, game) else { continue };
                for load in loads {
                    if let Some(bytes) = pack.read_file_normalized(&whmm_features::icons::normalize_icon_path(&load.path)) {
                        bytes_of.insert(load.path.as_str(), bytes);
                    }
                }
            }
            for load in &plan {
                if let Some(bytes) = bytes_of.remove(load.path.as_str()) {
                    stat_icons.push(StatIcon { path: load.path.clone(), bytes: bytes.into() });
                }
            }
            let result = UnitViewerBuildResult {
                signature: signature.clone(),
                icon_generation: 0,
                icon_load_plan: plan,
                core_from_cache,
                model_from_cache: false,
                ready: true,
                degraded: degraded.is_some(),
            };
            let model = Arc::new(UnitViewerModel {
                signature,
                vanilla_loc_cache_path: args.vanilla_loc_cache_path.clone(),
                built,
                stat_icons: result.icon_load_plan.iter().map(|l| l.path.clone()).collect(),
                stat_icon_data: stat_icons,
                packed: None,
                parts: None,
                build: result.clone(),
                degraded_for: degraded,
            });
            ctx.check_cancelled()?;
            *ctx.backend().shared.unit_viewer.model.lock().expect("unit viewer lock") = Some(model.clone());
            save_model_in_background(ctx.backend(), model, args.model_cache_path.clone(), args.app_version.clone());
            Ok::<_, CommandError>(result)
        })
        .await?
}

// ---------------------------------------------------------------------------------------------------------------
// unit_viewer_catalog, unit_viewer_details, unit_viewer_parts

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UnitViewerSignatureArgs {
    pub signature: String,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UnitViewerCatalogArgs {
    pub signature: String,
    /// The icon asset generation the URLs carry (a cache buster owned by the caller).
    pub icon_generation: u32,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UnitViewerCatalog {
    pub groups: Vec<CatalogGroup>,
    pub lord_options: Vec<LordOption>,
    pub agent_subtype_units: JsObject<AgentSubtypeUnit>,
    pub unit_groups: Vec<UiGroup>,
    pub constants: Constants,
    pub character_experience: CharacterExperience,
    /// Stat icon path to its asset URL, for the icons the build plan holds.
    pub stat_icons: JsObject<String>,
}

/// `getUnitViewerCatalog` without the session: everything the picker and the stat panel need.
pub async fn unit_viewer_catalog(ctx: CommandContext, args: UnitViewerCatalogArgs) -> Result<UnitViewerCatalog, CommandError> {
    let model = model_for(&ctx, &args.signature)?;
    let backend = ctx.backend().clone();
    backend
        .spawn_cpu(move || {
            ctx.check_cancelled()?;
            let built = &model.built;
            Ok(UnitViewerCatalog {
                groups: built.groups.clone(),
                lord_options: built.lord_options.clone(),
                agent_subtype_units: built.agent_subtype_units.clone(),
                unit_groups: built.unit_groups.clone(),
                constants: built.constants.clone(),
                character_experience: built.character_experience.clone(),
                stat_icons: JsObject(
                    model.stat_icons.iter().map(|p| (p.clone(), icon_asset_url(args.icon_generation, p))).collect(),
                ),
            })
        })
        .await?
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UnitViewerDetailsArgs {
    pub signature: String,
    pub unit_key: String,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UnitViewerDetails {
    pub unit: UnitModel,
    /// The ability and attribute icons of the unit (deduplicated, in order).
    pub icon_paths: Vec<String>,
}

/// `getUnitViewerDetails`: one unit; `null` for an unknown key.
pub async fn unit_viewer_details(ctx: CommandContext, args: UnitViewerDetailsArgs) -> Result<Option<UnitViewerDetails>, CommandError> {
    let model = model_for(&ctx, &args.signature)?;
    let backend = ctx.backend().clone();
    backend
        .spawn_cpu(move || {
            ctx.check_cancelled()?;
            let Some(&i) = model.built.unit_index.get(&args.unit_key) else { return Ok(None) };
            let unit = match &model.packed {
                Some(packed) => packed
                    .get(i)
                    .ok_or_else(|| CommandError::internal("The cached unit viewer model holds a damaged unit"))?,
                None => model.built.units[i].clone(),
            };
            Ok(Some(UnitViewerDetails { unit, icon_paths: model.built.icon_paths[i].clone() }))
        })
        .await?
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UnitViewerModVariantsArgs {
    pub signature: String,
    pub unit_key: String,
    /// What the model of `signature` was built from: needed once, to load the tables.
    #[serde(default)]
    #[specta(optional)]
    pub build: Option<UnitViewerBuildArgs>,
}

/// The tables behind the per mod values of the current model, loaded on first use.
async fn variant_source_for(
    ctx: &CommandContext,
    signature: &str,
    build: Option<UnitViewerBuildArgs>,
) -> Result<Arc<VariantSource>, CommandError> {
    let backend = ctx.backend().clone();
    let state = &backend.shared.unit_viewer;
    let _loading = state.variants_loading.lock().await;
    ctx.check_cancelled()?;
    let generation = {
        let slot = state.variants.lock().expect("variants lock");
        match &slot.loaded {
            Some((loaded, source)) if loaded == signature => return Ok(source.clone()),
            _ => slot.generation,
        }
    };
    let args = build.ok_or_else(|| {
        CommandError::new(UNIT_VIEWER_VARIANTS_MISSING, "The per mod unit data was not loaded")
    })?;
    state.drop_variants();
    let generation = generation + 1;
    let (load_ctx, wanted) = (ctx.clone(), signature.to_string());
    let source = backend
        .spawn_heavy(move || {
            let ctx = load_ctx;
            let game = PackGame::from_id(&args.game)
                .ok_or_else(|| CommandError::invalid_args(format!("Unknown game {}", args.game)))?;
            let schema_bytes = std::fs::read(&args.schema_path)
                .map_err(|e| CommandError::invalid_args(format!("Cannot read schema {}: {e}", args.schema_path)))?;
            let hash = schema_hash(&schema_bytes);
            let db_identity = PackIdentity::of(&args.db_pack_path)
                .ok_or_else(|| CommandError::internal(format!("Cannot read {}", args.db_pack_path)))?;
            let loc_identity = args.vanilla_loc_cache_path.as_deref().and_then(PackIdentity::of);
            let mod_identities: Vec<Option<PackIdentity>> = args.mods.iter().map(|m| PackIdentity::of(&m.path)).collect();
            if signature_of(&args, &hash, &db_identity, loc_identity.as_ref(), &mod_identities) != wanted {
                return Err(CommandError::new(UNIT_VIEWER_MODEL_STALE, "The mods changed; build the unit viewer data again"));
            }
            let registry = &ctx.backend().shared.caches;
            let schema = load_schema(&args.schema_path)?;
            let vanilla_db = args.vanilla_db_cache_path.as_deref().and_then(|p| db_reader(registry, p).ok());
            let tables = read_unit_tables(&ctx, &args, game, &schema, &hash, vanilla_db.as_deref())?;
            ctx.check_cancelled()?;
            Ok(Arc::new(variant_source(tables, &args.mods)))
        })
        .await??;
    let mut slot = state.variants.lock().expect("variants lock");
    if slot.generation == generation {
        slot.loaded = Some((signature.to_string(), source.clone()));
    }
    Ok(source)
}

/// `getUnitViewerModVariants`: one unit as each mod changes it; `null` for an unknown key.
pub async fn unit_viewer_mod_variants(
    ctx: CommandContext,
    args: UnitViewerModVariantsArgs,
) -> Result<Option<UnitVariants>, CommandError> {
    model_for(&ctx, &args.signature)?;
    // The vanilla texts come from the loc cache, whose path the model keeps.
    let source = variant_source_for(&ctx, &args.signature, args.build).await?;
    let model = model_for(&ctx, &args.signature)?;
    let backend = ctx.backend().clone();
    backend
        .spawn_cpu(move || {
            ctx.check_cancelled()?;
            let vanilla_loc = model
                .vanilla_loc_cache_path
                .as_deref()
                .and_then(|p| loc_reader(&ctx.backend().shared.caches, p).ok());
            let vanilla = |key: &str| vanilla_loc.as_ref().and_then(|v| v.get(key).ok().flatten());
            Ok(source.variants(&args.unit_key, &vanilla))
        })
        .await?
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UnitViewerParts {
    /// Land-unit key to its parts; only units with two parts or more, or in a custom battle mount group.
    pub units: JsObject<UnitPartsInfo>,
}

/// `getVisualsUnitParts`.
pub async fn unit_viewer_parts(ctx: CommandContext, args: UnitViewerSignatureArgs) -> Result<UnitViewerParts, CommandError> {
    let model = model_for(&ctx, &args.signature)?;
    let backend = ctx.backend().clone();
    backend
        .spawn_cpu(move || {
            ctx.check_cancelled()?;
            Ok(UnitViewerParts { units: model.parts.clone().unwrap_or_else(|| unit_parts(&model.built)) })
        })
        .await?
}

#[cfg(any(test, feature = "test-harness"))]
pub fn commands() -> Vec<Command> {
    collect_commands![
        unit_viewer_build,
        unit_viewer_catalog,
        unit_viewer_details,
        unit_viewer_look_changes,
        unit_viewer_look_sides,
        unit_viewer_mod_variants,
        unit_viewer_parts
    ]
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

    /// `(table, [(column, type)])`, the schema types of the columns the test packs write.
    const SCHEMA: &[(&str, &[(&str, &str)])] = &[
        (
            "main_units_tables",
            &[("unit", "StringU8"), ("land_unit", "StringU8"), ("caste", "StringU8"), ("num_men", "I32"), ("ui_unit_group_land", "StringU8")],
        ),
        ("land_units_tables", &[("key", "StringU8"), ("man_entity", "StringU8"), ("category", "StringU8")]),
        ("battle_entities_tables", &[("key", "StringU8"), ("type", "StringU8"), ("walk_speed", "I32")]),
        ("variants_tables", &[("variant_name", "StringU8"), ("variant_filename", "StringU8")]),
        ("unit_variants_tables", &[("unit", "StringU8"), ("variant", "StringU8"), ("faction", "StringU8")]),
        ("ui_unit_stats_tables", &[("key", "StringU8"), ("icon", "StringU8")]),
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
        args: UnitViewerBuildArgs,
        ui_pack: String,
    }

    fn mod_pack(men: &str, unit: &str, name: &str, icon: Option<u8>) -> Vec<u8> {
        let mut entries = vec![
            Entry {
                name: "db\\main_units_tables\\mod__",
                payload: table("SSSIS", &[&["u_inf", "l_inf", "melee_infantry", men, "g"], &[unit, "l_new", "hero", "1", "g"]]),
            },
            Entry { name: "db\\land_units_tables\\mod__", payload: table("SSS", &[&["l_new", "e_man", "hero"]]) },
            Entry { name: "text\\db\\mod.loc", payload: loc_file(&[("land_units_onscreen_name_l_inf", name)]) },
        ];
        if let Some(byte) = icon {
            entries.push(Entry { name: "ui\\unit stats\\armour.png", payload: vec![byte] });
        }
        build_pack(&entries)
    }

    fn world(tag: &str) -> World {
        let dir = std::env::temp_dir().join(format!("whmm-units-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = build_pack(&[
            Entry { name: "db\\main_units_tables\\data__", payload: table("SSSIS", &[&["u_inf", "l_inf", "melee_infantry", "40", "g"]]) },
            Entry { name: "db\\land_units_tables\\data__", payload: table("SSS", &[&["l_inf", "e_man", "infantry"]]) },
            Entry { name: "db\\battle_entities_tables\\data__", payload: table("SSI", &[&["e_man", "man", "5"]]) },
            Entry { name: "db\\variants_tables\\data__", payload: table("SS", &[&["v_man", "man_vmd"]]) },
            Entry { name: "db\\unit_variants_tables\\data__", payload: table("SSS", &[&["l_inf", "v_man", ""]]) },
            Entry {
                name: "db\\ui_unit_stats_tables\\data__",
                payload: table(
                    "SS",
                    &[&["stat_armour", "ui/unit stats/armour.png"], &["stat_health", "ui/unit stats/health.png"], &["stat_gone", "ui/x.png"]],
                ),
            },
        ]);
        let db_path = write(&dir, "db.pack", &db);
        let ui = build_pack(&[
            Entry { name: "ui\\unit stats\\armour.png", payload: vec![1] },
            Entry { name: "ui\\unit stats\\health.png", payload: vec![2] },
        ]);
        let ui_pack = write(&dir, "ui.pack", &ui);
        let mod_a = write(&dir, "mod_a.pack", &mod_pack("10", "u_a", "From A", Some(3)));
        let mod_b = write(&dir, "mod_b.pack", &mod_pack("7", "u_b", "From B", None));
        let args = UnitViewerBuildArgs {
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
                UnitViewerModArg { path: mod_a, load_order: None, last_changed_local: Some(1.0) },
                UnitViewerModArg { path: mod_b, load_order: None, last_changed_local: Some(2.0) },
            ],
            cache_path: dir.join("units-core.bin").to_string_lossy().into_owned(),
            model_cache_path: dir.join("units-model.bin").to_string_lossy().into_owned(),
            cache_only: None,
            app_version: "1.0.0".into(),
        };
        World { dir, args, ui_pack }
    }

    fn backend() -> Backend {
        Backend::new("1.0.0", Arc::new(NullSink))
    }

    async fn call(b: &Backend, name: &str, args: serde_json::Value) -> Result<Value, CommandError> {
        let answer = b.call(name, &args.to_string(), None).await.map(|s| serde_json::from_str(&s).unwrap());
        if name == "unit_viewer_build" {
            // the model cache is written after the answer, on its own thread
            while PENDING_MODEL_SAVES.load(std::sync::atomic::Ordering::SeqCst) > 0 {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        }
        answer
    }

    fn build_args_json(args: &UnitViewerBuildArgs) -> serde_json::Value {
        serde_json::json!({
            "game": args.game, "language": args.language,
            "schemaPath": args.schema_path, "dbPackPath": args.db_pack_path, "vanillaPackPaths": args.vanilla_pack_paths,
            "mods": args.mods.iter().map(|m| serde_json::json!({"path": m.path, "lastChangedLocal": m.last_changed_local})).collect::<Vec<_>>(),
            "cachePath": args.cache_path, "modelCachePath": args.model_cache_path, "appVersion": args.app_version,
        })
    }

    #[tokio::test]
    async fn build_catalog_details_parts_and_stale_model() {
        let w = world("full");
        let b = backend();
        let missing = call(&b, "unit_viewer_catalog", serde_json::json!({"signature": "x", "iconGeneration": 1})).await.unwrap_err();
        assert_eq!(missing.code, UNIT_VIEWER_MODEL_MISSING);

        let built = call(&b, "unit_viewer_build", build_args_json(&w.args)).await.unwrap();
        assert_eq!(built["coreFromCache"], false);
        let signature = built["signature"].as_str().unwrap().to_string();
        let plan: Vec<(&str, &str)> = built["iconLoadPlan"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| (l["path"].as_str().unwrap(), l["packPath"].as_str().unwrap()))
            .collect();
        // the unused stat is not in the plan; the mod holding armour.png wins over the vanilla ui pack
        assert_eq!(
            plan,
            [("ui\\unit stats\\armour.png", w.args.mods[0].path.as_str()), ("ui\\unit stats\\health.png", w.ui_pack.as_str())]
        );

        // both mods list u_inf: the last listed (mod_b) wins the row and the loc; heroes sort before the infantry
        let catalog = call(&b, "unit_viewer_catalog", serde_json::json!({"signature": signature, "iconGeneration": 4})).await.unwrap();
        let units: Vec<(&str, &str)> = catalog["groups"][0]["units"]
            .as_array()
            .unwrap()
            .iter()
            .map(|u| (u["key"].as_str().unwrap(), u["name"].as_str().unwrap()))
            .collect();
        assert_eq!(units, [("u_a", "u_a"), ("u_b", "u_b"), ("u_inf", "From B")]);
        assert_eq!(catalog["groups"][0]["units"][2]["originPackPath"], w.args.mods[1].path.as_str());
        assert!(catalog["groups"][0]["units"][2].get("mountName").is_none());
        assert_eq!(
            catalog["statIcons"],
            serde_json::json!({
                "ui\\unit stats\\armour.png": "whmm://icon/4/ui%5Cunit%20stats%5Carmour.png",
                "ui\\unit stats\\health.png": "whmm://icon/4/ui%5Cunit%20stats%5Chealth.png",
            })
        );
        assert_eq!(catalog["constants"]["statIconPaths"]["stat_armour"], "ui\\unit stats\\armour.png");
        assert!(catalog["constants"]["statIconPaths"].get("stat_gone").is_none());
        assert_eq!(catalog["unitGroups"][0]["key"], "campaign_exclusives");
        assert_eq!(catalog["unitGroups"][0]["name"], "Extended Roster");

        let details = call(&b, "unit_viewer_details", serde_json::json!({"signature": signature, "unitKey": "u_inf"})).await.unwrap();
        assert_eq!(details["unit"]["numMen"], 7);
        assert_eq!(details["unit"]["name"], "From B");
        assert_eq!(details["unit"]["baseEntity"]["walkSpeed"], 5);
        assert_eq!(details["iconPaths"], serde_json::json!([]));
        assert_eq!(
            call(&b, "unit_viewer_details", serde_json::json!({"signature": signature, "unitKey": "nope"})).await.unwrap(),
            Value::Null
        );
        let parts = call(&b, "unit_viewer_parts", serde_json::json!({"signature": signature})).await.unwrap();
        assert_eq!(parts, serde_json::json!({"units": {}}));

        // the same build is answered from memory; a changed mod list rebuilds with the vanilla core from the cache
        let again = call(&b, "unit_viewer_build", build_args_json(&w.args)).await.unwrap();
        assert_eq!(again["signature"], signature.as_str());
        assert_eq!(again["coreFromCache"], false, "answered from memory: the original result");
        let mut changed = w.args.clone();
        changed.mods.clear();
        let rebuilt = call(&b, "unit_viewer_build", build_args_json(&changed)).await.unwrap();
        assert_eq!(rebuilt["coreFromCache"], true);
        assert_ne!(rebuilt["signature"], signature.as_str());
        let plan: Vec<&str> = rebuilt["iconLoadPlan"].as_array().unwrap().iter().map(|l| l["packPath"].as_str().unwrap()).collect();
        assert_eq!(plan, [w.ui_pack.as_str(), w.ui_pack.as_str()]);
        let stale = call(&b, "unit_viewer_details", serde_json::json!({"signature": signature, "unitKey": "u_inf"})).await.unwrap_err();
        assert_eq!(stale.code, UNIT_VIEWER_MODEL_STALE);
        let details = call(&b, "unit_viewer_details", serde_json::json!({"signature": rebuilt["signature"], "unitKey": "u_inf"})).await.unwrap();
        assert_eq!(details["unit"]["numMen"], 40, "vanilla only");
        assert_eq!(details["unit"]["name"], "u_inf");

        // the order of the mods decides who wins, and it is part of the signature
        let mut reversed = w.args.clone();
        reversed.mods.reverse();
        let flipped = call(&b, "unit_viewer_build", build_args_json(&reversed)).await.unwrap();
        assert_ne!(flipped["signature"], signature.as_str());
        assert_eq!(flipped["coreFromCache"], true);
        let details = call(&b, "unit_viewer_details", serde_json::json!({"signature": flipped["signature"], "unitKey": "u_inf"})).await.unwrap();
        assert_eq!(details["unit"]["numMen"], 10);
        assert_eq!(details["unit"]["name"], "From A");
        // another language is another model
        let mut french = changed.clone();
        french.language = "fr".into();
        let other = call(&b, "unit_viewer_build", build_args_json(&french)).await.unwrap();
        assert_ne!(other["signature"], rebuilt["signature"]);
        let _ = std::fs::remove_dir_all(&w.dir);
    }

    #[tokio::test]
    async fn a_changed_schema_or_vanilla_pack_misses_the_core_cache() {
        let w = world("cache");
        let b = backend();
        let first = call(&b, "unit_viewer_build", build_args_json(&w.args)).await.unwrap();
        assert_eq!(first["coreFromCache"], false);
        // a new Backend has no model: the core comes from the file (the model cache is out of the way)
        std::fs::remove_file(&w.args.model_cache_path).unwrap();
        let second = call(&backend(), "unit_viewer_build", build_args_json(&w.args)).await.unwrap();
        assert_eq!(second["coreFromCache"], true);
        assert_eq!(second["signature"], first["signature"]);
        // a damaged cache file is rebuilt, not an error
        std::fs::remove_file(&w.args.model_cache_path).unwrap();
        std::fs::write(&w.args.cache_path, b"garbage").unwrap();
        let third = call(&backend(), "unit_viewer_build", build_args_json(&w.args)).await.unwrap();
        assert_eq!(third["coreFromCache"], false);
        // a different app version
        let mut args = build_args_json(&w.args);
        args["appVersion"] = "2.0.0".into();
        assert_eq!(call(&backend(), "unit_viewer_build", args).await.unwrap()["coreFromCache"], false);
        let _ = std::fs::remove_dir_all(&w.dir);
    }

    #[tokio::test]
    async fn the_finished_model_cache_hits_and_misses_per_key_part() {
        let w = world("model");
        let first_backend = backend();
        let first = call(&first_backend, "unit_viewer_build", build_args_json(&w.args)).await.unwrap();
        assert_eq!(first["modelFromCache"], false);
        assert_eq!(first["ready"], true);
        // the build registers the stat icon bytes: armour.png from mod_a (3), health.png from the ui pack (2)
        let first_icons = crate::index_test_support::registered_icons(&first_backend, &first);
        assert_eq!(first_icons.len(), 2);
        assert_eq!(first_icons[0], ("ui\\unit stats\\armour.png".to_string(), "Aw==".to_string()));
        assert_eq!(first_icons[1].1, "Ag==");
        assert_eq!(first["iconGeneration"], first_backend.app().icon_generation());
        assert_eq!(first_backend.app().icon_asset("UI/Unit Stats/Armour.png").unwrap().1, "image/png");
        let sig = first["signature"].as_str().unwrap().to_string();
        let catalog_of = |b: Backend, sig: String| async move {
            call(&b, "unit_viewer_catalog", serde_json::json!({"signature": sig, "iconGeneration": 2})).await.unwrap()
        };

        // a new backend: answered from the file, same signature, same answers, same icons, no table read
        let b = backend();
        let hit = call(&b, "unit_viewer_build", build_args_json(&w.args)).await.unwrap();
        assert_eq!(hit["modelFromCache"], true);
        assert_eq!(hit["signature"], sig.as_str());
        assert_eq!(crate::index_test_support::registered_icons(&b, &hit), first_icons);
        assert_eq!(hit["iconLoadPlan"], first["iconLoadPlan"]);
        let cold = catalog_of(backend_with(&w, "cold-ref").await, sig.clone()).await;
        assert_eq!(catalog_of(b.clone(), sig.clone()).await, cold, "the cached model answers like the built one");
        let details = call(&b, "unit_viewer_details", serde_json::json!({"signature": sig, "unitKey": "u_inf"})).await.unwrap();
        assert_eq!(details["unit"]["name"], "From B");
        let parts = call(&b, "unit_viewer_parts", serde_json::json!({"signature": sig})).await.unwrap();
        assert_eq!(parts, serde_json::json!({"units": {}}));

        // cacheOnly: a hit answers, a miss answers not ready and builds nothing
        let mut only = build_args_json(&w.args);
        only["cacheOnly"] = true.into();
        let ok = call(&backend(), "unit_viewer_build", only.clone()).await.unwrap();
        assert_eq!((ok["ready"].clone(), ok["modelFromCache"].clone()), (true.into(), true.into()));
        let mut other = only.clone();
        other["language"] = "fr".into();
        let miss = call(&backend(), "unit_viewer_build", other).await.unwrap();
        assert_eq!((miss["ready"].clone(), miss["signature"].clone()), (false.into(), "".into()));

        // each part of the key misses (the file is rewritten by the build that missed, so restore the first model)
        let restore = || std::fs::write(&w.args.model_cache_path, std::fs::read(w.dir.join("model-first.bin")).unwrap()).unwrap();
        std::fs::copy(&w.args.model_cache_path, w.dir.join("model-first.bin")).unwrap();
        let mut variants: Vec<(&str, serde_json::Value)> = Vec::new();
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
            let r = call(&backend(), "unit_viewer_build", args).await.unwrap();
            assert_eq!(r["modelFromCache"], false, "{what} must miss");
        }
        // a changed db.pack (size/mtime) and a changed mod file
        restore();
        let mut db = std::fs::read(&w.args.db_pack_path).unwrap();
        db.push(0);
        std::fs::write(&w.args.db_pack_path, db).unwrap();
        assert_eq!(call(&backend(), "unit_viewer_build", build_args_json(&w.args)).await.map(|r| r["modelFromCache"].clone()).unwrap_or(true.into()), false, "db.pack");
        restore();
        let modfile = &w.args.mods[0].path;
        let mut bytes = std::fs::read(modfile).unwrap();
        bytes.push(0);
        std::fs::write(modfile, bytes).unwrap();
        assert_eq!(call(&backend(), "unit_viewer_build", build_args_json(&w.args)).await.map(|r| r["modelFromCache"].clone()).unwrap_or(true.into()), false, "mod file");

        // a corrupt or foreign file is a miss, not an error
        for junk in [&b"garbage"[..], &b""[..]] {
            std::fs::write(&w.args.model_cache_path, junk).unwrap();
            let r = call(&backend(), "unit_viewer_build", build_args_json(&w.args)).await;
            assert_eq!(r.map(|r| r["modelFromCache"].clone()).unwrap_or(true.into()), false);
        }
        let _ = std::fs::remove_dir_all(&w.dir);
    }

    async fn backend_with(w: &World, tag: &str) -> Backend {
        // a model built without any cache file, for comparing with the cached one
        let mut args = w.args.clone();
        args.model_cache_path = w.dir.join(format!("{tag}-model.bin")).to_string_lossy().into_owned();
        let b = backend();
        call(&b, "unit_viewer_build", build_args_json(&args)).await.unwrap();
        b
    }

    #[tokio::test]
    async fn build_errors() {
        let w = world("errors");
        let b = backend();
        let mut args = build_args_json(&w.args);
        args["game"] = "nope".into();
        assert_eq!(call(&b, "unit_viewer_build", args).await.unwrap_err().code, crate::INVALID_ARGS);
        let mut args = build_args_json(&w.args);
        args["dbPackPath"] = w.dir.join("missing.pack").to_string_lossy().to_string().into();
        assert_eq!(call(&b, "unit_viewer_build", args).await.unwrap_err().code, crate::INTERNAL);
        let mut args = build_args_json(&w.args);
        args["schemaPath"] = w.dir.join("missing.zst").to_string_lossy().to_string().into();
        assert_eq!(call(&b, "unit_viewer_build", args).await.unwrap_err().code, crate::INVALID_ARGS);
        let _ = std::fs::remove_dir_all(&w.dir);
    }

    #[tokio::test]
    async fn mod_variants_load_once_and_show_each_mods_values() {
        let w = world("variants");
        let b = backend();
        let built = call(&b, "unit_viewer_build", build_args_json(&w.args)).await.unwrap();
        let signature = built["signature"].as_str().unwrap().to_string();
        let ask = |unit: &str| serde_json::json!({"signature": signature, "unitKey": unit});
        let missing = call(&b, "unit_viewer_mod_variants", ask("u_inf")).await.unwrap_err();
        assert_eq!(missing.code, UNIT_VIEWER_VARIANTS_MISSING);

        let mut loading = ask("u_inf");
        loading["build"] = build_args_json(&w.args);
        let answer = call(&b, "unit_viewer_mod_variants", loading).await.unwrap();
        let men = |v: &Value| v["unit"]["numMen"].clone();
        assert_eq!(men(&answer["vanilla"]), 40);
        assert_eq!(answer["vanilla"]["unit"]["name"], "u_inf");
        let mods = answer["mods"].as_array().unwrap();
        assert_eq!(mods.len(), 2);
        assert_eq!(mods[0]["path"], w.args.mods[0].path.as_str());
        assert_eq!((men(&mods[0]["alone"]), men(&mods[0]["step"])), (10.into(), 10.into()));
        assert_eq!((men(&mods[1]["alone"]), men(&mods[1]["step"])), (7.into(), 7.into()));
        assert_eq!(mods[1]["step"]["unit"]["name"], "From B");
        assert!(answer.get("iconPaths").is_none());

        // loaded now: no build arguments needed
        assert_eq!(call(&b, "unit_viewer_mod_variants", ask("u_inf")).await.unwrap(), answer);
        assert_eq!(call(&b, "unit_viewer_mod_variants", ask("nope")).await.unwrap(), Value::Null);
        // a model for other mods takes the tables with it
        let mut changed = w.args.clone();
        changed.mods.clear();
        let other = call(&b, "unit_viewer_build", build_args_json(&changed)).await.unwrap();
        assert_eq!(call(&b, "unit_viewer_mod_variants", ask("u_inf")).await.unwrap_err().code, UNIT_VIEWER_MODEL_STALE);
        let now = serde_json::json!({"signature": other["signature"], "unitKey": "u_inf"});
        assert_eq!(call(&b, "unit_viewer_mod_variants", now).await.unwrap_err().code, UNIT_VIEWER_VARIANTS_MISSING);
        let _ = std::fs::remove_dir_all(&w.dir);
    }

    /// Every unit of the real game and mods comes out the same from its slice as from the full build.
    ///
    /// `WHMM_UV_DATA` (the game's data folder), `WHMM_UV_SCHEMA` (`schema_wh3.json.zst`), `WHMM_UV_MODS` (the enabled
    /// packs in application order, `;` between them) and, optionally, `WHMM_UV_TABLE_PACKS` (vanilla packs in load order,
    /// `db.pack` alone without it). Run it with `--release`.
    #[test]
    #[ignore = "needs the real game and mod packs"]
    fn unit_viewer_slices_equal_the_full_build_on_real_data() {
        let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("set {name}"));
        let list = |value: String| value.split(';').filter(|p| !p.is_empty()).map(str::to_string).collect::<Vec<_>>();
        let dir = std::env::temp_dir().join(format!("whmm-unit-slices-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let data = var("WHMM_UV_DATA");
        let args = UnitViewerBuildArgs {
            game: "wh3".into(),
            language: "en".into(),
            schema_path: var("WHMM_UV_SCHEMA"),
            db_pack_path: std::path::Path::new(&data).join("db.pack").to_string_lossy().into_owned(),
            vanilla_table_pack_paths: list(std::env::var("WHMM_UV_TABLE_PACKS").unwrap_or_default()),
            vanilla_db_cache_path: None,
            vanilla_loc_cache_path: None,
            vanilla_pack_index: None,
            vanilla_pack_paths: Vec::new(),
            mods: list(var("WHMM_UV_MODS"))
                .into_iter()
                .map(|path| {
                    assert!(std::path::Path::new(&path).is_file(), "no such mod {path}");
                    UnitViewerModArg { path, load_order: None, last_changed_local: None }
                })
                .collect(),
            model_cache_path: String::new(),
            cache_only: None,
            cache_path: dir.join("units-core.bin").to_string_lossy().into_owned(),
            app_version: "test".into(),
        };
        let backend = backend();
        let ctx = backend.standalone_context();
        let schema = load_schema(&args.schema_path).unwrap();
        let game = PackGame::from_id("wh3").unwrap();
        // The first read writes the vanilla core cache, so the second is timed as the app's first use is.
        drop(read_unit_tables(&ctx, &args, game, &schema, "test", None).unwrap());
        let started = std::time::Instant::now();
        let tables = read_unit_tables(&ctx, &args, game, &schema, "test", None).unwrap();
        assert!(tables.core_from_cache);
        let source = variant_source(tables, &args.mods);
        println!("tables loaded in {:?}", started.elapsed());
        let cells = source.raw().tables.iter().flatten().flat_map(|c| &c.data).flatten();
        let bytes: usize = cells.map(|v| v.capacity() + std::mem::size_of::<String>()).sum();
        println!("table cells hold {} MB (without the indexes and texts)", bytes >> 20);
        let get = |_: &str| None;
        let full = build(source.raw(), &get, &HashMap::new());
        let json = |built: &Built, key: &str| {
            built.unit(key).map(|unit| {
                let mut unit = unit.clone();
                unit.painter_variant_context = None;
                unit.visual_parts = Vec::new();
                serde_json::to_value(unit).unwrap()
            })
        };
        let constants = |built: &Built| {
            let mut constants = built.constants.clone();
            constants.stat_icon_paths.0.clear();
            serde_json::to_value(constants).unwrap()
        };
        let full_constants = constants(&full);
        let different: Vec<&str> = full
            .units
            .par_iter()
            .map(|unit| unit.key.as_str())
            .filter(|key| {
                let sliced = build(&source.slice(key), &|_| None, &HashMap::new());
                json(&sliced, key) != json(&full, key) || constants(&sliced) != full_constants
            })
            .collect();
        let _ = std::fs::remove_dir_all(&dir);
        println!("{} units compared", full.units.len());
        let mut times: Vec<_> = full
            .units
            .iter()
            .step_by(full.units.len() / 100 + 1)
            .map(|unit| {
                let started = std::time::Instant::now();
                assert!(source.variants(&unit.key, &|_| None).is_some(), "{}", unit.key);
                started.elapsed()
            })
            .collect();
        times.sort();
        println!("one unit's variants: median {:?}, slowest {:?}", times[times.len() / 2], times[times.len() - 1]);
        assert!(full.units.len() > 100, "the tables were not read");
        assert!(different.is_empty(), "{} units differ: {:?}", different.len(), &different[..different.len().min(20)]);
    }

    /// The index of a call that main could not confirm never reaches the model (see `index_test_support`).
    #[tokio::test]
    async fn an_unconfirmed_vanilla_pack_index_gives_a_degraded_model() {
        const CLAIM: &str = "ui\\unit stats\\health.png";
        let w = world("degraded");
        crate::index_test_support::degraded_scenario(crate::index_test_support::Case {
            command: "unit_viewer_build",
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
