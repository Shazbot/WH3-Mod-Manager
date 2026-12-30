//! The two sub-options of "low-detail assets": a pack of small copies of the mods' assets, listed before every mod, and
//! a copy of the game-asset pack without the files the sharp mods (the data mods and the excluded ones) use. A child module of `launch_low_detail.rs`.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use whmm_core::pack::PackGame;
use whmm_core::sha256::sha256_hex;
use whmm_features::low_detail::{self, BuildError, Group, ModPlan, Progress, Record, Stats, GENERATOR_VERSION};

use super::{
    build_threads, is_real_dir, lock, read_meta, write_meta, Key, Meta, BUILD_FAILED, FILTERED_PACK_NAME,
    FREE_SPACE_NEEDED, MODS_PACK_NAME, MODS_PACK_TEMP, MODS_RECORD_NAME, PACK_NAME, PACK_TEMP, PROTECTED_NAME,
    SPOOL_TEMP,
};

#[path = "launch_low_detail_protect.rs"]
mod protect;

/// Bump when the rules of what stays sharp change.
const PROTECTION_VERSION: u32 = 2;
/// The format of [`MODS_RECORD_NAME`].
const RECORD_VERSION: u32 = 1;
/// For [`PROTECTED_NAME`] and [`MODS_RECORD_NAME`].
const MAX_RECORD_BYTES: u64 = 64 << 20;

/// A pack of the mod list.
#[derive(Debug, Clone)]
pub(in super::super) struct ListedMod {
    /// The file the game loads.
    pub path: PathBuf,
    /// Left as it is, with all that its units use: a data mod (unless those are shrunk too) or an excluded one.
    pub sharp: bool,
    /// Written anew by launches, so that its contents and not its date identify it.
    pub generated: bool,
}

/// What the launch knows of the mods.
#[derive(Debug, Clone, Default)]
pub(in super::super) struct ModsInput {
    /// The mods of the list as the game loads them, highest priority first, the flow packs aside.
    pub listed: Vec<ListedMod>,
    pub flow_packs: Vec<String>,
    pub replaced_pack_paths: Vec<String>,
    /// The packs of the sharp mods as the request names them: what flows may have been made from.
    pub sharp_sources: Vec<String>,
    pub shrink_mods: bool,
}

/// What a built pack was made from, and its size; 0: nothing to shrink, so no pack.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Part {
    key: String,
    size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) enum ModsInputs {
    Pack(String),
    Empty(String),
}

#[derive(Serialize, Deserialize)]
struct Protected {
    /// The key over the identities of the packs.
    identities: String,
    /// The key over what the scan reads from the packs; empty when nothing had to be scanned.
    key: String,
    paths: Vec<String>,
    /// What the scan reads from a pack, by the pack's identity.
    fingerprints: HashMap<String, String>,
}

/// The record of the mods' pack, and which pack it is of.
#[derive(Serialize, Deserialize)]
struct ModsRecord {
    version: u32,
    generator: u32,
    key: String,
    size: u64,
    record: Record,
}

/// The packs to list, and what to tell the user.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Listing {
    /// The mods' pack, before every mod.
    pub mods: Option<&'static str>,
    /// The game-asset pack or its copy, after every other line.
    pub base: Option<&'static str>,
    pub warnings: Vec<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Step {
    Done(Listing),
    /// Something has to be scanned or built first.
    NeedsBuild,
}

pub(super) struct Work<'a> {
    pub game: PackGame,
    pub dir: &'a Path,
    pub user_data: &'a Path,
    pub data_folder: &'a Path,
    pub sources: &'a [(Group, PathBuf)],
    pub key: &'a Key,
    pub input: &'a ModsInput,
    pub free_space: &'a (dyn Fn(&Path) -> io::Result<u64> + Sync),
}

