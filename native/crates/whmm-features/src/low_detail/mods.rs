//! The low-detail copies of the mods' own assets, and the copy of the game-asset pack without the paths that must
//! stay sharp.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use whmm_core::pack::{PackGame, PackReader, DEFAULT_MAX_INDEX_BYTES};
use whmm_core::pack_write::{write_raw_pack, PackWriteEntry, WriteData};

use super::{metadata, write_jobs, BuildError, Group, Job, Outcome, Progress, Reuse, Stats, REASONS};

/// A pack path as it is compared: lower case, backslashes.
pub(super) fn key(name: &str) -> String {
    name.replace('/', "\\").to_lowercase()
}

fn folder(key: &str) -> &str {
    key.rsplit_once('\\').map_or("", |(folder, _)| folder)
}

fn open(game: PackGame, path: &Path) -> Result<PackReader, BuildError> {
    PackReader::open(&path.to_string_lossy(), game, DEFAULT_MAX_INDEX_BYTES)
        .map_err(|e| BuildError::Failed(format!("Could not read {}: {}", path.display(), e.0)))
}

/// What the mod pack is made of.
pub struct ModPlan {
    game: PackGame,
    packs: Vec<PathBuf>,
    jobs: Vec<Job>,
    /// The path key of every job.
    names: Vec<String>,
    /// Stored bytes of the entries of the jobs.
    pub source_bytes: u64,
}

impl ModPlan {
    pub fn is_empty(&self) -> bool {
        self.jobs.is_empty()
    }

    /// (path key, rule, source pack) of every entry to shrink.
    pub fn entries(&self) -> impl Iterator<Item = (&str, Group, &Path)> {
        self.jobs.iter().zip(&self.names).map(|(job, name)| (name.as_str(), job.group, self.packs[job.pack].as_path()))
    }
}

/// The entries to shrink of `mods`, highest priority first: the copy the game would load of every path whose pack is to
/// be shrunk (`true`) and that is not `protected`. A path of the game follows the rule of the game's entry; a new model
/// or texture is treated as a unit model or as a texture of the models group, but new terrain and UI files are left
/// alone.
pub fn plan_mods(
    game: PackGame,
    vanilla: &[(Group, PathBuf)],
    mods: &[(PathBuf, bool)],
    protected: &HashSet<String>,
) -> Result<ModPlan, BuildError> {
    let mut rules = HashMap::<String, Group>::new();
    let mut cloth = HashSet::<String>::new();
    for (group, path) in vanilla {
        for entry in &open(game, path)?.index().entries {
            let name = key(&entry.name);
            if name.ends_with(".cloth") {
                cloth.insert(folder(&name).to_owned());
            } else if let Some(group) = group.rule(&name) {
                rules.entry(name).or_insert(group);
            }
        }
    }
    let readers = mods.iter().map(|(path, _)| open(game, path)).collect::<Result<Vec<_>, _>>()?;
    for reader in &readers {
        for entry in &reader.index().entries {
            let name = key(&entry.name);
            if name.ends_with(".cloth") {
                cloth.insert(folder(&name).to_owned());
            }
        }
    }
    let mut plan = ModPlan {
        game,
        packs: mods.iter().map(|(path, _)| path.clone()).collect(),
        jobs: Vec::new(),
        names: Vec::new(),
        source_bytes: 0,
    };
    let mut seen = HashSet::new();
    for (pack, (reader, (_, shrink))) in readers.iter().zip(mods).enumerate() {
        for (entry, e) in reader.index().entries.iter().enumerate() {
            let name = key(&e.name);
            let model = name.ends_with(".rigid_model_v2");
            if !model && !name.ends_with(".dds") {
                continue;
            }
            // the first pack holding a path is the one the game loads it from
            if !seen.insert(name.clone()) || !shrink || protected.contains(&name) {
                continue;
            }
            if game == PackGame::Troy && super::troy_keeps_full_detail(&name) {
                continue;
            }
            let group = match rules.get(&name) {
                Some(&group) => group,
                None if model => Group::Units,
                None if !name.starts_with("terrain\\") && !name.starts_with("ui\\") => Group::Models,
                None => continue,
            };
            if model && cloth.contains(folder(&name)) {
                continue;
            }
            plan.source_bytes += u64::from(e.file_size);
            plan.jobs.push(Job { pack, entry, group });
            plan.names.push(name);
        }
    }
    Ok(plan)
}

/// What a build made of one entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Made {
    /// Path key.
    pub path: String,
    pub group: Group,
    /// Index into [`Record::sources`].
    pub source: usize,
    /// Of the entry's stored bytes.
    pub hash: String,
    pub compressed: bool,
    /// Why there is no small copy; `None`: there is one in the pack.
    pub skipped: Option<String>,
}

/// What a build of the mods' pack made, for the next one to take over. An entry that could not be read is not in it.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    /// The identity of every source pack; empty for one that has none.
    pub sources: Vec<String>,
    pub entries: Vec<Made>,
}

/// An entry of the previous build that can be taken over.
pub(super) struct Old<'a> {
    pub made: &'a Made,
    pub source: &'a str,
    /// Where its copy is in the previous pack: (offset, size).
    pub at: (u64, u64),
    skipped: Option<&'static str>,
}

