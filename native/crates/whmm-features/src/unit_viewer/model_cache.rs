//! The finished unit viewer model on disk (S3c): the assembled [`Built`] plus the part list, the stat icon plan and
//! bytes, for ONE build signature (the latest), in one file, a new format. A warm start reads it before any table work:
//! the key is the build signature (game, language, schema hash, `db.pack`, loc cache and every mod's path, order,
//! size and mtime) and the app version, so a mod change, a `db.pack` change, a language or loc cache change misses; so
//! does another magic or [`CACHE_VERSION`], or a corrupt file. Written with temp file + rename. Bump [`CACHE_VERSION`]
//! when the shape of [`Built`] or the assembly rules change.
//!
//! Layout: `u32` header length, the zstd JSON header (key, catalog parts, unit keys, ability icon paths, part list, icon
//! plan and bytes, the painter's faction colour lists), `u32` unit count, one `u32` length per unit, then every unit as
//! its own zstd JSON blob. The unit models are most of the data (tens of MB of JSON), so a load reads the file and
//! parses the header only; a unit is decoded when asked for ([`PackedUnits::get`]). The unit blobs leave out the faction
//! colours: a list holds up to every faction and thousands of units share a few dozen lists, so each list is stored
//! once in the header and put back by [`PackedUnits::get`].
use super::assemble::{
    AgentSubtypeUnit, Built, CatalogGroup, CharacterExperience, Constants, FactionColour, LordOption, UiGroup, UnitModel,
};
use super::parts::UnitPartsInfo;
use crate::icons::IconLoad;
use crate::skills::JsObject;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use whmm_core::zstd_codec;

pub const CACHE_MAGIC: &str = "WHMM-UNITS-MODEL";
pub const CACHE_VERSION: u32 = 2;
const ZSTD_LEVEL: i32 = 1;

/// A stat icon the plan names, with its bytes.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StatIcon {
    pub path: String,
    /// Shared with the icon registry.
    pub bytes: Arc<[u8]>,
}

/// The unit models of a loaded file, still compressed.
#[derive(Debug)]
pub struct PackedUnits {
    bytes: Vec<u8>,
    ranges: Vec<(usize, usize)>,
    /// The distinct faction colour lists, and per unit the one it shows.
    colour_lists: Vec<Arc<Vec<FactionColour>>>,
    unit_colour_lists: Vec<Option<usize>>,
}

impl PackedUnits {
    /// The unit at `index` (in `main_units` order), decoded.
    pub fn get(&self, index: usize) -> Option<UnitModel> {
        let &(start, end) = self.ranges.get(index)?;
        let json = zstd_codec::decompress(&self.bytes[start..end]).ok()?;
        let mut unit: UnitModel = serde_json::from_slice(&json).ok()?;
        if let Some(list) = self.unit_colour_lists[index] {
            unit.painter_variant_context.as_mut()?.faction_colours = Some(self.colour_lists[list].clone());
        }
        Some(unit)
    }

    pub fn len(&self) -> usize {
        self.ranges.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ranges.is_empty()
    }
}

/// What a hit gives back. `built.units` is empty: use `units` (`built.unit_index` and `icon_paths` are complete).
#[derive(Debug)]
pub struct CachedModel {
    pub built: Built,
    pub units: PackedUnits,
    pub parts: JsObject<UnitPartsInfo>,
    pub icon_load_plan: Vec<IconLoad>,
    pub stat_icons: Vec<StatIcon>,
}

#[derive(Serialize)]
struct HeaderOut<'a> {
    magic: &'a str,
    version: u32,
    signature: &'a str,
    app_version: &'a str,
    unit_keys: Vec<&'a str>,
    groups: &'a [CatalogGroup],
    unit_groups: &'a [UiGroup],
    constants: &'a Constants,
    icon_paths: &'a [Vec<String>],
    lord_options: &'a [LordOption],
    agent_subtype_units: &'a JsObject<AgentSubtypeUnit>,
    character_experience: &'a CharacterExperience,
    parts: &'a JsObject<UnitPartsInfo>,
    icon_load_plan: &'a [IconLoad],
    stat_icons: &'a [StatIcon],
    colour_lists: Vec<&'a Arc<Vec<FactionColour>>>,
    unit_colour_lists: &'a [Option<usize>],
}

#[derive(Deserialize)]
struct HeaderIn {
    magic: String,
    version: u32,
    signature: String,
    app_version: String,
    unit_keys: Vec<String>,
    groups: Vec<CatalogGroup>,
    unit_groups: Vec<UiGroup>,
    constants: Constants,
    icon_paths: Vec<Vec<String>>,
    lord_options: Vec<LordOption>,
    agent_subtype_units: JsObject<AgentSubtypeUnit>,
    character_experience: CharacterExperience,
    parts: JsObject<UnitPartsInfo>,
    icon_load_plan: Vec<IconLoad>,
    stat_icons: Vec<StatIcon>,
    colour_lists: Vec<Arc<Vec<FactionColour>>>,
    unit_colour_lists: Vec<Option<usize>>,
}

fn read_u32(bytes: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?) as usize)
}

