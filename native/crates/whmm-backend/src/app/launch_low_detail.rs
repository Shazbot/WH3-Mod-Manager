//! The "low-detail assets" launch option: a pack of small copies of the game's own textures and models
//! (`whmm_features::low_detail`), built in a separate cache for each supported game and loaded below every mod.
//! A child module of `launch.rs`. See docs/CACHES.md.
//!
//! The pack is never a mod: it is one `add_working_directory` and one `mod` line at the very end of the mod list, so
//! every other pack wins over it (WHMM writes the list from the highest priority down). Its name also sorts after the
//! usual mod names. The sub-options (`launch_low_detail_mods.rs`) add a pack of small copies of the mods' assets,
//! listed before every mod, and may list a copy of the game's pack without the files the data mods use.
//!
//! **Deleting.** The cache is deleted when it is outdated (the game's packs or the generator changed; noticed at app
//! start or at a launch) and, at app start, when no launch used it for [`UNUSED_AFTER`]. Only the files listed in
//! [`delete_cache`], directly in the cache folder, are ever removed; a folder that is a link is left alone, and nothing
//! is deleted while the game runs.
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use whmm_core::pack::PackGame;
use whmm_features::low_detail::{self, BuildError, Group, Progress, GENERATOR_VERSION, GROUPS};

#[path = "launch_low_detail_mods.rs"]
mod mods;

use super::{staging, Captured, Launch, LaunchPlatform, StartGameRequest};
use mods::{Listing, Step};
pub(super) use mods::{ListedMod, ModsInput};
use crate::app::state::AppState;
use crate::app::{games, AppApi};
use crate::launch_io::{self, ExtraModListLine};

pub(super) const CACHE_DIR: &str = "lowDetailAssets";
pub(super) const PACK_NAME: &str = "zzzz_whmm_low_detail.pack";
/// The game's pack without what the data mods use.
const FILTERED_PACK_NAME: &str = "zzzz_whmm_low_detail_filtered.pack";
/// The mods' assets: it must win over the mods, so it is listed, and sorts, before them.
const MODS_PACK_NAME: &str = "!!!!whmm_low_detail_mods.pack";
const PROTECTED_NAME: &str = "protected.json";
/// What each entry of the mods' pack was made from.
const MODS_RECORD_NAME: &str = "mods_record.json";
const MODS_PACK_TEMP: &str = "mods.tmp";
const META_NAME: &str = "cache.json";
const PACK_TEMP: &str = "pack.tmp";
const SPOOL_TEMP: &str = "spool.tmp";
/// How long the cache is kept with no launch using it.
const UNUSED_AFTER: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// The pack is about 700 MB and as much again is needed while it is written.
const FREE_SPACE_NEEDED: u64 = 2 << 30;
/// More would mostly add memory.
const MAX_BUILD_THREADS: usize = 16;
const BUILD_FAILED: &str = "Couldn't build the low-detail assets; launching without them";

/// Cache builds and cleanup never run at once.
static LOCK: Mutex<()> = Mutex::new(());

fn lock() -> MutexGuard<'static, ()> {
    LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// What the pack was built from: any difference rebuilds it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Key {
    generator: u32,
    groups: Vec<String>,
    data_folder: String,
    /// (file name, size, modification time in ms) of every source pack.
    packs: Vec<(String, u64, u64)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Meta {
    key: Key,
    pack_size: u64,
    last_used_ms: u64,
    #[serde(default)]
    mods: Option<mods::Part>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mods_inputs: Option<mods::ModsInputs>,
    #[serde(default)]
    filtered: Option<mods::Part>,
}

