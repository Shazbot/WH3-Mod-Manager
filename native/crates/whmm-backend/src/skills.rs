//! The skills data on Rust (S3b-1): a model kept in backend state keyed by its signature, and the commands that build
//! and query it. The builders live in `whmm-features` (`skills::*`); this module is the adapter: argument mapping,
//! the vanilla readers from the F2 registry, the vanilla core disk cache, the icon bookkeeping and cancellation.
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, RwLock};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use whmm_core::pack::PackGame;
use whmm_core::vanilla_loc_cache::reader::VanillaLocCache;
use whmm_core::vanilla_pack_index::{select_packs_holding_files, PackIndexIdentity, VanillaPackIndex};
use whmm_features::cache::{schema_hash, PackIdentity};
use whmm_features::icons::{IconLoad, IconLocator, ModIconFiles};
use whmm_features::input::{read_pack_locs, read_tables, SortedPack};
use whmm_features::loc::LocChain;
use whmm_features::skills::abilities::AbilityTables;
use whmm_features::skills::assemble::{
    build_ancillary_tooltips, build_editor_data, build_skills_tree, default_subtype, stage_new_set,
    AncillaryAbilityTooltips, SkillsEditorData, SkillsTree,
};
use whmm_features::skills::cache::{self as core_cache, CoreKey};
use whmm_features::skills::extract::{
    all_table_specs, skill_and_effect_icon_paths, RawCore, SkillsCore, SubtypeAndSet,
};

use crate::backend::CommandContext;
#[cfg(any(test, feature = "test-harness"))]
use crate::collect_commands;
use crate::compat::load_schema;
use crate::error::CommandError;
#[cfg(any(test, feature = "test-harness"))]
use crate::registry::Command;
use crate::vanilla_cache::{db_reader, loc_reader};
use crate::vanilla_pack_cache::{degraded_for, degraded_model_hits, resolve_index, VanillaPackIndexArg};

/// No model was built yet.
pub const SKILLS_MODEL_MISSING: &str = "SKILLS_MODEL_MISSING";
/// The model in memory was built for another signature than the one asked for.
pub const SKILLS_MODEL_STALE: &str = "SKILLS_MODEL_STALE";

/// What the backend keeps between commands: the latest model only.
#[derive(Default)]
pub(crate) struct SkillsState {
    model: Mutex<Option<Arc<SkillsModel>>>,
}

impl SkillsState {
    /// Drops the model (the next build starts empty).
    pub(crate) fn clear(&self) {
        *self.model.lock().expect("model lock") = None;
    }
}

#[derive(Default)]
struct IconState {
    /// Icon paths as requested (exact keys, in insertion order): what the TypeScript `icons` record holds.
    order: Vec<String>,
    present: HashSet<String>,
    /// Found since the last report, bytes not yet read by the caller.
    pending: Vec<IconLoad>,
}

pub(crate) struct SkillsModel {
    signature: String,
    pub(crate) core: RwLock<SkillsCore>,
    abilities: AbilityTables,
    /// Highest priority first.
    mod_locs: Vec<HashMap<String, String>>,
    vanilla_loc: Option<Arc<VanillaLocCache>>,
    index: Option<Arc<VanillaPackIndex>>,
    vanilla_pack_paths: Vec<String>,
    /// Lowest priority first.
    mod_icons: Vec<ModIconFiles>,
    icons: Mutex<IconState>,
    build: SkillsBuildResult,
    /// The index identity this model was built for while it was unconfirmed (a degraded model).
    degraded_for: Option<PackIndexIdentity>,
}

impl SkillsModel {
    fn vanilla_icon_pack(&self, path: &str) -> Option<String> {
        let index = self.index.as_ref()?;
        select_packs_holding_files(index, &[path.to_string()], &self.vanilla_pack_paths).into_iter().next()
    }

    /// Whether an icon exists; one found for the first time is queued for loading when `report` is false.
    fn ensure_icon(&self, path: &str, report: bool) -> bool {
        let mut state = self.icons.lock().expect("icons lock");
        if state.present.contains(path) {
            return true;
        }
        let vanilla = |p: &str| self.vanilla_icon_pack(p);
        let locator = IconLocator { vanilla: &vanilla, mods: &self.mod_icons };
        let Some(pack_path) = locator.locate(path) else { return false };
        state.present.insert(path.to_string());
        state.order.push(path.to_string());
        if report {
            state.pending.push(IconLoad { path: path.to_string(), pack_path });
        }
        true
    }

    fn with_loc<R>(&self, f: impl FnOnce(&dyn Fn(&str) -> Option<String>) -> R) -> R {
        let vanilla = |key: &str| self.vanilla_loc.as_ref().and_then(|v| v.get(key).ok().flatten());
        let chain = LocChain::new(self.mod_locs.iter().collect(), &vanilla);
        f(&|key: &str| chain.get(key))
    }
}

