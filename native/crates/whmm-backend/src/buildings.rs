//! The Buildings tab data build on Rust (S3d-2 part 1): a model kept in backend state keyed by its signature, and the
//! commands that build it and hand it out. The builders live in `whmm-features` (`buildings::*`); this module is the
//! adapter: argument mapping, the vanilla readers from the F2 registry, the vanilla core disk cache, the finished model
//! cache, the icon plan and cancellation. Part 2 adds the derived views on top of the model.
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use whmm_core::pack::PackGame;
use whmm_core::vanilla_pack_index::{files_under_prefix, units_to_string, FirstPackPathByName, PackIndexIdentity};
use whmm_features::buildings::assemble::{build_data, row_record, tables_of};
use whmm_features::buildings::cache::{self as core_cache, Core};
use whmm_features::buildings::derive::{
    count_landmarks, resolve_cultures_without_chains, resolve_landmarks, resolve_region_buildings, BuildingsLandmarkRegion, BuildingsLandmarksQuery,
    BuildingsRegionQuery, BuildingsRegionView, LandmarkCounts, LandmarkIndex,
};
use whmm_features::buildings::extract::{merge, table_index, Source, BUILDINGS_TABLE_SPECS};
use whmm_features::buildings::icons::{
    wanted_icons, DiplomacyIcon, IconFacts, IconIndex, BUILDING_FRAME_PACK_NAME, BUILDING_FRAME_PATH, BUILDING_ICON_PREFIXES,
    DIPLOMACY_ICON_PATHS, STRATEGIC_ICON_PATH,
};
use whmm_features::buildings::model_cache::{self, IconBytes, PackedBlob, Sources};
use whmm_features::buildings::pending::{apply_pending, validate_rows, BuildingsPendingRows, BuildingsRowIssue};
use whmm_features::buildings::types::BuiltBuildingsData;
use whmm_features::buildings::view::{build_catalog, building_icon_url, cai_rows, decorate_tile, decorate_view, BuildingsCaiRows, BuildingsCatalog, DecorateCtx, IconUrls};
use whmm_features::buildings::JsRecord;
use whmm_features::cache::{schema_hash, PackIdentity};
use whmm_features::esf_map::loader::{load_startpos_region_slot_templates, SlotArgs};
use whmm_features::icons::{normalize_icon_path, IconLoad, IconLocator, ModIconFiles};
use whmm_features::input::{read_pack_locs, read_pack_locs_exact, read_tables, SortedPack};
use whmm_features::skills::cache::CoreKey;

use crate::visuals_session::mime_type;
use crate::backend::CommandContext;
#[cfg(any(test, feature = "test-harness"))]
use crate::collect_commands;
use crate::compat::load_schema;
use crate::error::CommandError;
#[cfg(any(test, feature = "test-harness"))]
use crate::registry::Command;
use crate::unit_viewer::{base64, ui_files};
use crate::vanilla_cache::{db_reader, loc_reader};
use crate::vanilla_pack_cache::{degraded_for, degraded_model_hits, resolve_index, VanillaPackIndexArg};

/// No model was built yet.
pub const BUILDINGS_MODEL_MISSING: &str = "BUILDINGS_MODEL_MISSING";
/// The model in memory was built for another signature than the one asked for.
pub const BUILDINGS_MODEL_STALE: &str = "BUILDINGS_MODEL_STALE";

/// What the backend keeps between commands: the latest model only.
#[derive(Default)]
pub(crate) struct BuildingsState {
    model: Mutex<Option<Arc<BuildingsModel>>>,
}

impl BuildingsState {
    /// Drops the model (the next build starts empty).
    pub(crate) fn clear(&self) {
        *self.model.lock().expect("model lock") = None;
    }
}

/// The built data: parsed after a build, a zstd JSON text after a model cache hit. Both views are made on demand (a
/// hit that only serves the text never parses it; a fresh build serialises once, for the answer and the cache file).
pub(crate) struct LazyData {
    parsed: OnceLock<Option<BuiltBuildingsData>>,
    json: OnceLock<Option<String>>,
    packed: Option<PackedBlob>,
}

impl LazyData {
    fn built(data: BuiltBuildingsData) -> Self {
        let parsed = OnceLock::new();
        let _ = parsed.set(Some(data));
        LazyData { parsed, json: OnceLock::new(), packed: None }
    }

    fn packed(blob: PackedBlob) -> Self {
        LazyData { parsed: OnceLock::new(), json: OnceLock::new(), packed: Some(blob) }
    }

    /// The JSON text of the data (`JSON.stringify` of the TypeScript `BuiltBuildingsData`).
    pub(crate) fn json(&self) -> Option<&str> {
        self.json
            .get_or_init(|| match self.parsed.get() {
                Some(Some(data)) => serde_json::to_string(data).ok(),
                _ => self.packed.as_ref().and_then(PackedBlob::decode).and_then(|b| String::from_utf8(b).ok()),
            })
            .as_deref()
    }

    /// The parsed data (the views read it).
    pub(crate) fn parsed(&self) -> Option<&BuiltBuildingsData> {
        self.parsed
            .get_or_init(|| self.json().and_then(|text| serde_json::from_str(text).ok()))
            .as_ref()
    }
}

/// The merged table files and texts: in memory after a build, still compressed after a model cache hit.
pub(crate) struct LazySources {
    cell: OnceLock<Option<Sources>>,
    packed: Option<PackedBlob>,
}

impl LazySources {
    fn built(sources: Sources) -> Self {
        let cell = OnceLock::new();
        let _ = cell.set(Some(sources));
        LazySources { cell, packed: None }
    }

    fn packed(blob: PackedBlob) -> Self {
        LazySources { cell: OnceLock::new(), packed: Some(blob) }
    }

    pub(crate) fn get(&self) -> Option<&Sources> {
        self.cell.get_or_init(|| self.packed.as_ref().and_then(Sources::decode)).as_ref()
    }
}

/// The model part 2 builds on: `data = build_data(tables_of(sources.tables) + pending rows, localizations)`.
pub(crate) struct BuildingsModel {
    signature: String,
    data: LazyData,
    /// The merged table files (vanilla, mods in the order given, the startpos rows last) and the captured texts the data
    /// was built from.
    sources: LazySources,
    /// The merged `slot_templates_tables` rows.
    slot_templates: Vec<JsRecord<String>>,
    facts: IconFacts,
    /// The icons that were loaded (normalised paths).
    pub(crate) loaded: HashSet<String>,
    icons: Vec<IconBytes>,
    /// The identity (size and mtime) each pack of the icon plan had when its icons were read, by pack path.
    icon_pack_ids: HashMap<String, PackIdentity>,
    build: BuildingsBuildResult,
    /// The index identity this model was built for while it was unconfirmed (a degraded model).
    degraded_for: Option<PackIndexIdentity>,
    /// The vanilla `db.pack` (the clone source a row no pack claims falls back to).
    db_pack_path: String,
    /// The last pending rows overlay: the rows as JSON text and the data they give (catalog and region view are asked
    /// per edit with the same rows). Held while it is built, so a second caller with the same rows waits and hits.
    overlay: Mutex<Option<(String, Arc<BuiltBuildingsData>)>>,
    /// The landmark chains of the base data, found on first use.
    landmarks: OnceLock<LandmarkIndex>,
    /// The counts of the last campaign asked for, with whether settlements and ports are in them.
    landmark_counts: Mutex<Option<((String, bool), LandmarkCounts)>>,
}

