//! What "skip data mods" and the excluded mods, both called data mods here, keep sharp: everything a data mod's own visuals, or a unit it changes the look of, is drawn
//! with. A child module of `launch_low_detail_mods.rs`.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rayon::prelude::*;
use whmm_automation::cache::MemoryCache;
use whmm_automation::policy::{normalize_internal_pack_path, pack_file_path_key, FilesystemPolicy};
use whmm_automation::references::disk::DiskReferences;
use whmm_automation::references::graph::path_extension;
use whmm_automation::references::rows::Session;
use whmm_automation::references::store::{is_fatal, ModelError, Store};
use whmm_automation::references::visual_roots::{self, is_model_path};
use whmm_automation::references::{self, resolve_asset, winner_of, Candidate, Inputs};
use whmm_automation::{AutomationError, CancelToken, Code, Context};
use whmm_core::pack::{PackGame, PackReader, DEFAULT_MAX_INDEX_BYTES};
use whmm_features::low_detail::BuildError;

/// The tables that say what units look like, and those that lead from a unit to its projectiles' models.
const TABLES: [&str; 20] = [
    "main_units",
    "land_units",
    "unit_variants",
    "variants",
    "mounts",
    "battlefield_engines",
    "warscape_animated",
    "warscape_animated_lod",
    "land_units_to_extra_engines",
    "units_custom_battle_permissions",
    "agent_subtypes",
    "agent_subtype_subculture_overrides",
    "campaign_character_art_sets",
    "campaign_character_arts",
    "agent_uniforms",
    "missile_weapons",
    "missile_weapons_to_projectiles",
    "projectiles",
    "projectile_displays",
    "unit_missile_weapon_junctions",
];
const VISUAL_EXTENSIONS: [&str; 5] =
    [".variantmeshdefinition", ".wsmodel", ".xml.material", ".rigid_model_v2", ".dds"];
/// Far more than the game and any set of mods hold: reaching it means the walk cannot be trusted.
const MAX_FILES: usize = 2_000_000;
const MEMORY_MIB: u64 = 256;

fn failed(error: AutomationError) -> BuildError {
    match error.code {
        Code::Cancelled => BuildError::Canceled,
        _ => BuildError::Failed(error.message),
    }
}

