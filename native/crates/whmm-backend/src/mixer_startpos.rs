//! The Mixer startpos trim on Rust (S22-1): everything `src/mixerStartpos/index.ts` did around the `mixerStartposWorker`
//! fork, as the main-only command `mixer_startpos_trim` on the CPU pool with the request's cancel token.
//!
//! One call: find Mixer in `sortedMods`; give up when a mod sorted before it holds its own startpos; read the
//! `factions_tables` keys of Mixer, of the other mods and of the vanilla packs; the removal set is Mixer's keys no
//! other pack uses, sorted in UTF-16 order; the cache file is `<cacheDir>/<sha256 of the key array>.esf` (the key text is
//! byte-identical to the TypeScript `JSON.stringify`, so the files the old code wrote still hit). A miss builds the file
//! (`<hash>.esf.tmp`, renamed on success; the startpos is read from the pack in memory) and prunes the cache to the
//! three newest `.esf` files. Concurrent calls for one cache file share one build: the first emits
//! `mixer_startpos_progress` (the "Removing N unused Mixer factions" toast) and owns the cancel token, a later one only
//! waits (cancelling it stops its wait, not the build).
//!
//! The answer carries the lines TypeScript logs, in order, so the adapter prints the same text as before: `logs` are the
//! lines not already carried by this request's progress event (`log`, emitted before the build).
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use whmm_core::db::Schema;
use whmm_core::js::{cmp_utf16, node_mtime_ms, number_to_string};
use whmm_core::pack::{
    PackGame, PackReader, DEFAULT_MAX_INDEX_BYTES, DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES,
};
use whmm_core::sha256::sha256_hex;
use whmm_esf::cancel::CancelCheck;
use whmm_esf::edit::startpos::{remove_factions_from_startpos_with, StartposOptions};
use whmm_features::input::{read_tables, SortedPack, TableSpec};

use crate::backend::CommandContext;
#[cfg(any(test, feature = "test-harness"))]
use crate::collect_commands;
use crate::compat::load_schema;
use crate::error::CommandError;
use crate::esf_common::{cancel_check, esf_error};
use crate::events::BackendEvent;
#[cfg(any(test, feature = "test-harness"))]
use crate::registry::Command;

/// `MIXER_STARTPOS_CACHE_VERSION` and `ESF_EDITOR_REVISION`: the first two numbers of the cache key.
const CACHE_VERSION: u32 = 1;
const EDITOR_REVISION: u32 = 1;
/// The newest `.esf` files a build leaves (the one just built included).
const KEEP_CACHE_FILES: usize = 3;
const FACTIONS_TABLES: [TableSpec; 1] = [TableSpec {
    name: "factions_tables",
    columns: &["key"],
}];

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct MixerModArg {
    pub name: String,
    pub path: String,
    /// The pack header's `hasStartpos` flag; only a flagged mod sorted before Mixer can override its startpos.
    #[serde(default)]
    #[specta(optional)]
    pub has_startpos: Option<bool>,
    /// `Mod.lastChangedLocal` (ms since the epoch, fractional); null or absent uses the fresh file mtime.
    #[serde(default)]
    #[specta(optional)]
    pub last_changed_local: Option<f64>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct MixerStartposTrimArgs {
    /// A `packGames` id (`wh3`).
    pub game: String,
    /// `getSchemaFilePath(game)`: the `factions_tables` layout comes from it.
    pub schema_path: String,
    /// The Mixer mod's path; when absent the first `sortedMods` entry named `!b_mixer.pack` (any case) is Mixer.
    #[serde(default)]
    #[specta(optional)]
    pub mixer_path: Option<String>,
    /// Enabled mods in load order (`sortByNameAndLoadOrder`), Mixer included.
    pub sorted_mods: Vec<MixerModArg>,
    /// The vanilla packs (`data.pack`, `db.pack`, `data_script.pack`) whose keys Mixer's factions are checked against.
    pub vanilla_pack_paths: Vec<String>,
    /// `<userData>/mixer-startpos`.
    pub cache_dir: String,
    /// `wh3_main_combi`: part of the cache key and of the startpos entry name.
    pub campaign: String,
}

#[derive(Debug, Clone, Default, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct MixerStartposTrimResult {
    /// `none` (nothing to do, see `reason`), `overridden`, `cached` (the file existed) or `built`.
    pub status: String,
    /// `none` only: `noMixer`, `noKeys` (no `factions_tables` keys in Mixer) or `nothingToRemove` (every key is used).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub reason: Option<String>,
    /// `overridden` only: the first mod that carries its own startpos before Mixer.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub mod_name: Option<String>,
    /// `overridden` only: the info toast text.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub toast: Option<String>,
    /// `cached` and `built`: the cache file to read the startpos from (`launch_write_option_pack`'s `mixerStartposPath`).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub mixer_key_count: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub key_count: Option<u32>,
    /// `built`: factions removed and the region owners that stayed.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub removed_count: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub kept_region_owners: Option<Vec<String>>,
    /// The `console.log` lines to print, in order (the progress event carried the others).
    pub logs: Vec<String>,
}

