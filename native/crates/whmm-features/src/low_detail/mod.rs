//! Low-detail copies of the game's own textures and models, built on the player's PC into one mod pack that the launch
//! loads below every mod (the "low-detail assets" option). Port of the `mock_assets` build scripts.

mod mods;
mod model;
mod texture;

#[cfg(test)]
mod tests;

pub use mods::{build_mods, copy_without, entries_in, plan_mods, ModPlan};

use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use rayon::prelude::*;
use whmm_core::pack::{PackGame, PackReader, DEFAULT_MAX_INDEX_BYTES, DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES};
use whmm_core::pack_write::{compare_packed_file_names, write_raw_pack, PackWriteEntry, PackWriteMetadata, WriteData};

/// Changes whenever the same game files would give another pack: a part of the cache key.
pub const GENERATOR_VERSION: u32 = 1;
/// Offsets in a pack are not limited to 32 bits, but no build comes near this.
const MAX_OUTPUT: u64 = 4 << 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    Terrain,
    Models,
    Battle,
    Sky,
    Units,
    CampaignModels,
}

pub const GROUPS: [Group; 6] =
    [Group::Terrain, Group::Models, Group::Battle, Group::Sky, Group::Units, Group::CampaignModels];

impl Group {
    pub fn name(self) -> &'static str {
        match self {
            Group::Terrain => "terrain",
            Group::Models => "models",
            Group::Battle => "battle",
            Group::Sky => "sky",
            Group::Units => "units",
            Group::CampaignModels => "campaign_models",
        }
    }

    /// The group a game pack is a source of, by its file name. No pack is a source of two groups.
    pub fn of_pack(name: &str) -> Option<Group> {
        let name = name.to_ascii_lowercase();
        let stem = name.strip_suffix(".pack")?;
        let digits = |rest: &str| rest.chars().all(|c| c.is_ascii_digit());
        Some(match stem {
            "tcamp" => Group::Terrain,
            "terrain" => Group::Battle,
            "skyboxes" | "commontextures" => Group::Sky,
            "models4" => Group::CampaignModels,
            "warmachines" => Group::Units,
            "vfx" | "vfx_models_dds" => Group::Models,
            _ if stem.strip_prefix("terrain_textures").is_some_and(digits) => Group::Battle,
            _ if stem.starts_with("variants_dds") || stem.starts_with("warmachines_dds") => Group::Models,
            _ if stem.starts_with("models") && stem.ends_with("_dds") => Group::Models,
            _ if stem.strip_prefix("variants").is_some_and(|rest| digits(rest.strip_suffix("_bl").unwrap_or(rest))) => {
                Group::Units
            }
            _ => return None,
        })
    }

    fn extension(self) -> &'static str {
        match self {
            Group::Units | Group::CampaignModels => ".rigid_model_v2",
            _ => ".dds",
        }
    }

    /// The top levels dropped from every texture of the group; `None`: as many as it takes to reach 64.
    fn fixed_drop(self) -> Option<u32> {
        match self {
            Group::Terrain => Some(4),
            Group::Battle => Some(5),
            _ => None,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum BuildError {
    Canceled,
    Failed(String),
}

/// What a build did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Stats {
    /// Entries written, per group.
    pub written: BTreeMap<Group, usize>,
    /// Entries left to the game's own file, per reason.
    pub skipped: BTreeMap<&'static str, usize>,
    pub pack_bytes: u64,
}

#[derive(Debug, Clone, Copy)]
pub struct Progress {
    /// Stored bytes of source entries handled so far, and of all of them.
    pub done: u64,
    pub total: u64,
}

struct Job {
    pack: usize,
    entry: usize,
    group: Group,
}

fn transform(group: Group, name: &str, data: &[u8]) -> Result<Vec<u8>, &'static str> {
    if group.extension() == ".dds" {
        texture::shrink(data, &name.replace('\\', "/"), group.fixed_drop()).map_err(|skip| match skip {
            texture::Skip::Unreadable => "unreadable",
            texture::Skip::Format => "skipped format",
            texture::Skip::AlreadySmall => "already small",
            texture::Skip::BadLength => "bad length",
        })
    } else {
        model::simplify(data).map_err(|skip| match skip {
            model::Skip::Unreadable => "unreadable",
            model::Skip::Version => "version",
            model::Skip::Gaps => "gaps",
            model::Skip::Trailing => "trailing",
            model::Skip::Cloth => "cloth",
            model::Skip::SmallGain => "small gain",
        })
    }
}

