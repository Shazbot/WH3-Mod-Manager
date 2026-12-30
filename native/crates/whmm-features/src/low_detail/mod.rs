//! Low-detail copies of the game's own textures and models, built on the player's PC into one mod pack that the launch
//! loads below every mod (the "low-detail assets" option). Port of the `mock_assets` build scripts.

mod mods;
mod model;
mod texture;

#[cfg(test)]
mod tests;

pub use mods::{build_mods, copy_without, entries_in, plan_mods, Made, ModPlan, Record};

use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use whmm_core::pack::{PackGame, PackReader, DEFAULT_MAX_INDEX_BYTES, DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES};
use whmm_core::pack_write::{compare_packed_file_names, write_raw_pack, PackWriteEntry, PackWriteMetadata, WriteData};
use whmm_core::sha256::sha256_hex;

/// Changes whenever the same game files would give another pack: a part of the cache key.
pub const GENERATOR_VERSION: u32 = 1;
/// Offsets in a pack are not limited to 32 bits, but no build comes near this.
const MAX_OUTPUT: u64 = 4 << 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Group {
    Terrain,
    Models,
    Battle,
    Sky,
    Units,
    CampaignModels,
    TroyMixed,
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
            Group::TroyMixed => "troy_mixed",
        }
    }

    /// The asset group a WH3 pack supplies, by its file name.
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

    pub fn troy_pack(name: &str) -> Option<Group> {
        match name.to_ascii_lowercase().as_str() {
            "data.pack" | "models.pack" | "terrain.pack" | "terrain2.pack" | "variants.pack" => Some(Group::TroyMixed),
            _ => None,
        }
    }

    fn rule(self, name: &str) -> Option<Group> {
        if self != Group::TroyMixed {
            return name.ends_with(self.extension()).then_some(self);
        }
        if troy_keeps_full_detail(name) {
            return None;
        }
        if name.ends_with(".rigid_model_v2") {
            return Some(Group::Units);
        }
        if name.ends_with(".dds") {
            return Some(if name.starts_with("terrain\\") { Group::Battle } else { Group::Models });
        }
        None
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

fn troy_keeps_full_detail(name: &str) -> bool {
    name.starts_with("ui\\")
        || (name.starts_with("terrain\\") && name.ends_with("\\road_mesh.wsmodel.rigid_model_v2"))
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
    /// Of the entries looked at, those whose outcome was taken from the previous build.
    pub reused: usize,
}

#[derive(Debug, Clone, Copy)]
pub struct Progress {
    /// Stored bytes of source entries handled so far, and of all of them.
    pub done: u64,
    pub total: u64,
}

/// Every reason an entry is left alone for, as a record names it.
const REASONS: [&str; 11] = [
    "unreadable",
    "skipped format",
    "already small",
    "bad length",
    "version",
    "gaps",
    "trailing",
    "cloth",
    "small gain",
    "duplicate path",
    "cloth folder",
];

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

fn cloth_folders(reader: &PackReader, key: fn(&str) -> String) -> impl Iterator<Item = String> + '_ {
    reader.index().entries.iter().filter_map(move |entry| {
        let name = key(&entry.name);
        name.ends_with(".cloth").then(|| model_folder(&name).to_owned())
    })
}

fn model_folder(name: &str) -> &str {
    name.rsplit_once('\\').map(|(folder, _)| folder).unwrap_or_default()
}

/// The entries of the source packs to look at, and the reasons of those left out here.
fn plan(game: PackGame, readers: &[(Group, PackReader)], stats: &mut Stats) -> Vec<Job> {
    let mut seen = HashSet::new();
    let mut jobs = Vec::new();
    let key = if game == PackGame::Troy { mods::key } else { str::to_lowercase };
    // Troy's mixed packs can hold a model and its cloth data in different packs.
    let shared_cloth = (game == PackGame::Troy)
        .then(|| readers.iter().flat_map(|(_, reader)| cloth_folders(reader, key)).collect::<HashSet<_>>());
    for (pack, (group, reader)) in readers.iter().enumerate() {
        let entries = &reader.index().entries;
        let local_cloth;
        let cloth = match &shared_cloth {
            Some(shared) => shared,
            None => {
                local_cloth = cloth_folders(reader, key).collect();
                &local_cloth
            }
        };
        for (entry, e) in entries.iter().enumerate() {
            let name = key(&e.name);
            let Some(group) = group.rule(&name) else { continue };
            if !seen.insert(name.clone()) {
                *stats.skipped.entry("duplicate path").or_default() += 1;
            } else if group.extension() == ".rigid_model_v2" && cloth.contains(model_folder(&name)) {
                *stats.skipped.entry("cloth folder").or_default() += 1;
            } else {
                jobs.push(Job { pack, entry, group });
            }
        }
    }
    jobs
}

