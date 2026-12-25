//! The technology tree data on Rust (S3b-2): a model kept in backend state keyed by its signature, and the commands
//! that build and query it. The builders live in `whmm-features` (`tech::*`); this module is the adapter: argument
//! mapping, the vanilla readers from the F2 registry, the vanilla core disk cache, icon bookkeeping and
//! cancellation.
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use whmm_core::pack::PackGame;
use whmm_core::vanilla_loc_cache::reader::VanillaLocCache;
use whmm_core::vanilla_pack_index::{files_under_prefix, select_packs_holding_files, units_to_string, PackIndexIdentity};
use whmm_features::cache::{schema_hash, PackIdentity};
use whmm_features::icons::{normalize_icon_path, IconLoad, IconLocator, ModIconFiles};
use whmm_features::input::{read_pack_locs, read_tables, SortedPack};
use whmm_features::loc::LocChain;
use whmm_features::skills::cache::CoreKey;
use whmm_features::tech::assemble::{self, Ctx, TechCatalog, TechTree, TECHNOLOGY_ICON_PREFIX};
use whmm_features::tech::cache as core_cache;
use whmm_features::tech::extract::{RawTech, SetRow, Tech, TECH_TABLES};
#[cfg(any(test, feature = "test-harness"))]
use whmm_features::tech::query::{self, TechQueryResult};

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
pub const TECH_MODEL_MISSING: &str = "TECH_MODEL_MISSING";
/// The model in memory was built for another signature than the one asked for.
pub const TECH_MODEL_STALE: &str = "TECH_MODEL_STALE";

/// What the backend keeps between commands: the latest model only.
#[derive(Default)]
pub(crate) struct TechState {
    model: Mutex<Option<Arc<TechModel>>>,
}

impl TechState {
    /// Drops the model (the next build starts empty).
    pub(crate) fn clear(&self) {
        *self.model.lock().expect("model lock") = None;
    }
}

pub(crate) struct TechModel {
    signature: String,
    pub(crate) tech: Tech,
    /// Highest priority first.
    mod_locs: Vec<HashMap<String, String>>,
    vanilla_loc: Option<Arc<VanillaLocCache>>,
    /// The icons that exist, in plan order, and the same normalised.
    loaded_icons: Vec<String>,
    present: HashSet<String>,
    build: TechBuildResult,
    /// The index identity this model was built for while it was unconfirmed (a degraded model).
    degraded_for: Option<PackIndexIdentity>,
}

impl TechModel {
    pub(crate) fn with_loc<R>(&self, f: impl FnOnce(&dyn Fn(&str) -> Option<String>) -> R) -> R {
        let vanilla = |key: &str| self.vanilla_loc.as_ref().and_then(|v| v.get(key).ok().flatten());
        let chain = LocChain::new(self.mod_locs.iter().collect(), &vanilla);
        f(&|key: &str| chain.get(key))
    }

    fn icon_exists(&self, path: &str) -> bool {
        self.present.contains(&normalize_icon_path(path))
    }
}

pub(crate) fn model_for(ctx: &CommandContext, signature: &str) -> Result<Arc<TechModel>, CommandError> {
    let model = ctx.backend().shared.tech.model.lock().expect("tech lock").clone();
    match model {
        None => Err(CommandError::new(TECH_MODEL_MISSING, "The technology data was not built yet")),
        Some(m) if m.signature != signature => {
            Err(CommandError::new(TECH_MODEL_STALE, "The technology data was rebuilt for other mods; build it again"))
        }
        Some(m) => Ok(m),
    }
}