impl Old<'_> {
    pub fn outcome(&self) -> Outcome<'_> {
        match self.skipped {
            Some(reason) => Outcome::Left(reason),
            None => Outcome::Copied(self),
        }
    }
}

/// The previous build, checked against its pack.
pub(super) struct Previous<'a> {
    path: String,
    entries: HashMap<&'a str, Old<'a>>,
}

impl<'a> Previous<'a> {
    /// `None` unless the pack at `pack` (`None`: nothing came out of the build) opens and holds every copy of `record`.
    fn new(game: PackGame, record: &'a Record, pack: Option<&Path>) -> Option<Self> {
        let mut copies = HashMap::new();
        if let Some(pack) = pack {
            for entry in &open(game, pack).ok()?.index().entries {
                if entry.is_compressed {
                    return None;
                }
                copies.insert(key(&entry.name), (entry.start_pos, u64::from(entry.file_size)));
            }
        }
        let mut entries = HashMap::new();
        for made in &record.entries {
            let skipped = match &made.skipped {
                Some(reason) => Some(*REASONS.iter().find(|known| **known == reason.as_str())?),
                None => None,
            };
            let at = match skipped {
                Some(_) => (0, 0),
                None => *copies.get(&made.path)?,
            };
            let source = record.sources.get(made.source)?.as_str();
            entries.insert(made.path.as_str(), Old { made, source, at, skipped });
        }
        let path = pack.map(|pack| pack.to_string_lossy().into_owned()).unwrap_or_default();
        Some(Self { path, entries })
    }

    pub fn pack_path(&self) -> String {
        self.path.clone()
    }

    pub fn find(&self, path: &str, group: Group) -> Option<&Old<'a>> {
        self.entries.get(path).filter(|old| old.made.group == group)
    }
}

/// Builds the pack of `plan` at `output`; `pack_bytes` is 0, and there is no pack, when every entry is left alone. On
/// any error neither file is left.
///
/// `identities` says which contents each source pack has. `previous` is the record of an earlier build and its pack
/// (`None`: it gave none), which must not be `output`: what is unchanged is taken from there, and the result is the
/// same as without it. A record that does not fit its pack is not used.
#[allow(clippy::too_many_arguments)]
pub fn build_mods(
    plan: &ModPlan,
    identities: &HashMap<&Path, String>,
    previous: Option<(&Record, Option<&Path>)>,
    output: &Path,
    spool: &Path,
    threads: usize,
    canceled: &(dyn Fn() -> bool + Sync),
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<(Stats, Record), BuildError> {
    let readers = plan.packs.iter().map(|path| open(plan.game, path)).collect::<Result<Vec<_>, _>>()?;
    let reuse = Reuse {
        names: &plan.names,
        sources: plan.packs.iter().map(|path| identities.get(path.as_path()).cloned().unwrap_or_default()).collect(),
        previous: previous.and_then(|(record, pack)| Previous::new(plan.game, record, pack)),
    };
    let result = write_jobs(
        plan.game,
        &readers,
        &plan.jobs,
        Stats::default(),
        Some(&reuse),
        output,
        spool,
        threads,
        canceled,
        progress,
    );
    if result.is_err() {
        let _ = fs::remove_file(output);
    }
    result.map(|(stats, entries)| (stats, Record { sources: reuse.sources, entries }))
}

/// The path keys of `pack` that are among `paths`, sorted, and how many other entries it has.
pub fn entries_in(game: PackGame, pack: &Path, paths: &HashSet<String>) -> Result<(Vec<String>, usize), BuildError> {
    let reader = open(game, pack)?;
    let entries = &reader.index().entries;
    let mut found: Vec<String> = entries.iter().map(|e| key(&e.name)).filter(|name| paths.contains(name)).collect();
    found.sort_unstable();
    let others = entries.len() - found.len();
    Ok((found, others))
}

/// Copies `pack` (a pack this module built, so nothing in it is compressed) to `output` without `paths`; its size.
pub fn copy_without(
    game: PackGame,
    pack: &Path,
    output: &Path,
    paths: &HashSet<String>,
    canceled: &(dyn Fn() -> bool + Sync),
) -> Result<u64, BuildError> {
    let reader = open(game, pack)?;
    let source = pack.to_string_lossy().into_owned();
    let entries: Vec<PackWriteEntry> = reader
        .index()
        .entries
        .iter()
        .filter(|e| !paths.contains(&key(&e.name)))
        .map(|e| {
            let mut entry = PackWriteEntry::buffer(e.name.clone(), Vec::new(), false);
            entry.data =
                WriteData::Source { path: source.clone(), start_pos: e.start_pos, file_size: u64::from(e.file_size) };
            entry
        })
        .collect();
    if canceled() {
        return Err(BuildError::Canceled);
    }
    let failed = |message: String| {
        let _ = fs::remove_file(output);
        BuildError::Failed(message)
    };
    write_raw_pack(&output.to_string_lossy(), &entries, &metadata(game)).map_err(|e| failed(e.0))?;
    fs::metadata(output).map(|m| m.len()).map_err(|e| failed(e.to_string()))
}