fn metadata(game: PackGame) -> PackWriteMetadata {
    PackWriteMetadata {
        game,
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
    /// (name, where its payload is) of every entry.
    entries: Vec<(String, WriteData)>,
}

/// Builds the pack at `output` from `sources` (game packs, read only), with `spool` as scratch file beside it. On any
/// error neither file is left. At most `threads` entries are in memory at once.
#[allow(clippy::too_many_arguments)]
pub fn build(
    game: PackGame,
    sources: &[(Group, PathBuf)],
    output: &Path,
    spool: &Path,
    threads: usize,
    canceled: &(dyn Fn() -> bool + Sync),
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<Stats, BuildError> {
    let result = build_inner(game, sources, output, spool, threads, canceled, progress);
    if result.is_err() {
        let _ = fs::remove_file(output);
    }
    result
}

#[allow(clippy::too_many_arguments)]
fn build_inner(
    game: PackGame,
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
        let reader = PackReader::open(&path.to_string_lossy(), game, DEFAULT_MAX_INDEX_BYTES)
            .map_err(|e| failed(format!("Could not read {}: {}", path.display(), e.0)))?;
        readers.push((*group, reader));
    }
    let mut stats = Stats::default();
    let jobs = plan(game, &readers, &mut stats);
    let readers: Vec<PackReader> = readers.into_iter().map(|(_, reader)| reader).collect();
    let (stats, _) = write_jobs(game, &readers, &jobs, stats, None, output, spool, threads, canceled, progress)?;
    if stats.pack_bytes == 0 {
        return Err(failed("The game packs have nothing to make low-detail copies of".to_owned()));
    }
    Ok(stats)
}

/// What a build of the mods' pack needs beyond that of the game's: a record of it, and what of the previous one may
/// be taken over.
struct Reuse<'a> {
    /// The path key of every job.
    names: &'a [String],
    /// The identity of every reader's pack; empty for one that is not known.
    sources: Vec<String>,
    previous: Option<mods::Previous<'a>>,
}

/// What became of an entry: the data of its small copy, or the reason it is left to the pack it is in.
enum Outcome<'a> {
    Built(Vec<u8>),
    /// The copy in the previous pack.
    Copied(&'a mods::Old<'a>),
    Left(&'static str),
}

#[derive(Default)]
struct Totals {
    written: BTreeMap<Group, usize>,
    skipped: BTreeMap<&'static str, usize>,
    reused: usize,
}