/// Sent once per build, by the request that owns it, right before the Mixer pack is read: the info toast
/// (`message`) and the log line that precedes it.
#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct MixerStartposProgress {
    pub request_id: Option<String>,
    pub phase: String,
    pub key_count: u32,
    pub mixer_key_count: u32,
    pub log: String,
    pub message: String,
}

impl BackendEvent for MixerStartposProgress {
    const NAME: &'static str = "mixer_startpos_progress";
}

/// The shared outcome of one build.
#[derive(Debug, Clone)]
struct Built {
    removed_count: u32,
    kept_region_owners: Vec<String>,
}

type BuildResult = Result<Built, CommandError>;

/// Builds in flight by cache file. The value resolves once with the owner's result.
#[derive(Default)]
pub(crate) struct MixerStartposState {
    in_flight: Mutex<HashMap<PathBuf, watch::Receiver<Option<BuildResult>>>>,
}

/// Publishes the owner's result (also when its future is dropped) and frees the cache file for the next build.
struct OwnerGuard<'a> {
    state: &'a MixerStartposState,
    file: PathBuf,
    tx: watch::Sender<Option<BuildResult>>,
}

impl OwnerGuard<'_> {
    fn finish(self, result: BuildResult) {
        self.state
            .in_flight
            .lock()
            .expect("mixer in-flight lock")
            .remove(&self.file);
        self.tx.send_replace(Some(result));
    }
}

impl Drop for OwnerGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut map) = self.state.in_flight.lock() {
            map.remove(&self.file);
        }
        // A dropped owner that never finished leaves the joiners an error instead of a hang.
        self.tx.send_if_modified(|value| {
            if value.is_none() {
                *value = Some(Err(CommandError::cancelled()));
                true
            } else {
                false
            }
        });
    }
}

fn is_mixer_name(name: &str) -> bool {
    name.to_lowercase() == "!b_mixer.pack"
}

/// `replaceAll("/", "\\").toLowerCase()`, how the TypeScript compares pack entry names.
fn normalised(name: &str) -> String {
    name.replace('/', "\\").to_lowercase()
}

/// The `JSON.stringify` text of a string (serde_json writes the same escapes, lower-case hex included).
fn json_string(text: &str) -> String {
    serde_json::to_string(text).expect("a string serialises")
}

/// `JSON.stringify([1, 1, path, size, lastChangedLocal ?? mtimeMs, campaign, keys])`.
pub(crate) fn cache_key_json(
    path: &str,
    size: u64,
    time_ms: f64,
    campaign: &str,
    keys: &[String],
) -> String {
    let mut text = format!(
        "[{CACHE_VERSION},{EDITOR_REVISION},{},{},{},{},[",
        json_string(path),
        number_to_string(size as f64),
        number_to_string(time_ms),
        json_string(campaign)
    );
    for (index, key) in keys.iter().enumerate() {
        if index > 0 {
            text.push(',');
        }
        text.push_str(&json_string(key));
    }
    text.push_str("]]");
    text
}