/// Whether any of the data mods holds a visual file or a row of [`TABLES`]; without either nothing is protected.
pub(super) fn needs_scan(data_packs: &[&Path]) -> Result<bool, BuildError> {
    for path in data_packs {
        let reader = PackReader::open(&path.to_string_lossy(), PackGame::Wh3, DEFAULT_MAX_INDEX_BYTES)
            .map_err(|e| BuildError::Failed(format!("Could not read {}: {}", path.display(), e.0)))?;
        let relevant = reader.index().entries.iter().any(|entry| {
            let name = pack_file_path_key(&entry.name);
            VISUAL_EXTENSIONS.iter().any(|extension| name.ends_with(extension))
                || name.strip_prefix("db\\").and_then(|rest| rest.split('\\').next()).is_some_and(|folder| {
                    folder.strip_suffix("_tables").is_some_and(|table| TABLES.contains(&table))
                })
        });
        if relevant {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The models of every unit's projectiles (`visual_roots` does not follow weapons), and, apart, those a data mod's
/// own `projectile_displays` rows name, whoever fires them.
fn projectiles(
    session: &mut Session,
    units: &mut HashMap<String, BTreeSet<String>>,
    is_data: &dyn Fn(Candidate) -> bool,
) -> Result<Vec<String>, AutomationError> {
    let mut table = |name: &str| session.table(&format!("db\\{name}_tables"));
    let main_units = table("main_units")?;
    let land_units = table("land_units")?;
    let engines = table("battlefield_engines")?;
    let extra_engines = table("land_units_to_extra_engines")?;
    let junctions = table("unit_missile_weapon_junctions")?;
    let weapons = table("missile_weapons")?;
    let weapon_projectiles = table("missile_weapons_to_projectiles")?;
    let projectiles = table("projectiles")?;
    let displays = table("projectile_displays")?;
    let texts = |table: &references::rows::Table, field: &str, value: &str, wanted: &str| -> Vec<String> {
        table.folded(field, value).into_iter().map(|at| table.rows[at].text(wanted)).collect()
    };
    for main in &main_units.rows {
        let (unit, land) = (main.text("unit"), main.text("land_unit"));
        let mut fired = texts(&junctions, "unit", &unit, "missile_weapon");
        fired.extend(texts(&land_units, "key", &land, "primary_missile_weapon"));
        let mut engine_keys = texts(&land_units, "key", &land, "engine");
        engine_keys.extend(texts(&extra_engines, "land_unit", &land, "battle_engine"));
        for engine in engine_keys.iter().filter(|key| !key.is_empty()) {
            fired.extend(texts(&engines, "key", engine, "missile_weapon"));
        }
        for weapon in fired.iter().filter(|key| !key.is_empty()) {
            let mut shot = texts(&weapons, "key", weapon, "default_projectile");
            shot.extend(texts(&weapon_projectiles, "missile_weapon", weapon, "projectile"));
            for projectile in shot.iter().filter(|key| !key.is_empty()) {
                for display in texts(&projectiles, "key", projectile, "projectile_display") {
                    for model in texts(&displays, "key", &display, "display_model") {
                        if is_model_path(&model) {
                            units.entry(unit.to_lowercase()).or_default().insert(pack_file_path_key(&model));
                        }
                    }
                }
            }
        }
    }
    Ok(displays
        .rows
        .iter()
        .filter(|row| is_data(row.file))
        .map(|row| row.text("display_model"))
        .filter(|model| is_model_path(model))
        .collect())
}

/// The root paths of every unit, and the projectile models of the data mods.
fn unit_roots(
    store: &Store,
    is_data: &dyn Fn(Candidate) -> bool,
) -> Result<(HashMap<String, BTreeSet<String>>, Vec<String>), BuildError> {
    let mut session = Session::new(store);
    let scan = visual_roots::collect(&mut session, None).map_err(failed)?;
    let mut units = HashMap::<String, BTreeSet<String>>::new();
    for root in scan.roots {
        units.entry(root.unit_key.to_lowercase()).or_default().insert(pack_file_path_key(&root.path));
    }
    let seeds = projectiles(&mut session, &mut units, is_data).map_err(failed)?;
    Ok((units, seeds))
}

/// The files each file refers to, and how many references led nowhere or could not be read.
#[derive(Default)]
struct Graph {
    children: HashMap<String, Vec<String>>,
    /// What each path (and whether it may name a variant mesh definition) led to.
    resolved: HashMap<(String, bool), Option<String>>,
    missing: usize,
}

impl Graph {
    /// The key of the visual file `path` names; a `fallback` path without an extension may name a unit's variant mesh
    /// definition. Other files can't be shrunk or lead anywhere, and `resolve_asset` searches every pack for them.
    fn key(&mut self, store: &Store, path: &str, fallback: bool) -> Option<String> {
        let Ok(normalized) = normalize_internal_pack_path(path) else {
            self.missing += 1;
            return None;
        };
        let wanted = (pack_file_path_key(&normalized), fallback);
        if let Some(known) = self.resolved.get(&wanted) {
            return known.clone();
        }
        let named = !VISUAL_EXTENSIONS.iter().any(|extension| wanted.0.ends_with(extension));
        if named && !(fallback && !wanted.0.rsplit('\\').next().unwrap_or_default().contains('.')) {
            return None;
        }
        let found = resolve_asset(&store.env, path, fallback).ok().filter(|resolved| resolved.winner().is_some());
        let found = found.map(|resolved| resolved.key);
        if found.is_none() {
            self.missing += 1;
        }
        self.resolved.insert(wanted, found.clone());
        found
    }

    /// Adds everything reachable from `starts`, a level at a time.
    fn walk(
        &mut self,
        store: &Store,
        starts: Vec<String>,
        canceled: &(dyn Fn() -> bool + Sync),
    ) -> Result<(), BuildError> {
        let mut seen: HashSet<String> = HashSet::new();
        let mut level: Vec<String> = starts.into_iter().filter(|key| seen.insert(key.clone())).collect();
        while !level.is_empty() {
            let mut next = Vec::new();
            for chunk in level.chunks(256) {
                if canceled() {
                    store.context.cancel.cancel();
                    return Err(BuildError::Canceled);
                }
                let read: Vec<(&String, Result<Option<Vec<String>>, AutomationError>)> =
                    chunk.par_iter().map(|key| (key, references_of(store, key))).collect();
                for (key, references) in read {
                    let references = match references {
                        Ok(Some(references)) => references,
                        Ok(None) => Vec::new(),
                        Err(error) if is_fatal(&error) => return Err(failed(error)),
                        Err(_) => {
                            self.missing += 1;
                            Vec::new()
                        }
                    };
                    let children: Vec<String> =
                        references.iter().filter_map(|path| self.key(store, path, false)).collect();
                    next.extend(children.iter().filter(|child| seen.insert((*child).clone())).cloned());
                    self.children.insert(key.clone(), children);
                }
                if seen.len() > MAX_FILES {
                    return Err(BuildError::Failed("The mods refer to more files than can be followed".to_owned()));
                }
            }
            level = next;
        }
        Ok(())
    }

    /// `seeds` and all they lead to.
    fn closure(&self, seeds: impl IntoIterator<Item = String>) -> HashSet<String> {
        let mut found = HashSet::new();
        let mut queue: Vec<String> = seeds.into_iter().collect();
        while let Some(key) = queue.pop() {
            if found.insert(key.clone()) {
                queue.extend(self.children.get(&key).into_iter().flatten().cloned());
            }
        }
        found
    }

    /// `targets` and all that leads to them.
    fn reaching(&self, targets: &[String]) -> HashSet<String> {
        let mut parents = HashMap::<&String, Vec<&String>>::new();
        for (parent, children) in &self.children {
            for child in children {
                parents.entry(child).or_default().push(parent);
            }
        }
        let mut found = HashSet::new();
        let mut queue: Vec<&String> = targets.iter().collect();
        while let Some(key) = queue.pop() {
            if found.insert(key.clone()) {
                queue.extend(parents.get(key).into_iter().flatten().copied());
            }
        }
        found
    }
}

/// The paths the file that wins `key` names; `None` for a file that names none.
fn references_of(store: &Store, key: &str) -> Result<Option<Vec<String>>, AutomationError> {
    let Some(source) = winner_of(store.env.assets.get(key)) else { return Ok(None) };
    Ok(match path_extension(store.entry_name(source)).as_str() {
        "variantmeshdefinition" | "wsmodel" | "xml.material" => {
            let extraction = store.scan_extraction(source)?;
            if let Some(error) = &extraction.error {
                return Err(AutomationError::invalid(error.clone()));
            }
            Some(extraction.references.iter().map(|reference| reference.path.clone()).collect())
        }
        "rigid_model_v2" => {
            let model = store.scan_model(source).map_err(|error| match error {
                ModelError::Codec(error) => AutomationError::invalid(error.message),
                ModelError::Other(error) => error,
            })?;
            let textures = model.parts().flat_map(|part| part.textures.iter().flatten());
            Some(textures.map(|texture| texture.path.clone()).filter(|path| !path.trim().is_empty()).collect())
        }
        _ => None,
    })
}

/// The path keys (sorted) that must not be shrunk. `mods` are the packs of the mod list, highest priority first, each
/// with whether it is a data mod.
pub(super) fn protected_paths(
    user_data: &Path,
    data_folder: &Path,
    mods: &[(PathBuf, bool)],
    canceled: &(dyn Fn() -> bool + Sync),
) -> Result<Vec<String>, BuildError> {
    let mut context = Context::new(FilesystemPolicy::new(None, None, CancelToken::default()));
    // the reference files on disk, shared with the headless tools, are used only along with a memory cache
    context.set_cache(Arc::new(MemoryCache::new(MEMORY_MIB, false)));
    context.disk = DiskReferences::new(Some(&user_data.to_string_lossy()), None);
    let game_data = data_folder.to_string_lossy().into_owned();
    let paths: Vec<(String, bool)> =
        mods.iter().rev().map(|(path, data)| (path.to_string_lossy().into_owned(), *data)).collect();
    let prepare = |skip_data: bool, reuse: Option<&references::Environment>| {
        let packs: Vec<&str> =
            paths.iter().filter(|(_, data)| !(skip_data && *data)).map(|(path, _)| path.as_str()).collect();
        let inputs = Inputs {
            mod_packs: packs,
            game_data: Some(&game_data),
            with_vanilla: true,
            visuals_only: true,
            reuse,
            ..Default::default()
        };
        references::prepare(&context, &inputs).map_err(failed)
    };
    let full = prepare(false, None)?;
    let vanilla = full.providers.len().checked_sub(paths.len());
    let Some(vanilla) = vanilla else {
        return Err(BuildError::Failed("The mod list names a pack twice".to_owned()));
    };
    let is_data = move |candidate: Candidate| {
        (candidate.provider as usize).checked_sub(vanilla).is_some_and(|at| paths_data(mods, at))
    };
    let full = Store::new(&context, full);
    // a table of a data mod that cannot be read would leave its units out unnoticed
    for table in TABLES {
        for &file in full.env.db_files.get(&format!("db\\{table}_tables")) {
            if is_data(file) {
                full.table(file).map_err(|error| {
                    BuildError::Failed(format!("Could not read {}: {}", full.entry_name(file), error.message))
                })?;
            }
        }
    }
    let without = Store::sharing(prepare(true, Some(&full.env))?, &full);
    let (units, projectile_seeds) = unit_roots(&full, &is_data)?;
    let (base_units, _) = unit_roots(&without, &|_| false)?;

    let data_files: Vec<String> = full
        .env
        .assets
        .iter()
        .filter(|(key, candidates)| {
            VISUAL_EXTENSIONS.iter().any(|extension| key.ends_with(extension))
                && winner_of(candidates).is_some_and(is_data)
        })
        .map(|(key, _)| key.to_string())
        .collect();
    let changed: HashSet<&String> =
        units.iter().filter(|(unit, roots)| base_units.get(*unit) != Some(*roots)).map(|(unit, _)| unit).collect();

    let mut graph = Graph::default();
    let mut root_keys = HashMap::<&String, Vec<String>>::new();
    for (unit, roots) in &units {
        // only the changed units' files are needed when no data mod holds a file another unit could use
        if data_files.is_empty() && !changed.contains(unit) {
            continue;
        }
        let keys = roots.iter().filter_map(|path| graph.key(&full, path, true)).collect();
        root_keys.insert(unit, keys);
    }
    let mut seeds: Vec<String> =
        projectile_seeds.iter().filter_map(|path| graph.key(&full, path, true)).collect();
    seeds.extend(data_files.iter().cloned());
    let starts = seeds.iter().cloned().chain(root_keys.values().flatten().cloned()).collect();
    graph.walk(&full, starts, canceled)?;
    let reaching = graph.reaching(&data_files);
    for (unit, keys) in &root_keys {
        if changed.contains(unit) || keys.iter().any(|key| reaching.contains(key)) {
            seeds.extend(keys.iter().cloned());
        }
    }
    let mut protected: Vec<String> = graph.closure(seeds).into_iter().collect();
    protected.sort_unstable();
    if let Err(error) = context.disk.flush(&context) {
        log::warn!("Could not keep the reference files: {}", error.message);
    }
    log::info!(
        "Low-detail assets: {} files stay sharp for the data mods ({} references led nowhere)",
        protected.len(),
        graph.missing
    );
    Ok(protected)
}

/// The data flag of the pack at `at` in load order (lowest priority first).
fn paths_data(mods: &[(PathBuf, bool)], at: usize) -> bool {
    mods.len().checked_sub(at + 1).and_then(|at| mods.get(at)).is_some_and(|(_, data)| *data)
}