pub(crate) fn model_for(ctx: &CommandContext, signature: &str) -> Result<Arc<SkillsModel>, CommandError> {
    let model = ctx.backend().shared.skills.model.lock().expect("skills lock").clone();
    match model {
        None => Err(CommandError::new(SKILLS_MODEL_MISSING, "The skills data was not built yet")),
        Some(m) if m.signature != signature => {
            Err(CommandError::new(SKILLS_MODEL_STALE, "The skills data was rebuilt for other mods; build it again"))
        }
        Some(m) => Ok(m),
    }
}

// ---------------------------------------------------------------------------------------------------------------
// skills_build

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SkillsModArg {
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
pub struct SkillsBuildArgs {
    /// Game id (`wh3`, `wh2`, ...).
    pub game: String,
    /// Part of the signature: the loc language the texts come from.
    pub language: String,
    /// `schema_<game>.json.zst`.
    pub schema_path: String,
    /// The game's `db.pack`.
    pub db_pack_path: String,
    /// The vanilla packs the skills tables are read from, in load order (`readVanillaTablePacks`); `db.pack` alone
    /// when empty.
    #[serde(default)]
    pub vanilla_table_pack_paths: Vec<String>,
    /// The vanilla DB cache (`WDBC`); the tables are parsed from the pack when it is absent or does not hold one.
    #[serde(default)]
    #[specta(optional)]
    pub vanilla_db_cache_path: Option<String>,
    /// The vanilla loc cache (`WLCC`); without it only the mods' texts exist.
    #[serde(default)]
    #[specta(optional)]
    pub vanilla_loc_cache_path: Option<String>,
    /// The vanilla pack index (`WVPI`) icons are located with: null when none can exist; with an identity but no
    /// confirmed file (or one that does not hold that identity) the model is built without it and is "degraded".
    pub vanilla_pack_index: Option<VanillaPackIndexArg>,
    /// Every vanilla pack path in load order (the WVPI answers with pack names, these give the paths).
    #[serde(default)]
    pub vanilla_pack_paths: Vec<String>,
    /// Enabled mods in `sortByNameAndLoadOrder` order, which is also the order their rows apply in: the last wins.
    pub mods: Vec<SkillsModArg>,
    /// The vanilla core cache file.
    pub cache_path: String,
    /// Stored in the cache key; a cache of another app version is ignored.
    pub app_version: String,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SkillsBuildResult {
    /// Identifies the model; every other command passes it back.
    pub signature: String,
    /// `getDefaultSkillsSubtype`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_subtype: Option<String>,
    pub default_index: u32,
    /// The skill and effect icons that exist: read each `path` out of `packPath` (the last pack holding it wins).
    pub icon_load_plan: Vec<IconLoad>,
    /// Whether the vanilla core came from the disk cache.
    pub core_from_cache: bool,
    /// Built while the vanilla pack index was unconfirmed: answers only a call that is unconfirmed too.
    pub degraded: bool,
}

struct ModRead {
    tables: whmm_features::input::PackTables,
    locs: HashMap<String, String>,
    ui_files: Vec<String>,
}

fn signature_of(args: &SkillsBuildArgs, db: &PackIdentity, mods: &[Option<PackIdentity>]) -> String {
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
        "db": { "size": db.size, "mtimeMs": db.mtime_ms },
        "mods": mods,
    })
    .to_string()
}