/// The cached model, if the file exists and matches `signature` and `app_version`.
pub fn load(path: &str, signature: &str, app_version: &str) -> Option<CachedModel> {
    let bytes = std::fs::read(path).ok()?;
    let header_len = read_u32(&bytes, 0)?;
    let header_end = 4usize.checked_add(header_len)?;
    let json = zstd_codec::decompress(bytes.get(4..header_end)?).ok()?;
    let header: HeaderIn = serde_json::from_slice(&json).ok()?;
    if header.magic != CACHE_MAGIC
        || header.version != CACHE_VERSION
        || header.signature != signature
        || header.app_version != app_version
        || header.icon_paths.len() != header.unit_keys.len()
        || header.unit_colour_lists.len() != header.unit_keys.len()
        || header.unit_colour_lists.iter().flatten().any(|&list| list >= header.colour_lists.len())
    {
        return None;
    }
    let count = read_u32(&bytes, header_end)?;
    if count != header.unit_keys.len() {
        return None;
    }
    let mut ranges = Vec::with_capacity(count);
    let mut offset = header_end.checked_add(4)?.checked_add(count.checked_mul(4)?)?;
    for i in 0..count {
        let len = read_u32(&bytes, header_end + 4 + i * 4)?;
        let end = offset.checked_add(len)?;
        if end > bytes.len() {
            return None;
        }
        ranges.push((offset, end));
        offset = end;
    }
    if offset != bytes.len() {
        return None;
    }
    let unit_index: HashMap<String, usize> =
        header.unit_keys.iter().enumerate().map(|(i, key)| (key.clone(), i)).collect();
    // A unit key twice would not survive the index: the file did not come from a build.
    if unit_index.len() != count {
        return None;
    }
    Some(CachedModel {
        built: Built {
            groups: header.groups,
            unit_groups: header.unit_groups,
            units: Vec::new(),
            unit_index,
            constants: header.constants,
            icon_paths: header.icon_paths,
            lord_options: header.lord_options,
            agent_subtype_units: header.agent_subtype_units,
            character_experience: header.character_experience,
        },
        units: PackedUnits {
            bytes,
            ranges,
            colour_lists: header.colour_lists,
            unit_colour_lists: header.unit_colour_lists,
        },
        parts: header.parts,
        icon_load_plan: header.icon_load_plan,
        stat_icons: header.stat_icons,
    })
}

/// Writes the cache (temp file + rename). `built` must hold its units.
pub fn save(
    path: &str,
    signature: &str,
    app_version: &str,
    built: &Built,
    parts: &JsObject<UnitPartsInfo>,
    icon_load_plan: &[IconLoad],
    stat_icons: &[StatIcon],
) -> Result<(), String> {
    // The builder shares one allocation per distinct list, so the pointer tells them apart.
    let mut colour_lists: Vec<&Arc<Vec<FactionColour>>> = Vec::new();
    let mut list_index: HashMap<*const Vec<FactionColour>, usize> = HashMap::new();
    let unit_colour_lists: Vec<Option<usize>> = built
        .units
        .iter()
        .map(|unit| {
            let list = unit.painter_variant_context.as_ref()?.faction_colours.as_ref()?;
            Some(*list_index.entry(Arc::as_ptr(list)).or_insert_with(|| {
                colour_lists.push(list);
                colour_lists.len() - 1
            }))
        })
        .collect();
    let header = HeaderOut {
        magic: CACHE_MAGIC,
        version: CACHE_VERSION,
        signature,
        app_version,
        unit_keys: built.units.iter().map(|u| u.key.as_str()).collect(),
        groups: &built.groups,
        unit_groups: &built.unit_groups,
        constants: &built.constants,
        icon_paths: &built.icon_paths,
        lord_options: &built.lord_options,
        agent_subtype_units: &built.agent_subtype_units,
        character_experience: &built.character_experience,
        parts,
        icon_load_plan,
        stat_icons,
        colour_lists,
        unit_colour_lists: &unit_colour_lists,
    };
    let header_json = serde_json::to_vec(&header).map_err(|e| e.to_string())?;
    let header_packed = zstd_codec::compress(&header_json, ZSTD_LEVEL)?;
    let mut blobs: Vec<Vec<u8>> = Vec::with_capacity(built.units.len());
    for unit in &built.units {
        let mut unit = unit.clone();
        if let Some(context) = unit.painter_variant_context.as_mut() {
            context.faction_colours = None;
        }
        let json = serde_json::to_vec(&unit).map_err(|e| e.to_string())?;
        blobs.push(zstd_codec::compress(&json, ZSTD_LEVEL)?);
    }
    let mut out: Vec<u8> = Vec::with_capacity(8 + header_packed.len() + blobs.len() * 4 + blobs.iter().map(Vec::len).sum::<usize>());
    out.extend_from_slice(&(header_packed.len() as u32).to_le_bytes());
    out.extend_from_slice(&header_packed);
    out.extend_from_slice(&(blobs.len() as u32).to_le_bytes());
    for blob in &blobs {
        out.extend_from_slice(&(blob.len() as u32).to_le_bytes());
    }
    for blob in &blobs {
        out.extend_from_slice(blob);
    }
    let target = Path::new(path);
    if let Some(parent) = target.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    static NEXT_TMP: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let tmp = format!("{path}.tmp-{}-{}", std::process::id(), NEXT_TMP.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    let written = std::fs::write(&tmp, &out).and_then(|()| std::fs::rename(&tmp, target));
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.to_string());
    }
    Ok(())
}
