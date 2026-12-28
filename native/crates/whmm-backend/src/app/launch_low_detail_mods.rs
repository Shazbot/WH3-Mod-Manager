//! The two sub-options of "low-detail assets": a pack of small copies of the mods' assets, listed before every mod, and
//! a copy of the game-asset pack without the files the sharp mods (the data mods and the excluded ones) use. A child module of `launch_low_detail.rs`.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use whmm_core::sha256::sha256_hex;
use whmm_features::low_detail::{self, BuildError, Group, Progress, GENERATOR_VERSION};

use super::{
    build_threads, is_real_dir, lock, read_meta, write_meta, Key, Meta, BUILD_FAILED, FILTERED_PACK_NAME,
    FREE_SPACE_NEEDED, MODS_PACK_NAME, MODS_PACK_TEMP, PACK_NAME, PACK_TEMP, PROTECTED_NAME, SPOOL_TEMP,
};

#[path = "launch_low_detail_protect.rs"]
mod protect;

/// Bump when the rules of what stays sharp change.
const PROTECTION_VERSION: u32 = 1;
const MAX_PROTECTED_BYTES: u64 = 64 << 20;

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

#[derive(Serialize, Deserialize)]
struct Protected {
    key: String,
    paths: Vec<String>,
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
fn listed(input: &ModsInput) -> Vec<ListedMod> {
    let sharp_flows = input.sharp_sources.iter().any(|source| {
        input.replaced_pack_paths.contains(source)
            || (!input.flow_packs.is_empty() && whmm_flows::launch::pack_has_flows(source, whmm_core::pack::PackGame::Wh3))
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

/// The identity of every pack the protected files depend on.
fn protection_key(work: &Work<'_>, mods: &[ListedMod]) -> io::Result<String> {
    let mut text = format!("{GENERATOR_VERSION}|{PROTECTION_VERSION}|{}\n", env!("CARGO_PKG_VERSION"));
    let manifest = fs::read(work.data_folder.join("manifest.txt"))?;
    for line in String::from_utf8_lossy(&manifest).lines() {
        let Some(name) = line.split_whitespace().next() else { continue };
        if let Ok(identity) = identity(&work.data_folder.join(name), false) {
            text.push_str(&identity);
            text.push('\n');
        }
    }
    for m in mods {
        text.push_str(&format!("{}|{}\n", identity(&m.path, m.generated)?, m.sharp));
    }
    Ok(sha256_hex(text.as_bytes()))
}

fn read_protected(dir: &Path, key: &str) -> Option<Vec<String>> {
    let path = dir.join(PROTECTED_NAME);
    let metadata = fs::symlink_metadata(&path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_PROTECTED_BYTES {
        return None;
    }
    let protected: Protected = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    (protected.key == key).then_some(protected.paths)
}

/// The files that stay sharp. `None`: finding them needs a scan, which `may_build` does not allow.
fn protected(
    work: &Work<'_>,
    mods: &[ListedMod],
    may_build: bool,
    canceled: &(dyn Fn() -> bool + Sync),
) -> Result<Option<HashSet<String>>, BuildError> {
    let sharp: Vec<&Path> = mods.iter().filter(|m| m.sharp).map(|m| m.path.as_path()).collect();
    if sharp.is_empty() {
        return Ok(Some(HashSet::new()));
    }
    let failed = |error: io::Error| BuildError::Failed(error.to_string());
    let key = protection_key(work, mods).map_err(failed)?;
    if let Some(paths) = read_protected(work.dir, &key) {
        return Ok(Some(paths.into_iter().collect()));
    }
    let paths = if protect::needs_scan(&sharp)? {
        if !may_build {
            return Ok(None);
        }
        let list: Vec<(PathBuf, bool)> = mods.iter().map(|m| (m.path.clone(), m.sharp)).collect();
        protect::protected_paths(work.user_data, work.data_folder, &list, canceled)?
    } else {
        Vec::new()
    };
    let _lock = lock();
    let stored = Protected { key, paths };
    let written = serde_json::to_vec(&stored)
        .map_err(io::Error::other)
        .and_then(|bytes| whmm_core::fs_safe::write_file_safely(&work.dir.join(PROTECTED_NAME), &bytes));
    if let Err(error) = written {
        log::warn!("Could not keep the list of the files that stay sharp: {error}");
    }
    Ok(Some(stored.paths.into_iter().collect()))
}

/// Whether the recorded `part` is still the pack of `key`.
fn is_current(dir: &Path, name: &str, part: Option<&Part>, key: &str) -> bool {
    part.is_some_and(|part| {
        part.key == key
            && (part.size == 0
                || fs::symlink_metadata(dir.join(name)).is_ok_and(|pack| pack.is_file() && pack.len() == part.size))
    })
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

/// Replaces the pack `name` by what `write` makes at `temp`, recording it in `cache.json` with `record`.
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
    let (removed, others) = low_detail::entries_in(&base, protected)?;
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
            low_detail::copy_without(&base, temp, protected, canceled)
        })?;
    }
    Ok(Some(Some(FILTERED_PACK_NAME)))
}

/// The mods' pack to list, if any mod has something to shrink. `Ok(None)`: nothing to build is allowed.
fn mods_pack(
    work: &Work<'_>,
    mods: &[ListedMod],
    protected: &HashSet<String>,
    may_build: bool,
    canceled: &(dyn Fn() -> bool + Sync),
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<Option<Option<&'static str>>, BuildError> {
    let packs: Vec<(PathBuf, bool)> = mods.iter().map(|m| (m.path.clone(), !m.sharp)).collect();
    if !work.input.shrink_mods || !packs.iter().any(|(_, shrink)| *shrink) {
        return Ok(Some(None));
    }
    let plan = low_detail::plan_mods(work.sources, &packs, protected)?;
    if plan.is_empty() {
        return Ok(Some(None));
    }
    let generated: HashMap<&Path, bool> = mods.iter().map(|m| (m.path.as_path(), m.generated)).collect();
    let mut identities = HashMap::<&Path, String>::new();
    let mut text = format!("{GENERATOR_VERSION}\n");
    for (name, group, pack) in plan.entries() {
        if !identities.contains_key(pack) {
            let generated = generated.get(pack).copied().unwrap_or(true);
            let identity = identity(pack, generated).map_err(|e| BuildError::Failed(e.to_string()))?;
            identities.insert(pack, identity);
        }
        text.push_str(&format!("{name}|{}|{}\n", group.name(), identities[pack]));
    }
    let key = sha256_hex(text.as_bytes());
    let part = read_meta(work.dir).and_then(|meta| meta.mods);
    let size = match part.as_ref().filter(|part| is_current(work.dir, MODS_PACK_NAME, Some(part), &key)) {
        Some(part) => part.size,
        None => {
            if !may_build {
                return Ok(None);
            }
            // the copies and, while they are written, the pack are never larger than what they are made from
            room(work, plan.source_bytes.saturating_mul(2).min(FREE_SPACE_NEEDED))?;
            let spool = work.dir.join(SPOOL_TEMP);
            let threads = build_threads(std::thread::available_parallelism().map_or(1, usize::from));
            replace(work, MODS_PACK_NAME, MODS_PACK_TEMP, key, |meta| &mut meta.mods, |temp| {
                let stats = low_detail::build_mods(&plan, temp, &spool, threads, canceled, progress)?;
                log::info!("Built the low-detail assets of the mods: {stats:?}");
                Ok(stats.pack_bytes)
            })?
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
    let mods = listed(work.input);
    let protected = match protected(work, &mods, may_build, canceled) {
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
    match mods_pack(work, &mods, &protected, may_build, canceled, progress) {
        Ok(Some(pack)) => listing.mods = pack,
        Ok(None) => return Ok(Step::NeedsBuild),
        Err(BuildError::Failed(message)) => listing
            .warnings
            .push(format!("Couldn't build the low-detail assets of the mods; launching without them: {message}")),
        Err(BuildError::Canceled) => return Err(BuildError::Canceled),
    }
    Ok(Step::Done(listing))
}

#[cfg(test)]
#[path = "launch_low_detail_mods_tests.rs"]
mod tests;
