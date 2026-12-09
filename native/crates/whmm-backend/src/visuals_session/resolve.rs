//! Pack indexes and the file resolver of a Visuals session (S17-1b): `resolveVisualsFileInSession` over per-session pack
//! indexes, with D-PRIORITY (the first sorted mod wins; the preferred pack first) and D-UNREADABLE (a pack that cannot be
//! stat-ed, opened or indexed is skipped and recorded, never an error).
//!
//! A pack index is kept per session, keyed by path and valid for the same size and mtime (milliseconds from the
//! nanoseconds, the S3a rule). No payload is retained: a read returns fresh bytes. A lookup builds, on first use, a map
//! of the exact spellings and one of the folded keys (`normalizePackFilePathKey`, `js::lower`), so a miss never scans
//! the pack: the exact spelling wins first, then the folded key (the first name in `comparePackedFileNames` order).
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use whmm_core::pack::{PackGame, PackReader, DEFAULT_MAX_INDEX_BYTES, DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES};
use whmm_core::pack_write::compare_packed_file_names;
use whmm_features::cache::mtime_ms_of;
use whmm_features::visuals::files::{path_key, requested_path, search_order};

use super::{lock, VisualsSession};

/// One pack's open index and its lookup maps.
pub(crate) struct PackIndex {
    size: u64,
    mtime_ms: f64,
    reader: PackReader,
    lookup: OnceLock<Lookup>,
}

struct Lookup {
    exact: HashMap<String, usize>,
    folded: HashMap<String, usize>,
}

impl PackIndex {
    fn lookup(&self) -> &Lookup {
        self.lookup.get_or_init(|| {
            let entries = &self.reader.index().entries;
            let mut exact = HashMap::with_capacity(entries.len());
            let mut folded: HashMap<String, usize> = HashMap::with_capacity(entries.len());
            for (i, entry) in entries.iter().enumerate() {
                exact.entry(entry.name.clone()).or_insert(i);
                match folded.entry(path_key(&entry.name)) {
                    std::collections::hash_map::Entry::Vacant(slot) => {
                        slot.insert(i);
                    }
                    std::collections::hash_map::Entry::Occupied(mut slot) => {
                        if compare_packed_file_names(&entry.name, &entries[*slot.get()].name).is_lt() {
                            slot.insert(i);
                        }
                    }
                }
            }
            Lookup { exact, folded }
        })
    }

    /// `findPackedFileCaseInsensitive`: the exact spelling, else the folded key. The entry index.
    pub(crate) fn find(&self, requested: &str) -> Option<usize> {
        let lookup = self.lookup();
        lookup.exact.get(requested).or_else(|| lookup.folded.get(&path_key(requested))).copied()
    }

    pub(crate) fn names(&self) -> impl Iterator<Item = &str> {
        self.reader.index().entries.iter().map(|entry| entry.name.as_str())
    }

    pub(crate) fn name(&self, entry: usize) -> &str {
        &self.reader.index().entries[entry].name
    }

    /// The decompressed payload of an entry. Nothing is kept.
    pub(crate) fn read(&self, entry: usize) -> Result<Vec<u8>, String> {
        self.reader.read_payload(entry, DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES).map_err(|e| e.0)
    }
}

/// What a resolve found.
#[derive(Clone)]
pub(crate) struct Found {
    pub(crate) pack: Arc<PackIndex>,
    pub(crate) pack_path: String,
    /// The pack's own spelling.
    pub(crate) file_name: String,
    pub(crate) entry: usize,
}

pub(crate) struct Resolved {
    /// `normalizePackFilePath(fileName)`, with the `.variantmeshdefinition` completion when asked; empty when the name
    /// is empty after normalizing.
    pub(crate) requested_path: String,
    pub(crate) found: Option<Found>,
}

/// The open index of a pack out of `indexes`, current for the file's size and mtime. A pack that cannot be stat-ed,
/// opened or indexed gives `None` after `problem` was told why (D-UNREADABLE); shared by the Visuals and the Unit
/// Viewer helper sessions.
pub(crate) fn load_pack_index(
    game: PackGame,
    path: &str,
    indexes: &Mutex<HashMap<String, Arc<PackIndex>>>,
    problem: &dyn Fn(&str),
) -> Option<Arc<PackIndex>> {
    let stat = std::fs::metadata(path).and_then(|meta| {
        let mtime = meta.modified()?;
        Ok((meta.len(), mtime))
    });
    let (size, mtime_ms) = match stat.map(|(size, mtime)| (size, mtime_ms_of(mtime))) {
        Ok((size, Some(mtime_ms))) => (size, mtime_ms),
        Ok((_, None)) => {
            problem("its modified time is not readable");
            return None;
        }
        Err(e) => {
            problem(&format!("cannot be read: {e}"));
            return None;
        }
    };
    if let Some(index) = lock(indexes).get(path).filter(|i| i.size == size && i.mtime_ms == mtime_ms) {
        return Some(index.clone());
    }
    match PackReader::open(path, game, DEFAULT_MAX_INDEX_BYTES) {
        Ok(reader) => {
            let index = Arc::new(PackIndex { size, mtime_ms, reader, lookup: OnceLock::new() });
            lock(indexes).insert(path.to_string(), index.clone());
            Some(index)
        }
        Err(e) => {
            lock(indexes).remove(path);
            problem(&e.0);
            None
        }
    }
}

impl VisualsSession {
    /// The open index of a pack, current for its size and mtime. A pack that cannot be stat-ed, opened or indexed
    /// gives `None` and a diagnostic (D-UNREADABLE).
    pub(crate) fn pack_index(&self, path: &str) -> Option<Arc<PackIndex>> {
        load_pack_index(self.game, path, &self.indexes, &|message| self.record(path, message))
    }

    /// `resolveVisualsFileInSession`: the first pack that holds the file, in `search_order`. Unreadable packs are
    /// skipped.
    pub(crate) fn resolve(
        &self,
        file_name: &str,
        variant_mesh_definition_fallback: bool,
        preferred_pack_path: Option<&str>,
    ) -> Resolved {
        let requested = requested_path(file_name, variant_mesh_definition_fallback);
        if requested.is_empty() {
            return Resolved { requested_path: requested, found: None };
        }
        for pack_path in search_order(&self.mods, &self.vanilla, preferred_pack_path) {
            let Some(pack) = self.pack_index(pack_path) else { continue };
            if let Some(entry) = pack.find(&requested) {
                let file_name = pack.name(entry).to_string();
                return Resolved {
                    requested_path: requested,
                    found: Some(Found { pack, pack_path: pack_path.to_string(), file_name, entry }),
                };
            }
        }
        Resolved { requested_path: requested, found: None }
    }

    /// Decompressed bytes of a resolved file.
    pub(crate) fn read_found(&self, found: &Found) -> Result<Vec<u8>, String> {
        found.pack.read(found.entry)
    }
}