/// The packs of the list that exist, each once, with the flow packs, which are sharp when a sharp mod's flow made
/// or replaced any of them.
fn listed(game: PackGame, input: &ModsInput) -> Vec<ListedMod> {
    let sharp_flows = input.sharp_sources.iter().any(|source| {
        input.replaced_pack_paths.contains(source)
            || (!input.flow_packs.is_empty() && whmm_flows::launch::pack_has_flows(source, game))
    });
    let flows = input.flow_packs.iter().map(|path| ListedMod {
        path: PathBuf::from(path),
        sharp: sharp_flows,
        generated: true,
    });
    let mut seen = HashSet::new();
    input
        .listed
        .iter()
        .cloned()
        .chain(flows)
        .filter(|m| m.path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("pack")))
        .filter(|m| m.path.is_file())
        .filter(|m| {
            let path = m.path.to_string_lossy();
            seen.insert(if cfg!(windows) { path.to_lowercase() } else { path.into_owned() })
        })
        .collect()
}

/// What tells whether a pack is the one of last time.
fn identity(path: &Path, generated: bool) -> io::Result<String> {
    let metadata = fs::metadata(path)?;
    let size = metadata.len();
    let changed = if generated {
        let mut file = File::open(path)?;
        let mut block = vec![0; 4 << 20];
        let mut hashes = String::new();
        loop {
            let mut length = 0;
            while length < block.len() {
                match file.read(&mut block[length..])? {
                    0 => break,
                    read => length += read,
                }
            }
            if length == 0 {
                break;
            }
            hashes.push_str(&sha256_hex(&block[..length]));
        }
        sha256_hex(hashes.as_bytes())
    } else {
        let modified = metadata.modified()?.duration_since(std::time::UNIX_EPOCH).map_err(io::Error::other)?;
        modified.as_millis().to_string()
    };
    Ok(format!("{}|{size}|{changed}", path.to_string_lossy()))
}

fn mod_identities(mods: &[ListedMod], canceled: &(dyn Fn() -> bool + Sync)) -> Result<Vec<String>, BuildError> {
    mods.iter()
        .map(|m| {
            if canceled() {
                return Err(BuildError::Canceled);
            }
            identity(&m.path, m.generated).map_err(|e| BuildError::Failed(e.to_string()))
        })
        .collect()
}

/// What the protected files depend on besides the listed mods.
fn protection_base(work: &Work<'_>) -> io::Result<String> {
    let mut text = format!("{GENERATOR_VERSION}|{PROTECTION_VERSION}|{}\n", env!("CARGO_PKG_VERSION"));
    let manifest = fs::read(work.data_folder.join("manifest.txt"))?;
    for line in String::from_utf8_lossy(&manifest).lines() {
        let Some(name) = line.split_whitespace().next() else { continue };
        if let Ok(identity) = identity(&work.data_folder.join(name), false) {
            text.push_str(&identity);
            text.push('\n');
        }
    }
    Ok(text)
}

/// `base` and, in the order of the list, what stands for each mod and whether it is sharp.
fn protection_key<'a>(base: &str, mods: &[ListedMod], stands: impl Iterator<Item = &'a str>) -> String {
    let mut text = base.to_owned();
    for (m, stands) in mods.iter().zip(stands) {
        text.push_str(&format!("{stands}|{}\n", m.sharp));
    }
    sha256_hex(text.as_bytes())
}

