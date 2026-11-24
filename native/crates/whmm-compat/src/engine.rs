//! The compat check driver: loads the packs, runs the per-pack analyses in parallel, then the cross-pack checks.
//! The structure mirrors `getCompatData` -> `findPackTableMissingReferencesAndRunAnalysis` ->
//! `findPackTableReferencesOptimized`: one pass per pack does the table, script and XML analyses; the table references
//! of every pack are collected in parallel once the vanilla tables are loaded, then resolved in pack order.
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rayon::prelude::*;
use whmm_core::db::Schema;
use whmm_core::pack::PackGame;

use crate::analysis::{analyse_pack, PackAnalysis};
use crate::analysis_cache::{now_ms, AnalysisCache, Outcome, PackIdentity};
use crate::checks::{
    find_pack_file_collisions, find_pack_table_collisions, process_listeners, process_unique_ids,
    ListenerRegistry, Report, UniqueIdRegistry,
};
use crate::js::lower;
use crate::load::{load_mod_tables, load_vanilla_tables, open_pack, VanillaCache};
use crate::model::PackData;
use crate::paths::{get_db_version, pack_name_from_path, parse_live_db_table_path};
use crate::refs::{collect_pack_refs, resolve_missing_refs, PackRefs, ReferenceMaps};
use crate::result::*;

pub struct CompatInput {
    /// Mod packs in the order the check should treat them (the TypeScript order is `appData.packsData`).
    pub mod_pack_paths: Vec<String>,
    /// Vanilla packs, after the mods. They are only indexed unless a table or the option asks for more.
    pub vanilla_pack_paths: Vec<String>,
    pub game: PackGame,
    pub schema: Arc<Schema>,
    /// `vanilla_db_cache` file of the game, used instead of parsing `db.pack` tables.
    pub vanilla_db_cache_path: Option<String>,
    /// `appData.isCompatCheckingVanillaPacks`: also analyse the scripts and XML of the vanilla packs.
    pub is_compat_checking_vanilla_packs: bool,
    /// `appData.allVanillaPackNames`; defaults to the names of `vanilla_pack_paths`.
    pub all_vanilla_pack_names: Option<Vec<String>>,
    /// Persistent per-pack analysis cache file (see `analysis_cache`); `None` runs without a cache.
    pub analysis_cache_path: Option<String>,
    /// Stored in the cache header: a cache written by another app version reads as empty.
    pub app_version: Option<String>,
}

/// What a run did besides computing the result.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RunStats {
    pub analysis_cache_hits: usize,
    pub analysis_cache_misses: usize,
    /// The cache file was rewritten.
    pub analysis_cache_written: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompatError {
    Cancelled,
    Failed(String),
}

impl std::fmt::Display for CompatError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CompatError::Cancelled => f.write_str("Cancelled"),
            CompatError::Failed(m) => f.write_str(m),
        }
    }
}

fn check(report: &dyn Report) -> Result<(), CompatError> {
    if report.cancelled() {
        Err(CompatError::Cancelled)
    } else {
        Ok(())
    }
}

/// `collectReferencedVanillaTablesForCompat`: vanilla tables that a mod table points at.
pub fn referenced_vanilla_tables(mod_packs: &[PackData], vanilla_tables: &HashSet<String>, schema: &Schema) -> Vec<String> {
    let mut cache: HashMap<String, HashMap<String, crate::refs::Target>> = HashMap::new();
    let mut referenced: HashSet<String> = HashSet::new();
    for pack in mod_packs {
        for table in &pack.tables {
            let Some(version) = get_db_version(schema, &table.db_name, table.version) else { continue };
            let targets = cache.entry(table.db_name.clone()).or_insert_with(|| crate::refs::table_targets(schema, &table.db_name));
            if targets.is_empty() {
                continue;
            }
            for field in &version.fields {
                if let Some((target, _)) = targets.get(&field.name) {
                    if vanilla_tables.contains(target) {
                        referenced.insert(target.clone());
                    }
                }
            }
        }
    }
    let mut out: Vec<String> = referenced.into_iter().collect();
    out.sort_by(|a, b| crate::collation::compare(a, b));
    out
}

/// Phase timings on stderr when `WHMM_COMPAT_TRACE=1` (profiling aid, no other effect).
struct Trace(Option<std::time::Instant>);