/// The source packs of the game in `data_folder` (the vanilla packs `manifest.txt` names) and the cache key they give.
pub(super) fn sources(game: PackGame, data_folder: &Path) -> Result<(Vec<(Group, PathBuf)>, Key), String> {
    let manifest = data_folder.join("manifest.txt");
    let text = fs::read(&manifest).map_err(|error| format!("Could not read {}: {error}", manifest.display()))?;
    let group_of = if game == PackGame::Troy { Group::troy_pack } else { Group::of_pack };
    let (mut sources, mut packs) = (Vec::new(), Vec::new());
    for line in String::from_utf8_lossy(&text).lines() {
        let Some(name) = line.split_whitespace().next() else { continue };
        // a manifest name is a plain file name
        let (Some(group), false) = (group_of(name), name.contains(['/', '\\'])) else { continue };
        let path = data_folder.join(name);
        // a pack the manifest names but this install lacks is no source
        let Ok(metadata) = fs::metadata(&path) else { continue };
        let modified = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |since| since.as_millis() as u64);
        packs.push((name.to_lowercase(), metadata.len(), modified));
        sources.push((group, path));
    }
    if sources.is_empty() {
        return Err(format!("No game packs to make low-detail copies of in {}", data_folder.display()));
    }
    let groups = if game == PackGame::Troy {
        // In the mixed packs, duplicate assets follow manifest priority (last listed wins).
        sources.reverse();
        vec![Group::TroyMixed.name().to_owned()]
    } else {
        GROUPS.iter().map(|group| group.name().to_owned()).collect()
    };
    let key = Key {
        generator: GENERATOR_VERSION,
        groups,
        data_folder: data_folder.to_string_lossy().into_owned(),
        packs,
    };
    Ok((sources, key))
}

fn now_ms() -> u64 {
    crate::app::log::now_ms().max(0) as u64
}

/// Whether `path` is a folder itself, not a link or junction to one.
fn is_real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir())
}

fn read_meta(dir: &Path) -> Option<Meta> {
    let path = dir.join(META_NAME);
    let metadata = fs::symlink_metadata(&path).ok()?;
    if !metadata.is_file() || metadata.len() > 1 << 20 {
        return None;
    }
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

fn write_meta(dir: &Path, meta: &Meta) -> io::Result<()> {
    let bytes = serde_json::to_vec(meta).map_err(io::Error::other)?;
    whmm_core::fs_safe::write_file_safely(&dir.join(META_NAME), &bytes)
}

fn pack_is_complete(dir: &Path, meta: &Meta) -> bool {
    fs::symlink_metadata(dir.join(PACK_NAME)).is_ok_and(|pack| pack.is_file() && pack.len() == meta.pack_size)
}

/// Removes the files this module writes from `dir`, then `dir` if that left it empty. Nothing else is touched: no
/// recursion, no link is followed (a link with one of these names is removed as a link), and a `dir` that is itself a
/// link is left alone.
fn delete_cache(dir: &Path) -> io::Result<()> {
    let ours = [PACK_NAME, FILTERED_PACK_NAME, MODS_PACK_NAME, MODS_RECORD_NAME, PROTECTED_NAME, META_NAME];
    delete_files(dir, |name| ours.contains(&name) || name.ends_with(".tmp"))
}

/// The leftovers of an interrupted build or write.
fn delete_temporaries(dir: &Path) -> io::Result<()> {
    delete_files(dir, |name| name.ends_with(".tmp"))
}

fn delete_files(dir: &Path, ours: impl Fn(&str) -> bool) -> io::Result<()> {
    if !is_real_dir(dir) {
        return Ok(());
    }
    let mut failed = None;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        // a folder is never removed, whatever its name
        if entry.file_type()?.is_dir() || !entry.file_name().to_str().is_some_and(&ours) {
            continue;
        }
        if let Err(error) = fs::remove_file(entry.path()) {
            failed = Some(error);
        }
    }
    // fails, rightly, while anything is left
    let _ = fs::remove_dir(dir);
    failed.map_or(Ok(()), Err)
}

/// Whether `meta` can no longer give this build. Without `current` (the game's packs could not be read) only the
/// generator tells.
fn is_outdated(meta: &Meta, current: Option<&Key>) -> bool {
    meta.key.generator != GENERATOR_VERSION || current.is_some_and(|current| *current != meta.key)
}