/// The entries of the source packs to look at, and the reasons of those left out here.
fn plan(readers: &[(Group, PackReader)], stats: &mut Stats) -> Vec<Job> {
    let mut seen = HashSet::new();
    let mut jobs = Vec::new();
    for (pack, (group, reader)) in readers.iter().enumerate() {
        let entries = &reader.index().entries;
        let folder = |name: &str| name.rsplit_once('\\').map(|(folder, _)| folder.to_owned()).unwrap_or_default();
        // a model beside cloth simulation data keeps its vertices
        let cloth: HashSet<String> = entries
            .iter()
            .map(|e| e.name.to_lowercase())
            .filter(|name| name.ends_with(".cloth"))
            .map(|name| folder(&name))
            .collect();
        for (entry, e) in entries.iter().enumerate() {
            let name = e.name.to_lowercase();
            if !name.ends_with(group.extension()) {
                continue;
            }
            if !seen.insert(name.clone()) {
                *stats.skipped.entry("duplicate path").or_default() += 1;
            } else if group.extension() == ".rigid_model_v2" && cloth.contains(&folder(&name)) {
                *stats.skipped.entry("cloth folder").or_default() += 1;
            } else {
                jobs.push(Job { pack, entry, group: *group });
            }
        }
    }
    jobs
}

fn metadata() -> PackWriteMetadata {
    PackWriteMetadata {
        game: PackGame::Wh3,
        byte_mask: 3,
        ref_file_count: 0,
        header_buffer: 0x7fff_ffffi32.to_le_bytes(),
        dependencies: Vec::new(),
        dependency_bytes: None,
        trailing_bytes: None,
        pack_type: None,
    }
}

/// Removes its file when it goes.
struct Removed<'a>(&'a Path);

impl Drop for Removed<'_> {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.0);
    }
}

struct Spool {
    file: BufWriter<File>,
    length: u64,
    /// (name, offset, size) of every payload.
    entries: Vec<(String, u64, u64)>,
}