impl Trace {
    fn new() -> Self {
        Trace(std::env::var_os("WHMM_COMPAT_TRACE").map(|_| std::time::Instant::now()))
    }
    fn mark(&mut self, phase: &str) {
        if let Some(last) = self.0 {
            eprintln!("[compat] {phase}: {} ms", last.elapsed().as_millis());
            self.0 = Some(std::time::Instant::now());
        }
    }
}

pub fn run(input: &CompatInput, report: &dyn Report) -> Result<PackCollisions, CompatError> {
    run_with_stats(input, report).map(|(result, _)| result)
}

pub fn run_with_stats(input: &CompatInput, report: &dyn Report) -> Result<(PackCollisions, RunStats), CompatError> {
    let mut trace = Trace::new();
    let schema = input.schema.as_ref();
    let is_wh3 = input.game == PackGame::Wh3;
    let vanilla_names: HashSet<String> = match &input.all_vanilla_pack_names {
        Some(names) => names.iter().cloned().collect(),
        None => input.vanilla_pack_paths.iter().map(|p| pack_name_from_path(p)).collect(),
    };
    let mut warnings: Vec<String> = Vec::new();

    // Index every pack.
    for path in &input.mod_pack_paths {
        if !std::path::Path::new(path).is_file() {
            return Err(CompatError::Failed(format!("Mod pack not found: {path}")));
        }
    }
    let opened: Vec<(PackData, Option<String>)> = input
        .mod_pack_paths
        .par_iter()
        .map(|p| open_pack(p, input.game, vanilla_names.contains(&pack_name_from_path(p)), true))
        .collect();
    check(report)?;
    trace.mark("open mod packs");
    let vanilla_opened: Vec<(PackData, Option<String>)> = input
        .vanilla_pack_paths
        .par_iter()
        .filter(|p| std::path::Path::new(p).is_file())
        .map(|p| open_pack(p, input.game, true, false))
        .collect();
    check(report)?;
    trace.mark("open vanilla packs");
    let mut packs: Vec<PackData> = Vec::new();
    for (pack, warning) in opened.into_iter().chain(vanilla_opened) {
        warnings.extend(warning);
        packs.push(pack);
    }
    let mod_count = input.mod_pack_paths.len();
    let max_index = packs.len().saturating_sub(1);

    // One pass per pack: tables (mods) and the text analyses. A pack whose path, size and mtime match a cache entry
    // reuses its analysis. Packs that could not be read are never cached.
    let tracing = std::env::var_os("WHMM_COMPAT_TRACE").is_some();
    let cache = input
        .analysis_cache_path
        .as_deref()
        .map(|path| AnalysisCache::load(path, input.game.id(), input.app_version.as_deref()));
    if let (true, Some(cache)) = (tracing, cache.as_ref()) {
        eprintln!("[compat] analysis cache: {} entries loaded", cache.len());
    }
    let analysed_with_cache: Vec<(PackAnalysis, Option<(PackIdentity, bool)>)> = packs
        .par_iter_mut()
        .enumerate()
        .map(|(i, pack)| {
            if report.cancelled() {
                return (PackAnalysis::default(), None);
            }
            report.progress(i, max_index, &pack.name, "", CheckType::MissingKeys);
            let is_mod = i < mod_count;
            let started = std::time::Instant::now();
            if is_mod {
                load_mod_tables(pack, schema);
            }
            let tables_ms = started.elapsed().as_millis();
            let analysed = is_mod || input.is_compat_checking_vanilla_packs;
            let identity = cache.as_ref().filter(|_| analysed && pack.reader.is_some()).and_then(|_| PackIdentity::of(&pack.path));
            let cached = identity.as_ref().zip(cache.as_ref()).and_then(|(id, cache)| cache.lookup(id)).cloned();
            let analysis_started = std::time::Instant::now();
            let (analysis, stored) = match (cached, identity) {
                (Some(analysis), Some(id)) => (analysis, Some((id, true))),
                (_, id) if analysed => {
                    let analysis = analyse_pack(pack, is_wh3);
                    (analysis, id.map(|id| (id, false)))
                }
                _ => (PackAnalysis::default(), None),
            };
            if tracing {
                let state = match (&stored, cache.is_some() && analysed) {
                    (Some((_, true)), _) => "cache hit",
                    (Some((_, false)), _) => "cache miss",
                    (None, true) => "not cacheable",
                    (None, false) => "no cache",
                };
                eprintln!(
                    "[compat]   {}: tables {tables_ms} ms, analysis {} ms ({state})",
                    pack.name,
                    analysis_started.elapsed().as_millis()
                );
            }
            (analysis, stored)
        })
        .collect();
    check(report)?;
    trace.mark("per-pack tables and analysis");
    let mut stats = RunStats::default();
    let mut updates: Vec<(PackIdentity, Outcome)> = Vec::new();
    let mut analysed: Vec<PackAnalysis> = Vec::with_capacity(analysed_with_cache.len());
    for (analysis, stored) in analysed_with_cache {
        match stored {
            Some((id, true)) => {
                stats.analysis_cache_hits += 1;
                updates.push((id, Outcome::Hit));
            }
            Some((id, false)) => {
                stats.analysis_cache_misses += 1;
                // Stored only when the analysis had no read problem (a transient failure must not stick).
                if analysis.warnings.is_empty() {
                    updates.push((id, Outcome::Miss(analysis.clone())));
                }
            }
            None => {}
        }
        analysed.push(analysis);
    }

    // Vanilla tables: the full lazy read plan of the TypeScript loader (`getLazyCompatVanillaReadPlan`), every game.
    let mut vanilla_db_names: HashSet<String> = HashSet::new();
    for pack in packs.iter().skip(mod_count) {
        for file in &pack.files {
            if let Some(p) = parse_live_db_table_path(&file.name) {
                vanilla_db_names.insert(p.db_name.to_string());
            }
        }
    }
    let wanted: HashSet<String> =
        referenced_vanilla_tables(&packs[..mod_count], &vanilla_db_names, schema).into_iter().collect();
    if !wanted.is_empty() {
        let cache = input.vanilla_db_cache_path.as_deref().and_then(VanillaCache::open);
        packs[mod_count..].par_iter_mut().for_each(|pack| load_vanilla_tables(pack, &wanted, schema, cache.as_ref()));
    }
    check(report)?;
    trace.mark("vanilla tables");

    // Table references of every pack. `appData.vanillaPacks` is the list of vanilla pack paths, which is not the same
    // set as `allVanillaPackNames` (`is_vanilla`).
    let reference_maps = ReferenceMaps::build(schema);
    let reference_vanilla_names: HashSet<String> =
        input.vanilla_pack_paths.iter().map(|p| pack_name_from_path(p)).collect();
    let pack_refs: Vec<PackRefs> = packs
        .par_iter()
        .map(|pack| {
            collect_pack_refs(pack, &reference_maps, schema, reference_vanilla_names.contains(&pack.name), &vanilla_db_names)
        })
        .collect();
    let mut all_own_keys: HashMap<(String, String), HashSet<String>> = HashMap::new();
    for refs in &pack_refs {
        for (key, values) in &refs.own_keys {
            all_own_keys.entry(key.clone()).or_default().extend(values.iter().cloned());
        }
    }
    let entries: Vec<(&str, &PackRefs)> = packs.iter().map(|p| p.name.as_str()).zip(pack_refs.iter()).collect();
    let missing_table_references =
        resolve_missing_refs(&entries, &all_own_keys, &reference_vanilla_names, &vanilla_db_names, schema);
    check(report)?;
    trace.mark("table references");

    // Registries in pack order, like the TypeScript loop.
    let mut unique_ids = UniqueIdRegistry::default();
    let mut listeners = ListenerRegistry::default();
    let mut errors: OrderedMap<OrderedMap<Vec<FileAnalysisError>>> = OrderedMap::default();
    let mut file_refs: OrderedMap<OrderedMap<Vec<FileToFileReference>>> = OrderedMap::default();
    for (pack, analysis) in packs.iter().zip(analysed) {
        warnings.extend(analysis.warnings);
        if is_wh3 {
            listeners.removed.extend(analysis.removed_listeners);
            listeners.add(&pack.name, analysis.listeners);
            unique_ids.add_pack(pack, schema);
        }
        for (file, error) in analysis.errors {
            let files = ordered_entry(&mut errors, &pack.name);
            let list = ordered_entry(files, &file);
            if !list.contains(&error) {
                list.push(error);
            }
        }
        for (file, refs) in analysis.missing_refs {
            let files = ordered_entry(&mut file_refs, &pack.name);
            let list = ordered_entry(files, &file);
            for r in refs {
                if !list.iter().any(|e| e.reference == r.reference) {
                    list.push(r);
                }
            }
        }
    }
    trace.mark("registries");
    let unique_ids_collisions = process_unique_ids(&mut unique_ids, schema);
    trace.mark("unique ids");
    let script_listener_collisions = process_listeners(&listeners);
    trace.mark("listeners");

    let missing_file_refs = filter_missing_file_refs(file_refs, &packs, input.is_compat_checking_vanilla_packs);
    check(report)?;
    trace.mark("file reference filter");

    let pack_file_collisions = find_pack_file_collisions(&packs, report);
    check(report)?;
    trace.mark("file collisions");
    let pack_table_collisions = find_pack_table_collisions(&packs, schema, report);
    check(report)?;
    trace.mark("table collisions");

    if let Some(mut cache) = cache {
        cache.apply(updates, now_ms());
        match cache.save() {
            Ok(written) => stats.analysis_cache_written = written,
            Err(message) => log::warn!("compat analysis cache not saved: {message}"),
        }
        if tracing {
            eprintln!(
                "[compat] analysis cache: {} hits, {} misses, {}",
                stats.analysis_cache_hits,
                stats.analysis_cache_misses,
                if stats.analysis_cache_written { "written" } else { "unchanged" }
            );
        }
    }

    let result = PackCollisions {
        pack_file_collisions,
        pack_table_collisions,
        missing_table_references,
        unique_ids_collisions,
        script_listener_collisions,
        pack_file_analysis_errors: errors,
        missing_file_refs,
        load_warnings: warnings,
    };
    Ok((result, stats))
}