/// A cache file of ours: a regular file of a plausible size.
fn read_cache_file<T: serde::de::DeserializeOwned>(dir: &Path, name: &str) -> Option<T> {
    let path = dir.join(name);
    let metadata = fs::symlink_metadata(&path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_RECORD_BYTES {
        return None;
    }
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

fn write_cache_file(dir: &Path, name: &str, value: &impl Serialize) -> io::Result<()> {
    let bytes = serde_json::to_vec(value).map_err(io::Error::other)?;
    whmm_core::fs_safe::write_file_safely(&dir.join(name), &bytes)
}

/// The files that stay sharp. `None`: finding them needs a scan, which `may_build` does not allow.
///
/// Unchanged packs are told by their identities alone. A changed one is read for what the scan would get from it; only
/// when that differs is everything scanned again.
fn protected(
    work: &Work<'_>,
    mods: &[ListedMod],
    ids: &[String],
    may_build: bool,
    canceled: &(dyn Fn() -> bool + Sync),
) -> Result<Option<HashSet<String>>, BuildError> {
    let sharp: Vec<&Path> = mods.iter().filter(|m| m.sharp).map(|m| m.path.as_path()).collect();
    let failed = |error: io::Error| BuildError::Failed(error.to_string());
    let base = protection_base(work).map_err(failed)?;
    let identities = protection_key(&base, mods, ids.iter().map(String::as_str));
    let stored: Option<Protected> = read_cache_file(work.dir, PROTECTED_NAME);
    let (old_key, old_paths, mut fingerprints) = match stored {
        Some(stored) if stored.identities == identities => return Ok(Some(stored.paths.into_iter().collect())),
        Some(stored) => (stored.key, stored.paths, stored.fingerprints),
        None => Default::default(),
    };
    fingerprints.retain(|identity, _| ids.contains(identity));
    let (key, paths) = if !protect::needs_scan(work.game, &sharp)? {
        (String::new(), Vec::new())
    } else {
        if !may_build {
            return Ok(None);
        }
        let missing: Vec<(&str, &Path)> = ids
            .iter()
            .zip(mods)
            .filter(|(identity, _)| !fingerprints.contains_key(*identity))
            .map(|(identity, m)| (identity.as_str(), m.path.as_path()))
            .collect();
        let packs: Vec<&Path> = missing.iter().map(|(_, path)| *path).collect();
        let made = protect::fingerprints(work.game, work.user_data, &packs, canceled)?;
        for ((identity, _), fingerprint) in missing.iter().zip(made) {
            // without one the identity stands for the pack, and it is tried again next time
            if let Some(fingerprint) = fingerprint {
                fingerprints.insert((*identity).to_owned(), fingerprint);
            }
        }
        let key = protection_key(&base, mods, ids.iter().map(|id| fingerprints.get(id).unwrap_or(id).as_str()));
        let paths = if key == old_key {
            old_paths
        } else {
            let list: Vec<(PathBuf, bool)> = mods.iter().map(|m| (m.path.clone(), m.sharp)).collect();
            protect::protected_paths(work.game, work.user_data, work.data_folder, &list, canceled)?
        };
        (key, paths)
    };
    let _lock = lock();
    let stored = Protected { identities, key, paths, fingerprints };
    if let Err(error) = write_cache_file(work.dir, PROTECTED_NAME, &stored) {
        log::warn!("Could not keep the list of the files that stay sharp: {error}");
    }
    Ok(Some(stored.paths.into_iter().collect()))
}

/// Whether the recorded `part` is still the pack of `key`.
fn is_current(dir: &Path, name: &str, part: Option<&Part>, key: &str) -> bool {
    part.is_some_and(|part| part.key == key && part_is_complete(dir, name, part))
}

fn part_is_complete(dir: &Path, name: &str, part: &Part) -> bool {
    part.size == 0 || fs::symlink_metadata(dir.join(name)).is_ok_and(|pack| pack.is_file() && pack.len() == part.size)
}

fn room(work: &Work<'_>, needed: u64) -> Result<(), BuildError> {
    let failed = |error: io::Error| BuildError::Failed(format!("{}: {error}", work.dir.display()));
    let free = (work.free_space)(work.dir).map_err(failed)?;
    if free < needed {
        return Err(BuildError::Failed(format!(
            "Low-detail assets need about {} MB of free space on the drive of {}; {} MB are free",
            needed >> 20,
            work.dir.display(),
            free >> 20
        )));
    }
    Ok(())
}

/// Replaces the pack `name`, deleting it first, by what `write` makes at `temp`, recording it in `cache.json` with `record`.
fn replace(
    work: &Work<'_>,
    name: &str,
    temp: &str,
    key: String,
    record: fn(&mut Meta) -> &mut Option<Part>,
    write: impl FnOnce(&Path) -> Result<u64, BuildError>,
) -> Result<u64, BuildError> {
    let _lock = lock();
    let dir = work.dir;
    let failed = |error: io::Error| BuildError::Failed(format!("{}: {error}", dir.display()));
    if !is_real_dir(dir) {
        return Err(BuildError::Failed(format!("{} is a link, not a folder", dir.display())));
    }
    let Some(mut meta) = read_meta(dir) else {
        return Err(BuildError::Failed("The low-detail assets changed while they were used".to_owned()));
    };
    // nothing is recorded while the file may be half there
    *record(&mut meta) = None;
    write_meta(dir, &meta).map_err(failed)?;
    let (temp, target) = (dir.join(temp), dir.join(name));
    match fs::remove_file(&target) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(failed(error)),
        _ => {}
    }
    let result = write(&temp).and_then(|size| {
        if size > 0 {
            fs::rename(&temp, &target).map_err(failed)?;
        }
        *record(&mut meta) = Some(Part { key, size });
        write_meta(dir, &meta).map_err(failed)?;
        Ok(size)
    });
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

/// The game-asset pack to list: the built one, or its copy without the `protected` files. `Ok(None)`: nothing to build
/// is allowed.
fn base_pack(
    work: &Work<'_>,
    protected: &HashSet<String>,
    may_build: bool,
    canceled: &(dyn Fn() -> bool + Sync),
) -> Result<Option<Option<&'static str>>, BuildError> {
    if protected.is_empty() {
        return Ok(Some(Some(PACK_NAME)));
    }
    let base = work.dir.join(PACK_NAME);
    let (removed, others) = low_detail::entries_in(work.game, &base, protected)?;
    if removed.is_empty() {
        return Ok(Some(Some(PACK_NAME)));
    }
    if others == 0 {
        return Ok(Some(None));
    }
    let key = serde_json::to_string(&(work.key, &removed)).map_err(|e| BuildError::Failed(e.to_string()))?;
    let key = sha256_hex(key.as_bytes());
    let part = read_meta(work.dir).and_then(|meta| meta.filtered);
    if !is_current(work.dir, FILTERED_PACK_NAME, part.as_ref(), &key) {
        if !may_build {
            return Ok(None);
        }
        room(work, fs::metadata(&base).map_or(FREE_SPACE_NEEDED, |m| m.len()))?;
        replace(work, FILTERED_PACK_NAME, PACK_TEMP, key, |meta| &mut meta.filtered, |temp| {
            low_detail::copy_without(work.game, &base, temp, protected, canceled)
        })?;
    }
    Ok(Some(Some(FILTERED_PACK_NAME)))
}

/// Builds the mods' pack anew, taking what is unchanged from the one there is, which stays, with its records, until
/// the new one is complete; its size.
fn rebuild_mods(
    work: &Work<'_>,
    plan: &ModPlan,
    identities: &HashMap<&Path, String>,
    key: String,
    inputs_key: String,
    canceled: &(dyn Fn() -> bool + Sync),
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<Stats, BuildError> {
    let _lock = lock();
    let dir = work.dir;
    let failed = |error: io::Error| BuildError::Failed(format!("{}: {error}", dir.display()));
    if !is_real_dir(dir) {
        return Err(BuildError::Failed(format!("{} is a link, not a folder", dir.display())));
    }
    let Some(mut meta) = read_meta(dir).filter(|meta| &meta.key == work.key) else {
        return Err(BuildError::Failed("The low-detail assets changed while they were used".to_owned()));
    };
    let (temp, target, spool) = (dir.join(MODS_PACK_TEMP), dir.join(MODS_PACK_NAME), dir.join(SPOOL_TEMP));
    let record = meta.mods.as_ref().and_then(|part| {
        read_cache_file::<ModsRecord>(dir, MODS_RECORD_NAME).filter(|record| {
            (record.version, record.generator, &record.key, record.size)
                == (RECORD_VERSION, GENERATOR_VERSION, &part.key, part.size)
        })
    });
    let previous = record.as_ref().and_then(|record| {
        let complete = |pack: fs::Metadata| pack.is_file() && pack.len() == record.size;
        match record.size {
            0 => Some((&record.record, None)),
            _ => fs::symlink_metadata(&target)
                .is_ok_and(complete)
                .then_some((&record.record, Some(target.as_path()))),
        }
    });
    let threads = build_threads(std::thread::available_parallelism().map_or(1, usize::from));
    let built =
        low_detail::build_mods(plan, identities, previous, &temp, &spool, threads, canceled, progress);
    let result = built.and_then(|(stats, record)| {
        if canceled() {
            return Err(BuildError::Canceled);
        }
        let size = stats.pack_bytes;
        let old = meta.mods.take();
        // nothing is recorded while the pack is swapped
        write_meta(dir, &meta).map_err(failed)?;
        let swapped = if size > 0 {
            fs::rename(&temp, &target)
        } else {
            fs::remove_file(&target).or_else(|error| match error.kind() {
                io::ErrorKind::NotFound => Ok(()),
                _ => Err(error),
            })
        };
        if let Err(error) = swapped {
            meta.mods = old;
            write_meta(dir, &meta).map_err(failed)?;
            return Err(failed(error));
        }
        let record = ModsRecord { version: RECORD_VERSION, generator: GENERATOR_VERSION, key, size, record };
        if let Err(error) = write_cache_file(dir, MODS_RECORD_NAME, &record) {
            log::warn!("Could not keep the record of the mods' low-detail assets: {error}");
        }
        meta.mods = Some(Part { key: record.key, size });
        meta.mods_inputs = Some(ModsInputs::Pack(inputs_key));
        write_meta(dir, &meta).map_err(failed)?;
        Ok(stats)
    });
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

fn mods_inputs_key(
    game_key: &Key,
    mods: &[ListedMod],
    ids: &[String],
    protected: &HashSet<String>,
) -> Result<String, BuildError> {
    let ordered: Vec<_> = mods.iter().zip(ids).map(|(m, id)| (id, m.sharp)).collect();
    let mut protected: Vec<_> = protected.iter().collect();
    protected.sort_unstable();
    let bytes = serde_json::to_vec(&(game_key, ordered, protected)).map_err(|e| BuildError::Failed(e.to_string()))?;
    Ok(sha256_hex(&bytes))
}

/// Keep the fast key with the part it describes, even when the slow key did not change.
fn refresh_mods_inputs(work: &Work<'_>, inputs: ModsInputs, part_key: Option<&str>) {
    let _lock = lock();
    if !is_real_dir(work.dir) {
        return;
    }
    let Some(mut meta) = read_meta(work.dir).filter(|meta| &meta.key == work.key) else { return };
    if part_key.is_some_and(|key| !is_current(work.dir, MODS_PACK_NAME, meta.mods.as_ref(), key)) {
        return;
    }
    meta.mods_inputs = Some(inputs);
    if let Err(error) = write_meta(work.dir, &meta) {
        log::warn!("Could not keep the inputs of the mods' low-detail assets: {error}");
    }
}

/// The mods' pack to list, if any mod has something to shrink. `Ok(None)`: nothing to build is allowed.
fn mods_pack(
    work: &Work<'_>,
    mods: &[ListedMod],
    ids: Vec<String>,
    protected: &HashSet<String>,
    may_build: bool,
    canceled: &(dyn Fn() -> bool + Sync),
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<Option<Option<&'static str>>, BuildError> {
    if canceled() {
        return Err(BuildError::Canceled);
    }
    let inputs_key = mods_inputs_key(work.key, mods, &ids, protected)?;
    let meta = read_meta(work.dir).filter(|meta| &meta.key == work.key);
    if let Some(meta) = meta {
        match meta.mods_inputs {
            Some(ModsInputs::Empty(key)) if key == inputs_key => return Ok(Some(None)),
            Some(ModsInputs::Pack(key)) if key == inputs_key => {
                if let Some(part) = meta.mods.filter(|part| part_is_complete(work.dir, MODS_PACK_NAME, part)) {
                    return Ok(Some((part.size > 0).then_some(MODS_PACK_NAME)));
                }
            }
            _ => {}
        }
    }
    let packs: Vec<(PathBuf, bool)> = mods.iter().map(|m| (m.path.clone(), !m.sharp)).collect();
    let plan = low_detail::plan_mods(work.game, work.sources, &packs, protected)?;
    if canceled() {
        return Err(BuildError::Canceled);
    }
    if plan.is_empty() {
        refresh_mods_inputs(work, ModsInputs::Empty(inputs_key), None);
        return Ok(Some(None));
    }
    let identities: HashMap<&Path, String> = mods.iter().map(|m| m.path.as_path()).zip(ids).collect();
    let mut text = format!("{GENERATOR_VERSION}\n");
    for (name, group, pack) in plan.entries() {
        text.push_str(&format!("{name}|{}|{}\n", group.name(), identities[pack]));
    }
    let key = sha256_hex(text.as_bytes());
    let part = read_meta(work.dir).filter(|meta| &meta.key == work.key).and_then(|meta| meta.mods);
    let size = match part.filter(|part| is_current(work.dir, MODS_PACK_NAME, Some(part), &key)) {
        Some(part) => {
            refresh_mods_inputs(work, ModsInputs::Pack(inputs_key), Some(&key));
            part.size
        }
        None => {
            if !may_build {
                return Ok(None);
            }
            // the copies and, while they are written, the pack are never larger than what they are made from
            room(work, plan.source_bytes.saturating_mul(2).min(FREE_SPACE_NEEDED))?;
            let stats = rebuild_mods(work, &plan, &identities, key, inputs_key, canceled, progress)?;
            log::info!("Built the low-detail assets of the mods: {stats:?}");
            stats.pack_bytes
        }
    };
    Ok(Some((size > 0).then_some(MODS_PACK_NAME)))
}

/// Which packs this launch lists, the game-asset pack being there already. Without `may_build` nothing that takes long
/// is done; `Err` is a canceled launch.
pub(super) fn run(
    work: &Work<'_>,
    may_build: bool,
    canceled: &(dyn Fn() -> bool + Sync),
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<Step, BuildError> {
    let mut listing = Listing::default();
    let mods = listed(work.game, work.input);
    let has_sharp = mods.iter().any(|m| m.sharp);
    let shrink = work.input.shrink_mods && mods.iter().any(|m| !m.sharp);
    if !has_sharp && !shrink {
        listing.base = Some(PACK_NAME);
        return Ok(Step::Done(listing));
    }
    let ids = match mod_identities(&mods, canceled) {
        Ok(ids) => ids,
        Err(BuildError::Failed(message)) => {
            if has_sharp {
                listing.warnings.push(format!("{BUILD_FAILED}: {message}"));
            } else {
                listing.base = Some(PACK_NAME);
                listing.warnings.push(mods_failed(&message));
            }
            return Ok(Step::Done(listing));
        }
        Err(BuildError::Canceled) => return Err(BuildError::Canceled),
    };
    let protected = if has_sharp {
        protected(work, &mods, &ids, may_build, canceled)
    } else {
        Ok(Some(HashSet::new()))
    };
    let protected = match protected {
        Ok(Some(protected)) => protected,
        Ok(None) => return Ok(Step::NeedsBuild),
        Err(BuildError::Failed(message)) => {
            // what must stay sharp is unknown, so nothing is shrunk
            listing.warnings.push(format!("{BUILD_FAILED}: {message}"));
            return Ok(Step::Done(listing));
        }
        Err(BuildError::Canceled) => return Err(BuildError::Canceled),
    };
    match base_pack(work, &protected, may_build, canceled) {
        Ok(Some(base)) => listing.base = base,
        Ok(None) => return Ok(Step::NeedsBuild),
        // the whole pack would shrink what was to stay sharp
        Err(BuildError::Failed(message)) => listing
            .warnings
            .push(format!("Couldn't leave out what the mods kept at full detail use; launching without the game's low-detail assets: {message}")),
        Err(BuildError::Canceled) => return Err(BuildError::Canceled),
    }
    if !shrink {
        return Ok(Step::Done(listing));
    }
    match mods_pack(work, &mods, ids, &protected, may_build, canceled, progress) {
        Ok(Some(pack)) => listing.mods = pack,
        Ok(None) => return Ok(Step::NeedsBuild),
        Err(BuildError::Failed(message)) => listing.warnings.push(mods_failed(&message)),
        Err(BuildError::Canceled) => return Err(BuildError::Canceled),
    }
    Ok(Step::Done(listing))
}

fn mods_failed(message: &str) -> String {
    format!("Couldn't build the low-detail assets of the mods; launching without them: {message}")
}

#[cfg(test)]
#[path = "launch_low_detail_mods_tests.rs"]
mod tests;
