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
use whmm_core::sha256::sha256_hex;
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
/// The [`path_extension`]s of the files read as XML for the files they name.
const XML_KINDS: [&str; 3] = ["variantmeshdefinition", "wsmodel", "xml.material"];
/// Far more than the game and any set of mods hold: reaching it means the walk cannot be trusted.
const MAX_FILES: usize = 2_000_000;
const MEMORY_MIB: u64 = 256;

fn failed(error: AutomationError) -> BuildError {
    match error.code {
        Code::Cancelled => BuildError::Canceled,
        _ => BuildError::Failed(error.message),
    }
}

fn is_visual(key: &str) -> bool {
    VISUAL_EXTENSIONS.iter().any(|extension| key.ends_with(extension))
}

/// Whether the file at `key` is of one of [`TABLES`].
fn is_unit_table(key: &str) -> bool {
    key.strip_prefix("db\\")
        .and_then(|rest| rest.split('\\').next())
        .is_some_and(|folder| folder.strip_suffix("_tables").is_some_and(|table| TABLES.contains(&table)))
}

/// Whether any of the data mods holds a visual file or a row of [`TABLES`]; without either nothing is protected.
pub(super) fn needs_scan(game: PackGame, data_packs: &[&Path]) -> Result<bool, BuildError> {
    for path in data_packs {
        let reader = PackReader::open(&path.to_string_lossy(), game, DEFAULT_MAX_INDEX_BYTES)
            .map_err(|e| BuildError::Failed(format!("Could not read {}: {}", path.display(), e.0)))?;
        let relevant = reader.index().entries.iter().any(|entry| {
            let name = pack_file_path_key(&entry.name);
            is_visual(&name) || is_unit_table(&name)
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
        let named = !is_visual(&wanted.0);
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
    references_of_entry(store, source)
}

/// [`references_of`] for one entry.
fn references_of_entry(store: &Store, source: Candidate) -> Result<Option<Vec<String>>, AutomationError> {
    Ok(match path_extension(store.entry_name(source)).as_str() {
        kind if XML_KINDS.contains(&kind) => {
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

/// A context for reading packs, sharing the reference files of the headless tools.
fn context(game: PackGame, user_data: &Path) -> Context {
    let mut context = Context::new(FilesystemPolicy::new(None, None, CancelToken::default()));
    context.pack_game = game;
    // the reference files on disk are used only along with a memory cache
    context.set_cache(Arc::new(MemoryCache::new(MEMORY_MIB, false)));
    context.disk = DiskReferences::new(Some(&user_data.to_string_lossy()), None);
    context
}

/// What the scan gets from the entry, as a line of the fingerprint; `None`: it could not be told.
fn fingerprint_line(store: &Store, source: Candidate, key: &str, first: bool) -> Option<String> {
    let entry = &store.provider(source).pack.index().entries[source.entry as usize];
    let contents = || {
        if u64::from(entry.file_size) > store.context.max_payload_bytes {
            return None;
        }
        let pack = &store.provider(source).pack;
        let stored = store.env.files.range(pack, source.entry as usize, 0, entry.file_size as usize).ok()?;
        Some(format!("{}|{}", entry.is_compressed, sha256_hex(&stored)))
    };
    // every file of a table counts: its path occurring twice leaves it out of the rows, and its name orders them
    if is_unit_table(key) {
        return Some(format!("{}|{}", entry.name, contents()?));
    }
    // of a visual path only the first entry is read
    if !first {
        return Some(key.to_owned());
    }
    match path_extension(&entry.name).as_str() {
        kind if XML_KINDS.contains(&kind) => Some(format!("{key}|{}", contents()?)),
        "rigid_model_v2" => match references_of_entry(store, source) {
            Ok(textures) => Some(format!("{key}|{}", serde_json::to_string(&textures).ok()?)),
            Err(error) if is_fatal(&error) => None,
            // the scan gets nothing from it; any change of it may mend that
            Err(_) => Some(format!("{key}|unreadable|{}", contents()?)),
        },
        _ => Some(key.to_owned()),
    }
}

/// A hash of all the scan reads from the mod pack at `path`: in the order of its index, its visual files and the files
/// of [`TABLES`], with what matters of each. `None`: a part of it could not be read.
fn fingerprint(
    context: &Context,
    path: &Path,
    canceled: &(dyn Fn() -> bool + Sync),
) -> Result<Option<String>, BuildError> {
    let path = path.to_string_lossy();
    let inputs = Inputs { mod_packs: vec![&path], visuals_only: true, ..Default::default() };
    let env = match references::prepare(context, &inputs) {
        Ok(env) => env,
        Err(error) if error.code == Code::Cancelled => return Err(BuildError::Canceled),
        Err(_) => return Ok(None),
    };
    let store = Store::new(context, env);
    let mut seen = HashSet::new();
    let wanted: Vec<(u32, String, bool)> = store.env.providers[0]
        .pack
        .index()
        .entries
        .iter()
        .enumerate()
        .filter_map(|(at, entry)| {
            let key = pack_file_path_key(&entry.name);
            (is_visual(&key) || is_unit_table(&key)).then(|| {
                let first = seen.insert(key.clone());
                (at as u32, key, first)
            })
        })
        .collect();
    let mut text = String::new();
    for chunk in wanted.chunks(256) {
        if canceled() {
            context.cancel.cancel();
            return Err(BuildError::Canceled);
        }
        let lines: Vec<Option<String>> = chunk
            .par_iter()
            .map(|(entry, key, first)| {
                fingerprint_line(&store, Candidate { provider: 0, entry: *entry }, key, *first)
            })
            .collect();
        for line in lines {
            let Some(line) = line else { return Ok(None) };
            text.push_str(&line);
            text.push('\n');
        }
    }
    if let Err(error) = store.release_references(0) {
        log::warn!("Could not keep the reference files: {}", error.message);
    }
    Ok(Some(sha256_hex(text.as_bytes())))
}

/// The [`fingerprint`] of every pack, in the current thread pool.
pub(super) fn fingerprints(
    game: PackGame,
    user_data: &Path,
    packs: &[&Path],
    canceled: &(dyn Fn() -> bool + Sync),
) -> Result<Vec<Option<String>>, BuildError> {
    let context = context(game, user_data);
    packs.par_iter().map(|path| fingerprint(&context, path, canceled)).collect()
}

#[cfg(test)]
thread_local! {
    /// How often this thread scanned.
    pub(super) static SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The path keys (sorted) that must not be shrunk. `mods` are the packs of the mod list, highest priority first, each
/// with whether it is a data mod.
pub(super) fn protected_paths(
    game: PackGame,
    user_data: &Path,
    data_folder: &Path,
    mods: &[(PathBuf, bool)],
    canceled: &(dyn Fn() -> bool + Sync),
) -> Result<Vec<String>, BuildError> {
    #[cfg(test)]
    SCANS.set(SCANS.get() + 1);
    let context = context(game, user_data);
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
            is_visual(key)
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