/// Builds the pack at `output` from `sources` (game packs, read only), with `spool` as scratch file beside it. On any
/// error neither file is left. At most `threads` entries are in memory at once.
pub fn build(
    sources: &[(Group, PathBuf)],
    output: &Path,
    spool: &Path,
    threads: usize,
    canceled: &(dyn Fn() -> bool + Sync),
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<Stats, BuildError> {
    let result = build_inner(sources, output, spool, threads, canceled, progress);
    if result.is_err() {
        let _ = fs::remove_file(output);
    }
    result
}

fn build_inner(
    sources: &[(Group, PathBuf)],
    output: &Path,
    spool: &Path,
    threads: usize,
    canceled: &(dyn Fn() -> bool + Sync),
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<Stats, BuildError> {
    let failed = |error: String| BuildError::Failed(error);
    let check = || if canceled() { Err(BuildError::Canceled) } else { Ok(()) };
    let mut readers = Vec::with_capacity(sources.len());
    for (group, path) in sources {
        check()?;
        let reader = PackReader::open(&path.to_string_lossy(), PackGame::Wh3, DEFAULT_MAX_INDEX_BYTES)
            .map_err(|e| failed(format!("Could not read {}: {}", path.display(), e.0)))?;
        readers.push((*group, reader));
    }
    let mut stats = Stats::default();
    let jobs = plan(&readers, &mut stats);
    let readers: Vec<PackReader> = readers.into_iter().map(|(_, reader)| reader).collect();
    let stats = write_jobs(&readers, &jobs, stats, output, spool, threads, canceled, progress)?;
    if stats.pack_bytes == 0 {
        return Err(failed("The game packs have nothing to make low-detail copies of".to_owned()));
    }
    Ok(stats)
}

/// Writes the small copies of `jobs` into a pack at `output`; none of them giving one leaves no pack (`pack_bytes` 0).
#[allow(clippy::too_many_arguments)]
fn write_jobs(
    readers: &[PackReader],
    jobs: &[Job],
    mut stats: Stats,
    output: &Path,
    spool: &Path,
    threads: usize,
    canceled: &(dyn Fn() -> bool + Sync),
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<Stats, BuildError> {
    let failed = |error: String| BuildError::Failed(error);
    let check = || if canceled() { Err(BuildError::Canceled) } else { Ok(()) };
    let size_of = |job: &Job| u64::from(readers[job.pack].index().entries[job.entry].file_size);
    let total = jobs.iter().map(size_of).sum();

    let io = |e: std::io::Error| BuildError::Failed(format!("Could not write the low-detail files: {e}"));
    let file = File::create(spool).map_err(io)?;
    let _spool_removed = Removed(spool);
    let spooled = Mutex::new(Spool { file: BufWriter::with_capacity(1 << 20, file), length: 0, entries: Vec::new() });
    let skipped = Mutex::new(BTreeMap::<&'static str, usize>::new());
    let written = Mutex::new(BTreeMap::<Group, usize>::new());
    let done = AtomicU64::new(0);
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads.max(1))
        .build()
        .map_err(|e| failed(e.to_string()))?;
    pool.install(|| {
        jobs.par_iter().try_for_each(|job| {
            check()?;
            let reader = &readers[job.pack];
            let name = &reader.index().entries[job.entry].name;
            let outcome = reader
                .with_payload(job.entry, DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES, |data| transform(job.group, name, data))
                .unwrap_or(Err("unreadable"));
            match outcome {
                Ok(data) => {
                    let mut spool = spooled.lock().unwrap_or_else(|p| p.into_inner());
                    let (at, size) = (spool.length, data.len() as u64);
                    spool.length += size;
                    if spool.length > MAX_OUTPUT {
                        return Err(failed("The low-detail files are unexpectedly large".to_owned()));
                    }
                    spool.file.write_all(&data).map_err(io)?;
                    spool.entries.push((name.clone(), at, size));
                    *written.lock().unwrap_or_else(|p| p.into_inner()).entry(job.group).or_default() += 1;
                }
                Err(reason) => *skipped.lock().unwrap_or_else(|p| p.into_inner()).entry(reason).or_default() += 1,
            }
            let size = size_of(job);
            progress(Progress { done: done.fetch_add(size, Ordering::Relaxed) + size, total });
            Ok(())
        })
    })?;
    check()?;

    let mut spooled = spooled.into_inner().unwrap_or_else(|p| p.into_inner());
    spooled.file.flush().map_err(io)?;
    drop(spooled.file);
    if spooled.entries.is_empty() {
        stats.skipped.extend(skipped.into_inner().unwrap_or_else(|p| p.into_inner()));
        return Ok(stats);
    }
    spooled.entries.sort_by(|a, b| compare_packed_file_names(&a.0, &b.0));
    let spool_path = spool.to_string_lossy().into_owned();
    let entries: Vec<PackWriteEntry> = spooled
        .entries
        .into_iter()
        .map(|(name, start_pos, file_size)| {
            let mut entry = PackWriteEntry::buffer(name, Vec::new(), false);
            entry.data = WriteData::Source { path: spool_path.clone(), start_pos, file_size };
            entry
        })
        .collect();
    write_raw_pack(&output.to_string_lossy(), &entries, &metadata()).map_err(|e| failed(e.0))?;
    check()?;
    stats.skipped.extend(skipped.into_inner().unwrap_or_else(|p| p.into_inner()));
    stats.written = written.into_inner().unwrap_or_else(|p| p.into_inner());
    stats.pack_bytes = fs::metadata(output).map_err(io)?.len();
    Ok(stats)
}
