//! Battle animation tables of a Unit Viewer helper session. The game reads them from `.animpack` bundles as well as
//! from loose `.bin` files: enabled mods' bundles come first (highest priority first), then the loose file, then the
//! vanilla bundles.
//!
//! A side (mods, vanilla) is indexed on first need: each bundle is decompressed once to note where its tables are.
//! Only the tables asked for are kept; another table costs one more read of its bundle. Vanilla bundles are reached
//! only for the few tables that have no loose file.
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::{Arc, Mutex};

use whmm_core::js::lower;
use whmm_core::vanilla_pack_index::query::files_under_prefix;
use whmm_features::visuals::animpack::parse_animpack;

use super::lock;
use super::resolve::PackIndex;
use super::uv_helpers::{base_name, UvHelperSession};
use crate::vanilla_cache::CacheRegistry;
use crate::vanilla_pack_cache::resolve_index;

const TABLE_FOLDER: &str = "animations\\database\\battle\\bin\\";

/// Where a table sits: a bundle entry of a pack and the range inside it.
#[derive(Clone)]
struct Location {
    pack: Arc<PackIndex>,
    entry: usize,
    range: Range<usize>,
}

/// The tables of one side's bundles by [`table_key`]; the first bundle in priority order wins.
#[derive(Default)]
struct Side {
    locations: Option<HashMap<String, Location>>,
    read: HashMap<String, Arc<[u8]>>,
}

#[derive(Default)]
pub(super) struct AnimationBundles {
    mods: Mutex<Side>,
    vanilla: Mutex<Side>,
}

fn table_key(path: &str) -> String {
    lower(&path.replace('/', "\\"))
}

fn read_bundle(pack: &PackIndex, entry: usize) -> Option<(Vec<u8>, Vec<(String, Range<usize>)>)> {
    let data = pack.read(entry).map_err(|message| log::warn!("Cannot read {}: {message}", pack.name(entry))).ok()?;
    let Some(files) = parse_animpack(&data) else {
        log::warn!("Skipped the corrupt animation bundle {}", pack.name(entry));
        return None;
    };
    Some((data, files))
}

impl UvHelperSession {
    /// The bytes of `animations\database\battle\bin\<table_name>.bin`.
    pub(super) fn animation_table(&self, registry: &CacheRegistry, table_name: &str) -> Option<Arc<[u8]>> {
        let path = format!("{TABLE_FOLDER}{table_name}.bin");
        let key = table_key(&path);
        self.bundled_table(&self.animation_bundles.mods, &key, || self.mod_bundle_packs())
            .or_else(|| self.fetch(registry, &[path]).pop().flatten().map(|asset| asset.bytes.clone()))
            .or_else(|| self.bundled_table(&self.animation_bundles.vanilla, &key, || self.vanilla_bundle_packs(registry)))
    }

    fn is_vanilla_pack(&self, path: &str) -> bool {
        self.vanilla_pack_names.contains(&lower(base_name(path)))
    }

    /// The mods' packs, highest priority first, each with every bundle it holds.
    fn mod_bundle_packs(&self) -> Vec<(Arc<PackIndex>, Vec<usize>)> {
        let mods = self.asset_pack_paths.iter().rev().filter(|path| !self.is_vanilla_pack(path));
        self.bundle_entries(mods, "")
    }

    /// The vanilla packs with a bundle in the table folder, narrowed with the vanilla index when it is confirmed.
    fn vanilla_bundle_packs(&self, registry: &CacheRegistry) -> Vec<(Arc<PackIndex>, Vec<usize>)> {
        let holders: Option<HashSet<String>> = resolve_index(registry, self.vanilla_index.as_ref()).index().map(|index| {
            files_under_prefix(index, TABLE_FOLDER)
                .into_iter()
                .filter(|(path, _)| lower(&String::from_utf16_lossy(path)).ends_with(".animpack"))
                .map(|(_, pack_name)| lower(&pack_name))
                .collect()
        });
        let packs = self.asset_pack_paths.iter().rev().filter(|path| {
            self.is_vanilla_pack(path) && holders.as_ref().is_none_or(|names| names.contains(&lower(base_name(path))))
        });
        self.bundle_entries(packs, TABLE_FOLDER)
    }

    /// The `.animpack` entries under `folder` of each pack that has any.
    fn bundle_entries<'a>(
        &self,
        packs: impl Iterator<Item = &'a String>,
        folder: &str,
    ) -> Vec<(Arc<PackIndex>, Vec<usize>)> {
        packs
            .filter_map(|path| {
                let pack = self.pack_index(path)?;
                let entries: Vec<usize> = pack
                    .names()
                    .enumerate()
                    .filter(|(_, name)| {
                        let name = table_key(name);
                        name.starts_with(folder) && name.ends_with(".animpack")
                    })
                    .map(|(entry, _)| entry)
                    .collect();
                (!entries.is_empty()).then_some((pack, entries))
            })
            .collect()
    }

    fn bundled_table(
        &self,
        side: &Mutex<Side>,
        key: &str,
        packs: impl FnOnce() -> Vec<(Arc<PackIndex>, Vec<usize>)>,
    ) -> Option<Arc<[u8]>> {
        let mut side = lock(side);
        let Side { locations, read } = &mut *side;
        if let Some(bytes) = read.get(key) {
            return Some(bytes.clone());
        }
        let locations = locations.get_or_insert_with(|| {
            let mut locations = HashMap::new();
            for (pack, entries) in packs() {
                for entry in entries {
                    let Some((data, files)) = read_bundle(&pack, entry) else { continue };
                    for (name, range) in files {
                        let name = table_key(&name);
                        if !name.starts_with(TABLE_FOLDER) || !name.ends_with(".bin") {
                            continue;
                        }
                        // The wanted table is kept now, so that its bundle is not read twice.
                        if name == key && !locations.contains_key(&name) {
                            read.insert(name.clone(), Arc::from(&data[range.clone()]));
                        }
                        locations.entry(name).or_insert_with(|| Location { pack: pack.clone(), entry, range });
                    }
                }
            }
            locations
        });
        if let Some(bytes) = read.get(key) {
            return Some(bytes.clone());
        }
        let location = locations.get(key)?;
        let (data, _) = read_bundle(&location.pack, location.entry)?;
        let bytes: Arc<[u8]> = Arc::from(data.get(location.range.clone())?);
        read.insert(key.to_string(), bytes.clone());
        Some(bytes)
    }
}