/// The bytes of the icons of `plan` that `previous` already holds: the same normalised path, read out of the same pack
/// path, whose pack identity did not change since. Keyed by normalised path.
fn reusable_icons(previous: Option<&BuildingsModel>, plan: &[IconLoad], now: &HashMap<String, Option<PackIdentity>>) -> HashMap<String, Arc<[u8]>> {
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

/// `base64` decoding (the frame travels as base64 inside the data).
pub(crate) fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let value = |c: u8| -> Option<u32> {
        match c {
            b'A'..=b'Z' => Some(u32::from(c - b'A')),
            b'a'..=b'z' => Some(u32::from(c - b'a') + 26),
            b'0'..=b'9' => Some(u32::from(c - b'0') + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    let bytes: Vec<u8> = text.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    for chunk in bytes.chunks(4) {
        let pad = chunk.iter().filter(|&&c| c == b'=').count();
        if chunk.len() != 4 || pad > 2 {
            return None;
        }
        let mut n = 0u32;
        for &c in &chunk[..4 - pad] {
            n = (n << 6) | value(c)?;
        }
        n <<= 6 * pad as u32;
        out.push((n >> 16) as u8);
        if pad < 2 {
            out.push((n >> 8) as u8);
        }
        if pad < 1 {
            out.push(n as u8);
        }
    }
    Some(out)
}

/// Model cache writes in flight (they run off the build's path; tests wait for them).
pub(crate) static PENDING_MODEL_SAVES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Writes the finished model to its cache file on a thread of its own, unless a newer build replaced it meanwhile.
fn save_model_in_background(backend: &crate::backend::Backend, model: Arc<BuildingsModel>, path: String, app_version: String) {
    use std::sync::atomic::Ordering;
    // A degraded model (built without the index it should have had) is never written.
    if model.degraded_for.is_some() {
        return;
    }
    PENDING_MODEL_SAVES.fetch_add(1, Ordering::SeqCst);
    let backend = backend.clone();
    std::thread::spawn(move || {
        let current = backend.shared.buildings.model.lock().expect("buildings lock").as_ref().map(|m| m.signature.clone());
        if current.as_deref() == Some(model.signature.as_str()) {
            if let (Some(json), Some(sources)) = (model.data.json(), model.sources.get()) {
                if let Err(e) = model_cache::save(
                    &path,
                    &model.signature,
                    &app_version,
                    &model.facts,
                    &model.slot_templates,
                    json,
                    &sources.tables,
                    &sources.localizations,
                    &model.build.icon_load_plan,
                    &model.icons,
                ) {
                    log::warn!("buildings: cannot write {path}: {e}");
                }
            }
        }
        PENDING_MODEL_SAVES.fetch_sub(1, Ordering::SeqCst);
        crate::backend::collect_allocator_later();
    });
}

pub(crate) fn model_for(ctx: &CommandContext, signature: &str) -> Result<Arc<BuildingsModel>, CommandError> {
    let model = ctx.backend().shared.buildings.model.lock().expect("buildings lock").clone();
    match model {
        None => Err(CommandError::new(BUILDINGS_MODEL_MISSING, "The buildings data was not built yet")),
        Some(m) if m.signature != signature => {
            Err(CommandError::new(BUILDINGS_MODEL_STALE, "The buildings data was rebuilt for other mods; build it again"))
        }
        Some(m) => Ok(m),
    }
}

// ---------------------------------------------------------------------------------------------------------------
// buildings_build

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct BuildingsModArg {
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
pub struct BuildingsBuildArgs {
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
    /// Every vanilla pack path in load order (the WVPI answers with pack names, these give the paths). The building
    /// frame is read out of the one named `ui2.pack`.
    #[serde(default)]
    pub vanilla_pack_paths: Vec<String>,
    /// Enabled mods in the REVERSE of `sortByNameAndLoadOrder` (the order the TypeScript build used): rows and texts
    /// are applied in this order and the last listed wins, so the first sorted mod wins everything.
    pub mods: Vec<BuildingsModArg>,
    /// The region slot template rows the startpos ESF gives (`loadStartposRegionSlotTemplates`), appended to
    /// `start_pos_region_slot_templates_tables` after the merge. Part of the signature. Absent means the build reads
    /// them itself from `dataFolder` and the mods (S3e: the effective startpos files, cached on disk at
    /// `startposSlotTemplateCachePath`); `[]` means none.
    #[serde(default)]
    #[specta(optional)]
    pub startpos_slot_template_rows: Option<Vec<BTreeMap<String, String>>>,
    /// The game's `data` folder (the loose vanilla startpos files live in `campaigns` under it). Only read when
    /// `startposSlotTemplateRows` is absent; without it the rows are empty.
    #[serde(default)]
    #[specta(optional)]
    pub data_folder: Option<String>,
    /// The disk cache of the startpos rows (only read and written when `startposSlotTemplateRows` is absent).
    #[serde(default)]
    #[specta(optional)]
    pub startpos_slot_template_cache_path: Option<String>,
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
pub struct BuildingsBuildResult {
    /// Identifies the model; every other command passes it back.
    pub signature: String,
    /// `false` only for a `cacheOnly` build that missed: nothing was built and `signature` is empty.
    pub ready: bool,
    /// Whether the finished model came from its disk cache (no table was read).
    pub model_from_cache: bool,
    /// Whether the vanilla core came from the disk cache.
    pub core_from_cache: bool,
    /// The icons that exist: read each `path` out of `packPath` (the last pack holding it wins). The building frame is
    /// first (`ui\skins\default\building_frame.png`, out of `ui2.pack`) when there is one.
    pub icon_load_plan: Vec<IconLoad>,
    /// The icon registry generation the icon URLs of this build carry. The backend registers the bytes of the icons the
    /// plan names that could be read (a model cache hit opens no pack) before it answers.
    pub icon_generation: u32,
    /// Variant `icon` cell as a bare lower case name -> the packed file that holds it (`iconPathByBaseName`).
    pub icon_path_by_base_name: JsRecord<String>,
    /// Every icon of the browse folder, including icons no row uses (`buildingIconPaths`).
    pub building_icon_paths: Vec<String>,
    /// The diplomacy icons that were loaded: build `diplomacyIconUrls` as `iconAssetUrl(generation, path)` per key.
    pub diplomacy_icons: Vec<DiplomacyIcon>,
    /// The faction flag paths that were loaded (the map's flag lookup).
    pub faction_flag_paths: Vec<String>,
    /// Built while the vanilla pack index was unconfirmed (never saved to the model cache; false for a model loaded
    /// from disk and for a not-ready `cacheOnly` result).
    pub degraded: bool,
}

struct ModRead {
    source: Source,
    ui_files: Vec<String>,
}

#[allow(clippy::too_many_arguments)]
fn signature_of(
    args: &BuildingsBuildArgs,
    schema_hash: &str,
    db: &PackIdentity,
    frame: Option<&PackIdentity>,
    loc: Option<&PackIdentity>,
    mods: &[Option<PackIdentity>],
    startpos_rows: &[BTreeMap<String, String>],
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
    let startpos = serde_json::to_vec(startpos_rows).unwrap_or_default();
    serde_json::json!({
        "feature": "buildings",
        "game": args.game,
        "language": args.language,
        "schema": schema_hash,
        "db": { "size": db.size, "mtimeMs": db.mtime_ms },
        "frame": frame.map(|f| serde_json::json!({ "size": f.size, "mtimeMs": f.mtime_ms })),
        "loc": loc.map(|l| serde_json::json!({ "size": l.size, "mtimeMs": l.mtime_ms })),
        "startpos": { "rows": startpos_rows.len(), "hash": schema_hash_of(&startpos) },
        "mods": mods,
    })
    .to_string()
}

/// The startpos rows of a build: the ones the caller sent, else read from the effective startpos files (`mods` come
/// in the reverse of `sortByNameAndLoadOrder`; the startpos pick wants that order).
fn startpos_rows_of(args: &BuildingsBuildArgs, game: PackGame) -> Vec<BTreeMap<String, String>> {
    if let Some(rows) = &args.startpos_slot_template_rows {
        return rows.clone();
    }
    let sorted: Vec<String> = args.mods.iter().rev().map(|m| m.path.clone()).collect();
    let loaded = load_startpos_region_slot_templates(&SlotArgs {
        game_id: &args.game,
        game,
        data_folder: args.data_folder.as_deref().unwrap_or(""),
        mods: &sorted,
        cache_path: args.startpos_slot_template_cache_path.as_deref(),
    });
    loaded.rows.iter().map(|row| row.to_db_row()).collect()
}

fn schema_hash_of(bytes: &[u8]) -> String {
    schema_hash(bytes)
}

fn not_ready() -> BuildingsBuildResult {
    BuildingsBuildResult {
        signature: String::new(),
        ready: false,
        model_from_cache: false,
        core_from_cache: false,
        icon_load_plan: Vec::new(),
        icon_generation: 0,
        icon_path_by_base_name: JsRecord::new(),
        building_icon_paths: Vec::new(),
        diplomacy_icons: Vec::new(),
        faction_flag_paths: Vec::new(),
        degraded: false,
    }
}

fn result_of(
    signature: String,
    model_from_cache: bool,
    core_from_cache: bool,
    plan: Vec<IconLoad>,
    facts: &IconFacts,
    degraded: bool,
) -> BuildingsBuildResult {
    BuildingsBuildResult {
        signature,
        ready: true,
        model_from_cache,
        core_from_cache,
        icon_load_plan: plan,
        icon_generation: 0,
        icon_path_by_base_name: facts.icon_path_by_base_name.clone(),
        building_icon_paths: facts.building_icon_paths.clone(),
        diplomacy_icons: facts.diplomacy_icons.clone(),
        faction_flag_paths: facts.faction_flag_paths.clone(),
        degraded,
    }
}

/// The pack path of `ui2.pack` among the vanilla pack paths.
fn frame_pack_of(paths: &[String]) -> Option<String> {
    paths
        .iter()
        .find(|p| std::path::Path::new(p).file_name().is_some_and(|n| n.to_string_lossy().to_lowercase() == BUILDING_FRAME_PACK_NAME))
        .cloned()
}

/// Builds the buildings model (vanilla core from the disk cache or the vanilla packs, then the mods in order) and keeps
/// it as the current one. A build for the signature that is already current is answered from memory.
pub async fn buildings_build(ctx: CommandContext, args: BuildingsBuildArgs) -> Result<BuildingsBuildResult, CommandError> {
    let mut result = buildings_build_inner(ctx.clone(), args).await?;
    if result.ready {
        let model = ctx.backend().shared.buildings.model.lock().expect("buildings lock").clone();
        let icons = model
            .filter(|model| model.signature == result.signature)
            .map(|model| model.icons.iter().map(|icon| (icon.path.clone(), icon.bytes.clone(), mime_type(&icon.path).to_owned())).collect())
            .unwrap_or_default();
        result.icon_generation = ctx.backend().app().register_icons(icons);
    }
    Ok(result)
}

async fn buildings_build_inner(ctx: CommandContext, args: BuildingsBuildArgs) -> Result<BuildingsBuildResult, CommandError> {
    let game = PackGame::from_id(&args.game)
        .ok_or_else(|| CommandError::invalid_args(format!("Unknown game {}", args.game)))?;
    let backend = ctx.backend().clone();
    backend
        .spawn_heavy(move || {
            let registry = &ctx.backend().shared.caches;
            let db_identity = PackIdentity::of(&args.db_pack_path)
                .ok_or_else(|| CommandError::internal(format!("Cannot read {}", args.db_pack_path)))?;
            let frame_pack = frame_pack_of(&args.vanilla_pack_paths);
            let frame_identity = frame_pack.as_deref().and_then(PackIdentity::of);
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
            let startpos_rows = startpos_rows_of(&args, game);
            let signature = signature_of(
                &args,
                &hash,
                &db_identity,
                frame_identity.as_ref(),
                loc_identity.as_ref(),
                &mod_identities,
                &startpos_rows,
            );
            let previous: Option<Arc<BuildingsModel>> = ctx.backend().shared.buildings.model.lock().expect("buildings lock").clone();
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
                let result = result_of(signature.clone(), true, false, cached.icon_load_plan, &cached.facts, false);
                let model = BuildingsModel {
                    signature,
                    data: LazyData::packed(cached.data),
                    sources: LazySources::packed(cached.sources),
                    slot_templates: cached.slot_templates,
                    facts: cached.facts,
                    loaded: cached.icons.iter().map(|i| normalize_icon_path(&i.path)).collect(),
                    icons: cached.icons,
                    icon_pack_ids,
                    build: result.clone(),
                    degraded_for: None,
                    db_pack_path: args.db_pack_path.clone(),
                    overlay: Mutex::new(None),
                    landmarks: OnceLock::new(),
                    landmark_counts: Mutex::new(None),
                };
                ctx.check_cancelled()?;
                *ctx.backend().shared.buildings.model.lock().expect("buildings lock") = Some(Arc::new(model));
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

            // The vanilla core: disk cache, else the vanilla packs, the frame and the vanilla loc.
            let table_packs: Vec<String> = if args.vanilla_table_pack_paths.is_empty() {
                vec![args.db_pack_path.clone()]
            } else {
                args.vanilla_table_pack_paths.clone()
            };
            let identities: Option<Vec<PackIdentity>> = table_packs
                .iter()
                .map(|p| PackIdentity::of(p))
                .chain(frame_pack.as_ref().map(|_| frame_identity.clone()))
                .chain(args.vanilla_loc_cache_path.as_ref().map(|_| loc_identity.clone()))
                .collect();
            let key = identities.as_ref().map(|ids| CoreKey::new(&args.game, &args.app_version, &hash, ids));
            let cached = key.as_ref().and_then(|k| core_cache::load(&args.cache_path, k));
            let core_from_cache = cached.is_some();
            let vanilla: Core = match cached {
                Some(core) => core,
                None => {
                    let mut source = Source::default();
                    for path in &table_packs {
                        ctx.check_cancelled()?;
                        let pack = SortedPack::open(path, game)
                            .map_err(|e| CommandError::internal(format!("Failed to read the vanilla building tables: {e}")))?;
                        source.apply_pack(read_tables(&pack, &BUILDING_TABLE_SPECS_REF, &schema, vanilla_db.as_deref()), path);
                    }
                    // an empty vanilla text is kept: the TypeScript's `trie.get` returns it
                    let get = |key: &str| vanilla_loc.as_ref().and_then(|v| v.get(key).ok().flatten());
                    source.capture(&get, None);
                    let building_frame = frame_pack
                        .as_deref()
                        .and_then(|p| SortedPack::open(p, game).ok())
                        .and_then(|pack| pack.read_file_normalized(BUILDING_FRAME_PATH))
                        .map(|bytes| base64(&bytes));
                    let core = Core { source, building_frame };
                    if let Some(key) = &key {
                        if let Err(e) = core_cache::save(&args.cache_path, key, &core) {
                            log::warn!("buildings: cannot write {}: {e}", args.cache_path);
                        }
                    }
                    core
                }
            };
            ctx.check_cancelled()?;
            let Core { source: vanilla_source, building_frame } = vanilla;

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
                            source.apply_pack(read_tables(&pack, &BUILDING_TABLE_SPECS_REF, &schema, None), &m.path);
                            let exact = read_pack_locs_exact(&pack);
                            let entries = read_pack_locs(&pack);
                            // `getLoc` of a mod is its own trie: a stored empty text is returned
                            source.capture(&|key: &str| exact.get(key).cloned(), Some(&entries));
                            ModRead { source, ui_files: ui_files(&pack) }
                        }
                        Err(message) => {
                            // like `readPack`: an unreadable pack is an empty one
                            log::warn!("buildings: {message}");
                            ModRead { source: Source::default(), ui_files: Vec::new() }
                        }
                    })
                })
                .collect();
            // The files of the packs icons can come from, lowest priority first: without a vanilla pack index the
            // vanilla packs that can hold UI icons (the mods still win), then the mods.
            let mut pack_files: Vec<(String, Vec<String>)> = Vec::new();
            if index.is_none() {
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
                        pack_files.push((path.clone(), ui_files(&pack)));
                    }
                }
            }
            let mut mod_sources: Vec<Source> = Vec::new();
            for (m, read) in args.mods.iter().zip(reads) {
                let read = read?;
                pack_files.push((m.path.clone(), read.ui_files));
                mod_sources.push(read.source);
            }
            let merged = merge(vanilla_source, mod_sources, &startpos_rows);
            let mut data = {
                let get = |key: &str| merged.localizations.get(key).cloned();
                build_data(&tables_of(&merged.tables), &get)
            };
            data.building_frame = building_frame.clone();
            data.clone_source_pack_paths = Some(merged.clone_source_pack_paths.clone());
            ctx.check_cancelled()?;

            // The icon index: the building icon folders of the vanilla packs, then the packs above them in order.
            let mut icon_index = IconIndex::default();
            if let Some(index) = index.as_ref() {
                for prefix in BUILDING_ICON_PREFIXES {
                    for (path, _pack) in files_under_prefix(index, prefix) {
                        icon_index.record(&units_to_string(&path));
                    }
                }
            }
            for (_, files) in &pack_files {
                for name in files {
                    icon_index.record(name);
                }
            }

            // The icon plan (the last pack holding a path wins, mods after vanilla) and the bytes.
            let frame_bytes = building_frame.as_deref().and_then(base64_decode);
            let wanted = wanted_icons(&data, &icon_index, frame_bytes.is_some());
            let by_name = FirstPackPathByName::new(&args.vanilla_pack_paths);
            let vanilla_lookup = |path: &str| by_name.first_pack_holding(index.as_ref()?, path);
            let mod_icons: Vec<ModIconFiles> =
                pack_files.iter().map(|(path, files)| ModIconFiles::new(path, files.iter().map(String::as_str))).collect();
            let locator = IconLocator { vanilla: &vanilla_lookup, mods: &mod_icons };
            let to_plan: Vec<String> = wanted.paths.iter().filter(|p| p.as_str() != BUILDING_FRAME_PATH).cloned().collect();
            let mut plan = locator.plan(&to_plan);
            if frame_bytes.is_some() {
                plan.insert(
                    0,
                    IconLoad { path: BUILDING_FRAME_PATH.to_string(), pack_path: frame_pack.clone().unwrap_or_default() },
                );
            }
            // Icons the previous model holds out of an unchanged pack are not read again; only the rest is.
            let pack_ids = identities_of_plan(&plan);
            let mut bytes_of = reusable_icons(previous.as_deref(), &plan, &pack_ids);
            let mut by_pack: Vec<(String, Vec<&IconLoad>)> = Vec::new();
            let mut pack_slot: HashMap<&str, usize> = HashMap::new();
            for load in plan.iter().filter(|l| l.path != BUILDING_FRAME_PATH && !bytes_of.contains_key(&normalize_icon_path(&l.path))) {
                let slot = *pack_slot.entry(load.pack_path.as_str()).or_insert_with(|| {
                    by_pack.push((load.pack_path.clone(), Vec::new()));
                    by_pack.len() - 1
                });
                by_pack[slot].1.push(load);
            }
            for (pack_path, loads) in &by_pack {
                ctx.check_cancelled()?;
                let Ok(pack) = SortedPack::open(pack_path, game) else { continue };
                // the plan keeps the path as the rows spell it; the pack lookup wants the normalised name
                let normalised: Vec<String> = loads.iter().map(|l| normalize_icon_path(&l.path)).collect();
                let wanted: HashSet<&str> = normalised.iter().map(String::as_str).collect();
                bytes_of.extend(pack.read_files_normalized(&wanted).into_iter().map(|(path, bytes)| (path, bytes.into())));
            }
            let mut icons: Vec<IconBytes> = Vec::new();
            for load in &plan {
                if load.path == BUILDING_FRAME_PATH {
                    if let Some(bytes) = &frame_bytes {
                        icons.push(IconBytes { path: load.path.clone(), bytes: bytes.as_slice().into() });
                    }
                } else if let Some(bytes) = bytes_of.remove(&normalize_icon_path(&load.path)) {
                    icons.push(IconBytes { path: load.path.clone(), bytes });
                }
            }
            let loaded: HashSet<String> = icons.iter().map(|i| normalize_icon_path(&i.path)).collect();
            let facts = IconFacts {
                icon_path_by_base_name: wanted.icon_path_by_base_name.clone(),
                building_icon_paths: icon_index.browse_paths().to_vec(),
                diplomacy_icons: DIPLOMACY_ICON_PATHS
                    .iter()
                    .filter(|(_, path)| loaded.contains(&normalize_icon_path(path)))
                    .map(|(key, path)| DiplomacyIcon { key: (*key).to_string(), path: (*path).to_string() })
                    .collect(),
                faction_flag_paths: wanted.faction_flag_paths.iter().filter(|p| loaded.contains(&normalize_icon_path(p))).cloned().collect(),
            };
            let slot_templates: Vec<JsRecord<String>> = table_index("slot_templates_tables")
                .map(|at| {
                    merged.tables[at]
                        .iter()
                        .flat_map(|chunk| (0..chunk.rows).map(move |row| row_record(&whmm_features::unit_viewer::extract::Row { chunk, row })))
                        .collect()
                })
                .unwrap_or_default();
            let result = result_of(signature.clone(), false, core_from_cache, plan, &facts, degraded.is_some());
            let model = Arc::new(BuildingsModel {
                signature,
                icon_pack_ids: known_identities(pack_ids),
                data: LazyData::built(data),
                sources: LazySources::built(Sources { tables: merged.tables, localizations: merged.localizations }),
                slot_templates,
                facts,
                loaded,
                icons,
                build: result.clone(),
                degraded_for: degraded,
                db_pack_path: args.db_pack_path.clone(),
                overlay: Mutex::new(None),
                landmarks: OnceLock::new(),
                landmark_counts: Mutex::new(None),
            });
            ctx.check_cancelled()?;
            *ctx.backend().shared.buildings.model.lock().expect("buildings lock") = Some(model.clone());
            save_model_in_background(ctx.backend(), model, args.model_cache_path.clone(), args.app_version.clone());
            Ok::<_, CommandError>(result)
        })
        .await?
}