// ---------------------------------------------------------------------------------------------------------------
// tech_build

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TechModArg {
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
pub struct TechBuildArgs {
    /// Game id (`wh3`, `wh2`, ...).
    pub game: String,
    /// Part of the signature: the loc language the texts come from.
    pub language: String,
    /// Part of the signature: the "English localizations" option picks which vanilla loc cache `vanilla_loc_cache_path`
    /// is (main chooses it); a flip must not reuse a model.
    #[serde(default)]
    pub use_english_localizations: bool,
    /// `schema_<game>.json.zst`.
    pub schema_path: String,
    /// The game's `db.pack`.
    pub db_pack_path: String,
    /// The vanilla packs the technology tables are read from, in load order; `db.pack` alone when empty.
    #[serde(default)]
    pub vanilla_table_pack_paths: Vec<String>,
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
    /// Enabled mods in the order the TypeScript tech build used them, which is the REVERSE of `sortByNameAndLoadOrder`:
    /// rows and icons apply in this order (the last listed wins, so the first sorted mod does) while texts take the
    /// first listed mod first (so the last sorted mod wins). The two are not symmetric in the TypeScript; kept as is.
    pub mods: Vec<TechModArg>,
    /// The vanilla core cache file.
    pub cache_path: String,
    /// Stored in the cache key; a cache of another app version is ignored.
    pub app_version: String,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TechBuildResult {
    /// Identifies the model; every other command passes it back.
    pub signature: String,
    /// Every icon that exists (technology icons of the game and the mods, effect icons): read each `path` out of
    /// `packPath` (the last pack holding it wins).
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

fn signature_of(args: &TechBuildArgs, db: &PackIdentity, mods: &[Option<PackIdentity>]) -> String {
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
        "useEnglishLocalizations": args.use_english_localizations,
        "db": { "size": db.size, "mtimeMs": db.mtime_ms },
        "mods": mods,
    })
    .to_string()
}

fn ui_files(pack: &SortedPack) -> Vec<String> {
    pack.file_names().filter(|n| n.to_lowercase().starts_with("ui\\")).map(str::to_string).collect()
}

/// Builds the technology model (vanilla core from the disk cache or the vanilla packs, then the mods in order) and
/// keeps it as the current one. A build for the signature that is already current is answered from memory.
#[specta::specta]
pub async fn tech_build(ctx: CommandContext, args: TechBuildArgs) -> Result<TechBuildResult, CommandError> {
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
            let current = ctx.backend().shared.tech.model.lock().expect("tech lock").clone();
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
            let mut raw: RawTech = match cached {
                Some(core) => core,
                None => {
                    let mut raw = RawTech::default();
                    for path in &table_packs {
                        ctx.check_cancelled()?;
                        let pack = SortedPack::open(path, game)
                            .map_err(|e| CommandError::internal(format!("Failed to read the vanilla technology tables: {e}")))?;
                        raw.apply_pack(&read_tables(&pack, TECH_TABLES, &schema, vanilla_db.as_deref()));
                    }
                    if let Some(key) = &key {
                        if let Err(e) = core_cache::save(&args.cache_path, key, &raw) {
                            log::warn!("tech: cannot write {}: {e}", args.cache_path);
                        }
                    }
                    raw
                }
            };
            ctx.check_cancelled()?;

            // The mods, read in parallel; rows and icons apply in list order (the last wins), texts take the first first.
            let reads: Vec<Result<ModRead, CommandError>> = args
                .mods
                .par_iter()
                .map(|m| {
                    if ctx.is_cancelled() {
                        return Err(CommandError::cancelled());
                    }
                    Ok(match SortedPack::open(&m.path, game) {
                        Ok(pack) => ModRead {
                            tables: read_tables(&pack, TECH_TABLES, &schema, None),
                            locs: read_pack_locs(&pack).into_iter().collect(),
                            ui_files: ui_files(&pack),
                        },
                        Err(message) => {
                            // like `readPack`: an unreadable pack is an empty one
                            log::warn!("tech: {message}");
                            ModRead { tables: Default::default(), locs: HashMap::new(), ui_files: Vec::new() }
                        }
                    })
                })
                .collect();
            let mut mod_locs: Vec<HashMap<String, String>> = Vec::new();
            let mut mod_icons: Vec<ModIconFiles> = Vec::new();
            // Every file name that may be a technology icon: the vanilla index's, then the packs'.
            let mut pack_files: Vec<String> = Vec::new();
            match &index {
                Some(index) => {
                    pack_files.extend(
                        files_under_prefix(index, TECHNOLOGY_ICON_PREFIX).into_iter().map(|(path, _)| units_to_string(&path)),
                    );
                }
                None => {
                    // No vanilla pack index: look through the packs that can hold campaign icons (lowest priority,
                    // so the mods still win), like the skills build.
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
                            pack_files.extend(files);
                        }
                    }
                }
            }
            for (m, read) in args.mods.iter().zip(reads) {
                let read = read?;
                raw.apply_pack(&read.tables);
                mod_icons.push(ModIconFiles::new(&m.path, read.ui_files.iter().map(String::as_str)));
                pack_files.extend(read.ui_files);
                mod_locs.push(read.locs);
            }

            let tech = Tech::new(raw);
            let paths = assemble::icon_paths(&tech, &pack_files);
            let vanilla_lookup = |path: &str| {
                let index = index.as_ref()?;
                select_packs_holding_files(index, &[path.to_string()], &args.vanilla_pack_paths).into_iter().next()
            };
            let locator = IconLocator { vanilla: &vanilla_lookup, mods: &mod_icons };
            let plan = locator.plan(&paths);
            let build = TechBuildResult { signature: signature.clone(), icon_load_plan: plan, core_from_cache, degraded: degraded.is_some() };
            let model = TechModel {
                signature,
                tech,
                mod_locs,
                vanilla_loc,
                loaded_icons: build.icon_load_plan.iter().map(|l| l.path.clone()).collect(),
                present: build.icon_load_plan.iter().map(|l| normalize_icon_path(&l.path)).collect(),
                build: build.clone(),
                degraded_for: degraded,
            };
            ctx.check_cancelled()?;
            *ctx.backend().shared.tech.model.lock().expect("tech lock") = Some(Arc::new(model));
            Ok::<_, CommandError>(build)
        })
        .await?
}