/// Writes the small copies of `jobs` into a pack at `output`; none of them giving one leaves no pack (`pack_bytes` 0).
#[allow(clippy::too_many_arguments)]
fn write_jobs(
    game: PackGame,
    readers: &[PackReader],
    jobs: &[Job],
    mut stats: Stats,
    reuse: Option<&Reuse<'_>>,
    output: &Path,
    spool: &Path,
    threads: usize,
    canceled: &(dyn Fn() -> bool + Sync),
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<(Stats, Vec<Made>), BuildError> {
    let failed = |error: String| BuildError::Failed(error);
    let check = || if canceled() { Err(BuildError::Canceled) } else { Ok(()) };
    let size_of = |job: &Job| u64::from(readers[job.pack].index().entries[job.entry].file_size);
    let total = jobs.iter().map(size_of).sum();

    let io = |e: std::io::Error| BuildError::Failed(format!("Could not write the low-detail files: {e}"));
    let file = File::create(spool).map_err(io)?;
    let _spool_removed = Removed(spool);
    let spooled = Mutex::new(Spool { file: BufWriter::with_capacity(1 << 20, file), length: 0, entries: Vec::new() });
    let totals = Mutex::new(Totals::default());
    let done = AtomicU64::new(0);
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads.max(1))
        .build()
        .map_err(|e| failed(e.to_string()))?;
    let spool_path = spool.to_string_lossy().into_owned();
    let previous = reuse.and_then(|reuse| reuse.previous.as_ref());
    let old_path = previous.map(|previous| previous.pack_path()).unwrap_or_default();
    let made: Vec<Option<Made>> = pool.install(|| {
        jobs.par_iter()
            .enumerate()
            .map(|(at, job)| {
                check()?;
                let reader = &readers[job.pack];
                let entry = &reader.index().entries[job.entry];
                let name = &entry.name;
                let old = reuse.and_then(|reuse| {
                    previous?.find(&reuse.names[at], job.group)
                });
                let identity = reuse.map_or("", |reuse| reuse.sources[job.pack].as_str());
                // the outcome, and the hash and compression of the stored bytes it is of
                let (outcome, of) = match old {
                    Some(old) if !identity.is_empty() && old.source == identity => {
                        (old.outcome(), Some((old.made.hash.clone(), old.made.compressed)))
                    }
                    _ => {
                        let read = reader.with_stored_payload(
                            job.entry,
                            DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES,
                            |stored| {
                                if reuse.is_none() {
                                    return Err(None);
                                }
                                let of = (sha256_hex(stored), entry.is_compressed);
                                match old {
                                    Some(old) if (&old.made.hash, old.made.compressed) == (&of.0, of.1) => {
                                        Ok((old.outcome(), Some(of)))
                                    }
                                    _ => Err(Some(of)),
                                }
                            },
                            |data, of| match transform(job.group, name, data) {
                                Ok(data) => (Outcome::Built(data), of),
                                Err(reason) => (Outcome::Left(reason), of),
                            },
                        );
                        // what could not be read is not remembered: it may be readable next time
                        read.unwrap_or((Outcome::Left("unreadable"), None))
                    }
                };
                let reused = match (&outcome, &of) {
                    (Outcome::Built(_), _) | (_, None) => false,
                    (Outcome::Copied(_), _) => true,
                    (Outcome::Left(_), Some(of)) => old.is_some_and(|old| old.made.hash == of.0),
                };
                let skipped = match &outcome {
                    Outcome::Left(reason) => Some(*reason),
                    _ => None,
                };
                match outcome {
                    Outcome::Built(data) => {
                        let mut spool = spooled.lock().unwrap_or_else(|p| p.into_inner());
                        let (start_pos, file_size) = (spool.length, data.len() as u64);
                        spool.length += file_size;
                        if spool.length > MAX_OUTPUT {
                            return Err(failed("The low-detail files are unexpectedly large".to_owned()));
                        }
                        spool.file.write_all(&data).map_err(io)?;
                        let source = WriteData::Source { path: spool_path.clone(), start_pos, file_size };
                        spool.entries.push((name.clone(), source));
                    }
                    Outcome::Copied(old) => {
                        let (start_pos, file_size) = old.at;
                        let source = WriteData::Source { path: old_path.clone(), start_pos, file_size };
                        spooled.lock().unwrap_or_else(|p| p.into_inner()).entries.push((name.clone(), source));
                    }
                    Outcome::Left(_) => {}
                }
                {
                    let mut totals = totals.lock().unwrap_or_else(|p| p.into_inner());
                    match skipped {
                        Some(reason) => *totals.skipped.entry(reason).or_default() += 1,
                        None => *totals.written.entry(job.group).or_default() += 1,
                    }
                    totals.reused += usize::from(reused);
                }
                let size = size_of(job);
                progress(Progress { done: done.fetch_add(size, Ordering::Relaxed) + size, total });
                Ok(reuse.zip(of).map(|(reuse, (hash, compressed))| Made {
                    path: reuse.names[at].clone(),
                    group: job.group,
                    source: job.pack,
                    hash,
                    compressed,
                    skipped: skipped.map(str::to_owned),
                }))
            })
            .collect::<Result<_, BuildError>>()
    })?;
    check()?;
    let made = made.into_iter().flatten().collect();

    let mut spooled = spooled.into_inner().unwrap_or_else(|p| p.into_inner());
    spooled.file.flush().map_err(io)?;
    drop(spooled.file);
    let totals = totals.into_inner().unwrap_or_else(|p| p.into_inner());
    stats.skipped.extend(totals.skipped);
    stats.reused = totals.reused;
    if spooled.entries.is_empty() {
        return Ok((stats, made));
    }
    spooled.entries.sort_by(|a, b| compare_packed_file_names(&a.0, &b.0));
    let entries: Vec<PackWriteEntry> = spooled
        .entries
        .into_iter()
        .map(|(name, data)| {
            let mut entry = PackWriteEntry::buffer(name, Vec::new(), false);
            entry.data = data;
            entry
        })
        .collect();
    let bytes: u64 = entries
        .iter()
        .map(|e| match &e.data {
            WriteData::Source { file_size, .. } => *file_size,
            _ => 0,
        })
        .sum();
    if bytes > MAX_OUTPUT {
        return Err(failed("The low-detail files are unexpectedly large".to_owned()));
    }
    write_raw_pack(&output.to_string_lossy(), &entries, &metadata(game)).map_err(|e| failed(e.0))?;
    check()?;
    stats.written = totals.written;
    stats.pack_bytes = fs::metadata(output).map_err(io)?.len();
    Ok((stats, made))
}