/// Builds the skills model (vanilla core from the disk cache or the vanilla packs, then the mods in order) and keeps
/// it as the current one. A build for the signature that is already current is answered from memory.
#[specta::specta]
pub async fn skills_build(ctx: CommandContext, args: SkillsBuildArgs) -> Result<SkillsBuildResult, CommandError> {
    let game = PackGame::from_id(&args.game)
        .ok_or_else(|| CommandError::invalid_args(format!("Unknown game {}", args.game)))?;
    let backend = ctx.backend().clone();
    backend
        .spawn_heavy(move || {
            let registry = &ctx.backend().shared.caches;
            let db_identity = PackIdentity::of(&args.db_pack_path)
                .ok_or_else(|| CommandError::internal(format!("Cannot read {}", args.db_pack_path)))?;
            let mod_identities: Vec<Option<PackIdentity>> = args.mods.iter().map(|m| PackIdentity::of(&m.path)).collect();
            let signature = signature_of(&args, &db_identity, &mod_identities);
            let arg = args.vanilla_pack_index.as_ref();
            let mut resolved = None;
            let current = ctx.backend().shared.skills.model.lock().expect("skills lock").clone();
            if let Some(model) = current.as_ref().filter(|m| m.signature == signature) {
                match &model.degraded_for {
                    None => return Ok(model.build.clone()),
                    Some(built_for) => {
                        if degraded_model_hits(registry, built_for, arg, false, &mut resolved) {
                            return Ok(model.build.clone());
                        }
                    }
                }
            }
            let schema = load_schema(&args.schema_path)?;
            let schema_bytes = std::fs::read(&args.schema_path)
                .map_err(|e| CommandError::invalid_args(format!("Cannot read schema {}: {e}", args.schema_path)))?;
            let hash = schema_hash(&schema_bytes);
            let specs = all_table_specs();
            let vanilla_db = args.vanilla_db_cache_path.as_deref().and_then(|p| db_reader(registry, p).ok());
            let vanilla_loc = args.vanilla_loc_cache_path.as_deref().and_then(|p| loc_reader(registry, p).ok());
            let used = resolved.unwrap_or_else(|| resolve_index(registry, arg));
            let degraded = degraded_for(arg, &used);
            let index = used.index().cloned();

            // The vanilla core: disk cache, else the vanilla packs.
            let table_packs: Vec<String> = if args.vanilla_table_pack_paths.is_empty() {
                vec![args.db_pack_path.clone()]
            } else {
                args.vanilla_table_pack_paths.clone()
            };
            let identities: Option<Vec<PackIdentity>> = table_packs.iter().map(|p| PackIdentity::of(p)).collect();
            let key = identities.as_ref().map(|ids| CoreKey::new(&args.game, &args.app_version, &hash, ids));
            let cached = key.as_ref().and_then(|k| core_cache::load(&args.cache_path, k));
            let core_from_cache = cached.is_some();
            let mut raw: RawCore = match cached {
                Some(core) => core,
                None => {
                    let mut raw = RawCore::default();
                    for path in &table_packs {
                        ctx.check_cancelled()?;
                        let pack = SortedPack::open(path, game)
                            .map_err(|e| CommandError::internal(format!("Failed to read the vanilla skills tables: {e}")))?;
                        raw.apply_pack(&read_tables(&pack, &specs, &schema, vanilla_db.as_deref()), false);
                    }
                    if let Some(key) = &key {
                        if let Err(e) = core_cache::save(&args.cache_path, key, &raw) {
                            log::warn!("skills: cannot write {}: {e}", args.cache_path);
                        }
                    }
                    raw
                }
            };
            ctx.check_cancelled()?;

            // The mods, read in parallel, applied from the lowest to the highest priority.
            let reads: Vec<Result<ModRead, CommandError>> = args
                .mods
                .par_iter()
                .map(|m| {
                    if ctx.is_cancelled() {
                        return Err(CommandError::cancelled());
                    }
                    Ok(match SortedPack::open(&m.path, game) {
                        Ok(pack) => ModRead {
                            tables: read_tables(&pack, &specs, &schema, None),
                            locs: read_pack_locs(&pack).into_iter().collect(),
                            ui_files: pack
                                .file_names()
                                .filter(|n| n.to_lowercase().starts_with("ui\\"))
                                .map(str::to_string)
                                .collect(),
                        },
                        Err(message) => {
                            // like `readPack`: an unreadable pack is an empty one
                            log::warn!("skills: {message}");
                            ModRead { tables: Default::default(), locs: HashMap::new(), ui_files: Vec::new() }
                        }
                    })
                })
                .collect();
            let mut mod_locs: Vec<HashMap<String, String>> = Vec::new();
            let mut mod_icons: Vec<ModIconFiles> = Vec::new();
            if index.is_none() {
                // No vanilla pack index: like the TypeScript fallback, look through the packs that can hold campaign
                // icons (lowest priority, so the mods still win).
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
                        let files: Vec<String> = pack
                            .file_names()
                            .filter(|n| n.to_lowercase().starts_with("ui\\"))
                            .map(str::to_string)
                            .collect();
                        mod_icons.push(ModIconFiles::new(path, files.iter().map(String::as_str)));
                    }
                }
            }
            for (m, read) in args.mods.iter().zip(reads) {
                let read = read?;
                raw.apply_pack(&read.tables, true);
                mod_icons.push(ModIconFiles::new(&m.path, read.ui_files.iter().map(String::as_str)));
                mod_locs.push(read.locs);
            }
            mod_locs.reverse();

            let core = raw.derive();
            let abilities = std::mem::take(&mut raw.abilities);
            drop(raw);
            let (default, default_index) = (default_subtype(&core), 0);

            // Icons: which pack wins for every skill and effect icon.
            let vanilla_lookup = |path: &str| {
                let index = index.as_ref()?;
                select_packs_holding_files(index, &[path.to_string()], &args.vanilla_pack_paths).into_iter().next()
            };
            let locator = IconLocator { vanilla: &vanilla_lookup, mods: &mod_icons };
            let plan = locator.plan(&skill_and_effect_icon_paths(&core));
            let mut icon_state = IconState::default();
            for load in &plan {
                icon_state.present.insert(load.path.clone());
                icon_state.order.push(load.path.clone());
            }
            let build = SkillsBuildResult {
                signature: signature.clone(),
                default_subtype: default,
                default_index,
                icon_load_plan: plan,
                core_from_cache,
                degraded: degraded.is_some(),
            };
            let model = SkillsModel {
                signature,
                core: RwLock::new(core),
                abilities,
                mod_locs,
                vanilla_loc,
                index,
                vanilla_pack_paths: args.vanilla_pack_paths.clone(),
                mod_icons,
                icons: Mutex::new(icon_state),
                build: build.clone(),
                degraded_for: degraded,
            };
            ctx.check_cancelled()?;
            *ctx.backend().shared.skills.model.lock().expect("skills lock") = Some(Arc::new(model));
            Ok::<_, CommandError>(build)
        })
        .await?
}