/// The `factions_tables` keys of one pack; `None` when it cannot be read (it then contributes nothing, like a pack
/// the TypeScript `readTablesFromMods` skipped).
fn read_faction_keys(path: &str, game: PackGame, schema: &Schema) -> Option<HashSet<String>> {
    let pack = match SortedPack::open(path, game) {
        Ok(pack) => pack,
        Err(message) => {
            log::warn!("mixer startpos: skipping an unreadable pack: {message}");
            return None;
        }
    };
    let tables = read_tables(&pack, &FACTIONS_TABLES, schema, None);
    let mut keys = HashSet::new();
    for table in tables.files("factions_tables") {
        for key in table.column("key").unwrap_or(&[]) {
            if !key.is_empty() {
                keys.insert(key.clone());
            }
        }
    }
    Some(keys)
}

/// `packHasFile(modPath, STARTPOS_PATH)`: only the index is read. An unreadable pack is an error, not "no".
fn pack_has_file(path: &str, game: PackGame, file: &str) -> Result<bool, CommandError> {
    let reader = PackReader::open(path, game, DEFAULT_MAX_INDEX_BYTES)
        .map_err(|e| CommandError::internal(e.0))?;
    Ok(reader
        .index()
        .entries
        .iter()
        .any(|entry| normalised(&entry.name) == file))
}

/// What the plan decided.
enum Plan {
    Done(MixerStartposTrimResult),
    Build(BuildPlan),
}

pub(crate) struct BuildPlan {
    mixer_name: String,
    mixer_path: String,
    startpos_path: String,
    keys: Vec<String>,
    mixer_key_count: u32,
    pub(crate) cache_file: PathBuf,
    /// "Mixer startpos: N Mixer factions, M unused".
    summary: String,
}

fn log_summary(mixer_key_count: usize, key_count: usize) -> String {
    format!("Mixer startpos: {mixer_key_count} Mixer factions, {key_count} unused")
}

fn none(reason: &str, logs: Vec<String>) -> Plan {
    Plan::Done(MixerStartposTrimResult {
        status: "none".into(),
        reason: Some(reason.into()),
        logs,
        ..Default::default()
    })
}