/// The table specs as a slice (the readers take `&[TableSpec]`).
const BUILDING_TABLE_SPECS_REF: &[whmm_features::input::TableSpec] = &BUILDINGS_TABLE_SPECS;

// ---------------------------------------------------------------------------------------------------------------
// buildings_slot_template_resources

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct BuildingsSlotTemplateResourcesArgs {
    pub signature: String,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct BuildingsSlotTemplateResource {
    pub key: String,
    pub resource: String,
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct BuildingsSlotTemplateResourcesResult {
    /// The `slot_templates_tables` rows that name a resource, in table order (`readSaveForMap` maps the lower cased
    /// `key` to the `resource`; a later row wins).
    pub resources: Vec<BuildingsSlotTemplateResource>,
}

#[cfg(any(test, feature = "test-harness"))]
/// The slot template to resource pairs of the merged `slot_templates_tables`.
pub async fn buildings_slot_template_resources(
    ctx: CommandContext,
    args: BuildingsSlotTemplateResourcesArgs,
) -> Result<BuildingsSlotTemplateResourcesResult, CommandError> {
    let model = model_for(&ctx, &args.signature)?;
    Ok(BuildingsSlotTemplateResourcesResult { resources: slot_template_resources(&model) })
}

/// The `slot_templates_tables` rows that name a resource, in table order (also read by `campaign_save_read`).
pub(crate) fn slot_template_resources(model: &BuildingsModel) -> Vec<BuildingsSlotTemplateResource> {
    model
        .slot_templates
        .iter()
        .filter_map(|row| {
            let (key, resource) = (row.get("key")?, row.get("resource")?);
            (!key.is_empty() && !resource.is_empty()).then(|| BuildingsSlotTemplateResource { key: key.clone(), resource: resource.clone() })
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------------------------
// buildings_catalog, buildings_region_view, buildings_landmarks, buildings_cai_rows

/// The data the pending rows give (`applyPendingBuildingsRows`), or `None` when the base data applies. The model is never
/// changed; the last overlay is kept by the rows it was built for.
fn overlay_for(model: &BuildingsModel, pending: Option<&BuildingsPendingRows>) -> Result<Option<Arc<BuiltBuildingsData>>, CommandError> {
    let Some(pending) = pending.filter(|p| !p.0.is_empty()) else { return Ok(None) };
    let key = serde_json::to_string(pending).map_err(|e| CommandError::internal(format!("Cannot serialise the pending rows: {e}")))?;
    let mut slot = model.overlay.lock().expect("buildings overlay lock");
    if let Some((cached_key, data)) = slot.as_ref() {
        if *cached_key == key {
            return Ok(Some(data.clone()));
        }
    }
    let sources = model.sources.get().ok_or_else(|| CommandError::internal("The cached buildings model holds damaged tables"))?;
    let base = model.data.parsed().ok_or_else(|| CommandError::internal("The cached buildings model holds damaged data"))?;
    let Some(mut data) = apply_pending(&tables_of(&sources.tables), &sources.localizations, pending) else { return Ok(None) };
    // The frame is an asset added after the table extraction, and the clone sources are facts of the packs.
    data.building_frame = base.building_frame.clone();
    data.clone_source_pack_paths = base.clone_source_pack_paths.clone();
    let data = Arc::new(data);
    *slot = Some((key, data.clone()));
    Ok(Some(data))
}

pub(crate) fn base_data(model: &BuildingsModel) -> Result<&BuiltBuildingsData, CommandError> {
    model.data.parsed().ok_or_else(|| CommandError::internal("The cached buildings model holds damaged data"))
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct BuildingsCatalogArgs {
    pub signature: String,
    /// The icon asset generation the URLs carry (a cache buster owned by the caller).
    pub icon_generation: u32,
    /// The rows the user has added or edited, by table (see `docs/NATIVE.md`); the model itself is never changed.
    #[serde(default)]
    #[specta(optional)]
    pub pending_rows: Option<BuildingsPendingRows>,
}

/// `getBuildingsCatalog` without the session fields main adds (`dbPackPath`, `tableSchemas`, `moddersPrefix`), with the
/// pending rows applied.
pub async fn buildings_catalog(ctx: CommandContext, args: BuildingsCatalogArgs) -> Result<BuildingsCatalog, CommandError> {
    let model = model_for(&ctx, &args.signature)?;
    let backend = ctx.backend().clone();
    backend
        .spawn_cpu(move || {
            ctx.check_cancelled()?;
            let overlay = overlay_for(&model, args.pending_rows.as_ref())?;
            let data = match overlay.as_deref() {
                Some(data) => data,
                None => base_data(&model)?,
            };
            let icons = IconUrls { loaded: &model.loaded, generation: args.icon_generation };
            Ok(build_catalog(data, &model.facts.building_icon_paths, &icons))
        })
        .await?
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct BuildingsRegionViewArgs {
    pub signature: String,
    pub icon_generation: u32,
    pub query: BuildingsRegionQuery,
    #[serde(default)]
    #[specta(optional)]
    pub pending_rows: Option<BuildingsPendingRows>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct BuildingsRegionViewResult {
    /// The board; NO catalog (user decision: the catalog is fetched on its own).
    pub view: BuildingsRegionView,
    /// Problems with the pending rows, checked against the base data; only when `pendingRows` was passed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub row_issues: Option<Vec<BuildingsRowIssue>>,
}

/// `getBuildingsRegionView` without the catalog: the view with the pending rows applied and decorated, and the issues of
/// the pending rows.
pub async fn buildings_region_view(ctx: CommandContext, args: BuildingsRegionViewArgs) -> Result<BuildingsRegionViewResult, CommandError> {
    let model = model_for(&ctx, &args.signature)?;
    let backend = ctx.backend().clone();
    backend
        .spawn_cpu(move || {
            ctx.check_cancelled()?;
            let pending = args.pending_rows.as_ref();
            let base = base_data(&model)?;
            let overlay = overlay_for(&model, pending)?;
            let data = overlay.as_deref().unwrap_or(base);
            let mut view = resolve_region_buildings(data, &args.query);
            view.cultures_without_chains = resolve_cultures_without_chains(data, &args.query);
            let decorate = DecorateCtx {
                icons: IconUrls { loaded: &model.loaded, generation: args.icon_generation },
                icon_path_by_base_name: &model.facts.icon_path_by_base_name,
                clone_paths: base.clone_source_pack_paths.as_ref(),
                db_pack_path: &model.db_pack_path,
            };
            decorate_view(&mut view, &decorate);
            // Validated against the base data: every pending row exists in the derived data by construction.
            let row_issues = pending.map(|p| validate_rows(base, p));
            Ok(BuildingsRegionViewResult { view, row_issues })
        })
        .await?
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct BuildingsLandmarksArgs {
    pub signature: String,
    pub icon_generation: u32,
    pub query: BuildingsLandmarksQuery,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct BuildingsLandmarksResult {
    /// The strategic location icon, when a pack holds it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon_url: Option<String>,
    pub regions: Vec<BuildingsLandmarkRegion>,
    pub counts: LandmarkCounts,
}

/// `getBuildingsLandmarks`: the regions of a campaign with buildings only they offer. Pending rows are not applied.
pub async fn buildings_landmarks(ctx: CommandContext, args: BuildingsLandmarksArgs) -> Result<BuildingsLandmarksResult, CommandError> {
    if args.query.campaign.is_empty() {
        return Err(CommandError::invalid_args("The campaign is missing".to_string()));
    }
    let model = model_for(&ctx, &args.signature)?;
    let backend = ctx.backend().clone();
    backend
        .spawn_cpu(move || {
            ctx.check_cancelled()?;
            let data = base_data(&model)?;
            let index = model.landmarks.get_or_init(|| LandmarkIndex::build(data));
            let mut regions = resolve_landmarks(data, index, &args.query);
            let decorate = DecorateCtx {
                icons: IconUrls { loaded: &model.loaded, generation: args.icon_generation },
                icon_path_by_base_name: &model.facts.icon_path_by_base_name,
                clone_paths: data.clone_source_pack_paths.as_ref(),
                db_pack_path: &model.db_pack_path,
            };
            for region in &mut regions {
                for tile in &mut region.tiles {
                    decorate_tile(tile, &decorate);
                }
                for version in region.levels.values_mut().flat_map(|level| level.versions.iter_mut()) {
                    version.icon_url = building_icon_url(version.icon_path.as_deref(), &decorate);
                }
            }
            let counts = {
                let key = (args.query.campaign.clone(), args.query.include_settlements_and_ports);
                let mut held = model.landmark_counts.lock().expect("landmark counts lock");
                match &*held {
                    Some((held_key, counts)) if *held_key == key => counts.clone(),
                    _ => {
                        let counts = count_landmarks(data, index, &key.0, key.1);
                        *held = Some((key, counts.clone()));
                        counts
                    }
                }
            };
            Ok(BuildingsLandmarksResult {
                icon_url: decorate.icons.url(Some(STRATEGIC_ICON_PATH)),
                regions,
                counts,
            })
        })
        .await?
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct BuildingsCaiRowsArgs {
    pub signature: String,
    pub chain_key: String,
    #[serde(default)]
    #[specta(optional)]
    pub pending_rows: Option<BuildingsPendingRows>,
}

/// `getBuildingsCaiRows`: a chain's whole CAI rows (with the pending rows applied) and its superchain.
pub async fn buildings_cai_rows(ctx: CommandContext, args: BuildingsCaiRowsArgs) -> Result<BuildingsCaiRows, CommandError> {
    let model = model_for(&ctx, &args.signature)?;
    let backend = ctx.backend().clone();
    backend
        .spawn_cpu(move || {
            ctx.check_cancelled()?;
            let overlay = overlay_for(&model, args.pending_rows.as_ref())?;
            let data = match overlay.as_deref() {
                Some(data) => data,
                None => base_data(&model)?,
            };
            Ok(cai_rows(data, &args.chain_key))
        })
        .await?
}

#[cfg(any(test, feature = "test-harness"))]
pub fn commands() -> Vec<Command> {
    collect_commands![
        buildings_build,
        buildings_slot_template_resources,
        buildings_catalog,
        buildings_region_view,
        buildings_landmarks,
        buildings_cai_rows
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

    const SCHEMA: &[(&str, &[(&str, &str)])] = &[
        ("building_chains_tables", &[("key", "StringU8"), ("building_superchain", "StringU8")]),
        ("building_levels_tables", &[("level_name", "StringU8"), ("chain", "StringU8"), ("level", "I32")]),
        (
            "building_culture_variants_tables",
            &[("building", "StringU8"), ("culture", "StringU8"), ("subculture", "StringU8"), ("faction", "StringU8"), ("icon", "StringU8")],
        ),
        ("effects_tables", &[("effect", "StringU8"), ("icon", "StringU8")]),
        ("building_effects_junction_tables", &[("building", "StringU8"), ("effect", "StringU8"), ("effect_scope", "StringU8"), ("value", "I32")]),
        ("factions_tables", &[("key", "StringU8"), ("flags_path", "StringU8")]),
        ("slot_templates_tables", &[("key", "StringU8"), ("resource", "StringU8")]),
        ("slot_template_permitted_building_chains_tables", &[("slot_template", "StringU8"), ("chain", "StringU8")]),
        ("building_set_to_building_junctions_tables", &[("building_chain", "StringU8"), ("building_set", "StringU8")]),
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
        args: BuildingsBuildArgs,
        ui2: String,
    }

    /// mod A: renames chain_a, sets lvl_2 to 5, adds chain_b, its own `ic` building icon. mod B: renames chain_a again,
    /// sets lvl_2 to 7, a translation with a replacement.
    fn mod_a() -> Vec<u8> {
        build_pack(&[
            Entry { name: "db\\building_chains_tables\\mod__", payload: table("SS", &[&["chain_b", "sc"]]) },
            Entry { name: "db\\building_levels_tables\\mod__", payload: table("SSI", &[&["lvl_2", "chain_a", "5"], &["lvl_b", "chain_b", "1"]]) },
            Entry { name: "text\\db\\mod.loc", payload: loc_file(&[("building_chains_encyclopedia_name_chain_a", "From A"), ("building_chains_encyclopedia_name_chain_b", "Chain B")]) },
            Entry { name: "ui\\buildings\\icons\\ic.png", payload: vec![9] },
        ])
    }

    fn mod_b() -> Vec<u8> {
        build_pack(&[
            Entry { name: "db\\building_levels_tables\\mod__", payload: table("SSI", &[&["lvl_2", "chain_a", "7"]]) },
            Entry {
                name: "text\\db\\mod.loc",
                payload: loc_file(&[("building_chains_encyclopedia_name_chain_a", "From B {{tr:tok}}"), ("ui_text_replacements_localised_text_tok", "Tok")]),
            },
        ])
    }

    fn world(tag: &str) -> World {
        let dir = std::env::temp_dir().join(format!("whmm-bld-be-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = build_pack(&[
            Entry { name: "db\\building_chains_tables\\data__", payload: table("SS", &[&["chain_a", "sc"]]) },
            Entry { name: "db\\building_levels_tables\\data__", payload: table("SSI", &[&["lvl_1", "chain_a", "1"], &["lvl_2", "chain_a", "2"]]) },
            Entry { name: "db\\building_culture_variants_tables\\data__", payload: table("SSSSS", &[&["lvl_1", "", "", "", "ic"]]) },
            Entry { name: "db\\effects_tables\\data__", payload: table("SS", &[&["eff", "e.png"]]) },
            Entry { name: "db\\building_effects_junction_tables\\data__", payload: table("SSSI", &[&["lvl_1", "eff", "scope", "3"]]) },
            Entry { name: "db\\factions_tables\\data__", payload: table("SS", &[&["fac", "ui/Flags/Fac"]]) },
            Entry { name: "db\\slot_templates_tables\\data__", payload: table("SS", &[&["tmpl", "res"]]) },
        ]);
        let db_path = write(&dir, "db.pack", &db);
        let ui2 = build_pack(&[
            Entry { name: "ui\\skins\\default\\building_frame.png", payload: vec![7] },
            Entry { name: "ui\\buildings\\icons\\ic.png", payload: vec![1] },
            Entry { name: "ui\\buildings\\icons\\browse.png", payload: vec![5] },
            Entry { name: "ui\\campaign ui\\diplomacy_icons\\diplomatic_option_soft_access.png", payload: vec![2] },
            Entry { name: "ui\\flags\\fac\\mon_64.png", payload: vec![3] },
            Entry { name: "ui\\campaign ui\\effect_bundles\\e.png", payload: vec![4] },
        ]);
        let ui2_path = write(&dir, "ui2.pack", &ui2);
        let args = BuildingsBuildArgs {
            game: "wh3".into(),
            language: "en".into(),
            schema_path: schema_file(&dir),
            db_pack_path: db_path.clone(),
            vanilla_table_pack_paths: Vec::new(),
            vanilla_db_cache_path: None,
            vanilla_loc_cache_path: None,
            vanilla_pack_index: None,
            vanilla_pack_paths: vec![db_path, ui2_path.clone()],
            mods: vec![
                BuildingsModArg { path: write(&dir, "mod_a.pack", &mod_a()), load_order: None, last_changed_local: Some(1.0) },
                BuildingsModArg { path: write(&dir, "mod_b.pack", &mod_b()), load_order: None, last_changed_local: Some(2.0) },
            ],
            startpos_slot_template_rows: Some(vec![BTreeMap::from([
                ("campaign".to_string(), "main".to_string()),
                ("region".to_string(), "r1".to_string()),
                ("slot_template".to_string(), "tmpl".to_string()),
                ("slot_type".to_string(), "ty".to_string()),
            ])]),
            data_folder: None,
            startpos_slot_template_cache_path: None,
            cache_path: dir.join("core.bin").to_string_lossy().into_owned(),
            model_cache_path: dir.join("model.bin").to_string_lossy().into_owned(),
            cache_only: None,
            app_version: "1.0.0".into(),
        };
        World { dir, args, ui2: ui2_path }
    }

    fn backend() -> Backend {
        Backend::new("1.0.0", Arc::new(NullSink))
    }

    /// What the retired `buildings_data` command answered: the whole data as JSON text and the slot template rows.
    fn buildings_data_for_test(b: &Backend, signature: &str) -> Result<Value, CommandError> {
        let model = b.shared.buildings.model.lock().unwrap().clone();
        match model {
            None => Err(CommandError::new(BUILDINGS_MODEL_MISSING, "missing")),
            Some(m) if m.signature != signature => Err(CommandError::new(BUILDINGS_MODEL_STALE, "stale")),
            Some(m) => Ok(serde_json::json!({
                "dataJson": m.data.json().expect("data").to_string(),
                "slotTemplatesRows": serde_json::to_value(&m.slot_templates).unwrap(),
            })),
        }
    }

    async fn call(b: &Backend, name: &str, args: Value) -> Result<Value, CommandError> {
        if name == "buildings_data" {
            return buildings_data_for_test(b, args["signature"].as_str().unwrap());
        }
        let answer = b.call(name, &args.to_string(), None).await.map(|s| serde_json::from_str(&s).unwrap());
        if name == "buildings_build" {
            // the model cache is written after the answer, on its own thread
            while PENDING_MODEL_SAVES.load(std::sync::atomic::Ordering::SeqCst) > 0 {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        }
        answer
    }

    fn build_args_json(args: &BuildingsBuildArgs) -> Value {
        serde_json::json!({
            "game": args.game, "language": args.language,
            "schemaPath": args.schema_path, "dbPackPath": args.db_pack_path, "vanillaPackPaths": args.vanilla_pack_paths,
            "mods": args.mods.iter().map(|m| serde_json::json!({"path": m.path, "lastChangedLocal": m.last_changed_local})).collect::<Vec<_>>(),
            "startposSlotTemplateRows": args.startpos_slot_template_rows,
            "dataFolder": args.data_folder, "startposSlotTemplateCachePath": args.startpos_slot_template_cache_path,
            "cachePath": args.cache_path, "modelCachePath": args.model_cache_path, "appVersion": args.app_version,
        })
    }

    fn data_of(answer: &Value) -> Value {
        serde_json::from_str(answer["dataJson"].as_str().unwrap()).unwrap()
    }

    #[tokio::test]
    async fn build_data_icons_and_stale_model() {
        let w = world("full");
        let b = backend();
        let missing = call(&b, "buildings_data", serde_json::json!({"signature": "x"})).await.unwrap_err();
        assert_eq!(missing.code, BUILDINGS_MODEL_MISSING);

        let built = call(&b, "buildings_build", build_args_json(&w.args)).await.unwrap();
        assert_eq!((built["ready"].clone(), built["coreFromCache"].clone(), built["modelFromCache"].clone()), (true.into(), false.into(), false.into()));
        let signature = built["signature"].as_str().unwrap().to_string();

        // the plan: the frame first (out of ui2.pack), the icons mod_a overrides come from it, the rest from ui2.pack
        let plan: Vec<(&str, &str)> = built["iconLoadPlan"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| (l["path"].as_str().unwrap(), l["packPath"].as_str().unwrap()))
            .collect();
        assert_eq!(
            plan,
            [
                ("ui\\skins\\default\\building_frame.png", w.ui2.as_str()),
                ("ui\\buildings\\icons\\browse.png", w.ui2.as_str()),
                ("ui\\buildings\\icons\\ic.png", w.args.mods[0].path.as_str()),
                ("ui\\campaign ui\\effect_bundles\\e.png", w.ui2.as_str()),
                ("ui\\Flags\\Fac\\mon_64.png", w.ui2.as_str()),
                ("ui\\campaign ui\\diplomacy_icons\\diplomatic_option_soft_access.png", w.ui2.as_str()),
            ]
        );
        let registered = crate::index_test_support::registered_icons(&b, &built);
        let bytes: Vec<&str> = registered.iter().map(|(_, bytes)| bytes.as_str()).collect();
        assert_eq!(bytes, ["Bw==", "BQ==", "CQ==", "BA==", "Aw==", "Ag=="]);
        assert_eq!(built["iconGeneration"], b.app().icon_generation());
        assert_eq!(built["iconPathByBaseName"], serde_json::json!({"ic": "ui\\buildings\\icons\\ic.png"}));
        assert_eq!(built["buildingIconPaths"], serde_json::json!(["ui\\buildings\\icons\\browse.png", "ui\\buildings\\icons\\ic.png"]));
        assert_eq!(built["diplomacyIcons"], serde_json::json!([{"key": "mil_access", "path": "ui\\campaign ui\\diplomacy_icons\\diplomatic_option_soft_access.png"}]));
        assert_eq!(built["factionFlagPaths"], serde_json::json!(["ui\\Flags\\Fac\\mon_64.png"]));

        let answer = call(&b, "buildings_data", serde_json::json!({"signature": signature})).await.unwrap();
        let data = data_of(&answer);
        // the first sorted mod wins: mods come in reverse sorted order, so the LAST listed (mod_b) wins rows and texts
        assert_eq!(data["levelsByKey"]["lvl_2"]["level"], 7);
        assert_eq!(data["chains"]["chain_a"]["localizedName"], "From B Tok");
        assert_eq!(data["chains"]["chain_b"]["localizedName"], "Chain B");
        assert_eq!(data["cloneSourcePackPaths"]["levels"]["lvl_1"], w.args.db_pack_path.as_str());
        assert_eq!(data["cloneSourcePackPaths"]["levels"]["lvl_2"], w.args.mods[1].path.as_str());
        assert_eq!(data["cloneSourcePackPaths"]["levels"]["lvl_b"], w.args.mods[0].path.as_str());
        assert_eq!(data["buildingFrame"], "Bw==");
        assert_eq!(data["levelKeysByChain"]["chain_a"], serde_json::json!(["lvl_1", "lvl_2"]));
        assert_eq!(data["regionSlotTemplates"]["main|r1"][0]["id"], "0", "the startpos row was appended");
        assert_eq!(data["effectsByLevel"]["lvl_1"][0]["icon"], "e.png");
        assert_eq!(data["factions"][0]["flagPath"], "ui/Flags/Fac");
        assert_eq!(answer["slotTemplatesRows"], serde_json::json!([{"key": "tmpl", "resource": "res"}]));

        // the same build is answered from memory; a changed mod list rebuilds with the vanilla core from the cache
        let same = call(&b, "buildings_build", build_args_json(&w.args)).await.unwrap();
        assert_eq!(same["signature"], signature.as_str());
        let mut changed = w.args.clone();
        changed.mods.clear();
        let rebuilt = call(&b, "buildings_build", build_args_json(&changed)).await.unwrap();
        assert_eq!(rebuilt["coreFromCache"], true);
        assert_ne!(rebuilt["signature"], signature.as_str());
        let stale = call(&b, "buildings_data", serde_json::json!({"signature": signature})).await.unwrap_err();
        assert_eq!(stale.code, BUILDINGS_MODEL_STALE);
        let vanilla = data_of(&call(&b, "buildings_data", serde_json::json!({"signature": rebuilt["signature"]})).await.unwrap());
        assert_eq!(vanilla["levelsByKey"]["lvl_2"]["level"], 2);
        assert_eq!(vanilla["cloneSourcePackPaths"]["levels"]["lvl_2"], w.args.db_pack_path.as_str());
        // the vanilla icon is the one the pack holds, the mod override is gone
        assert_eq!(icon_of(&b, &rebuilt, "ui\\buildings\\icons\\ic.png"), "AQ==");

        // the mod order and the startpos rows are part of the signature
        let mut reversed = w.args.clone();
        reversed.mods.reverse();
        let flipped = call(&b, "buildings_build", build_args_json(&reversed)).await.unwrap();
        assert_ne!(flipped["signature"], signature.as_str());
        assert_eq!(data_of(&call(&b, "buildings_data", serde_json::json!({"signature": flipped["signature"]})).await.unwrap())["levelsByKey"]["lvl_2"]["level"], 5);
        let mut no_rows = w.args.clone();
        no_rows.startpos_slot_template_rows = Some(Vec::new());
        let other = call(&b, "buildings_build", build_args_json(&no_rows)).await.unwrap();
        assert_ne!(other["signature"], signature.as_str());
        assert!(data_of(&call(&b, "buildings_data", serde_json::json!({"signature": other["signature"]})).await.unwrap())["regionSlotTemplates"].as_object().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&w.dir);
    }

    #[tokio::test]
    async fn release_memory_drops_the_model_and_the_next_build_works() {
        let w = world("release");
        let b = backend();
        let built = call(&b, "buildings_build", build_args_json(&w.args)).await.unwrap();
        b.release_memory();
        let gone = call(&b, "buildings_data", serde_json::json!({"signature": built["signature"]})).await.unwrap_err();
        assert_eq!(gone.code, BUILDINGS_MODEL_MISSING);
        let again = call(&b, "buildings_build", build_args_json(&w.args)).await.unwrap();
        assert_eq!(again["signature"], built["signature"]);
        let _ = std::fs::remove_dir_all(&w.dir);
    }

    fn icon_of(backend: &Backend, built: &Value, path: &str) -> String {
        crate::index_test_support::registered_icons(backend, built).into_iter().find(|(p, _)| p == path).unwrap().1
    }

    #[tokio::test]
    async fn the_model_cache_hits_and_serves_the_same_data() {
        let w = world("model");
        let b0 = backend();
        let first = call(&b0, "buildings_build", build_args_json(&w.args)).await.unwrap();
        let cold = call(&b0, "buildings_data", serde_json::json!({"signature": first["signature"]})).await.unwrap();
        let b = backend();
        let hit = call(&b, "buildings_build", build_args_json(&w.args)).await.unwrap();
        assert_eq!((hit["modelFromCache"].clone(), hit["signature"].clone()), (true.into(), first["signature"].clone()));
        for key in ["iconLoadPlan", "iconPathByBaseName", "buildingIconPaths", "diplomacyIcons", "factionFlagPaths"] {
            assert_eq!(hit[key], first[key], "{key}");
        }
        let icons_of = crate::index_test_support::registered_icons;
        assert_eq!(icons_of(&b, &hit), icons_of(&b0, &first), "the cached model registers the same icons");
        let warm = call(&b, "buildings_data", serde_json::json!({"signature": hit["signature"]})).await.unwrap();
        assert_eq!(warm["dataJson"], cold["dataJson"], "byte identical data text");
        assert_eq!(warm["slotTemplatesRows"], cold["slotTemplatesRows"]);

        // cacheOnly: a hit answers, a miss answers not ready and keeps no model
        let mut only = build_args_json(&w.args);
        only["cacheOnly"] = true.into();
        let ok = call(&backend(), "buildings_build", only.clone()).await.unwrap();
        assert_eq!((ok["ready"].clone(), ok["modelFromCache"].clone()), (true.into(), true.into()));
        let mut other = only.clone();
        other["language"] = "fr".into();
        let nb = backend();
        let miss = call(&nb, "buildings_build", other).await.unwrap();
        assert_eq!((miss["ready"].clone(), miss["signature"].clone()), (false.into(), "".into()));
        assert_eq!(call(&nb, "buildings_data", serde_json::json!({"signature": ""})).await.unwrap_err().code, BUILDINGS_MODEL_MISSING);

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
        let mut v = build_args_json(&w.args);
        v["startposSlotTemplateRows"] = serde_json::json!([]);
        variants.push(("startpos rows", v));
        for (what, args) in variants {
            restore();
            let r = call(&backend(), "buildings_build", args).await.unwrap();
            assert_eq!(r["modelFromCache"], false, "{what} must miss");
        }
        restore();
        let mut ui2 = std::fs::read(&w.ui2).unwrap();
        ui2.push(0);
        std::fs::write(&w.ui2, ui2).unwrap();
        assert_eq!(call(&backend(), "buildings_build", build_args_json(&w.args)).await.unwrap()["modelFromCache"], false, "frame pack");
        restore();
        let mut db = std::fs::read(&w.args.db_pack_path).unwrap();
        db.push(0);
        std::fs::write(&w.args.db_pack_path, db).unwrap();
        assert_eq!(call(&backend(), "buildings_build", build_args_json(&w.args)).await.unwrap()["modelFromCache"], false, "db.pack");
        restore();
        let modfile = &w.args.mods[0].path;
        let mut bytes = std::fs::read(modfile).unwrap();
        bytes.push(0);
        std::fs::write(modfile, bytes).unwrap();
        assert_eq!(call(&backend(), "buildings_build", build_args_json(&w.args)).await.unwrap()["modelFromCache"], false, "mod file");
        for junk in [&b"garbage"[..], &b""[..]] {
            std::fs::write(&w.args.model_cache_path, junk).unwrap();
            assert_eq!(call(&backend(), "buildings_build", build_args_json(&w.args)).await.unwrap()["modelFromCache"], false);
        }
        let _ = std::fs::remove_dir_all(&w.dir);
    }

    #[tokio::test]
    async fn the_core_cache_survives_a_mod_toggle_and_a_damaged_file_is_rebuilt() {
        let w = world("core");
        let first_backend = backend();
        let first = call(&first_backend, "buildings_build", build_args_json(&w.args)).await.unwrap();
        assert_eq!(first["coreFromCache"], false);
        std::fs::remove_file(&w.args.model_cache_path).unwrap();
        let b = backend();
        let second = call(&b, "buildings_build", build_args_json(&w.args)).await.unwrap();
        assert_eq!(second["coreFromCache"], true);
        assert_eq!(second["signature"], first["signature"]);
        assert_eq!(
            crate::index_test_support::registered_icons(&b, &second),
            crate::index_test_support::registered_icons(&first_backend, &first)
        );
        // the frame came out of the core cache
        assert_eq!(data_of(&call(&b, "buildings_data", serde_json::json!({"signature": second["signature"]})).await.unwrap())["buildingFrame"], "Bw==");
        std::fs::remove_file(&w.args.model_cache_path).unwrap();
        std::fs::write(&w.args.cache_path, b"garbage").unwrap();
        assert_eq!(call(&backend(), "buildings_build", build_args_json(&w.args)).await.unwrap()["coreFromCache"], false);
        std::fs::remove_file(&w.args.model_cache_path).unwrap();
        let mut args = build_args_json(&w.args);
        args["appVersion"] = "2.0.0".into();
        assert_eq!(call(&backend(), "buildings_build", args).await.unwrap()["coreFromCache"], false);
        let _ = std::fs::remove_dir_all(&w.dir);
    }

    #[tokio::test]
    async fn icons_are_reused_for_an_unchanged_pack_and_the_frame_is_optional() {
        let w = world("reuse");
        let b = backend();
        let built = call(&b, "buildings_build", build_args_json(&w.args)).await.unwrap();
        let built_icons = crate::index_test_support::registered_icons(&b, &built);
        // same identity, other content: a new signature takes the previous bytes
        let before = std::fs::metadata(&w.ui2).unwrap().modified().unwrap();
        let mut bytes = std::fs::read(&w.ui2).unwrap();
        *bytes.iter_mut().rev().find(|b| **b == 5).unwrap() = 6;
        std::fs::write(&w.ui2, bytes).unwrap();
        std::fs::OpenOptions::new().write(true).open(&w.ui2).unwrap().set_modified(before).unwrap();
        let mut args = w.args.clone();
        args.language = "fr".into();
        let reused = call(&b, "buildings_build", build_args_json(&args)).await.unwrap();
        assert_ne!(reused["signature"], built["signature"]);
        assert_eq!(crate::index_test_support::registered_icons(&b, &reused), built_icons);
        // no ui2.pack: no frame, no plan entry for it, the data has none
        let mut no_frame = w.args.clone();
        no_frame.language = "de".into();
        no_frame.vanilla_pack_paths = vec![w.args.db_pack_path.clone()];
        let r = call(&b, "buildings_build", build_args_json(&no_frame)).await.unwrap();
        assert!(r["iconLoadPlan"].as_array().unwrap().iter().all(|l| l["path"] != "ui\\skins\\default\\building_frame.png"));
        assert!(data_of(&call(&b, "buildings_data", serde_json::json!({"signature": r["signature"]})).await.unwrap()).get("buildingFrame").is_none());
        let _ = std::fs::remove_dir_all(&w.dir);
    }

    fn board_rows() -> Value {
        serde_json::json!({
            "slot_template_permitted_building_chains_tables": [{"id": "p1", "values": {"slot_template": "tmpl", "chain": "chain_a"}}],
            "building_set_to_building_junctions_tables": [{"id": "p2", "values": {"building_chain": "chain_a", "building_set": "set_x"}}],
            "cai_construction_system_building_values_tables": [{"id": "p3", "values": {"building_chain": "chain_a", "value": "4"}}],
        })
    }

    #[tokio::test]
    async fn landmarks_answer_the_regions_with_decorated_tiles_and_the_marker() {
        let mut w = world("landmarks");
        let marker = build_pack(&[
            Entry { name: "db\\slot_template_permitted_building_chains_tables\\mod__", payload: table("SS", &[&["tmpl", "chain_a"]]) },
            Entry { name: "db\\building_set_to_building_junctions_tables\\mod__", payload: table("SS", &[&["chain_a", "set_x"]]) },
            Entry { name: "ui\\campaign ui\\effect_bundles\\strategic_location.png", payload: vec![8] },
        ]);
        let path = write(&w.dir, "mod_landmarks.pack", &marker);
        w.args.mods.push(BuildingsModArg { path, load_order: None, last_changed_local: Some(3.0) });
        let b = backend();
        let query = serde_json::json!({"campaign": "main", "includeSettlementsAndPorts": true});
        let ask = |signature: &str, query: Value| serde_json::json!({"signature": signature, "iconGeneration": 3, "query": query});
        assert_eq!(call(&b, "buildings_landmarks", ask("x", query.clone())).await.unwrap_err().code, BUILDINGS_MODEL_MISSING);
        let built = call(&b, "buildings_build", build_args_json(&w.args)).await.unwrap();
        let sig = built["signature"].as_str().unwrap().to_string();
        assert_eq!(call(&b, "buildings_landmarks", ask("other", query.clone())).await.unwrap_err().code, BUILDINGS_MODEL_STALE);

        let answer = call(&b, "buildings_landmarks", ask(&sig, query)).await.unwrap();
        assert_eq!(answer["iconUrl"], "whmm://icon/3/ui%5Ccampaign%20ui%5Ceffect_bundles%5Cstrategic_location.png");
        assert_eq!(answer["regions"].as_array().unwrap().len(), 1);
        assert_eq!(answer["regions"][0]["region"], "r1");
        let tile = &answer["regions"][0]["tiles"][0];
        assert_eq!(tile["levelKey"], "lvl_1");
        assert_eq!(tile["iconUrl"], "whmm://icon/3/ui%5Cbuildings%5Cicons%5Cic.png");
        assert_eq!(tile["effects"][0]["iconUrl"], "whmm://icon/3/ui%5Ccampaign%20ui%5Ceffect_bundles%5Ce.png");
        assert_eq!(answer["regions"][0]["levels"]["lvl_1"]["versions"][0]["iconUrl"], tile["iconUrl"]);
        assert!(tile.get("levelRowValues").is_none() && tile.get("recruitableRows").is_none());

        // the only slot is not a secondary one, so its chain is a settlement's or a port's
        let without = serde_json::json!({"campaign": "main", "includeSettlementsAndPorts": false});
        assert_eq!(call(&b, "buildings_landmarks", ask(&sig, without)).await.unwrap()["regions"], serde_json::json!([]));
        let empty = serde_json::json!({"campaign": "", "includeSettlementsAndPorts": true});
        assert_eq!(call(&b, "buildings_landmarks", ask(&sig, empty)).await.unwrap_err().code, "INVALID_ARGS");
        let _ = std::fs::remove_dir_all(&w.dir);
    }

    #[tokio::test]
    async fn views_catalog_region_view_and_cai_rows() {
        let w = world("views");
        let b = backend();
        for (name, args) in [
            ("buildings_catalog", serde_json::json!({"signature": "x", "iconGeneration": 1})),
            ("buildings_region_view", serde_json::json!({"signature": "x", "iconGeneration": 1, "query": {"campaign": "main", "region": "r1"}})),
            ("buildings_cai_rows", serde_json::json!({"signature": "x", "chainKey": "chain_a"})),
        ] {
            assert_eq!(call(&b, name, args).await.unwrap_err().code, BUILDINGS_MODEL_MISSING, "{name}");
        }
        let built = call(&b, "buildings_build", build_args_json(&w.args)).await.unwrap();
        let sig = built["signature"].as_str().unwrap().to_string();
        for (name, args) in [
            ("buildings_catalog", serde_json::json!({"signature": "other", "iconGeneration": 1})),
            ("buildings_region_view", serde_json::json!({"signature": "other", "iconGeneration": 1, "query": {"campaign": "main", "region": "r1"}})),
            ("buildings_cai_rows", serde_json::json!({"signature": "other", "chainKey": "chain_a"})),
        ] {
            assert_eq!(call(&b, name, args).await.unwrap_err().code, BUILDINGS_MODEL_STALE, "{name}");
        }

        // the catalog: icons by the loaded set, the variants of every level, no session fields
        let catalog = call(&b, "buildings_catalog", serde_json::json!({"signature": sig, "iconGeneration": 3})).await.unwrap();
        assert_eq!(catalog["buildingIcons"].as_array().unwrap().len(), 2);
        assert_eq!(catalog["buildingIcons"][0]["name"], "browse");
        assert_eq!(catalog["buildingIcons"][0]["iconUrl"], "whmm://icon/3/ui%5Cbuildings%5Cicons%5Cbrowse.png");
        assert_eq!(catalog["chainKeys"], serde_json::json!(["chain_a", "chain_b"]));
        assert_eq!(catalog["cultureVariantsByBuilding"]["lvl_1"].as_array().unwrap().len(), 1);
        assert!(catalog.get("dbPackPath").is_none() && catalog.get("tableSchemas").is_none() && catalog.get("moddersPrefix").is_none());
        assert_eq!(catalog["factions"][0]["key"], "fac");

        // the region view: no catalog, no rowIssues without pending rows, an empty board (nothing permits a chain yet)
        let query = serde_json::json!({"campaign": "main", "region": "r1", "culture": ""});
        let plain = call(&b, "buildings_region_view", serde_json::json!({"signature": sig, "iconGeneration": 3, "query": query})).await.unwrap();
        assert!(plain.get("catalog").is_none() && plain.get("rowIssues").is_none());
        assert_eq!(plain["view"]["bands"], serde_json::json!([]));
        assert_eq!(plain["view"]["culturesWithoutChains"], serde_json::json!([]));
        assert_eq!(plain["view"]["slotTemplates"][0]["slotTemplate"], "tmpl");
        assert_eq!(plain["view"]["query"], query);
        let empty = call(&b, "buildings_region_view", serde_json::json!({"signature": sig, "iconGeneration": 3, "query": query, "pendingRows": {}})).await.unwrap();
        assert_eq!(empty["rowIssues"], serde_json::json!([]), "present exactly when pendingRows was passed");

        // pending rows give the board, decorated; the base model is not changed
        let with = call(&b, "buildings_region_view", serde_json::json!({"signature": sig, "iconGeneration": 3, "query": query, "pendingRows": board_rows()})).await.unwrap();
        assert_eq!(with["rowIssues"][0]["message"], "No set named set_x.", "a binding to a set nothing defines");
        assert_eq!(with["rowIssues"].as_array().unwrap().len(), 1);
        let band = &with["view"]["bands"][0];
        assert_eq!(band["setKey"], "set_x");
        assert_eq!(band["cloneSourcePackPath"], w.args.db_pack_path.as_str(), "no pack claims the set");
        let tiles = band["columns"][0]["tiles"].as_array().unwrap();
        let t1 = tiles.iter().find(|t| t["levelKey"] == "lvl_1").unwrap();
        assert_eq!(t1["iconUrl"], "whmm://icon/3/ui%5Cbuildings%5Cicons%5Cic.png");
        assert_eq!(t1["effects"][0]["iconUrl"], "whmm://icon/3/ui%5Ccampaign%20ui%5Ceffect_bundles%5Ce.png");
        assert_eq!(t1["cloneSourcePackPath"], w.args.db_pack_path.as_str());
        let t2 = tiles.iter().find(|t| t["levelKey"] == "lvl_2");
        assert!(t2.is_none(), "a level without a variant is not drawn");
        assert_eq!(with["view"]["buildingFrameUrl"], "whmm://icon/3/ui%5Cskins%5Cdefault%5Cbuilding_frame.png");
        assert!(with.get("catalog").is_none());
        let after = call(&b, "buildings_region_view", serde_json::json!({"signature": sig, "iconGeneration": 3, "query": query})).await.unwrap();
        assert_eq!(after["view"]["bands"], serde_json::json!([]), "the base data is untouched");
        {
            let model = b.shared.buildings.model.lock().unwrap().clone().unwrap();
            let memo = model.overlay.lock().unwrap();
            assert!(memo.is_some(), "the last overlay is kept for the catalog call that follows");
        }
        // the catalog with the same rows sees the pending data
        let cat = call(&b, "buildings_catalog", serde_json::json!({"signature": sig, "iconGeneration": 3, "pendingRows": board_rows()})).await.unwrap();
        assert_eq!(cat["chainKeys"], catalog["chainKeys"]);

        // issues: a dangling reference
        let bad = serde_json::json!({"building_upgrades_junction_tables": [{"id": "u", "values": {"from": "lvl_1", "to": "ghost"}}]});
        let issues = call(&b, "buildings_region_view", serde_json::json!({"signature": sig, "iconGeneration": 3, "query": query, "pendingRows": bad})).await.unwrap();
        assert_eq!(issues["rowIssues"][0]["kind"], "danglingReference");
        assert_eq!(issues["rowIssues"][0]["message"], "No level named ghost.");

        // CAI rows
        let cai = call(&b, "buildings_cai_rows", serde_json::json!({"signature": sig, "chainKey": "chain_a"})).await.unwrap();
        assert_eq!(cai["rowsByTable"], serde_json::json!({}));
        assert_eq!(cai["superChain"], "sc");
        let cai = call(&b, "buildings_cai_rows", serde_json::json!({"signature": sig, "chainKey": "chain_a", "pendingRows": board_rows()})).await.unwrap();
        assert_eq!(cai["rowsByTable"]["cai_construction_system_building_values_tables"][0]["value"], "4");
        let none = call(&b, "buildings_cai_rows", serde_json::json!({"signature": sig, "chainKey": "nope"})).await.unwrap();
        assert!(none.get("superChain").is_none());
        let _ = std::fs::remove_dir_all(&w.dir);
    }

    #[tokio::test]
    async fn build_errors() {
        let w = world("errors");
        let b = backend();
        let mut args = build_args_json(&w.args);
        args["game"] = "nope".into();
        assert_eq!(call(&b, "buildings_build", args).await.unwrap_err().code, crate::INVALID_ARGS);
        let mut args = build_args_json(&w.args);
        args["dbPackPath"] = w.dir.join("missing.pack").to_string_lossy().to_string().into();
        assert_eq!(call(&b, "buildings_build", args).await.unwrap_err().code, crate::INTERNAL);
        let mut args = build_args_json(&w.args);
        args["schemaPath"] = w.dir.join("missing.zst").to_string_lossy().to_string().into();
        assert_eq!(call(&b, "buildings_build", args).await.unwrap_err().code, crate::INVALID_ARGS);
        // an unreadable mod is an empty one
        let mut args = build_args_json(&w.args);
        args["mods"] = serde_json::json!([{"path": w.dir.join("gone.pack").to_string_lossy()}]);
        assert_eq!(call(&b, "buildings_build", args).await.unwrap()["ready"], true);
        let _ = std::fs::remove_dir_all(&w.dir);
    }

    /// S3e: without `startposSlotTemplateRows` the build reads the rows itself, from the loose vanilla startpos files
    /// and the mods (which come in the reverse of the sorted order), and the answer equals a build that was given them.
    #[tokio::test]
    async fn startpos_rows_are_read_by_the_build_when_absent() {
        use whmm_features::esf_map::test_world::{pack, startpos, Region, World as MapWorld};
        let w = world("auto-startpos");
        let maps = MapWorld::new("bld-auto-startpos");
        let region = |template: &'static str| {
            vec![Region { index: 1, key: "r1", owner: "f", slots: Box::leak(vec![(template, "ty")].into_boxed_slice()), building: "" }]
        };
        maps.write("data/campaigns/main/startpos.esf", &startpos("main", "main_map", &region("tmpl")));
        let b = backend();
        let explicit = call(&b, "buildings_build", build_args_json(&w.args)).await.unwrap();
        let mut auto = w.args.clone();
        auto.startpos_slot_template_rows = None;
        auto.data_folder = Some(maps.data.clone());
        auto.startpos_slot_template_cache_path = Some(maps.path("cache/startpos.bin"));
        let b2 = backend();
        let built = call(&b2, "buildings_build", build_args_json(&auto)).await.unwrap();
        assert_eq!(built["signature"], explicit["signature"], "the same rows give the same key");
        assert!(std::path::Path::new(&maps.path("cache/startpos.bin")).exists(), "the rows are cached on disk");
        // no data folder: no rows, another key
        let mut bare = auto.clone();
        bare.data_folder = None;
        let bare = call(&backend(), "buildings_build", build_args_json(&bare)).await.unwrap();
        assert_ne!(bare["signature"], explicit["signature"]);

        // the mods are reversed before the pick: the first listed mod is the last sorted, so it wins
        let first = maps.write("mods/first.pack", &pack(&[("campaigns\\main\\startpos.esf", startpos("main", "main_map", &region("from_first")))]));
        let second = maps.write("mods/second.pack", &pack(&[("campaigns\\main\\startpos.esf", startpos("main", "main_map", &region("from_second")))]));
        let mut ordered = auto.clone();
        ordered.mods = vec![
            BuildingsModArg { path: first, load_order: None, last_changed_local: None },
            BuildingsModArg { path: second, load_order: None, last_changed_local: None },
        ];
        let rows = startpos_rows_of(&ordered, PackGame::Wh3);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["slot_template"], "from_first");
        let _ = std::fs::remove_dir_all(&w.dir);
    }
    /// S3e part 2: the `esf_map` command decorates over the model, caches the undecorated payload by the effective
    /// files (not the mod list), serves the images from content-addressed files and keeps `diplomacyIconUrls` last.
    #[tokio::test]
    async fn esf_map_decorates_over_the_model_and_caches_by_the_effective_files() {
        use whmm_features::esf_map::test_world::{dds, map_data_region_areas, pack, startpos, Region, World as MapWorld};
        let w = world("map-cmd");
        let maps = MapWorld::new("bld-map-cmd");
        const REGIONS: [Region<'static>; 2] = [
            Region { index: 1, key: "wh3_main_combi_region_a", owner: "f_a", slots: &[("tmpl_main", "primary")], building: "lvl_1" },
            Region { index: 2, key: "wh3_main_combi_region_b", owner: "fac", slots: &[("tmpl_b", "primary")], building: "" },
        ];
        maps.write("data/campaigns/wh3_main_combi/startpos.esf", &startpos("wh3_main_combi", "wh3_main_combi", &REGIONS));
        let packs = maps.write(
            "data/data_maps.pack",
            &pack(&[
                ("campaign_maps\\wh3_main_combi\\map_data.esf", map_data_region_areas("wh3_main_combi_region_a", "wh3_main_combi_region_b")),
                ("campaign_maps\\wh3_main_combi\\wh3_main_combi_map.dds", dds(0xf800)),
            ]),
        );
        let b = backend();
        let built = call(&b, "buildings_build", build_args_json(&w.args)).await.unwrap();
        let signature = built["signature"].as_str().unwrap().to_string();
        let ask = |mods: &[String], signature: &str| {
            serde_json::json!({
                "build": {"game": "wh3", "dataFolder": maps.data, "vanillaPackPaths": [packs], "englishLocalizationPackPaths": [], "mods": mods.iter().map(|m| serde_json::json!({"path": m})).collect::<Vec<_>>()},
                "buildingsSignature": signature, "iconGeneration": 3,
                "diplomacyIconUrls": [{"key": "soft_access", "url": "whmm://icons/3/x"}],
                "appVersion": "1.0.0", "cachePath": maps.path("cache/map.bin"), "imageDir": maps.path("cache/images"),
            })
        };
        let missing = call(&b, "esf_map", ask(&[], "nope")).await.unwrap_err();
        assert_eq!(missing.code, BUILDINGS_MODEL_STALE);

        let first = call(&b, "esf_map", ask(&[], &signature)).await.unwrap();
        assert_eq!(first["source"], "built");
        let text = first["payloadJson"].as_str().unwrap();
        let map: Value = serde_json::from_str(text).unwrap();
        // the factions: the owners first (the land holders), then the landless of the table; `fac` has a flag
        let factions: Vec<(&str, u64)> = map["factions"].as_array().unwrap().iter().map(|f| (f["key"].as_str().unwrap(), f["regionCount"].as_u64().unwrap())).collect();
        assert_eq!(factions, [("f_a", 1), ("fac", 1)]);
        let fac = &map["factions"][1];
        assert_eq!(fac["flagPath"], "ui\\Flags\\Fac\\mon_64.png");
        assert_eq!(fac["flagUrl"], "whmm://icon/3/ui%5Cflags%5Cfac%5Cmon_64.png");
        assert!(map["factions"][0].get("flagUrl").is_none());
        assert_eq!(map["buildingSlotCountsByRegion"], serde_json::json!({}), "no slot unlock rows in the world");
        assert!(map["settlementSiteTypesByRegion"]["wh3_main_combi_region_a"].as_array().unwrap().is_empty());
        assert_eq!(map["climatesByRegion"]["wh3_main_combi_region_a"], Value::Null);
        assert_eq!(map["provincesByRegion"]["wh3_main_combi_region_b"], Value::Null);
        let image = &map["backgroundImage"];
        let src = image["src"].as_str().unwrap();
        assert!(src.starts_with("whmm://map-cache/") && src.ends_with("/background.png"), "{src}");
        let hash = src.trim_start_matches("whmm://map-cache/").trim_end_matches("/background.png");
        assert_eq!(hash.len(), 64);
        let file = std::fs::read(maps.path(&format!("cache/images/{hash}.png"))).unwrap();
        assert_eq!(whmm_features::esf_map::sha256::sha256_hex(&file), hash, "the file is named by its content");
        assert_eq!(&file[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(map["backgroundTextImage"], Value::Null);
        assert_eq!(map["diplomacyIconUrls"], serde_json::json!({"soft_access": "whmm://icons/3/x"}));
        assert!(text.ends_with(r#","diplomacyIconUrls":{"soft_access":"whmm://icons/3/x"}}"#), "last key");

        // a mod without a map asset or startpos keeps the key: the memory entry answers, equal text
        // a `*_map.dds` texture outside `campaign_maps\\<folder>` can never be a map background
        let idle = maps.write("mods/idle.pack", &pack(&[("db\\x\\y", vec![1]), ("art\\ships\\ship_material_map.dds", vec![1])]));
        let again = call(&b, "esf_map", ask(&[idle.clone()], &signature)).await.unwrap();
        assert_eq!(again["source"], "memory");
        assert_eq!(again["payloadJson"], first["payloadJson"]);
        // another process (memory empty) reads the disk entry; a missing image file makes it a rebuild
        let b2 = backend();
        let built2 = call(&b2, "buildings_build", build_args_json(&w.args)).await.unwrap();
        assert_eq!(built2["signature"], built["signature"]);
        let disk = call(&b2, "esf_map", ask(&[], &signature)).await.unwrap();
        assert_eq!(disk["source"], "disk");
        assert_eq!(disk["payloadJson"], first["payloadJson"]);
        std::fs::remove_file(maps.path(&format!("cache/images/{hash}.png"))).unwrap();
        let b3 = backend();
        call(&b3, "buildings_build", build_args_json(&w.args)).await.unwrap();
        assert_eq!(call(&b3, "esf_map", ask(&[], &signature)).await.unwrap()["source"], "built");
        assert!(std::path::Path::new(&maps.path(&format!("cache/images/{hash}.png"))).exists());
        // a mod holding a map asset changes the key
        let with = maps.write("mods/with.pack", &pack(&[("campaign_maps\\wh3_main_combi\\wh3_main_combi_map.dds", dds(0x07e0))]));
        let changed = call(&b3, "esf_map", ask(&[with], &signature)).await.unwrap();
        assert_eq!(changed["source"], "built");
        assert_ne!(changed["payloadJson"], first["payloadJson"]);
        // the slot template resources of the model
        let resources = call(&b3, "buildings_slot_template_resources", serde_json::json!({"signature": signature})).await.unwrap();
        assert_eq!(resources["resources"], serde_json::json!([{"key": "tmpl", "resource": "res"}]));
        // `campaign_save_read` maps them the way `slotTemplateResourceMap` does (lower cased key), and a stale signature is an error
        let ctx = crate::backend::CommandContext::for_test_on_backend(b3.clone(), "save");
        assert_eq!(crate::campaign_save::resource_map(&ctx, &signature).unwrap(), std::collections::HashMap::from([("tmpl".to_string(), "res".to_string())]));
        assert_eq!(crate::campaign_save::resource_map(&ctx, "other").unwrap_err().code, BUILDINGS_MODEL_STALE);
        let _ = std::fs::remove_dir_all(&w.dir);
    }

    /// The index of a call that main could not confirm never reaches the model (see `index_test_support`). The
    /// buildings list the index's icon folder in `buildingIconPaths`, so a claimed icon there is the stale content.
    #[tokio::test]
    async fn an_unconfirmed_vanilla_pack_index_gives_a_degraded_model() {
        const CLAIM: &str = "ui\\buildings\\icons\\ghost.png";
        let w = world("degraded");
        crate::index_test_support::degraded_scenario(crate::index_test_support::Case {
            command: "buildings_build",
            base: build_args_json(&w.args),
            dir: w.dir.clone(),
            claim_path: CLAIM,
            model_cache: Some(w.args.model_cache_path.clone()),
            pending_saves: || PENDING_MODEL_SAVES.load(std::sync::atomic::Ordering::SeqCst),
            reached: Box::new(|r| r["buildingIconPaths"].as_array().unwrap().iter().any(|p| p == CLAIM)),
            // what scanning the packs finds: the icon the ui2 pack holds
            scanned: Box::new(|r| r["buildingIconPaths"].as_array().unwrap().iter().any(|p| p == "ui\\buildings\\icons\\browse.png")),
        })
        .await;
    }
}