/// Deletes an outdated, broken or (with `expire`) long unused cache, and leftover temporary files.
fn clean(dir: &Path, current: Option<&Key>, now: u64, expire: bool) -> io::Result<()> {
    let _lock = lock();
    if !is_real_dir(dir) {
        return Ok(());
    }
    let stale = match read_meta(dir) {
        None => Some("incomplete"),
        Some(meta) if !pack_is_complete(dir, &meta) => Some("incomplete"),
        Some(meta) if is_outdated(&meta, current) => Some("outdated"),
        Some(meta) if expire && now.saturating_sub(meta.last_used_ms) > UNUSED_AFTER.as_millis() as u64 => {
            Some("unused")
        }
        Some(_) => None,
    };
    match stale {
        Some(reason) => {
            log::info!("Deleting the {reason} low-detail assets in {}", dir.display());
            delete_cache(dir)
        }
        None => delete_temporaries(dir),
    }
}

/// The cached pack of `key`, its last use recorded.
fn use_cached(dir: &Path, key: &Key, now: u64) -> Option<PathBuf> {
    let _lock = lock();
    if !is_real_dir(dir) {
        return None;
    }
    let mut meta = read_meta(dir).filter(|meta| !is_outdated(meta, Some(key)) && pack_is_complete(dir, meta))?;
    meta.last_used_ms = now;
    if let Err(error) = write_meta(dir, &meta) {
        log::warn!("Could not record the use of the low-detail assets: {error}");
    }
    Some(dir.join(PACK_NAME))
}

/// All but two of the processor's threads, so the PC stays usable; all of them on a small processor.
fn build_threads(available: usize) -> usize {
    available.saturating_sub(2).max(available.min(4)).min(MAX_BUILD_THREADS)
}

struct BuildRequest<'a> {
    game: PackGame,
    dir: &'a Path,
    sources: &'a [(Group, PathBuf)],
    key: Key,
    now: u64,
    free_space: &'a dyn Fn(&Path) -> io::Result<u64>,
}