fn ordered_entry<'a, V: Default>(map: &'a mut OrderedMap<V>, key: &str) -> &'a mut V {
    let i = match map.0.iter().position(|(k, _)| k == key) {
        Some(i) => i,
        None => {
            map.0.push((key.to_string(), V::default()));
            map.0.len() - 1
        }
    };
    &mut map.0[i].1
}

/// `findMissingFileReferences`: a reference stays unless a file with that name exists in another loaded pack.
fn filter_missing_file_refs(
    mut registry: OrderedMap<OrderedMap<Vec<FileToFileReference>>>,
    packs: &[PackData],
    checking_vanilla: bool,
) -> OrderedMap<OrderedMap<Vec<FileToFileReference>>> {
    let wanted: HashSet<&str> = registry
        .0
        .iter()
        .flat_map(|(_, files)| files.0.iter().flat_map(|(_, refs)| refs.iter().map(|r| r.reference.as_str())))
        .collect();
    if wanted.is_empty() {
        return registry;
    }
    // reference -> names of the packs that contain a file of that (lower case) name.
    let hits: HashMap<String, HashSet<String>> = packs
        .par_iter()
        .map(|pack| {
            let mut found: Vec<String> = Vec::new();
            for file in &pack.files {
                let name = lower(&file.name);
                if wanted.contains(name.as_str()) {
                    found.push(name);
                }
            }
            (pack.name.as_str(), found)
        })
        .fold(HashMap::new, |mut acc: HashMap<String, HashSet<String>>, (pack, found)| {
            for name in found {
                acc.entry(name).or_default().insert(pack.to_string());
            }
            acc
        })
        .reduce(HashMap::new, |mut a, b| {
            for (k, v) in b {
                a.entry(k).or_default().extend(v);
            }
            a
        });
    let vanilla: HashSet<&str> = packs.iter().filter(|p| p.is_vanilla).map(|p| p.name.as_str()).collect();
    for (pack_name, files) in registry.0.iter_mut() {
        if !checking_vanilla && vanilla.contains(pack_name.as_str()) {
            continue;
        }
        for (_, refs) in files.0.iter_mut() {
            refs.retain(|r| match hits.get(&r.reference) {
                None => true,
                Some(containing) => containing.iter().all(|c| c == pack_name),
            });
        }
    }
    registry
}