// ---------------------------------------------------------------------------------------------------------------
// skills_tree, skills_editor_data, ancillary_ability_tooltips

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SkillsTreeArgs {
    pub signature: String,
    pub subtype: String,
    pub subtype_index: u32,
    /// The icon asset generation the URLs carry (a cache buster owned by the caller).
    pub icon_generation: u32,
    #[serde(default)]
    #[specta(optional)]
    pub request_id: Option<String>,
}

/// One tree's `SkillsData` (the JSON is the renderer's object, main forwards it as text). A subtype without a set at
/// the index is `INVALID_ARGS`. Icons found for the first time (tooltips, tagged images) queue up for
/// `skills_query` kind `pendingIcons`.
#[specta::specta]
pub async fn skills_tree(ctx: CommandContext, args: SkillsTreeArgs) -> Result<SkillsTree, CommandError> {
    let model = model_for(&ctx, &args.signature)?;
    let backend = ctx.backend().clone();
    backend
        .spawn_cpu(move || {
            ctx.check_cancelled()?;
            let core = model.core.read().expect("core lock");
            let tree = model.with_loc(|get| {
                let mut ensure = |p: &str| model.ensure_icon(p, true);
                build_skills_tree(
                    &core,
                    &model.abilities,
                    get,
                    &args.subtype,
                    args.subtype_index as usize,
                    args.request_id.as_deref(),
                    args.icon_generation,
                    &mut ensure,
                )
            });
            tree.ok_or_else(|| {
                CommandError::invalid_args(format!("No skill set found for {} index {}", args.subtype, args.subtype_index))
            })
        })
        .await?
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SkillsEditorDataArgs {
    pub signature: String,
    pub icon_generation: u32,
}

/// `getSkillsEditorData`.
#[specta::specta]
pub async fn skills_editor_data(ctx: CommandContext, args: SkillsEditorDataArgs) -> Result<SkillsEditorData, CommandError> {
    let model = model_for(&ctx, &args.signature)?;
    let backend = ctx.backend().clone();
    backend
        .spawn_cpu(move || {
            ctx.check_cancelled()?;
            let core = model.core.read().expect("core lock");
            Ok(model.with_loc(|get| {
                let mut ensure = |p: &str| model.ensure_icon(p, true);
                build_editor_data(&core, get, args.icon_generation, &mut ensure, &|| {
                    model.icons.lock().expect("icons lock").order.clone()
                })
            }))
        })
        .await?
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AncillaryAbilityTooltipsArgs {
    pub signature: String,
    pub effect_keys: Vec<String>,
    pub icon_generation: u32,
}

/// `getAncillaryAbilityTooltips`: `{ byEffect, icons }` for the abilities an ancillary's effects grant.
#[specta::specta]
pub async fn ancillary_ability_tooltips(
    ctx: CommandContext,
    args: AncillaryAbilityTooltipsArgs,
) -> Result<AncillaryAbilityTooltips, CommandError> {
    let model = model_for(&ctx, &args.signature)?;
    let backend = ctx.backend().clone();
    backend
        .spawn_cpu(move || {
            ctx.check_cancelled()?;
            Ok(model.with_loc(|get| {
                let mut ensure = |p: &str| model.ensure_icon(p, true);
                build_ancillary_tooltips(&model.abilities, get, &args.effect_keys, args.icon_generation, &mut ensure)
            }))
        })
        .await?
}

// ---------------------------------------------------------------------------------------------------------------
// skills_query, skills_stage_set

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SkillsQueryArgs {
    pub signature: String,
    /// `setInfo` (`subtype`, `subtypeIndex`), `originalSet` (`subtype`), `subtypeSets` (`subtype`), `usedKeys`,
    /// `pendingIcons`.
    pub kind: String,
    #[serde(default)]
    #[specta(optional)]
    pub subtype: Option<String>,
    #[serde(default)]
    #[specta(optional)]
    pub subtype_index: Option<u32>,
}

/// Only the fields of the asked kind are present.
#[derive(Debug, Clone, Default, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SkillsQueryResult {
    /// `setInfo`: the set key at `subtypeIndex` and its campaign key (`""` when unknown).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub set_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub campaign_key: Option<String>,
    /// `originalSet`: the first set row of the subtype.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub original_set: Option<SubtypeAndSet>,
    /// `subtypeSets`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sets: Option<Vec<String>>,
    /// `usedKeys`: every node key and every skill key the data knows (what a new key must not collide with).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node_keys: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skill_keys: Option<Vec<String>>,
    /// `pendingIcons`: the icons found since the last report; the call empties the queue.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending_icons: Option<Vec<IconLoad>>,
}

/// The small reads of the save paths and the icon queue. A `subtypeSets` or `setInfo` answer for an unknown subtype
/// has the field missing (`setKey`) or empty (`sets`).
#[specta::specta]
pub async fn skills_query(ctx: CommandContext, args: SkillsQueryArgs) -> Result<SkillsQueryResult, CommandError> {
    let model = model_for(&ctx, &args.signature)?;
    let core = model.core.read().expect("core lock");
    let subtype = args.subtype.as_deref().unwrap_or("");
    let sets_of = |subtype: &str| core.subtypes_to_set.iter().find(|(k, _)| k == subtype).map(|(_, v)| v.clone());
    let mut out = SkillsQueryResult::default();
    match args.kind.as_str() {
        "setInfo" => {
            let key = sets_of(subtype).and_then(|s| s.get(args.subtype_index.unwrap_or(0) as usize).cloned());
            out.campaign_key = Some(
                key.as_ref()
                    .and_then(|k| core.subtype_and_sets.iter().find(|s| &s.key == k))
                    .map(|s| s.campaign_key.clone())
                    .unwrap_or_default(),
            );
            out.set_key = key;
        }
        "originalSet" => {
            out.original_set = core.subtype_and_sets.iter().find(|s| s.agent_subtype == subtype).cloned();
        }
        "subtypeSets" => out.sets = Some(sets_of(subtype).unwrap_or_default()),
        "usedKeys" => {
            out.node_keys = Some(core.node_to_skill.keys().cloned().collect());
            out.skill_keys = Some(core.skills.iter().map(|s| s.key.clone()).collect());
        }
        "pendingIcons" => {
            out.pending_icons = Some(std::mem::take(&mut model.icons.lock().expect("icons lock").pending));
        }
        other => return Err(CommandError::invalid_args(format!("Unknown skills query {other}"))),
    }
    Ok(out)
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SkillsStageSetArgs {
    pub signature: String,
    pub subtype: String,
    /// The new set's key; `new_skill_set_<subtype>_<unix ms>` when absent.
    #[serde(default)]
    #[specta(optional)]
    pub set_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SkillsStageSetResult {
    pub set_key: String,
    pub subtype_index: u32,
}

/// `createNewSkillTree`: adds an empty set to the subtype (the set row is copied from the subtype's first set). It
/// lives in the model until the next build.
#[specta::specta]
pub async fn skills_stage_set(ctx: CommandContext, args: SkillsStageSetArgs) -> Result<SkillsStageSetResult, CommandError> {
    let model = model_for(&ctx, &args.signature)?;
    let set_key = args.set_key.unwrap_or_else(|| {
        format!("new_skill_set_{}_{}", args.subtype, whmm_features::cache::now_ms())
    });
    let index = stage_new_set(&mut model.core.write().expect("core lock"), &args.subtype, &set_key);
    Ok(SkillsStageSetResult { set_key, subtype_index: index as u32 })
}

#[cfg(any(test, feature = "test-harness"))]
pub fn commands() -> Vec<Command> {
    collect_commands![
        skills_build,
        skills_tree,
        skills_editor_data,
        ancillary_ability_tooltips,
        skills_query,
        skills_stage_set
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

    /// A DB table without preamble: columns are `S` (StringU8) or `I` (I32).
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

    /// `(table, [(column, type)])`.
    const SCHEMA: &[(&str, &[(&str, &str)])] = &[
        ("effects_tables", &[("effect", "StringU8"), ("icon", "StringU8"), ("is_positive_value_good", "StringU8"), ("priority", "StringU8")]),
        (
            "character_skill_node_sets_tables",
            &[
                ("key", "StringU8"),
                ("agent_subtype_key", "StringU8"),
                ("agent_key", "StringU8"),
                ("campaign_key", "StringU8"),
                ("faction_key", "StringU8"),
                ("subculture", "StringU8"),
                ("for_army", "StringU8"),
                ("for_navy", "StringU8"),
            ],
        ),
        ("character_skill_node_set_items_tables", &[("set", "StringU8"), ("item", "StringU8"), ("mod_disabled", "StringU8")]),
        (
            "character_skill_nodes_tables",
            &[
                ("key", "StringU8"),
                ("character_skill_key", "StringU8"),
                ("tier", "I32"),
                ("indent", "I32"),
                ("faction_key", "StringU8"),
                ("subculture", "StringU8"),
                ("required_num_parents", "I32"),
                ("visible_in_ui", "I32"),
            ],
        ),
        ("character_skills_tables", &[("key", "StringU8"), ("image_path", "StringU8"), ("unlocked_at_rank", "I32")]),
        (
            "character_skill_level_to_effects_junctions_tables",
            &[("character_skill_key", "StringU8"), ("effect_scope", "StringU8"), ("level", "I32"), ("value", "StringU8"), ("effect_key", "StringU8")],
        ),
        (
            "effect_bonus_value_unit_ability_junctions_tables",
            &[("effect", "StringU8"), ("bonus_value_id", "StringU8"), ("unit_ability", "StringU8")],
        ),
        (
            "unit_abilities_tables",
            &[("key", "StringU8"), ("icon_name", "StringU8"), ("type", "StringU8"), ("source_type", "StringU8")],
        ),
        ("unit_special_abilities_tables", &[("key", "StringU8")]),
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
        args: SkillsBuildArgs,
    }

    fn world(tag: &str) -> World {
        let dir = std::env::temp_dir().join(format!("whmm-skills-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = build_pack(&[
            Entry { name: "db\\effects_tables\\data__", payload: table("SSSS", &[&["e1", "e1.png", "true", "1"]]) },
            Entry {
                name: "db\\character_skill_node_sets_tables\\data__",
                payload: table("SSSSSSSS", &[&["set1", "sub1", "gen", "camp", "", "", "true", "false"]]),
            },
            Entry { name: "db\\character_skill_node_set_items_tables\\data__", payload: table("SSS", &[&["set1", "n1", "0"]]) },
            Entry {
                name: "db\\character_skill_nodes_tables\\data__",
                payload: table("SSIISSII", &[&["n1", "s1", "1", "0", "", "", "0", "1"]]),
            },
            Entry { name: "db\\character_skills_tables\\data__", payload: table("SSI", &[&["s1", "Icon_One.png", "2"]]) },
            Entry {
                name: "db\\character_skill_level_to_effects_junctions_tables\\data__",
                payload: table("SSISS", &[&["s1", "character_to_character_own", "1", "5", "e1"]]),
            },
            Entry {
                name: "db\\effect_bonus_value_unit_ability_junctions_tables\\data__",
                payload: table("SSS", &[&["e1", "enable", "ab1"]]),
            },
            Entry { name: "db\\unit_abilities_tables\\data__", payload: table("SSSS", &[&["ab1", "ab", "spell", "magic"]]) },
            Entry { name: "db\\unit_special_abilities_tables\\data__", payload: table("S", &[&["ab1"]]) },
        ]);
        let db_path = write(&dir, "db.pack", &db);
        let mod_a = build_pack(&[
            Entry {
                name: "text\\db\\mod.loc",
                payload: loc_file(&[
                    ("effects_description_e1", "Speed %n%"),
                    ("character_skills_localised_name_s1", "Skill One"),
                    ("unit_abilities_onscreen_name_ab1", "Ability One"),
                ]),
            },
            Entry { name: "ui\\campaign ui\\skills\\icon_one.png", payload: vec![1, 2, 3] },
            Entry { name: "db\\character_skills_tables\\mod__", payload: table("SSI", &[&["s1", "Icon_One.png", "7"]]) },
        ]);
        let mod_path = write(&dir, "mod_a.pack", &mod_a);
        let args = SkillsBuildArgs {
            game: "wh3".into(),
            language: "en".into(),
            schema_path: schema_file(&dir),
            db_pack_path: db_path,
            vanilla_table_pack_paths: Vec::new(),
            vanilla_db_cache_path: None,
            vanilla_loc_cache_path: None,
            vanilla_pack_index: None,
            vanilla_pack_paths: Vec::new(),
            mods: vec![SkillsModArg { path: mod_path, load_order: None, last_changed_local: Some(1.0) }],
            cache_path: dir.join("skills-core.bin").to_string_lossy().into_owned(),
            app_version: "1.0.0".into(),
        };
        World { dir, args }
    }

    fn backend() -> Backend {
        Backend::new("1.0.0", Arc::new(NullSink))
    }

    async fn call(b: &Backend, name: &str, args: serde_json::Value) -> Result<Value, CommandError> {
        b.call(name, &args.to_string(), None).await.map(|s| serde_json::from_str(&s).unwrap())
    }

    fn build_args_json(args: &SkillsBuildArgs) -> serde_json::Value {
        serde_json::json!({
            "game": args.game, "language": args.language, "schemaPath": args.schema_path, "dbPackPath": args.db_pack_path,
            "mods": args.mods.iter().map(|m| serde_json::json!({"path": m.path, "lastChangedLocal": m.last_changed_local})).collect::<Vec<_>>(),
            "cachePath": args.cache_path, "appVersion": args.app_version,
        })
    }

    #[tokio::test]
    async fn a_save_reads_what_the_model_can_answer() {
        use crate::app::skills_save::read_model;
        use whmm_core::json::Json;
        let w = world("save-reads");
        let b = backend();
        let data = |text: &str| Json::parse(text).unwrap();
        let whole = data(r#"{"subtype":"sub1","subtypeIndex":0}"#);
        // no model in the shell: nothing is read and nothing is lost
        let (none, lost) = read_model(&b.standalone_context(), None, &whole);
        assert!(!lost && none.sets.is_none() && none.used_skill_keys.is_empty() && none.original_set.is_none());
        // a signature the backend does not have (never built, or built for other mods)
        let (missing, lost) = read_model(&b.standalone_context(), Some("x"), &whole);
        assert!(lost && missing.sets.is_none() && missing.used_node_keys.is_empty());

        let built = call(&b, "skills_build", build_args_json(&w.args)).await.unwrap();
        let signature = built["signature"].as_str().unwrap();
        let read = |text: &str| read_model(&b.standalone_context(), Some(signature), &data(text));
        assert!(read_model(&b.standalone_context(), Some("other"), &whole).1);
        let (all, lost) = read(r#"{"subtype":"sub1","subtypeIndex":0}"#);
        assert!(!lost);
        assert_eq!(all.sets.as_deref(), Some(&["set1".to_string()][..]));
        assert_eq!(all.campaign_key, "camp");
        assert!(all.original_set.is_some());
        assert_eq!(all.used_skill_keys, ["s1"]);
        // a subtype that is not a string: only the used keys
        let (odd, lost) = read(r#"{"subtype":5,"subtypeIndex":0}"#);
        assert!(!lost && odd.sets.is_none() && odd.original_set.is_none() && odd.campaign_key.is_empty());
        assert_eq!(odd.used_skill_keys, ["s1"]);
        // an index that is not a set index: no campaign
        for index in [r#""0""#, "1.5", "-1", "7"] {
            let (other, _) = read(&format!(r#"{{"subtype":"sub1","subtypeIndex":{index}}}"#));
            assert!(other.campaign_key.is_empty() && other.sets.is_some(), "{index}");
        }
    }

    #[tokio::test]
    async fn build_tree_editor_ancillary_query_and_stage() {
        let w = world("full");
        let b = backend();
        // before any build
        let missing = call(&b, "skills_tree", serde_json::json!({"signature": "x", "subtype": "sub1", "subtypeIndex": 0, "iconGeneration": 1}))
            .await
            .unwrap_err();
        assert_eq!(missing.code, SKILLS_MODEL_MISSING);

        let built = call(&b, "skills_build", build_args_json(&w.args)).await.unwrap();
        assert_eq!(built["defaultSubtype"], "sub1");
        assert_eq!(built["defaultIndex"], 0);
        assert_eq!(built["coreFromCache"], false);
        let signature = built["signature"].as_str().unwrap().to_string();
        let plan = built["iconLoadPlan"].as_array().unwrap();
        assert_eq!(plan.len(), 1, "only the skill icon the mod holds exists: {plan:?}");
        assert_eq!(plan[0]["path"], "ui\\campaign ui\\skills\\Icon_One.png");
        assert_eq!(plan[0]["packPath"], w.args.mods[0].path.as_str());

        // the tree: the mod's rank and loc win, key order as the TypeScript object
        let tree = b
            .call("skills_tree", &serde_json::json!({"signature": signature, "subtype": "sub1", "subtypeIndex": 0, "iconGeneration": 4, "requestId": "r1"}).to_string(), None)
            .await
            .unwrap();
        assert!(tree.starts_with("{\"requestId\":\"r1\",\"currentSubtype\":\"sub1\",\"currentSubtypeIndex\":0,\"currentSkills\":[{\"title\""), "{}", &tree[..120.min(tree.len())]);
        let tree: Value = serde_json::from_str(&tree).unwrap();
        let skill = &tree["currentSkills"][0];
        assert_eq!(skill["localizedTitle"], "Skill One");
        assert_eq!(skill["unlockRank"], 7);
        assert_eq!(skill["effects"][0]["localizedKey"], "Speed 5%");
        assert_eq!(tree["subtypeToNumSets"]["sub1"], 1);
        assert_eq!(tree["abilityTooltipsByKey"]["ab1"]["name"], "Ability One");
        assert_eq!(tree["effectToUnitAbilityEnables"]["e1"][0]["unitAbilityKey"], "ab1");
        assert_eq!(
            tree["icons"]["ui\\campaign ui\\skills\\Icon_One.png"],
            "whmm://icon/4/ui%5Ccampaign%20ui%5Cskills%5Cicon_one.png"
        );
        // the tooltip's own icon does not exist anywhere: nothing pending
        let pending = call(&b, "skills_query", serde_json::json!({"signature": signature, "kind": "pendingIcons"})).await.unwrap();
        assert_eq!(pending["pendingIcons"], serde_json::json!([]));

        // an unknown set is INVALID_ARGS
        let none = call(&b, "skills_tree", serde_json::json!({"signature": signature, "subtype": "sub1", "subtypeIndex": 3, "iconGeneration": 1})).await.unwrap_err();
        assert_eq!(none.code, crate::INVALID_ARGS);

        // editor data
        let editor = call(&b, "skills_editor_data", serde_json::json!({"signature": signature, "iconGeneration": 4})).await.unwrap();
        assert_eq!(editor["allEffects"][0]["effectKey"], "e1");
        assert_eq!(editor["allSkills"][0]["localizedName"], "Skill One");
        assert_eq!(editor["allSkillIcons"][0]["name"], "Icon_One");
        assert!(editor["icons"]["ui\\campaign ui\\skills\\Icon_One.png"].is_string());

        // the ancillary cards
        let anc = call(&b, "ancillary_ability_tooltips", serde_json::json!({"signature": signature, "effectKeys": ["e1", "none"], "iconGeneration": 4})).await.unwrap();
        assert_eq!(anc["byEffect"]["e1"][0]["name"], "Ability One");
        assert!(anc["byEffect"].get("none").is_none());

        // the save-path reads
        let info = call(&b, "skills_query", serde_json::json!({"signature": signature, "kind": "setInfo", "subtype": "sub1", "subtypeIndex": 0})).await.unwrap();
        assert_eq!((info["setKey"].as_str(), info["campaignKey"].as_str()), (Some("set1"), Some("camp")));
        let used = call(&b, "skills_query", serde_json::json!({"signature": signature, "kind": "usedKeys"})).await.unwrap();
        assert_eq!(used["nodeKeys"], serde_json::json!(["n1"]));
        assert_eq!(used["skillKeys"], serde_json::json!(["s1"]));
        let bad = call(&b, "skills_query", serde_json::json!({"signature": signature, "kind": "nope"})).await.unwrap_err();
        assert_eq!(bad.code, crate::INVALID_ARGS);

        // staging a set copies the first set row and shows up in the tree
        let staged = call(&b, "skills_stage_set", serde_json::json!({"signature": signature, "subtype": "sub1", "setKey": "new_set"})).await.unwrap();
        assert_eq!((staged["setKey"].as_str(), staged["subtypeIndex"].as_u64()), (Some("new_set"), Some(1)));
        let original = call(&b, "skills_query", serde_json::json!({"signature": signature, "kind": "subtypeSets", "subtype": "sub1"})).await.unwrap();
        assert_eq!(original["sets"], serde_json::json!(["set1", "new_set"]));
        let staged_tree = call(&b, "skills_tree", serde_json::json!({"signature": signature, "subtype": "sub1", "subtypeIndex": 1, "iconGeneration": 4})).await.unwrap();
        assert_eq!(staged_tree["currentSkills"], serde_json::json!([]));
        assert_eq!(staged_tree["subtypeAndSets"][1]["campaignKey"], "camp");
        assert_eq!(staged_tree["subtypeAndSets"][1]["forArmy"], "true");

        // the same build is answered from memory, a changed mod list rebuilds (vanilla core now from the cache)
        let again = call(&b, "skills_build", build_args_json(&w.args)).await.unwrap();
        assert_eq!(again["signature"], signature.as_str());
        let mut changed = w.args.clone();
        changed.mods.clear();
        let rebuilt = call(&b, "skills_build", build_args_json(&changed)).await.unwrap();
        assert_eq!(rebuilt["coreFromCache"], true);
        assert_ne!(rebuilt["signature"], signature.as_str());
        let stale = call(&b, "skills_tree", serde_json::json!({"signature": signature, "subtype": "sub1", "subtypeIndex": 0, "iconGeneration": 1})).await.unwrap_err();
        assert_eq!(stale.code, SKILLS_MODEL_STALE);
        // vanilla only: the vanilla rank and no mod icon
        let new_signature = rebuilt["signature"].as_str().unwrap();
        let vanilla_tree = call(&b, "skills_tree", serde_json::json!({"signature": new_signature, "subtype": "sub1", "subtypeIndex": 0, "iconGeneration": 1})).await.unwrap();
        assert_eq!(vanilla_tree["currentSkills"][0]["unlockRank"], 2);
        assert_eq!(vanilla_tree["icons"], serde_json::json!({}));
        assert_eq!(rebuilt["iconLoadPlan"], serde_json::json!([]));
        let _ = std::fs::remove_dir_all(&w.dir);
    }

    #[tokio::test]
    async fn build_errors() {
        let w = world("errors");
        let b = backend();
        let mut args = build_args_json(&w.args);
        args["game"] = "nope".into();
        assert_eq!(call(&b, "skills_build", args).await.unwrap_err().code, crate::INVALID_ARGS);
        let mut args = build_args_json(&w.args);
        args["dbPackPath"] = w.dir.join("missing.pack").to_string_lossy().to_string().into();
        assert_eq!(call(&b, "skills_build", args).await.unwrap_err().code, crate::INTERNAL);
        let _ = std::fs::remove_dir_all(&w.dir);
    }

    /// The index of a call that main could not confirm never reaches the model (see `index_test_support`).
    #[tokio::test]
    async fn an_unconfirmed_vanilla_pack_index_gives_a_degraded_model() {
        const CLAIM: &str = "ui\\campaign ui\\skills\\icon_one.png";
        let w = world("degraded");
        let holder = write(&w.dir, "ui_v.pack", &build_pack(&[Entry { name: CLAIM, payload: vec![1] }]));
        let mut base = build_args_json(&w.args);
        base["vanillaPackPaths"] = serde_json::json!([w.args.db_pack_path, holder]);
        base["mods"] = serde_json::json!([]);
        crate::index_test_support::degraded_scenario(crate::index_test_support::Case {
            command: "skills_build",
            base,
            dir: w.dir.clone(),
            claim_path: CLAIM,
            model_cache: None,
            pending_saves: || 0,
            reached: crate::index_test_support::plan_names_pack(CLAIM, w.args.db_pack_path.clone()),
            scanned: crate::index_test_support::plan_names_pack(CLAIM, holder),
        })
        .await;
    }
}