/// Replaces whatever is in the cache folder with a new pack. On any error nothing of it is left.
fn build(
    request: BuildRequest<'_>,
    canceled: &(dyn Fn() -> bool + Sync),
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<PathBuf, BuildError> {
    let _lock = lock();
    let dir = request.dir;
    let failed = |error: io::Error| BuildError::Failed(format!("{}: {error}", dir.display()));
    delete_cache(dir).map_err(failed)?;
    fs::create_dir_all(dir).map_err(failed)?;
    if !is_real_dir(dir) {
        return Err(BuildError::Failed(format!("{} is a link, not a folder", dir.display())));
    }
    let result = (|| {
        let free = (request.free_space)(dir).map_err(failed)?;
        if free < FREE_SPACE_NEEDED {
            return Err(BuildError::Failed(format!(
                "Low-detail assets need about 2 GB of free space on the drive of {}; {} MB are free",
                dir.display(),
                free >> 20
            )));
        }
        let (pack, spool, target) = (dir.join(PACK_TEMP), dir.join(SPOOL_TEMP), dir.join(PACK_NAME));
        let threads = build_threads(std::thread::available_parallelism().map_or(1, usize::from));
        let stats = low_detail::build(request.game, request.sources, &pack, &spool, threads, canceled, progress)?;
        log::info!("Built the low-detail assets: {stats:?}");
        fs::rename(&pack, &target).map_err(failed)?;
        let meta = Meta {
            key: request.key,
            pack_size: stats.pack_bytes,
            last_used_ms: request.now,
            mods: None,
            mods_inputs: None,
            filtered: None,
        };
        write_meta(dir, &meta).map_err(failed)?;
        Ok(target)
    })();
    if result.is_err() {
        if let Err(error) = delete_cache(dir) {
            log::warn!("Could not remove the unfinished low-detail assets: {error}");
        }
    }
    result
}

fn cache_dir(user_data: &Path, game: PackGame) -> PathBuf {
    user_data.join(if game == PackGame::Troy { "lowDetailAssetsTroy" } else { CACHE_DIR })
}

/// `<userData>`, empty before the shell said where it is.
fn user_data_dir(state: &AppState) -> PathBuf {
    PathBuf::from(state.facts().map(|facts| facts.user_data_dir).unwrap_or_default())
}

/// The mod list lines the low-detail packs add.
#[derive(Default)]
pub(super) struct Lines {
    /// A working-directory line, when a pack is listed before the mods.
    pub directory: Option<String>,
    /// Names listed before every mod.
    pub first: Vec<String>,
    /// Lines after every other.
    pub last: Vec<ExtraModListLine>,
}

fn mod_list_lines(dir: &Path, platform: LaunchPlatform, listing: &Listing) -> Lines {
    let prefix = if platform == LaunchPlatform::Linux { "Z:" } else { "" };
    let path = format!("{prefix}{}", dir.display());
    let mut lines = Lines::default();
    if let Some(name) = listing.mods {
        lines.directory = Some(format!("add_working_directory \"{path}\";"));
        lines.first.push(name.to_owned());
    }
    if let Some(name) = listing.base {
        if lines.directory.is_none() {
            lines.last.push(ExtraModListLine::Directory { path_units: path.encode_utf16().collect() });
        }
        lines.last.push(ExtraModListLine::Mod { name_units: name.encode_utf16().collect() });
    }
    lines
}

/// What one pass over the cache found or did.
struct Pass {
    step: Step,
    /// Whether the game's pack was, or would have to be, built.
    base_missing: bool,
}

/// The game's pack (built if `may_build` and missing), then what the sub-options add to it.
fn pass(
    work: &mods::Work<'_>,
    may_build: bool,
    canceled: &(dyn Fn() -> bool + Sync),
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<Pass, BuildError> {
    let base_missing = use_cached(work.dir, work.key, now_ms()).is_none();
    if base_missing {
        if !may_build {
            return Ok(Pass { step: Step::NeedsBuild, base_missing });
        }
        let request = BuildRequest {
            game: work.game,
            dir: work.dir,
            sources: work.sources,
            key: work.key.clone(),
            now: now_ms(),
            free_space: work.free_space,
        };
        build(request, canceled, progress)?;
    }
    let step = mods::run(work, may_build, canceled, progress)?;
    Ok(Pass { step, base_missing })
}

/// The lines that add the low-detail packs to this launch (`mods` is `None` without the option), building what there is
/// none of for the game's packs and these mods. A failure warns and leaves out what failed; `Err` is a canceled launch.
pub(super) async fn prepare(
    launch: &mut Launch<'_>,
    captured: &Captured,
    request: &StartGameRequest,
    mods: Option<ModsInput>,
) -> Result<Lines, ()> {
    let user_data = user_data_dir(launch.state);
    let Some(game @ (PackGame::Wh3 | PackGame::Troy)) = PackGame::from_id(&captured.game) else {
        return Ok(Lines::default());
    };
    if user_data.as_os_str().is_empty() {
        return Ok(Lines::default());
    }
    let dir = cache_dir(&user_data, game);
    let data_folder = PathBuf::from(&captured.data_folder);
    let Some(input) = mods else {
        // an update of the game is noticed at a launch without the option too
        if let Err(error) = launch
            .backend
            .spawn_cpu(move || {
                let current = sources(game, &data_folder).ok().map(|(_, key)| key);
                clean(&dir, current.as_ref(), now_ms(), false)
            })
            .await
        {
            log::warn!("Could not check the low-detail assets: {}", error.message);
        }
        return Ok(Lines::default());
    };
    let owned = Arc::new((user_data, dir.clone(), data_folder, input));
    let checked = launch
        .backend
        .spawn_cpu({
            let owned = owned.clone();
            move || {
                let (user_data, dir, data_folder, input) = &*owned;
                let (packs, key) = sources(game, data_folder).map_err(BuildError::Failed)?;
                let work = mods::Work {
                    game,
                    dir,
                    user_data,
                    data_folder,
                    sources: &packs,
                    key: &key,
                    input,
                    free_space: &crate::mod_file_actions::free_bytes,
                };
                let done = pass(&work, false, &|| false, &|_| {})?;
                Ok::<_, BuildError>((done, packs, key))
            }
        })
        .await;
    let (base_missing, packs, key) = match checked {
        Ok(Ok((Pass { step: Step::Done(listing), .. }, ..))) => return Ok(finished(launch, &dir, listing)),
        Ok(Ok((Pass { base_missing, .. }, packs, key))) => (base_missing, packs, key),
        Ok(Err(BuildError::Failed(message))) => return Ok(failed(launch, &message)),
        Ok(Err(BuildError::Canceled)) => return Err(()),
        Err(error) => return Ok(failed(launch, &error.message)),
    };
    let message = if base_missing {
        "Building the low-detail assets (only the first time and after a game update)..."
    } else {
        "Updating the low-detail assets for your mods..."
    };
    launch.log(message);
    launch.toast("info", message);
    let card = staging::Card::open(launch, request);
    let (token, run_canceled, report) = (launch.token.clone(), card.canceled(), card.reporter());
    let canceled: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(move || token.is_cancelled() || run_canceled());
    let last = Mutex::new(None);
    let progress = move |progress: Progress| {
        let percent = progress.done.saturating_mul(100) / progress.total.max(1);
        let mut last = last.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if *last != Some(percent) {
            *last = Some(percent);
            report(percent);
        }
    };
    let check = canceled.clone();
    let built = launch
        .backend
        .spawn_cpu(move || {
            let (user_data, dir, data_folder, input) = &*owned;
            let work = mods::Work {
                game,
                dir,
                user_data,
                data_folder,
                sources: &packs,
                key: &key,
                input,
                free_space: &crate::mod_file_actions::free_bytes,
            };
            // the reference walk is held to the threads of a build too
            let threads = build_threads(std::thread::available_parallelism().map_or(1, usize::from));
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .map_err(|error| BuildError::Failed(error.to_string()))?;
            pool.install(|| pass(&work, true, &|| check(), &progress))
        })
        .await;
    let was_canceled = canceled() || matches!(built, Ok(Err(BuildError::Canceled)));
    card.close(launch, was_canceled);
    if was_canceled {
        return Err(());
    }
    match built {
        Ok(Ok(Pass { step: Step::Done(listing), .. })) => Ok(finished(launch, &dir, listing)),
        Ok(Ok(_)) => Ok(failed(launch, "Something is still to be built")),
        Ok(Err(BuildError::Failed(message))) => Ok(failed(launch, &message)),
        Ok(Err(BuildError::Canceled)) => Err(()),
        Err(error) => Ok(failed(launch, &error.message)),
    }
}

fn warn(launch: &Launch<'_>, message: &str) {
    log::error!("{message}");
    launch.log(message);
    launch.toast("warning", message);
}

fn finished(launch: &Launch<'_>, dir: &Path, listing: Listing) -> Lines {
    for message in &listing.warnings {
        warn(launch, message);
    }
    mod_list_lines(dir, launch.env.platform, &listing)
}

fn failed(launch: &Launch<'_>, message: &str) -> Lines {
    warn(launch, &format!("{BUILD_FAILED}: {message}"));
    Lines::default()
}

impl AppApi<'_> {
    /// At app start: deletes the low-detail assets that are outdated or that no launch used for 7 days, unless the game
    /// runs. Blocking.
    pub fn remove_unused_low_detail_assets(&self) {
        let state = self.state();
        let user_data = user_data_dir(state);
        if user_data.as_os_str().is_empty() {
            return;
        }
        let platform = if cfg!(windows) { "win32" } else { "linux" };
        for game in [PackGame::Wh3, PackGame::Troy] {
            let dir = cache_dir(&user_data, game);
            if !is_real_dir(&dir) {
                continue;
            }
            let Some(process) = games::process_name(game.id()) else { continue };
            match launch_io::find_game_processes(process, platform) {
                Ok(pids) if pids.is_empty() => {}
                _ => continue,
            }
            let data_folder = state.read(|inner| {
                inner
                    .fields
                    .get("gamesToGameFolderPaths")
                    .and_then(|all| all.get(game.id()))
                    .and_then(|paths| paths.get("dataFolder"))
                    .and_then(whmm_core::json::Json::as_str)
                    .filter(|folder| !folder.is_empty())
                    .map(PathBuf::from)
            });
            let current = data_folder.and_then(|folder| sources(game, &folder).ok()).map(|(_, key)| key);
            if let Err(error) = clean(&dir, current.as_ref(), now_ms(), true) {
                log::warn!("Could not delete the low-detail assets for {}: {error}", game.id());
            }
        }
    }
}

#[cfg(test)]
#[path = "launch_low_detail_tests.rs"]
mod tests;