// ---------------------------------------------------------------------------------------------------------------
// tech_node_sets, tech_tree, tech_catalog, tech_query

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TechSignatureArgs {
    pub signature: String,
}

/// `getTechnologyNodeSets`: the node sets sorted by name.
#[specta::specta]
pub async fn tech_node_sets(ctx: CommandContext, args: TechSignatureArgs) -> Result<Vec<SetRow>, CommandError> {
    let model = model_for(&ctx, &args.signature)?;
    let backend = ctx.backend().clone();
    backend
        .spawn_cpu(move || {
            ctx.check_cancelled()?;
            Ok(assemble::node_sets(&model.tech))
        })
        .await?
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TechTreeArgs {
    pub signature: String,
    pub set_key: String,
    /// The icon asset generation the URLs carry (a cache buster owned by the caller).
    pub icon_generation: u32,
}

/// `getTechnologyTree` of one set, without the catalogs; `null` for a set that does not exist.
#[specta::specta]
pub async fn tech_tree(ctx: CommandContext, args: TechTreeArgs) -> Result<Option<TechTree>, CommandError> {
    let model = model_for(&ctx, &args.signature)?;
    let backend = ctx.backend().clone();
    backend
        .spawn_cpu(move || {
            ctx.check_cancelled()?;
            Ok(model.with_loc(|get| {
                let exists = |p: &str| model.icon_exists(p);
                let ctx = Ctx { get, icon_exists: &exists, generation: args.icon_generation };
                assemble::build_tree(&model.tech, &ctx, &args.set_key)
            }))
        })
        .await?
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TechCatalogArgs {
    pub signature: String,
    pub icon_generation: u32,
}

/// `allTechnologies`, `allTechnologyIcons` and `allEffects`: the same for every set, so fetched once per model.
#[specta::specta]
pub async fn tech_catalog(ctx: CommandContext, args: TechCatalogArgs) -> Result<TechCatalog, CommandError> {
    let model = model_for(&ctx, &args.signature)?;
    let backend = ctx.backend().clone();
    backend
        .spawn_cpu(move || {
            ctx.check_cancelled()?;
            Ok(model.with_loc(|get| {
                let exists = |p: &str| model.icon_exists(p);
                let ctx = Ctx { get, icon_exists: &exists, generation: args.icon_generation };
                assemble::build_catalog(&model.tech, &ctx, &model.loaded_icons)
            }))
        })
        .await?
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TechQueryArgs {
    pub signature: String,
    /// `setRows`, `nodeRows`, `linkRows`, `technologyRows` (rows by key; all when no `keys`), `effectRows` (technology
    /// keys), `effectScopes` (effect keys), `technologyToEffects` (technology keys), `uiTabToNodes`, `uiGroups`,
    /// `usedUniqueIndexes`, `locs` (resolved texts for `keys`), `rawLocs`.
    pub kind: String,
    #[serde(default)]
    #[specta(optional)]
    pub keys: Option<Vec<String>>,
}

#[cfg(any(test, feature = "test-harness"))]
/// The reads of the save paths. Only the fields of the asked kind are present.
#[specta::specta]
pub async fn tech_query(ctx: CommandContext, args: TechQueryArgs) -> Result<TechQueryResult, CommandError> {
    let model = model_for(&ctx, &args.signature)?;
    let backend = ctx.backend().clone();
    backend
        .spawn_cpu(move || {
            ctx.check_cancelled()?;
            model
                .with_loc(|get| query::run(&model.tech, get, &args.kind, args.keys.as_deref()))
                .map_err(CommandError::invalid_args)
        })
        .await?
}

#[cfg(any(test, feature = "test-harness"))]
pub fn commands() -> Vec<Command> {
    collect_commands![tech_build, tech_node_sets, tech_tree, tech_catalog, tech_query]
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

    /// `(table, [(column, type)])`, the schema types of the columns the test packs write.
    const SCHEMA: &[(&str, &[(&str, &str)])] = &[
        ("technology_node_sets_tables", &[("key", "StringU8"), ("campaign_key", "StringU8"), ("localised_name", "StringU8")]),
        (
            "technology_nodes_tables",
            &[("key", "StringU8"), ("technology_key", "StringU8"), ("technology_node_set", "StringU8"), ("tier", "I32")],
        ),
        ("technology_node_links_tables", &[("parent_key", "StringU8"), ("child_key", "StringU8")]),
        ("technology_ui_tabs_tables", &[("key", "StringU8"), ("sort_order", "I32")]),
        ("technology_ui_tabs_to_technology_nodes_junctions_tables", &[("tab", "StringU8"), ("node", "StringU8")]),
        ("technology_ui_groups_tables", &[("key", "StringU8")]),
        (
            "technology_ui_groups_to_technology_nodes_junctions_tables",
            &[("tech_ui_group", "StringU8"), ("top_left_node", "StringU8"), ("bottom_right_node", "StringU8")],
        ),
        ("technologies_tables", &[("key", "StringU8"), ("icon_name", "StringU8"), ("unique_index", "StringU8")]),
        ("effects_tables", &[("effect", "StringU8"), ("icon", "StringU8")]),
        (
            "technology_effects_junction_tables",
            &[("technology", "StringU8"), ("effect", "StringU8"), ("effect_scope", "StringU8"), ("value", "StringU8")],
        ),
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
        args: TechBuildArgs,
    }

    fn world(tag: &str) -> World {
        let dir = std::env::temp_dir().join(format!("whmm-tech-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = build_pack(&[
            Entry {
                name: "db\\technology_node_sets_tables\\data__",
                payload: table("SSS", &[&["set_b", "main", "Beta"], &["set_a", "main", "Alpha"]]),
            },
            Entry {
                name: "db\\technology_nodes_tables\\data__",
                payload: table("SSSI", &[&["n1", "t1", "set_a", "1"], &["n2", "t2", "set_a", "2"], &["n3", "t3", "set_b", "1"]]),
            },
            Entry { name: "db\\technology_node_links_tables\\data__", payload: table("SS", &[&["n1", "n2"], &["n1", "n3"]]) },
            Entry { name: "db\\technology_ui_tabs_tables\\data__", payload: table("SI", &[&["tab_a", "1"]]) },
            Entry {
                name: "db\\technology_ui_tabs_to_technology_nodes_junctions_tables\\data__",
                payload: table("SS", &[&["tab_a", "n1"], &["tab_a", "n3"]]),
            },
            Entry { name: "db\\technologies_tables\\data__", payload: table("SSS", &[&["t1", "t1_icon", "11"], &["t2", "", "12"], &["t3", "", "13"]]) },
            Entry { name: "db\\effects_tables\\data__", payload: table("SS", &[&["e1", "e1.png"]]) },
            Entry {
                name: "db\\technology_effects_junction_tables\\data__",
                payload: table("SSSS", &[&["t1", "e1", "faction_to_faction_own", "5"]]),
            },
        ]);
        let db_path = write(&dir, "db.pack", &db);
        let mod_a = build_pack(&[
            Entry {
                name: "text\\db\\mod.loc",
                payload: loc_file(&[
                    ("effects_description_e1", "Speed %+n%"),
                    ("technologies_onscreen_name_t1", "Tech One"),
                    ("technologies_onscreen_name_t2", "Tech Two"),
                ]),
            },
            Entry { name: "ui\\campaign ui\\technologies\\t1_icon.png", payload: vec![1, 2, 3] },
            Entry { name: "ui\\campaign ui\\technologies\\extra.png", payload: vec![4] },
            Entry { name: "ui\\campaign ui\\effect_bundles\\e1.png", payload: vec![5] },
            Entry { name: "db\\technology_nodes_tables\\mod__", payload: table("SSSI", &[&["n2", "t2", "set_a", "9"], &["n4", "t4", "set_c", "1"]]) },
            Entry { name: "db\\technology_node_sets_tables\\mod__", payload: table("SSS", &[&["set_c", "mod", "Gamma"]]) },
            Entry { name: "db\\technologies_tables\\mod__", payload: table("SSS", &[&["t4", "extra", "14"]]) },
        ]);
        let mod_path = write(&dir, "mod_a.pack", &mod_a);
        let args = TechBuildArgs {
            game: "wh3".into(),
            language: "en".into(),
            use_english_localizations: false,
            schema_path: schema_file(&dir),
            db_pack_path: db_path,
            vanilla_table_pack_paths: Vec::new(),
            vanilla_db_cache_path: None,
            vanilla_loc_cache_path: None,
            vanilla_pack_index: None,
            vanilla_pack_paths: Vec::new(),
            mods: vec![TechModArg { path: mod_path, load_order: None, last_changed_local: Some(1.0) }],
            cache_path: dir.join("tech-core.bin").to_string_lossy().into_owned(),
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

    fn build_args_json(args: &TechBuildArgs) -> serde_json::Value {
        serde_json::json!({
            "game": args.game, "language": args.language, "useEnglishLocalizations": args.use_english_localizations,
            "schemaPath": args.schema_path, "dbPackPath": args.db_pack_path,
            "mods": args.mods.iter().map(|m| serde_json::json!({"path": m.path, "lastChangedLocal": m.last_changed_local})).collect::<Vec<_>>(),
            "cachePath": args.cache_path, "appVersion": args.app_version,
        })
    }

    #[tokio::test]
    async fn build_sets_tree_catalog_query_and_stale_model() {
        let w = world("full");
        let b = backend();
        let missing = call(&b, "tech_node_sets", serde_json::json!({"signature": "x"})).await.unwrap_err();
        assert_eq!(missing.code, TECH_MODEL_MISSING);

        let built = call(&b, "tech_build", build_args_json(&w.args)).await.unwrap();
        assert_eq!(built["coreFromCache"], false);
        let signature = built["signature"].as_str().unwrap().to_string();
        let plan: Vec<(&str, &str)> = built["iconLoadPlan"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| (l["path"].as_str().unwrap(), l["packPath"].as_str().unwrap()))
            .collect();
        let mod_path = w.args.mods[0].path.as_str();
        assert_eq!(
            plan,
            [
                ("ui\\campaign ui\\technologies\\t1_icon.png", mod_path),
                ("ui\\campaign ui\\technologies\\extra.png", mod_path),
                ("ui\\campaign ui\\effect_bundles\\e1.png", mod_path),
            ],
            "only icons a pack holds, technology icons first (extra.png is the mod technology's icon)"
        );

        // the sets, sorted by name; the mod's set and node count are in
        let sets = call(&b, "tech_node_sets", serde_json::json!({"signature": signature})).await.unwrap();
        let sets: Vec<(&str, u64)> = sets.as_array().unwrap().iter().map(|s| (s["key"].as_str().unwrap(), s["nodeCount"].as_u64().unwrap())).collect();
        assert_eq!(sets, [("set_a", 2), ("set_b", 1), ("set_c", 1)]);

        // a tree: the mod's tier and loc win, no catalogs
        let tree = b
            .call("tech_tree", &serde_json::json!({"signature": signature, "setKey": "set_a", "iconGeneration": 4}).to_string(), None)
            .await
            .unwrap();
        assert!(tree.starts_with("{\"set\":{\"key\":\"set_a\",\"nodeCount\":2,\"campaignKey\":\"main\",\"localizedName\":\"Alpha\"},\"nodes\":[{\"nodeKey\":\"n1\""), "{}", &tree[..160.min(tree.len())]);
        let tree: Value = serde_json::from_str(&tree).unwrap();
        assert_eq!(tree["nodes"][1]["tier"], 9);
        assert_eq!(tree["nodes"][0]["localizedName"], "Tech One");
        assert_eq!(tree["nodes"][0]["effects"][0]["localizedKey"], "Speed +5%");
        assert_eq!(tree["nodes"][0]["iconData"], "whmm://icon/4/ui%5Ccampaign%20ui%5Ctechnologies%5Ct1_icon.png");
        assert!(tree["nodes"][1].get("iconData").is_none());
        assert_eq!(tree["links"].as_array().unwrap().len(), 1);
        assert_eq!(tree["uiTabs"][0]["localizedName"], "tab_a");
        assert!(tree.get("allTechnologies").is_none());
        assert_eq!(call(&b, "tech_tree", serde_json::json!({"signature": signature, "setKey": "nope", "iconGeneration": 4})).await.unwrap(), Value::Null);

        // the catalog
        let catalog = call(&b, "tech_catalog", serde_json::json!({"signature": signature, "iconGeneration": 4})).await.unwrap();
        let names: Vec<&str> = catalog["allTechnologies"].as_array().unwrap().iter().map(|t| t["localizedName"].as_str().unwrap()).collect();
        assert_eq!(names, ["t3", "t4", "Tech One", "Tech Two"]);
        let icons: Vec<&str> = catalog["allTechnologyIcons"].as_array().unwrap().iter().map(|i| i["name"].as_str().unwrap()).collect();
        assert_eq!(icons, ["extra", "t1_icon"]);
        assert_eq!(catalog["allEffects"][0]["effectKey"], "e1");
        assert_eq!(catalog["allEffects"][0]["localizedKey"], "Speed %+n%");

        // the save-path reads
        let rows = call(&b, "tech_query", serde_json::json!({"signature": signature, "kind": "nodeRows", "keys": ["n2", "zz"]})).await.unwrap();
        assert_eq!(rows["rows"], serde_json::json!({"n2": {"key": "n2", "technology_key": "t2", "technology_node_set": "set_a", "tier": "9"}}));
        let used = call(&b, "tech_query", serde_json::json!({"signature": signature, "kind": "usedUniqueIndexes"})).await.unwrap();
        assert_eq!(used["uniqueIndexes"], serde_json::json!(["11", "12", "13", "14"]));
        let bad = call(&b, "tech_query", serde_json::json!({"signature": signature, "kind": "nope"})).await.unwrap_err();
        assert_eq!(bad.code, crate::INVALID_ARGS);

        // the same build is answered from memory; a changed mod list rebuilds with the vanilla core from the cache
        let again = call(&b, "tech_build", build_args_json(&w.args)).await.unwrap();
        assert_eq!(again["signature"], signature.as_str());
        let mut changed = w.args.clone();
        changed.mods.clear();
        let rebuilt = call(&b, "tech_build", build_args_json(&changed)).await.unwrap();
        assert_eq!(rebuilt["coreFromCache"], true);
        assert_ne!(rebuilt["signature"], signature.as_str());
        assert_eq!(rebuilt["iconLoadPlan"], serde_json::json!([]));
        let stale = call(&b, "tech_tree", serde_json::json!({"signature": signature, "setKey": "set_a", "iconGeneration": 1})).await.unwrap_err();
        assert_eq!(stale.code, TECH_MODEL_STALE);
        let sets = call(&b, "tech_node_sets", serde_json::json!({"signature": rebuilt["signature"]})).await.unwrap();
        assert_eq!(sets.as_array().unwrap().len(), 2, "vanilla only: no set_c");
        // flipping the English option is another model
        let mut english = changed.clone();
        english.use_english_localizations = true;
        let flipped = call(&b, "tech_build", build_args_json(&english)).await.unwrap();
        assert_ne!(flipped["signature"], rebuilt["signature"]);
        let _ = std::fs::remove_dir_all(&w.dir);
    }

    #[tokio::test]
    async fn build_errors() {
        let w = world("errors");
        let b = backend();
        let mut args = build_args_json(&w.args);
        args["game"] = "nope".into();
        assert_eq!(call(&b, "tech_build", args).await.unwrap_err().code, crate::INVALID_ARGS);
        let mut args = build_args_json(&w.args);
        args["dbPackPath"] = w.dir.join("missing.pack").to_string_lossy().to_string().into();
        assert_eq!(call(&b, "tech_build", args).await.unwrap_err().code, crate::INTERNAL);
        let _ = std::fs::remove_dir_all(&w.dir);
    }

    /// The index of a call that main could not confirm never reaches the model (see `index_test_support`).
    #[tokio::test]
    async fn an_unconfirmed_vanilla_pack_index_gives_a_degraded_model() {
        const CLAIM: &str = "ui\\campaign ui\\technologies\\t1_icon.png";
        let w = world("degraded");
        let holder = write(&w.dir, "ui_v.pack", &build_pack(&[Entry { name: CLAIM, payload: vec![1] }]));
        let mut base = build_args_json(&w.args);
        base["vanillaPackPaths"] = serde_json::json!([w.args.db_pack_path, holder]);
        base["mods"] = serde_json::json!([]);
        crate::index_test_support::degraded_scenario(crate::index_test_support::Case {
            command: "tech_build",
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