/// Everything before the cache file is touched.
fn plan(ctx: &CommandContext, args: &MixerStartposTrimArgs) -> Result<Plan, CommandError> {
    ctx.check_cancelled()?;
    let game = PackGame::from_id(&args.game)
        .ok_or_else(|| CommandError::invalid_args(format!("Unknown game {}", args.game)))?;
    let mixer_index = match &args.mixer_path {
        Some(path) => args.sorted_mods.iter().position(|m| &m.path == path),
        None => args.sorted_mods.iter().position(|m| is_mixer_name(&m.name)),
    };
    let Some(mixer_index) = mixer_index else {
        return Ok(none("noMixer", Vec::new()));
    };
    let mixer = &args.sorted_mods[mixer_index];
    let startpos_path = format!("campaigns\\{}\\startpos.esf", args.campaign);

    // The mods the game loads before Mixer win: the first one with its own startpos overrides it.
    for candidate in &args.sorted_mods[..mixer_index] {
        ctx.check_cancelled()?;
        if candidate.has_startpos == Some(true)
            && pack_has_file(&candidate.path, game, &startpos_path)?
        {
            return Ok(Plan::Done(MixerStartposTrimResult {
                status: "overridden".into(),
                toast: Some(format!(
                    "Not removing unused factions: {} overrides Mixer's startpos",
                    candidate.name
                )),
                mod_name: Some(candidate.name.clone()),
                logs: Vec::new(),
                ..Default::default()
            }));
        }
    }

    ctx.check_cancelled()?;
    let schema = load_schema(&args.schema_path)?;
    let mut paths: Vec<&str> = vec![mixer.path.as_str()];
    paths.extend(
        args.sorted_mods
            .iter()
            .filter(|m| m.path != mixer.path)
            .map(|m| m.path.as_str()),
    );
    paths.extend(args.vanilla_pack_paths.iter().map(String::as_str));
    let read: Vec<Option<HashSet<String>>> = paths
        .par_iter()
        .map(|path| read_faction_keys(path, game, &schema))
        .collect();
    ctx.check_cancelled()?;
    let mixer_keys = read[0].clone().unwrap_or_default();
    if mixer_keys.is_empty() {
        return Ok(none(
            "noKeys",
            vec![format!(
                "Mixer startpos: no factions_tables keys read from {}; skipping",
                mixer.name
            )],
        ));
    }
    let used: HashSet<&String> = read[1..]
        .iter()
        .flatten()
        .flat_map(|set| set.iter())
        .collect();
    let mut keys: Vec<String> = mixer_keys
        .iter()
        .filter(|key| !used.contains(key))
        .cloned()
        .collect();
    keys.sort_by(|a, b| cmp_utf16(a, b));
    let summary = log_summary(mixer_keys.len(), keys.len());
    if keys.is_empty() {
        return Ok(none("nothingToRemove", vec![summary]));
    }

    let metadata =
        std::fs::metadata(&mixer.path).map_err(|e| CommandError::internal(e.to_string()))?;
    let time_ms = match mixer.last_changed_local {
        Some(ms) => ms,
        None => metadata
            .modified()
            .ok()
            .and_then(node_mtime_ms)
            .ok_or_else(|| {
                CommandError::internal(format!("Cannot read the modified time of {}", mixer.path))
            })?,
    };
    let key_json = cache_key_json(&mixer.path, metadata.len(), time_ms, &args.campaign, &keys);
    let cache_file =
        Path::new(&args.cache_dir).join(format!("{}.esf", sha256_hex(key_json.as_bytes())));
    Ok(Plan::Build(BuildPlan {
        mixer_name: mixer.name.clone(),
        mixer_path: mixer.path.clone(),
        startpos_path,
        mixer_key_count: mixer_keys.len() as u32,
        keys,
        cache_file,
        summary,
    }))
}

fn path_text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Deletes the `*.esf.tmp` / `*.esf.input` files a build that was killed mid-way left behind.
fn delete_stale_temps(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with(".esf.tmp") || name.ends_with(".esf.input") {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// `pruneCache`: keeps `keep` and the newest others, three files in all. Newest first by mtime, equal mtimes by name.
fn prune_cache(dir: &Path, keep: &Path) -> std::io::Result<()> {
    let keep_name = keep.file_name().map(|n| n.to_string_lossy().into_owned());
    let mut others: Vec<(SystemTime, String)> = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".esf") || Some(&name) == keep_name.as_ref() {
            continue;
        }
        others.push((entry.metadata()?.modified()?, name));
    }
    others.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    for (_, name) in others.into_iter().skip(KEEP_CACHE_FILES - 1) {
        match std::fs::remove_file(dir.join(&name)) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// The build itself (CPU pool). Writes `<hash>.esf.tmp`, renames it over the cache file and prunes; the temp is deleted
/// on any failure or cancel, and nothing else is left behind.
fn build(
    ctx: &CommandContext,
    args: &MixerStartposTrimArgs,
    plan: &BuildPlan,
    cancel: CancelCheck,
    observer: Option<&ProgressObserver>,
) -> BuildResult {
    let stop = || {
        if cancel() {
            Err(CommandError::cancelled())
        } else {
            Ok(())
        }
    };
    let io_error = |e: std::io::Error| CommandError::internal(e.to_string());
    stop()?;
    let dir = plan.cache_file.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir).map_err(io_error)?;
    delete_stale_temps(dir);
    let progress = MixerStartposProgress {
        request_id: ctx.request_id().map(str::to_string),
        phase: "building".into(),
        key_count: plan.keys.len() as u32,
        mixer_key_count: plan.mixer_key_count,
        log: plan.summary.clone(),
        message: format!(
            "Removing {} unused Mixer factions (first time takes ~15 s)",
            plan.keys.len()
        ),
    };
    match observer {
        Some(observer) => observer(&progress),
        None => ctx.emit(&progress),
    }
    let game = PackGame::from_id(&args.game)
        .ok_or_else(|| CommandError::invalid_args(format!("Unknown game {}", args.game)))?;
    let reader = PackReader::open(&plan.mixer_path, game, DEFAULT_MAX_INDEX_BYTES)
        .map_err(|e| CommandError::internal(e.0))?;
    let Some(entry) = reader
        .index()
        .entries
        .iter()
        .position(|e| normalised(&e.name) == plan.startpos_path)
    else {
        return Err(CommandError::internal(format!(
            "{} has no {}",
            plan.mixer_name, plan.startpos_path
        )));
    };
    let payload = reader
        .read_payload(entry, DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES)
        .map_err(|e| CommandError::internal(e.0))?;
    drop(reader);
    stop()?;

    let temp = PathBuf::from(format!("{}.tmp", path_text(&plan.cache_file)));
    let result = (|| {
        let options = StartposOptions {
            keep_region_owners: true,
            transfers: Vec::new(),
        };
        let (bytes, report) = remove_factions_from_startpos_with(
            &payload,
            &plan.keys,
            &options,
            &mut |_| {},
            cancel.clone(),
        )
        .map_err(esf_error)?;
        drop(payload);
        stop()?;
        std::fs::write(&temp, &bytes).map_err(|e| {
            CommandError::internal(format!("Failed to write {}: {e}", path_text(&temp)))
        })?;
        drop(bytes);
        stop()?;
        std::fs::rename(&temp, &plan.cache_file).map_err(io_error)?;
        Ok(Built {
            removed_count: report.report.removed_keys.len() as u32,
            kept_region_owners: report.kept_region_owners,
        })
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    let built = result?;
    if let Err(error) = prune_cache(dir, &plan.cache_file) {
        log::error!("mixer startpos: pruning the cache failed: {error}");
    }
    Ok(built)
}

fn built_result(plan: &BuildPlan, built: &Built, logs: Vec<String>) -> MixerStartposTrimResult {
    MixerStartposTrimResult {
        status: "built".into(),
        path: Some(path_text(&plan.cache_file)),
        mixer_key_count: Some(plan.mixer_key_count),
        key_count: Some(plan.keys.len() as u32),
        removed_count: Some(built.removed_count),
        kept_region_owners: Some(built.kept_region_owners.clone()),
        logs,
        ..Default::default()
    }
}

/// Runs the plan, then the cache hit, a join of an in-flight build or the build.
/// Receives the build's progress in place of the `mixer_startpos_progress` event (the launch shows it as a toast).
pub(crate) type ProgressObserver = Arc<dyn Fn(&MixerStartposProgress) + Send + Sync>;

#[cfg(any(test, feature = "test-harness"))]
async fn trim(
    ctx: CommandContext,
    args: MixerStartposTrimArgs,
) -> Result<MixerStartposTrimResult, CommandError> {
    trim_observed(ctx, args, None).await
}

/// [`trim`], with the progress going to `observer` when there is one.
pub(crate) async fn trim_observed(
    ctx: CommandContext,
    args: MixerStartposTrimArgs,
    observer: Option<ProgressObserver>,
) -> Result<MixerStartposTrimResult, CommandError> {
    let backend = ctx.backend().clone();
    let planned = {
        let (ctx, args) = (ctx.clone(), args.clone());
        backend.spawn_heavy(move || plan(&ctx, &args)).await??
    };
    let plan = match planned {
        Plan::Done(result) => return Ok(result),
        Plan::Build(plan) => Arc::new(plan),
    };
    ctx.check_cancelled()?;

    enum Role<'a> {
        Hit,
        Join(watch::Receiver<Option<BuildResult>>),
        Own(OwnerGuard<'a>),
    }
    let state = &backend.shared.mixer_startpos;
    let role = {
        let mut map = state.in_flight.lock().expect("mixer in-flight lock");
        if let Some(rx) = map.get(&plan.cache_file) {
            Role::Join(rx.clone())
        } else if plan.cache_file.is_file() {
            Role::Hit
        } else {
            let (tx, rx) = watch::channel(None);
            map.insert(plan.cache_file.clone(), rx);
            Role::Own(OwnerGuard {
                state,
                file: plan.cache_file.clone(),
                tx,
            })
        }
    };
    match role {
        Role::Hit => Ok(MixerStartposTrimResult {
            status: "cached".into(),
            path: Some(path_text(&plan.cache_file)),
            mixer_key_count: Some(plan.mixer_key_count),
            key_count: Some(plan.keys.len() as u32),
            logs: vec![plan.summary.clone()],
            ..Default::default()
        }),
        Role::Join(mut rx) => {
            let shared = tokio::select! {
                _ = ctx.cancelled() => return Err(CommandError::cancelled()),
                shared = rx.wait_for(|value| value.is_some()) => shared,
            };
            let built = match shared {
                Ok(value) => value.clone().expect("waited for a value")?,
                Err(_) => {
                    return Err(CommandError::internal(
                        "The Mixer startpos build ended without a result",
                    ))
                }
            };
            Ok(built_result(&plan, &built, vec![plan.summary.clone()]))
        }
        Role::Own(owner) => {
            // Awaited to the end even when cancelled, so the temp file is gone when the request ends.
            let result = {
                let (ctx, args, plan) = (ctx.clone(), args.clone(), plan.clone());
                backend
                    .spawn_heavy(move || {
                        build(&ctx, &args, &plan, cancel_check(&ctx), observer.as_ref())
                    })
                    .await
            };
            let result = result.and_then(|inner| inner);
            owner.finish(result.clone());
            let built = result?;
            let removed = format!(
                "Mixer startpos: removed {} factions, kept {} region owners",
                built.removed_count,
                built.kept_region_owners.len()
            );
            Ok(built_result(&plan, &built, vec![removed]))
        }
    }
}

#[cfg(any(test, feature = "test-harness"))]
/// The Mixer startpos trim: see the module text.
#[specta::specta]
pub async fn mixer_startpos_trim(
    ctx: CommandContext,
    args: MixerStartposTrimArgs,
) -> Result<MixerStartposTrimResult, CommandError> {
    trim(ctx, args).await
}

#[cfg(any(test, feature = "test-harness"))]
pub(crate) fn commands() -> Vec<Command> {
    collect_commands![mixer_startpos_trim]
}

#[cfg(test)]
pub(crate) fn plan_for_test(
    ctx: &CommandContext,
    args: &MixerStartposTrimArgs,
) -> Result<Option<BuildPlan>, CommandError> {
    Ok(match plan(ctx, args)? {
        Plan::Build(plan) => Some(plan),
        Plan::Done(_) => None,
    })
}

#[cfg(test)]
pub(crate) fn build_for_test(
    ctx: &CommandContext,
    args: &MixerStartposTrimArgs,
    plan: &BuildPlan,
    cancel: CancelCheck,
) -> Result<(), CommandError> {
    build(ctx, args, plan, cancel, None).map(|_| ())
}

#[cfg(test)]
impl crate::backend::Shared {
    /// No build is in flight.
    pub(crate) fn mixer_startpos_idle(&self) -> bool {
        self.mixer_startpos.in_flight.lock().unwrap().is_empty()
    }
}
