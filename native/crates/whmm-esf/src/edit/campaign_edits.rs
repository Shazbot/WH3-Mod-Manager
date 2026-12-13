//! Port of `tools/esf/src/edit/applyCampaignEdits.ts`: map-panel edits (character moves, unit health and rank,
//! building swaps, diplomacy and region ownership transfers) applied to a campaign save, verified by re-extraction.
//!
//! The TypeScript walk structure is kept: baseline extract, `collect`, the edit loop building a replacement map and an
//! expected post-state, tree rewrite, write, re-extract and compare. Edits arrive as JSON text (`CampaignEdits`);
//! values are read with JavaScript's coercion rules where the TypeScript code relies on them.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};

use serde::de::{Deserialize, Deserializer, IgnoredAny, MapAccess, Visitor};
use serde_json::Value;

use crate::bail;
use crate::caab::{parse_tables_for, read_caab_header, StringTables};
use crate::campaign_state::{
    extract_campaign_state, extract_from_buffer, health_percent, is_region_key, CampaignState,
    OFF_MAP,
};
use crate::compressed::open_esf_buffer;
use crate::edit::campaign_collect::{
    collect, collect_garrison_references, id_list_width, Collected, FactionInfo, IdList, ListId, ProvinceManager,
    RegionInfo, Span, DIPLO_CODES_MARKER,
};
use crate::edit::ids::{encode_ascii, encode_u32};
use crate::error::{EsfError, Result};
use crate::js::{is_integer, js_num_str, js_round, nullish, num, prop, to_js_string, to_number, truthy};
use crate::recompress::repack_and_verify;
use crate::tree::{build_sparse_tree, build_tree, record_names_are_unique, Item, RecId, Tree};
use crate::cancel::checkpoint;
use crate::writer::{cauleb128_length, write_caab_buffer, write_cauleb128};

/// unit_experience_thresholds_tables `land_level_01..09`; rank 0 is 0 points.
pub const LAND_RANK_XP_THRESHOLDS: [u32; 10] = [0, 700, 1500, 2400, 3400, 4600, 7000, 10600, 15500, 22000];
const DIPLO_CODE_NON_AGGRESSION: u32 = 1659;
const DIPLO_CODE_TRADE: u32 = 4051;
const DIPLO_STANCES: [&str; 6] = ["neutral", "war", "military_allies", "defensive_allies", "master", "vassal"];
const DIPLO_FIELDS: [&str; 7] = ["mil_ally", "non_aggression", "trade", "war", "vassals", "mil_access", "def_ally"];
/// Fields stored as the stance string; a pair holds at most one.
const DIPLO_STANCE_FIELDS: [&str; 4] = ["war", "mil_ally", "def_ally", "vassals"];

#[derive(Debug, Clone, Copy, Default)]
pub struct ApplyOptions {
    /// Rewrite the file even when no edit applied.
    pub always_rewrite: bool,
    /// Diagnostics only: transfer a region to a faction without a province record in that province.
    pub allow_missing_province_manager: bool,
    /// Build the full record tree instead of the sparse one (the output is identical; tests compare the two).
    pub full_tree: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ApplyOutcome {
    /// The edited decompressed file, or None when the save is unchanged.
    pub buffer: Option<Vec<u8>>,
    pub applied: Vec<String>,
    pub skipped: Vec<String>,
}

/// The `{ applied, skipped }` JSON the native API returns.
pub fn result_json(applied: &[String], skipped: &[String]) -> String {
    serde_json::json!({ "applied": applied, "skipped": skipped }).to_string()
}

fn type_error(message: impl Into<String>) -> EsfError {
    EsfError(message.into())
}

/// `value.toLowerCase()` where TypeScript trusts the value to be a string.
fn lower(value: &Value, expression: &str) -> Result<String> {
    match value {
        Value::String(s) => Ok(s.to_lowercase()),
        _ => Err(type_error(format!("{expression}.toLowerCase is not a function"))),
    }
}

/// `(value ?? "").toLowerCase()`.
fn lower_or_empty(value: Option<&Value>, expression: &str) -> Result<String> {
    match nullish(value) {
        None => Ok(String::new()),
        Some(v) => lower(v, expression),
    }
}

fn json_str(value: Option<&Value>) -> Option<&str> {
    match value {
        Some(Value::String(s)) => Some(s),
        _ => None,
    }
}

fn json_f64(value: Option<&Value>) -> Option<f64> {
    match value {
        Some(Value::Number(n)) => Some(num(n)),
        _ => None,
    }
}

/// `array[index]` with an arbitrary JavaScript index value.
fn array_index(value: &Value, len: usize) -> Option<usize> {
    let index = match value {
        Value::Number(n) if is_integer(num(n)) && num(n) >= 0.0 => num(n) as usize,
        Value::String(s) => {
            let parsed: usize = s.parse().ok()?;
            if parsed.to_string() != *s {
                return None;
            }
            parsed
        }
        _ => return None,
    };
    (index < len).then_some(index)
}

/// Smallest array marker that holds every value.
fn encode_id_list(values: &[u32]) -> Box<[u8]> {
    let max = values.iter().copied().max().unwrap_or(0);
    let marker: u8 = if max < 0x100 {
        0x56
    } else if max < 0x10000 {
        0x57
    } else if max < 0x100_0000 {
        0x58
    } else {
        0x48
    };
    let width = id_list_width(marker).unwrap_or(4);
    let length = values.len() * width;
    let mut out: Vec<u8> = Vec::with_capacity(1 + cauleb128_length(length) + length);
    out.push(marker);
    write_cauleb128(&mut out, length, 0);
    for v in values {
        match width {
            3 => out.extend_from_slice(&[(*v >> 16) as u8, (*v >> 8) as u8, *v as u8]),
            1 => out.push(*v as u8),
            2 => out.extend_from_slice(&(*v as u16).to_le_bytes()),
            _ => out.extend_from_slice(&v.to_le_bytes()),
        }
    }
    out.into()
}

fn encode_u16(value: u32) -> Box<[u8]> {
    let b = (value as u16).to_le_bytes();
    Box::new([0x07, b[0], b[1]])
}

fn encode_f32(value: f64) -> Box<[u8]> {
    let b = (value as f32).to_le_bytes();
    Box::new([0x0a, b[0], b[1], b[2], b[3]])
}

fn encode_i32(value: i64) -> Result<Box<[u8]>> {
    if value < i32::MIN as i64 || value > i32::MAX as i64 {
        bail!(
            "The value of \"value\" is out of range. It must be >= -(2 ** 31) and < 2 ** 31. Received {}",
            value
        );
    }
    let b = (value as i32).to_le_bytes();
    Ok(Box::new([0x04, b[0], b[1], b[2], b[3]]))
}

fn encode_u32_array(values: &[u32]) -> Box<[u8]> {
    let length = values.len() * 4;
    let mut out = Vec::with_capacity(1 + cauleb128_length(length) + length);
    out.push(DIPLO_CODES_MARKER);
    write_cauleb128(&mut out, length, 0);
    for v in values {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.into()
}

fn encode_coord2d(x: f64, y: f64) -> Box<[u8]> {
    let (bx, by) = ((x as f32).to_le_bytes(), (y as f32).to_le_bytes());
    Box::new([0x0c, bx[0], bx[1], bx[2], bx[3], by[0], by[1], by[2], by[3]])
}

/// `encodeU32(value)` for a JavaScript number, which may not fit.
fn encode_u32_f64(value: f64) -> Result<Box<[u8]>> {
    if !(value >= 0.0 && value <= u32::MAX as f64 && value.trunc() == value) {
        bail!(
            "The value of \"value\" is out of range. It must be >= 0 and <= 4294967295. Received {}",
            js_num_str(value)
        );
    }
    Ok(encode_u32(value as u32))
}

fn linear_fit(xs: &[f64], ys: &[f64]) -> Option<(f64, f64)> {
    let n = xs.len();
    if n < 3 {
        return None;
    }
    let mx = xs.iter().fold(0.0, |s, v| s + v) / n as f64;
    let my = ys.iter().fold(0.0, |s, v| s + v) / n as f64;
    let mut sxy = 0.0;
    let mut sxx = 0.0;
    for i in 0..n {
        sxy += (xs[i] - mx) * (ys[i] - my);
        let d = xs[i] - mx;
        sxx += d * d;
    }
    if sxx == 0.0 {
        return None;
    }
    let a = sxy / sxx;
    Some((a, my - a * mx))
}

/// The chain key and level of a building key such as `wh_main_emp_barracks_3`: `/^(.*?)_(\d+)((?:_[a-z]+)?)$/`.
fn chain_of(key: &str) -> Option<(String, f64)> {
    let bytes = key.as_bytes();
    for (index, byte) in bytes.iter().enumerate() {
        if *byte != b'_' {
            continue;
        }
        let head = &key[..index];
        if head.contains(['\n', '\r', '\u{2028}', '\u{2029}']) {
            return None;
        }
        let rest = &bytes[index + 1..];
        let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
        if digits == 0 {
            continue;
        }
        let tail = &rest[digits..];
        let tail_ok = tail.is_empty()
            || (tail[0] == b'_' && tail.len() > 1 && tail[1..].iter().all(|b| b.is_ascii_lowercase()));
        if !tail_ok {
            continue;
        }
        let level: f64 = std::str::from_utf8(&rest[..digits]).ok()?.parse().ok()?;
        let suffix = std::str::from_utf8(tail).ok()?;
        return Some((format!("{head}_#{suffix}"), level));
    }
    None
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    CharacterArray,
    ArmyArray,
}

struct Move {
    from: usize,
    to: usize,
    kind: Kind,
    index: usize,
}

fn child_record(tree: &Tree, node: RecId, name: &str) -> Option<RecId> {
    for group in &tree.node(node).groups {
        for item in group {
            if let Item::Record(id) = item {
                if tree.is_named(*id, name) {
                    return Some(*id);
                }
            }
        }
    }
    None
}

/// Moves whole array elements between factions' CHARACTER_ARRAY / ARMY_ARRAY records (one group per element).
fn move_garrisons(tree: &mut Tree, moves: &[Move]) -> Result<()> {
    let missing = || type_error("Cannot read properties of undefined (reading 'groups')");
    let root = tree.root;
    let env = child_record(tree, root, "CAMPAIGN_ENV").ok_or_else(missing)?;
    let model = child_record(tree, env, "CAMPAIGN_MODEL").ok_or_else(missing)?;
    let world = child_record(tree, model, "WORLD").ok_or_else(missing)?;
    let faction_array = child_record(tree, world, "FACTION_ARRAY").ok_or_else(missing)?;
    let faction_node = |tree: &Tree, i: usize| -> Result<RecId> {
        let group = tree.node(faction_array).groups.get(i).ok_or_else(missing)?;
        tree.first_record(group).ok_or_else(missing)
    };
    // Group identity: (array record, index the group had when the arrays were first read).
    let mut identities: HashMap<RecId, Vec<(RecId, usize)>> = HashMap::new();
    struct Resolved {
        from_array: RecId,
        to_array: RecId,
        group: Vec<Item>,
        width: usize,
        id: (RecId, usize),
    }
    let name_of = |kind: Kind| match kind {
        Kind::CharacterArray => "CHARACTER_ARRAY",
        Kind::ArmyArray => "ARMY_ARRAY",
    };
    // Resolve every group first: removals shift indices.
    let mut resolved: Vec<Resolved> = Vec::new();
    for m in moves {
        let from_node = faction_node(tree, m.from)?;
        let to_node = faction_node(tree, m.to)?;
        let from_array = child_record(tree, from_node, name_of(m.kind)).ok_or_else(missing)?;
        let to_array = child_record(tree, to_node, name_of(m.kind)).ok_or_else(missing)?;
        identities
            .entry(from_array)
            .or_insert_with(|| (0..tree.node(from_array).groups.len()).map(|i| (from_array, i)).collect());
        identities
            .entry(to_array)
            .or_insert_with(|| (0..tree.node(to_array).groups.len()).map(|i| (to_array, i)).collect());
        let node = tree.node(from_array);
        let group = node.groups.get(m.index).cloned().unwrap_or_default();
        let width = node.group_size_widths.get(m.index).copied().unwrap_or(0);
        resolved.push(Resolved { from_array, to_array, group, width, id: (from_array, m.index) });
    }
    for r in resolved {
        let ids = identities.get_mut(&r.from_array).expect("resolved above");
        let at = ids.iter().position(|id| *id == r.id);
        let node = tree.node_mut(r.from_array);
        match at {
            Some(at) => {
                ids.remove(at);
                node.groups.remove(at);
                if at < node.group_size_widths.len() {
                    node.group_size_widths.remove(at);
                }
            }
            // `indexOf` found nothing, so `splice(-1, 1)` drops the last element.
            None => {
                ids.pop();
                node.groups.pop();
                node.group_size_widths.pop();
            }
        }
        // An array without elements has no groups at all, so an emptied source stays empty.
        identities.get_mut(&r.to_array).expect("resolved above").push(r.id);
        let node = tree.node_mut(r.to_array);
        node.groups.push(r.group);
        node.group_size_widths.push(r.width);
    }
    Ok(())
}

#[derive(Default)]
struct Strings {
    ids: HashMap<String, u32>,
    new: HashMap<String, u32>,
}

impl Strings {
    fn new(tables: &StringTables) -> Strings {
        let mut ids: HashMap<String, u32> = HashMap::new();
        let mut seen: HashSet<u32> = HashSet::new();
        // Map insertion order: first appearance of each id, final text.
        for (id, _) in &tables.utf8 {
            if seen.insert(*id) {
                if let Some(text) = tables.utf8_by_id.get(id) {
                    ids.entry(text.clone()).or_insert(*id);
                }
            }
        }
        Strings { ids, new: HashMap::new() }
    }

    /// `stringId(s)`: reuses an existing id or appends the text to the utf8 table.
    fn id(&mut self, tables: &mut StringTables, text: &str) -> u32 {
        if let Some(id) = self.ids.get(text).or_else(|| self.new.get(text)) {
            return *id;
        }
        let max = tables.utf8_by_id.keys().copied().max();
        let new_id = max.map_or(0, |m| m + 1);
        tables.utf8_by_id.insert(new_id, text.to_string());
        tables.utf8.push((new_id, text.to_string()));
        self.new.insert(text.to_string(), new_id);
        new_id
    }
}

/// Insertion-ordered set of diplomacy fields (a JavaScript `Set<string>`).
#[derive(Clone, Default)]
struct FieldSet(Vec<&'static str>);

impl FieldSet {
    fn has(&self, field: &str) -> bool {
        self.0.contains(&field)
    }
    fn add(&mut self, field: &'static str) {
        if !self.has(field) {
            self.0.push(field);
        }
    }
    fn delete(&mut self, field: &str) {
        self.0.retain(|f| *f != field);
    }
}

fn find_group(state: &CampaignState, faction_lower: &str) -> Option<usize> {
    state.faction_to_chars.iter().position(|g| g.faction.to_lowercase() == faction_lower)
}

struct Replacements(BTreeMap<usize, (usize, Box<[u8]>)>);

impl Replacements {
    fn put(&mut self, span: Span, data: Box<[u8]>) {
        self.0.insert(span.start, (span.end, data));
    }
}

fn remove_from(lists: &mut [IdList], to_write: &mut Vec<ListId>, list: Option<ListId>, id: f64) -> bool {
    let Some(list) = list else { return false };
    let Some(at) = lists[list].values.iter().position(|v| *v as f64 == id) else { return false };
    lists[list].values.remove(at);
    if !to_write.contains(&list) {
        to_write.push(list);
    }
    true
}

fn add_to(lists: &mut [IdList], to_write: &mut Vec<ListId>, list: Option<ListId>, id: f64, sorted: bool) -> bool {
    let Some(list) = list else { return false };
    if lists[list].values.iter().any(|v| *v as f64 == id) {
        return false;
    }
    let value = id as u32;
    let values = &mut lists[list].values;
    if sorted && values.windows(2).all(|w| w[0] <= w[1]) {
        let at = values.iter().position(|v| *v > value);
        values.insert(at.unwrap_or(values.len()), value);
    } else {
        values.push(value);
    }
    if !to_write.contains(&list) {
        to_write.push(list);
    }
    true
}

fn list_includes(lists: &[IdList], list: Option<ListId>, id: Option<f64>) -> bool {
    match (list, id) {
        (Some(list), Some(id)) => lists[list].values.iter().any(|v| *v as f64 == id),
        _ => false,
    }
}

fn index_of(items: &[f64], value: f64) -> Option<usize> {
    items.iter().position(|v| *v == value)
}

struct Found {
    faction: usize,
    character: usize,
    army: Option<usize>,
}

fn find_character(
    factions: &[FactionInfo],
    by_key: &HashMap<String, Vec<usize>>,
    families: &HashMap<u32, crate::edit::campaign_collect::FamilyEntry>,
    faction_key: Option<&Value>,
    id: Option<&Value>,
) -> Result<Option<Found>> {
    let key = lower_or_empty(faction_key, "(factionKey ?? \"\")")?;
    let wanted = json_f64(id);
    for &fi in by_key.get(&key).map(Vec::as_slice).unwrap_or(&[]) {
        let f = &factions[fi];
        for (ci, c) in f.chars.iter().enumerate() {
            let char_id = c.u32s.first().copied();
            let family_id = c.u32s.get(1).copied();
            let force_id = c.u32s.get(2).copied();
            if char_id.map(|v| v as f64) != wanted || char_id.is_none() {
                continue;
            }
            let char_id = char_id.unwrap();
            let member = family_id.and_then(|fid| families.get(&fid));
            let Some(member) = member else { return Ok(None) };
            if member.char_id != char_id || member.ty != c.ty || c.ty == "colonel" {
                return Ok(None);
            }
            if c.u32s.last().copied() != Some(0) {
                return Ok(None);
            }
            let army = force_id
                .filter(|v| *v != 0)
                .and_then(|force_id| f.forces.iter().position(|x| x.u32s.first() == Some(&force_id)))
                .or_else(|| f.forces.iter().position(|x| x.u32s.get(1) == Some(&char_id)));
            return Ok(Some(Found { faction: fi, character: ci, army }));
        }
    }
    Ok(None)
}

fn region_by_key(regions: &[RegionInfo]) -> HashMap<String, usize> {
    let mut map = HashMap::new();
    for (i, r) in regions.iter().enumerate() {
        if let Some(key) = r.strings.first() {
            if !key.is_empty() && is_region_key(key) {
                map.entry(key.to_lowercase()).or_insert(i);
            }
        }
    }
    map
}

/// `applyCampaignEditsToEsf` on a decompressed CAAB/CBAB file. Verifies by re-extracting the output.
pub fn apply_campaign_edits_to_esf(
    source: Cow<[u8]>,
    edits: &Edits,
    options: &ApplyOptions,
) -> Result<ApplyOutcome> {
    let header = read_caab_header(&source)?;
    let record_names_offset = header.record_names_offset as usize;
    let mut tables = parse_tables_for(&source, header.codec_id, record_names_offset)?;
    // `parseEsfDocument(source)`: rejects codecs other than CAAB and CBAB after the tables parsed.
    parse_esf_document_check(&source)?;
    checkpoint()?;
    let baseline = extract_campaign_state(&source, record_names_offset, &tables, None)?;
    checkpoint()?;
    let Collected {
        factions,
        families,
        regions,
        queue_building_counter,
        province_managers,
        cai,
        mut lists,
    } = collect(&source, record_names_offset, &tables)?;
    checkpoint()?;

    let mut applied: Vec<String> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();

    // Logical -> world fit over every on-map character.
    let (mut fit_x, mut fit_y, mut world_x, mut world_y) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for f in &factions {
        for c in &f.chars {
            if let Some((_, wx, wy)) = c.loco_coord {
                if c.loco_u16s.len() == 2 && c.loco_u16s.iter().all(|u| u.value != OFF_MAP) {
                    fit_x.push(c.loco_u16s[0].value as f64);
                    fit_y.push(c.loco_u16s[1].value as f64);
                    world_x.push(wx);
                    world_y.push(wy);
                }
            }
        }
    }
    let fx = linear_fit(&fit_x, &world_x);
    let fy = linear_fit(&fit_y, &world_y);

    let mut factions_by_key: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, f) in factions.iter().enumerate() {
        factions_by_key.entry(f.key.to_lowercase()).or_default().push(i);
    }

    // Expected post-state, built on a clone of the baseline.
    let mut expected: CampaignState = baseline.clone();
    drop(baseline);
    let mut replacements = Replacements(BTreeMap::new());
    let mut strings = Strings::new(&tables);
    let region_index = region_by_key(&regions);

    // Building level values per chain, read from the save's own buildings.
    let mut chain_values: HashMap<String, (f64, f64)> = HashMap::new();
    let mut exact_values: HashMap<String, f64> = HashMap::new();
    for r in &regions {
        for sl in &r.slots {
            let Some((_, building)) = &sl.building else { continue };
            if building.is_empty() || sl.base_floats.len() < 2 || sl.base_floats[0].value != sl.base_floats[1].value {
                continue;
            }
            let value = sl.base_floats[0].value;
            exact_values.insert(building.clone(), value);
            if let Some((chain, level)) = chain_of(building) {
                chain_values.entry(chain).or_insert((level, value));
            }
        }
    }
    let building_level_value = |key: &str| -> Option<f64> {
        if let Some(exact) = exact_values.get(key) {
            return Some(*exact);
        }
        let (chain, level) = chain_of(key)?;
        let (ref_level, ref_value) = chain_values.get(&chain)?;
        Some(ref_value + (level - ref_level))
    };
    let mut building_ids: u32 = 0;

    let mut lists_to_write: Vec<ListId> = Vec::new();
    let mut moves: Vec<Move> = Vec::new();
    struct GarrisonJob {
        force_id: u32,
        family_id: u32,
        old_key: String,
        new_key: String,
        old_id: u32,
        new_id: u32,
    }
    let mut garrison_jobs: Vec<GarrisonJob> = Vec::new();
    struct Transfer {
        region_id: u32,
        target_id: u32,
        force_id: u32,
        char_id: u32,
        from_index: usize,
        to_index: usize,
        pm: Option<f64>,
    }
    let mut transfers: Vec<Transfer> = Vec::new();
    let mut faction_index_by_id: HashMap<u32, usize> = HashMap::new();
    for (i, f) in factions.iter().enumerate() {
        if let Some(id) = f.id {
            faction_index_by_id.entry(id).or_insert(i);
        }
    }

    for (region_key, target) in &edits.ownership {
        let label_target = match target {
            Value::Null => "abandoned".to_string(),
            other => to_js_string(Some(other)),
        };
        let label = format!("Region {region_key} -> {label_target}");
        if matches!(target, Value::Null) {
            skipped.push(format!("{label}: abandoning a region cannot be written to saves (no verified encoding)."));
            continue;
        }
        let key_lower = region_key.to_lowercase();
        let region = region_index.get(&key_lower).map(|i| &regions[*i]);
        let expected_region = expected.regions.iter().position(|r| r.region.to_lowercase() == key_lower);
        let target_lower = lower(target, "target")?;
        let to_faction = factions_by_key.get(&target_lower).and_then(|v| v.first()).copied();
        let region_ok = match (region, expected_region) {
            (Some(r), Some(_)) => r.bools.get(1) != Some(&true) && r.u32s.len() >= 4,
            _ => false,
        };
        if !region_ok {
            skipped.push(format!("{label}: region not found, or it is abandoned."));
            continue;
        }
        let (region, expected_region) = (region.unwrap(), expected_region.unwrap());
        let Some(to_index) = to_faction else {
            skipped.push(format!("{label}: faction {} not found in the save.", to_js_string(Some(target))));
            continue;
        };
        let to_faction = &factions[to_index];
        let Some(to_id) = to_faction.id else {
            skipped.push(format!("{label}: faction {} not found in the save.", to_js_string(Some(target))));
            continue;
        };
        let region_id = region.u32s[0].value;
        let owner_id = region.u32s[3].value;
        let Some(&from_index) = faction_index_by_id.get(&owner_id) else {
            skipped.push(format!("{label}: the current owner (faction id {owner_id}) is not in the save."));
            continue;
        };
        if from_index == to_index {
            applied.push(format!("{label}: already owned by {}.", to_faction.key));
            continue;
        }
        let from = &factions[from_index];
        let owner_pm: Option<&ProvinceManager> = province_managers.iter().find(|pm| {
            pm.faction == owner_id as f64
                && list_includes(&lists, pm.regions, Some(region_id as f64))
        });
        let target_pm: Option<&ProvinceManager> = owner_pm.and_then(|owner_pm| {
            province_managers.iter().find(|pm| pm.province == owner_pm.province && pm.faction == to_id as f64)
        });
        let Some(owner_pm) = owner_pm.filter(|pm| pm.regions.is_some()) else {
            skipped.push(format!("{label}: no province record of {} lists the region.", from.key));
            continue;
        };
        let owner_regions = owner_pm.regions.unwrap();
        if lists[owner_regions].values.len() < 2 {
            skipped.push(format!(
                "{label}: it is {}'s only region in its province; the game would delete that province record.",
                from.key
            ));
            continue;
        }
        let target_has_regions = target_pm.map_or(false, |pm| pm.regions.is_some());
        if !target_has_regions && !options.allow_missing_province_manager {
            skipped.push(format!(
                "{label}: {} holds no region in this province, so the game would create a province manager with new AI components, which cannot be reproduced reliably.",
                to_faction.key
            ));
            continue;
        }
        // Garrison: the colonel CHARACTER and MILITARY_FORCE named by GARRISON_RESIDENCE move to the new owner.
        let garrison_force = region.garrison_force;
        let force_index = if garrison_force != 0.0 {
            from.forces.iter().position(|f| f.u32s.first().map(|v| *v as f64) == Some(garrison_force))
        } else {
            None
        };
        let force = force_index.map(|i| &from.forces[i]);
        let char_index = force.and_then(|force| {
            from.chars.iter().position(|c| c.u32s.first().copied() == force.u32s.get(1).copied())
        });
        let colonel = char_index.map(|i| &from.chars[i]);
        if garrison_force != 0.0 {
            let colonel_ok = match (force, colonel) {
                (Some(_), Some(colonel)) => {
                    colonel.ty == "colonel" && colonel.u32s.get(1).map_or(false, |f| families.contains_key(f))
                }
                _ => false,
            };
            if !colonel_ok {
                skipped.push(format!(
                    "{label}: the region's garrison force {} was not found among {}'s armies.",
                    js_num_str(garrison_force),
                    from.key
                ));
                continue;
            }
        }

        replacements.put(region.u32s[3].span, encode_u32(to_id));
        expected.regions[expected_region].faction = Some(to_faction.key.clone());
        remove_from(&mut lists, &mut lists_to_write, Some(owner_regions), region_id as f64);
        if let Some(target_regions) = target_pm.and_then(|pm| pm.regions) {
            add_to(&mut lists, &mut lists_to_write, Some(target_regions), region_id as f64, false);
        }
        let mut notes: Vec<&str> = Vec::new();
        // AI world: settlement owner, then (with the garrison) the garrison's mobile and character owners and lists.
        let to_cai = cai.faction_owners.get(to_index).copied();
        let from_cai = cai.faction_owners.get(from_index).copied();
        let settlement_at = index_of(&cai.settlement_regions, region_id as f64);
        if to_cai.is_some()
            && settlement_at.is_some()
            && cai.settlement_owners.get(settlement_at.unwrap()).map(|o| o.value) == from_cai
            && from_cai.is_some()
        {
            replacements.put(cai.settlement_owners[settlement_at.unwrap()].span, encode_u32_f64(to_cai.unwrap())?);
        } else {
            notes.push("AI settlement owner left unchanged");
        }
        let from_lists = cai.faction_lists.get(&(from_index as i64));
        let to_lists = cai.faction_lists.get(&(to_index as i64));
        let region_cai = index_of(&cai.region_of_region, region_id as f64).and_then(|i| cai.region_bdi.get(i).copied());
        let from_list0 = from_lists.and_then(|m| m.get(&0)).copied();
        let to_list0 = to_lists.and_then(|m| m.get(&0)).copied();
        if region_cai.is_some() && list_includes(&lists, from_list0, region_cai) && to_list0.is_some() {
            remove_from(&mut lists, &mut lists_to_write, from_list0, region_cai.unwrap());
            add_to(&mut lists, &mut lists_to_write, to_list0, region_cai.unwrap(), false);
        } else {
            notes.push("AI faction region list left unchanged");
        }
        let from_fp = cai.faction_provinces.iter().find(|fp| fp.0 == owner_pm.id);
        let to_fp = target_pm.and_then(|pm| cai.faction_provinces.iter().find(|fp| fp.0 == pm.id));
        if region_cai.is_some()
            && list_includes(&lists, from_fp.and_then(|fp| fp.1), region_cai)
            && to_fp.and_then(|fp| fp.1).is_some()
        {
            remove_from(&mut lists, &mut lists_to_write, from_fp.unwrap().1, region_cai.unwrap());
            add_to(&mut lists, &mut lists_to_write, to_fp.unwrap().1, region_cai.unwrap(), false);
        } else {
            notes.push("AI province lists left unchanged");
        }
        if let (Some(force), Some(colonel)) = (force, colonel) {
            let force_id = force.u32s.first().copied().map(|v| v as f64);
            let mobile_at = cai.mobiles.iter().position(|m| Some(m.1) == force_id);
            let char_at = colonel.u32s.first().and_then(|id| index_of(&cai.character_ids, *id as f64));
            if to_cai.is_some() && mobile_at.map_or(false, |i| i < cai.mobile_owners.len()) {
                replacements.put(cai.mobile_owners[mobile_at.unwrap()], encode_u32_f64(to_cai.unwrap())?);
            } else {
                notes.push("AI garrison force owner left unchanged");
            }
            if to_cai.is_some() && char_at.map_or(false, |i| i < cai.character_owners.len()) {
                replacements.put(cai.character_owners[char_at.unwrap()], encode_u32_f64(to_cai.unwrap())?);
            } else {
                notes.push("AI garrison character owner left unchanged");
            }
            let from3 = from_lists.and_then(|m| m.get(&3)).copied();
            let from4 = from_lists.and_then(|m| m.get(&4)).copied();
            let to3 = to_lists.and_then(|m| m.get(&3)).copied();
            let to4 = to_lists.and_then(|m| m.get(&4)).copied();
            let mobile_bdi = mobile_at.and_then(|i| cai.mobile_bdi.get(i).copied());
            let mobile_id = mobile_at.and_then(|i| cai.mobiles.get(i).map(|m| m.0));
            if mobile_at.is_some()
                && list_includes(&lists, from3, mobile_bdi)
                && list_includes(&lists, from4, mobile_id)
                && to3.is_some()
                && to4.is_some()
            {
                remove_from(&mut lists, &mut lists_to_write, from3, mobile_bdi.unwrap());
                remove_from(&mut lists, &mut lists_to_write, from4, mobile_id.unwrap());
                add_to(&mut lists, &mut lists_to_write, to3, mobile_bdi.unwrap(), true);
                add_to(&mut lists, &mut lists_to_write, to4, mobile_id.unwrap(), true);
            } else {
                notes.push("AI faction component lists left unchanged");
            }
            moves.push(Move { from: from_index, to: to_index, kind: Kind::CharacterArray, index: char_index.unwrap() });
            moves.push(Move { from: from_index, to: to_index, kind: Kind::ArmyArray, index: force_index.unwrap() });
            garrison_jobs.push(GarrisonJob {
                force_id: force.u32s[0],
                family_id: colonel.u32s[1],
                old_key: from.key.clone(),
                new_key: to_faction.key.clone(),
                old_id: owner_id,
                new_id: to_id,
            });
        }
        transfers.push(Transfer {
            region_id,
            target_id: to_id,
            force_id: force.map_or(0, |f| f.u32s.first().copied().unwrap_or(0)),
            char_id: colonel.map_or(0, |c| c.u32s.first().copied().unwrap_or(0)),
            from_index,
            to_index,
            pm: target_pm.map(|pm| pm.id),
        });
        applied.push(format!(
            "{label}: owner {} -> {}{}{}{}.",
            from.key,
            to_faction.key,
            if force.is_some() { ", garrison moved" } else { "" },
            if target_pm.is_some() { "" } else { ", province record not created (diagnostic mode)" },
            if notes.is_empty() { String::new() } else { format!(" ({})", notes.join("; ")) }
        ));
    }
    if !garrison_jobs.is_empty() {
        let force_ids: HashSet<u32> = garrison_jobs.iter().map(|j| j.force_id).collect();
        let family_ids: HashSet<u32> = garrison_jobs.iter().map(|j| j.family_id).collect();
        let (ascii, history) =
            collect_garrison_references(&source, record_names_offset, &tables, &force_ids, &family_ids)?;
        for a in &ascii {
            let job = garrison_jobs.iter().find(|j| {
                if a.owner >= 0 {
                    j.force_id as i64 == a.owner
                } else {
                    j.family_id as i64 == -a.owner
                }
            });
            if let Some(job) = job {
                if a.text == job.old_key {
                    let id = strings.id(&mut tables, &job.new_key);
                    replacements.put(a.span, encode_ascii(id));
                }
            }
        }
        for h in &history {
            let job = garrison_jobs.iter().find(|j| j.force_id as i64 == h.owner);
            if let Some(job) = job {
                if h.value == job.old_id {
                    replacements.put(h.span, encode_u32(job.new_id));
                }
            }
        }
    }
    for list in &lists_to_write {
        replacements.put(lists[*list].span, encode_id_list(&lists[*list].values));
    }

    let mut turn_cache: Option<f64> = None;
    let mut signing_turn = |turn: Option<&Value>| -> f64 {
        if turn_cache.is_none() {
            let mut highest: f64 = 1.0;
            for f in &factions {
                for d in &f.diplo {
                    highest = highest
                        .max(d.vassal_since.map_or(0.0, |s| s.value as f64))
                        .max(d.master_since.map_or(0.0, |s| s.value as f64));
                }
            }
            turn_cache = Some(match json_f64(turn) {
                Some(t) if is_integer(t) && t > 0.0 => t,
                _ => highest,
            });
        }
        turn_cache.unwrap()
    };

    let actions: &[Value] = match edits.get("actions") {
        Some(Value::Array(items)) => items,
        _ => return Err(type_error("edits.actions is not iterable")),
    };
    for action in actions {
        if matches!(action, Value::Null) {
            return Err(type_error("Cannot read properties of null (reading 'type')"));
        }
        let a = |key: &str| action.get(key);
        let type_str = json_str(a("type"));
        let label = match type_str {
            Some("update_character") => {
                format!("Character {} ({})", to_js_string(a("characterId")), to_js_string(a("faction")))
            }
            Some("update_unit") => format!(
                "Unit {} of character {} ({})",
                to_js_string(a("unitId")),
                to_js_string(a("characterId")),
                to_js_string(a("faction"))
            ),
            Some("set_building") => {
                format!("Building {} slot {}", to_js_string(a("region")), to_js_string(a("slotIndex")))
            }
            _ => to_js_string(a("type")),
        };

        if type_str == Some("update_character") && a("characterId").is_some() {
            let changes_default = Value::Object(Default::default());
            let changes = nullish(a("changes")).unwrap_or(&changes_default);
            let found = find_character(&factions, &factions_by_key, &families, a("faction"), a("characterId"))?;
            let faction_lower = lower_or_empty(a("faction"), "(action.faction ?? \"\")")?;
            let expected_char = find_group(&expected, &faction_lower).and_then(|g| {
                let id = json_f64(a("characterId"))?;
                expected.faction_to_chars[g].chars.iter().position(|c| c.id as f64 == id).map(|c| (g, c))
            });
            for field in ["rank", "subtype"] {
                if truthy(changes.get(field)) {
                    skipped.push(format!("{label}: {field} changes cannot be written to saves."));
                }
            }
            if truthy(changes.get("x")) || truthy(changes.get("y")) {
                let after_of = |field: &str, fallback: Option<u32>| -> f64 {
                    match nullish(prop(changes.get(field), "after")) {
                        Some(v) => to_number(Some(v)),
                        None => fallback.map_or(f64::NAN, |v| v as f64),
                    }
                };
                let current = expected_char.map(|(g, c)| &expected.faction_to_chars[g].chars[c]);
                let x = after_of("x", current.map(|c| c.x));
                let y = after_of("y", current.map(|c| c.y));
                let (Some(found), Some((g, c))) = (&found, expected_char) else {
                    skipped.push(format!("{label}: character not found in the save."));
                    continue;
                };
                let off = OFF_MAP as f64;
                if expected.faction_to_chars[g].chars[c].x == OFF_MAP || x == off || y == off {
                    skipped.push(format!("{label}: off-map characters cannot be moved."));
                } else if !is_integer(x) || !is_integer(y) || x < 0.0 || y < 0.0 || x > 65534.0 || y > 65534.0 {
                    skipped.push(format!("{label}: position ({}, {}) is out of range.", js_num_str(x), js_num_str(y)));
                } else {
                    let ch = &factions[found.faction].chars[found.character];
                    let reason: Option<&str> = match (fx, fy) {
                        (Some(fx), Some(fy)) => match ch.loco_coord {
                            Some((coord_span, cx, cy)) if ch.loco_u16s.len() >= 2 => {
                                let wx = fx.0 * x + fx.1;
                                let wy = fy.0 * y + fy.1;
                                replacements.put(ch.loco_u16s[0].span, encode_u16(x as u32));
                                replacements.put(ch.loco_u16s[1].span, encode_u16(y as u32));
                                replacements.put(coord_span, encode_coord2d(wx, wy));
                                let dx = wx - cx;
                                let dy = wy - cy;
                                for (bound_span, bx, by) in &ch.los {
                                    replacements.put(*bound_span, encode_coord2d(bx + dx, by + dy));
                                }
                                None
                            }
                            _ => Some("the character has no position record"),
                        },
                        _ => Some("the save has too few on-map characters to calibrate logical to world coordinates"),
                    };
                    match reason {
                        Some(reason) => skipped.push(format!("{label}: {reason}.")),
                        None => {
                            let expected_char = &mut expected.faction_to_chars[g].chars[c];
                            expected_char.x = x as u32;
                            expected_char.y = y as u32;
                            applied.push(format!("{label}: moved to ({}, {}).", js_num_str(x), js_num_str(y)));
                        }
                    }
                }
            }
            continue;
        }

        if type_str == Some("update_unit") && a("characterId").is_some() {
            let changes_default = Value::Object(Default::default());
            let changes = nullish(a("changes")).unwrap_or(&changes_default);
            let found = find_character(&factions, &factions_by_key, &families, a("faction"), a("characterId"))?;
            let unit_id = json_f64(a("unitId"));
            let unit = found.as_ref().and_then(|f| f.army.map(|army| (f.faction, army))).and_then(|(fi, army)| {
                factions[fi].forces[army].units.iter().find(|u| u.u32s.first().map(|v| *v as f64) == unit_id && unit_id.is_some())
            });
            let faction_lower = lower_or_empty(a("faction"), "(action.faction ?? \"\")")?;
            let expected_unit = find_group(&expected, &faction_lower).and_then(|g| {
                let id = json_f64(a("characterId"))?;
                let c = expected.faction_to_chars[g].chars.iter().position(|c| c.id as f64 == id)?;
                let units = expected.faction_to_chars[g].chars[c].units.as_ref()?;
                let uid = unit_id?;
                let u = units.iter().position(|u| u.id as f64 == uid)?;
                Some((g, c, u))
            });
            if truthy(changes.get("unit_key")) {
                skipped.push(format!("{label}: unit type changes cannot be written to saves."));
            }
            if truthy(changes.get("health")) || truthy(changes.get("xp")) {
                let (Some(unit), Some((g, c, u))) = (unit, expected_unit) else {
                    skipped.push(format!("{label}: unit not found in the save."));
                    continue;
                };
                if unit.u32s.len() < 5 {
                    skipped.push(format!("{label}: unit not found in the save."));
                    continue;
                }
                if truthy(changes.get("health")) {
                    let max = unit.u32s[2];
                    let target = to_number(prop(changes.get("health"), "after"));
                    if max == 0 || !target.is_finite() {
                        skipped.push(format!("{label}: health cannot be set."));
                    } else {
                        let current = js_round((max as f64 * target) / 100.0).max(0.0).min(max as f64) as u32;
                        replacements.put(unit.u32_spans[1], encode_u32(current));
                        expected.faction_to_chars[g].chars[c].units.as_mut().unwrap()[u].health =
                            health_percent(current, max);
                        applied.push(format!("{label}: health {current}/{max}."));
                    }
                }
                if truthy(changes.get("xp")) {
                    let after = prop(changes.get("xp"), "after");
                    let rank = to_number(after);
                    let current_rank = unit.rank.map_or(0u8, |r| r.value);
                    let current_xp = unit.u32s[4];
                    let threshold = LAND_RANK_XP_THRESHOLDS.get(current_rank as usize).copied();
                    if unit.rank.is_none() || !is_integer(rank) || rank < 0.0 || rank >= LAND_RANK_XP_THRESHOLDS.len() as f64 {
                        skipped.push(format!(
                            "{label}: rank {} has no known experience threshold.",
                            to_js_string(after)
                        ));
                    } else if Some(current_xp) != threshold
                        && !(current_rank == 0 && current_xp < LAND_RANK_XP_THRESHOLDS[1])
                    {
                        skipped.push(format!(
                            "{label}: the unit uses a non-standard experience threshold ({current_xp} points at rank {current_rank})."
                        ));
                    } else {
                        let rank = rank as usize;
                        replacements.put(unit.rank.unwrap().span, Box::new([0x06, rank as u8]));
                        replacements.put(unit.u32_spans[4], encode_u32(LAND_RANK_XP_THRESHOLDS[rank]));
                        expected.faction_to_chars[g].chars[c].units.as_mut().unwrap()[u].xp = rank as u8;
                        applied.push(format!("{label}: rank {rank} ({} xp).", LAND_RANK_XP_THRESHOLDS[rank]));
                    }
                }
            }
            continue;
        }

        if type_str == Some("set_building") && truthy(a("region")) && a("slotIndex").is_some() {
            let after = a("after");
            let before = a("before");
            let region_name = a("region").unwrap();
            let region_lower = lower(region_name, "action.region")?;
            let region = region_index.get(&region_lower).map(|i| &regions[*i]);
            let expected_region = expected.regions.iter().position(|r| r.region.to_lowercase() == region_lower);
            let (Some(region), Some(expected_region)) = (region, expected_region) else {
                skipped.push(format!("{label}: region not found or abandoned."));
                continue;
            };
            if expected.regions[expected_region].buildings.is_none() {
                skipped.push(format!("{label}: region not found or abandoned."));
                continue;
            }
            let slots: Vec<&crate::edit::campaign_collect::SlotInfo> = region
                .slots
                .iter()
                .filter(|s| s.strings.get(1).map_or(false, |v| !v.is_empty()) && s.strings.get(2).map_or(false, |v| !v.is_empty()))
                .collect();
            let slot_index = a("slotIndex").and_then(|v| array_index(v, slots.len()));
            let slot = slot_index.map(|i| slots[i]);
            let before_building = prop(before, "building");
            let after_building = prop(after, "building");
            let Some(slot) = slot.filter(|_| truthy(after) && truthy(before)) else {
                skipped.push(format!("{label}: slot not found."));
                continue;
            };
            let slot_index = slot_index.unwrap();
            if !truthy(before_building) || !truthy(after_building) {
                let starting = !truthy(before_building) && truthy(after_building);
                skipped.push(format!(
                    "{label}: {}.",
                    if starting {
                        "starting a building in an empty slot queues a construction item, costs and a treasury transaction, which cannot be reproduced"
                    } else {
                        "clearing a slot cannot be written to saves"
                    }
                ));
            } else if slot.building.as_ref().map_or(true, |(_, text)| Some(text.as_str()) != json_str(before_building)) {
                skipped.push(format!(
                    "{label}: the save holds \"{}\", not \"{}\".",
                    slot.building.as_ref().map_or("", |(_, text)| text.as_str()),
                    to_js_string(before_building)
                ));
            } else if json_str(prop(after, "type")) != Some(slot.strings[2].as_str())
                || json_str(prop(after, "template")) != Some(slot.strings[1].as_str())
            {
                skipped.push(format!("{label}: changing the slot type or template is not supported."));
            } else if slot.strings[2] == "primary" {
                skipped.push(format!(
                    "{label}: a primary building change also opens or closes settlement slots, which cannot be reproduced reliably."
                ));
            } else if slot.base_id.is_none() || slot.base_floats.len() < 2 || queue_building_counter.is_none() {
                skipped.push(format!("{label}: the slot's building record has an unexpected layout."));
            } else {
                let after_text = to_js_string(after_building);
                let level = building_level_value(&after_text);
                let Some(level) = level else {
                    skipped.push(format!(
                        "{label}: the level value of {after_text} cannot be derived from buildings in this save."
                    ));
                    continue;
                };
                let Some(after_str) = json_str(after_building) else {
                    return Err(type_error("The \"string\" argument must be of type string."));
                };
                // The game gives the replacing building a fresh id from the shared counter and sets both f32 level
                // values; the owner string and flags are unchanged.
                building_ids += 1;
                let id = strings.id(&mut tables, after_str);
                replacements.put(slot.building.as_ref().unwrap().0, encode_ascii(id));
                let counter = queue_building_counter.as_ref().unwrap().value;
                replacements.put(slot.base_id.unwrap().span, encode_u32(counter + building_ids - 1));
                for f in &slot.base_floats {
                    replacements.put(f.span, encode_f32(level));
                }
                if let Some(buildings) = expected.regions[expected_region].buildings.as_mut() {
                    if let Some(entry) = buildings.get_mut(slot_index) {
                        entry.building = after_str.to_string();
                    }
                }
                applied.push(format!("{label}: {} -> {}.", to_js_string(before_building), after_str));
            }
            continue;
        }

        let both = truthy(a("faction")) && truthy(a("targetFaction"));
        if matches!(type_str, Some("set_diplomacy") | Some("make_peace")) && both {
            let is_peace = type_str == Some("make_peace");
            let faction_str = to_js_string(a("faction"));
            let target_str = to_js_string(a("targetFaction"));
            let pair = format!("{} {} / {}", if is_peace { "Peace" } else { "Diplomacy" }, faction_str, target_str);
            let a_lower = lower(a("faction").unwrap(), "action.faction")?;
            let b_lower = lower(a("targetFaction").unwrap(), "action.targetFaction")?;
            let fa = factions_by_key.get(&a_lower).and_then(|v| v.first()).copied();
            let fb = factions_by_key.get(&b_lower).and_then(|v| v.first()).copied();
            let (Some(fa), Some(fb)) = (fa, fb) else {
                skipped.push(format!("{pair}: faction not found in the save."));
                continue;
            };
            let (a_info, b_info) = (&factions[fa], &factions[fb]);
            if fa == fb || a_info.id.is_none() || b_info.id.is_none() {
                skipped.push(format!("{pair}: faction not found in the save."));
                continue;
            }
            let (a_id, b_id) = (a_info.id.unwrap() as f64, b_info.id.unwrap() as f64);
            let expected_a = find_group(&expected, &a_info.key.to_lowercase());
            let expected_b = find_group(&expected, &b_info.key.to_lowercase());
            let block_ab = a_info.diplo.iter().find(|d| d.other == b_id);
            let block_ba = b_info.diplo.iter().find(|d| d.other == a_id);
            let (Some(block_ab), Some(block_ba)) = (block_ab, block_ba) else {
                skipped.push(format!("{pair}: the save has no relationship record for this pair."));
                continue;
            };
            // Wanted relation set of a -> b. make_peace only ends a war; set_diplomacy states the whole set.
            let stance_text = block_ab.stance.as_ref().map(|(_, t)| t.as_str());
            let mut current = FieldSet::default();
            if stance_text == Some("war") {
                current.add("war");
            }
            if stance_text == Some("military_allies") {
                current.add("mil_ally");
            }
            if stance_text == Some("defensive_allies") {
                current.add("def_ally");
            }
            if stance_text == Some("master") {
                current.add("vassals");
            }
            if block_ab.access.map(|s| s.value) == Some(-1) {
                current.add("mil_access");
            }
            if block_ab.codes.as_ref().map_or(false, |(_, v)| v.contains(&DIPLO_CODE_NON_AGGRESSION)) {
                current.add("non_aggression");
            }
            if block_ab.codes.as_ref().map_or(false, |(_, v)| v.contains(&DIPLO_CODE_TRADE)) {
                current.add("trade");
            }
            let mut wanted: FieldSet;
            if is_peace {
                wanted = current.clone();
                wanted.delete("war");
            } else {
                let known = |list: Option<&Value>| -> Option<Vec<&'static str>> {
                    let Some(Value::Array(items)) = list else { return None };
                    items
                        .iter()
                        .map(|item| match item {
                            Value::String(s) => DIPLO_FIELDS.iter().find(|f| **f == s.as_str()).copied(),
                            _ => None,
                        })
                        .collect()
                };
                let (Some(before), Some(after)) = (known(a("before")), known(a("after"))) else {
                    skipped.push(format!("{pair}: the change has no before/after relation lists."));
                    continue;
                };
                // Apply the before -> after difference on the save's own state.
                wanted = current.clone();
                for f in DIPLO_FIELDS {
                    if after.contains(&f) {
                        wanted.add(f);
                    } else if before.contains(&f) {
                        wanted.delete(f);
                    }
                }
                // Setting an exclusive stance replaces the one it was swapped from.
                let added: Vec<&str> =
                    DIPLO_STANCE_FIELDS.iter().copied().filter(|f| after.contains(f) && !before.contains(f)).collect();
                if added.len() == 1 {
                    for f in DIPLO_STANCE_FIELDS {
                        if f != added[0] {
                            wanted.delete(f);
                        }
                    }
                }
                if wanted.has("war") {
                    for f in ["non_aggression", "trade", "mil_access"] {
                        wanted.delete(f);
                    }
                }
            }
            if DIPLO_STANCE_FIELDS.iter().filter(|f| wanted.has(f)).count() > 1 {
                skipped.push(format!("{pair}: war, alliances and vassalage cannot be combined on one pair."));
                continue;
            }
            if stance_text == Some("vassal") {
                skipped.push(format!(
                    "{pair}: {} is the vassal of {}; edit the pair from the master's side.",
                    a_info.key, b_info.key
                ));
                continue;
            }
            let unknown_stance = [block_ab, block_ba]
                .into_iter()
                .find(|blk| blk.stance.as_ref().map_or(true, |(_, t)| !DIPLO_STANCES.contains(&t.as_str())));
            if let Some(blk) = unknown_stance {
                skipped.push(format!(
                    "{pair}: the pair has an unrecognised stance \"{}\".",
                    blk.stance.as_ref().map_or("", |(_, t)| t.as_str())
                ));
                continue;
            }
            if [block_ab, block_ba].iter().any(|blk| {
                blk.access.is_none() || blk.codes.is_none() || blk.vassal_since.is_none() || blk.master_since.is_none()
            }) {
                skipped.push(format!("{pair}: the pair's relationship record has an unexpected layout."));
                continue;
            }
            let stance_base = if wanted.has("war") {
                "war"
            } else if wanted.has("mil_ally") {
                "military_allies"
            } else if wanted.has("def_ally") {
                "defensive_allies"
            } else {
                "neutral"
            };
            let is_master = wanted.has("vassals");
            let mut changed = false;
            for (blk, role) in [(block_ab, "master"), (block_ba, "vassal")] {
                let stance = if is_master { role } else { stance_base };
                let (stance_span, stance_now) = blk.stance.as_ref().unwrap();
                if stance_now != stance {
                    let id = strings.id(&mut tables, stance);
                    replacements.put(*stance_span, encode_ascii(id));
                    changed = true;
                }
                // The signing turn is kept on both sides: [7] on the master's block, [6] on the vassal's.
                for (stamp, set) in [
                    (blk.master_since, is_master && role == "master"),
                    (blk.vassal_since, is_master && role == "vassal"),
                ] {
                    let Some(stamp) = stamp else { continue };
                    let target: f64 = if set {
                        if stamp.value > 0 {
                            stamp.value as f64
                        } else {
                            signing_turn(edits.get("turn"))
                        }
                    } else {
                        0.0
                    };
                    if stamp.value as f64 != target {
                        replacements.put(stamp.span, encode_i32(target as i64)?);
                        changed = true;
                    }
                }
                let access = blk.access.unwrap();
                if (access.value == -1) != wanted.has("mil_access") {
                    replacements.put(access.span, encode_i32(if wanted.has("mil_access") { -1 } else { 0 })?);
                    changed = true;
                }
                let (codes_span, original_codes) = blk.codes.as_ref().unwrap();
                let mut codes: Vec<u32> = original_codes.clone();
                let mut codes_changed = false;
                if codes.contains(&DIPLO_CODE_NON_AGGRESSION) != wanted.has("non_aggression") {
                    codes_changed = true;
                    if wanted.has("non_aggression") {
                        codes.push(DIPLO_CODE_NON_AGGRESSION);
                    } else {
                        codes.retain(|c| *c != DIPLO_CODE_NON_AGGRESSION);
                    }
                }
                if codes.contains(&DIPLO_CODE_TRADE) != wanted.has("trade") {
                    codes_changed = true;
                    if wanted.has("trade") {
                        codes.insert(0, DIPLO_CODE_TRADE);
                    } else {
                        codes.retain(|c| *c != DIPLO_CODE_TRADE);
                    }
                }
                if codes_changed {
                    replacements.put(*codes_span, encode_u32_array(&codes));
                    changed = true;
                }
            }
            if !changed {
                applied.push(format!("{pair}: already in the requested state."));
                continue;
            }
            for (group, other, is_first) in [(expected_a, &b_info.key, true), (expected_b, &a_info.key, false)] {
                let Some(group) = group else { continue };
                for f in ["war", "mil_ally", "def_ally", "mil_access", "non_aggression", "trade", "vassals"] {
                    // `vassals` lists the vassals of the master only; the other side shows nothing.
                    let mine = if f == "vassals" { wanted.has("vassals") && is_first } else { wanted.has(f) };
                    let list = expected.faction_to_chars[group].diplo.list_mut(f);
                    let other_lower = other.to_lowercase();
                    let index = list.iter().position(|k| k.to_lowercase() == other_lower);
                    if mine && index.is_none() {
                        list.push(other.clone());
                    } else if !mine {
                        if let Some(index) = index {
                            list.remove(index);
                        }
                    }
                }
            }
            applied.push(format!(
                "{pair}: {}.",
                if wanted.0.is_empty() { "no treaties".to_string() } else { wanted.0.join(", ") }
            ));
            continue;
        }

        let why = match type_str {
            Some("add_building_slot") => "adding a building slot cannot be written to saves yet.",
            Some("add_character") => "adding characters cannot be written to saves.",
            Some("remove_character") => "removing characters cannot be written to saves.",
            Some("add_unit") => "adding units cannot be written to saves.",
            Some("remove_unit") => "removing units cannot be written to saves.",
            Some("set_diplomacy") => "diplomacy needs faction and targetFaction.",
            Some("make_peace") => "peace needs faction and targetFaction.",
            Some("confederate") => "confederation cannot be written to saves.",
            _ => "unsupported action.",
        };
        let detail = if truthy(a("faction")) {
            format!(
                " ({}{})",
                to_js_string(a("faction")),
                if truthy(a("targetFaction")) { format!(" / {}", to_js_string(a("targetFaction"))) } else { String::new() }
            )
        } else {
            String::new()
        };
        skipped.push(format!("{}{}: {}", to_js_string(a("type")), detail, why));
    }

    if building_ids > 0 {
        if let Some(counter) = &queue_building_counter {
            replacements.put(counter.span, encode_u32(counter.value + building_ids));
        }
    }
    if replacements.0.is_empty() && !options.always_rewrite {
        return Ok(ApplyOutcome { buffer: None, applied, skipped });
    }

    checkpoint()?;
    // Only the records holding a replacement (and the arrays garrisons move between) are materialised: the other
    // ~3 million records of a large save stay raw bytes, which the writer copies verbatim.
    let mut root = if options.full_tree || !record_names_are_unique(&tables) {
        build_tree(&source, record_names_offset, &tables)?
    } else {
        let mut keep: Vec<usize> = replacements.0.keys().copied().collect();
        for m in &moves {
            for index in [m.from, m.to] {
                let faction = &factions[index];
                keep.extend(faction.char_array_start);
                keep.extend(faction.army_array_start);
            }
        }
        keep.sort_unstable();
        keep.dedup();
        build_sparse_tree(&source, record_names_offset, &tables, &keep)?
    };
    let list: Vec<(usize, usize, Box<[u8]>)> =
        std::mem::take(&mut replacements.0).into_iter().map(|(start, (end, data))| (start, end, data)).collect();
    root.replace_byte_ranges(list)?;
    if !moves.is_empty() {
        move_garrisons(&mut root, &moves)?;
    }
    let buffer = write_caab_buffer(&header, &tables, &mut root, &source)?;
    checkpoint()?;
    // The source, the tree and the collected spans are not needed any more; the expected state stays.
    drop(root);
    drop(source);
    drop((factions, families, regions, province_managers, cai, lists, garrison_jobs));

    verify_output(&buffer, &expected, &transfers.iter().map(|t| VerifyTransfer {
        region_id: t.region_id,
        target_id: t.target_id,
        force_id: t.force_id,
        char_id: t.char_id,
        from_index: t.from_index,
        to_index: t.to_index,
        pm: t.pm,
    }).collect::<Vec<_>>())?;
    Ok(ApplyOutcome { buffer: Some(buffer), applied, skipped })
}

struct VerifyTransfer {
    region_id: u32,
    target_id: u32,
    force_id: u32,
    char_id: u32,
    from_index: usize,
    to_index: usize,
    pm: Option<f64>,
}

fn parse_esf_document_check(buf: &[u8]) -> Result<()> {
    // Same codec check (and message) as `parseEsfDocument`; the tables were parsed by the caller already.
    if buf.len() < 4 {
        bail!("Invalid ESF file: missing codec id.");
    }
    let codec = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
    if codec != 0xabca && codec != 0xabcb {
        bail!("Unsupported ESF codec id 0x{codec:08x}. Supported: 0x0000abca (CAAB), 0x0000abcb (CBAB).");
    }
    Ok(())
}

/// Re-reads the output: exactly the applied edits may differ from the source.
fn verify_output(buffer: &[u8], expected: &CampaignState, transfers: &[VerifyTransfer]) -> Result<()> {
    let actual = extract_from_buffer(buffer, None)?;
    if actual.regions != expected.regions {
        bail!("Verification failed: re-extracted regions differ from the expected edit result.");
    }
    let no_diplo = |state: &CampaignState| -> Vec<(String, Vec<crate::campaign_state::StateCharacter>)> {
        state.faction_to_chars.iter().map(|f| (f.faction.clone(), f.chars.clone())).collect()
    };
    if no_diplo(&actual) != no_diplo(expected) {
        bail!("Verification failed: re-extracted characters differ from the expected edit result.");
    }
    if !transfers.is_empty() {
        let h2 = read_caab_header(buffer)?;
        let offset = h2.record_names_offset as usize;
        let t2 = parse_tables_for(buffer, h2.codec_id, offset)?;
        let out = collect(buffer, offset, &t2)?;
        for t in transfers {
            let fail = |what: &str| -> Result<()> {
                Err(EsfError(format!("Verification failed: {what} (region id {}).", t.region_id)))
            };
            let r = out.regions.iter().find(|x| x.u32s.first().map(|v| v.value) == Some(t.region_id));
            if r.and_then(|r| r.u32s.get(3)).map(|v| v.value) != Some(t.target_id) {
                fail("the region owner was not updated")?;
            }
            if out.province_managers.iter().any(|pm| {
                pm.faction != t.target_id as f64 && list_includes(&out.lists, pm.regions, Some(t.region_id as f64))
            }) {
                fail("a province record of another faction still lists the region")?;
            }
            if let Some(pm_id) = t.pm {
                let listed = out
                    .province_managers
                    .iter()
                    .find(|pm| pm.id == pm_id)
                    .map_or(false, |pm| list_includes(&out.lists, pm.regions, Some(t.region_id as f64)));
                if !listed {
                    fail("the new owner's province record does not list the region")?;
                }
            }
            if t.force_id != 0 {
                let has_force = |f: &FactionInfo| f.forces.iter().any(|x| x.u32s.first() == Some(&t.force_id));
                if !out.factions.get(t.to_index).map_or(false, has_force)
                    || out.factions.get(t.from_index).map_or(false, has_force)
                {
                    fail("the garrison force was not moved")?;
                }
                let has_char = |f: &FactionInfo| f.chars.iter().any(|c| c.u32s.first() == Some(&t.char_id));
                if !out.factions.get(t.to_index).map_or(false, has_char)
                    || out.factions.get(t.from_index).map_or(false, has_char)
                {
                    fail("the garrison character was not moved")?;
                }
            }
        }
    }
    let sort_diplo = |state: &CampaignState| -> Vec<(String, Vec<(&'static str, Vec<String>)>)> {
        state
            .faction_to_chars
            .iter()
            .map(|f| {
                (
                    f.faction.clone(),
                    f.diplo
                        .entries()
                        .iter()
                        .map(|(name, list)| {
                            let mut sorted = (*list).clone();
                            sorted.sort();
                            (*name, sorted)
                        })
                        .collect(),
                )
            })
            .collect()
    };
    if sort_diplo(&actual) != sort_diplo(expected) {
        bail!("Verification failed: re-extracted diplomacy differs from the expected edit result.");
    }
    Ok(())
}

/// `applyCampaignEdits`: apply, verify by re-extraction, repack and verify the stream. `buffer` is None when the
/// save is unchanged (the output is then the input file itself).
pub fn apply_campaign_edits(outer: &[u8], edits: &Edits, options: &ApplyOptions) -> Result<ApplyOutcome> {
    let opened = open_esf_buffer(outer)?;
    let was_compressed = opened.is_some();
    let source: Cow<[u8]> = match opened {
        Some(inner) => Cow::Owned(inner),
        None => Cow::Borrowed(outer),
    };
    checkpoint()?;
    let outcome = apply_campaign_edits_to_esf(source, edits, options)?;
    checkpoint()?;
    let Some(inner) = outcome.buffer else { return Ok(outcome) };
    let buffer = if was_compressed { repack_and_verify(outer, &inner)?.buffer } else { inner };
    checkpoint()?;
    Ok(ApplyOutcome { buffer: Some(buffer), applied: outcome.applied, skipped: outcome.skipped })
}

/// `CampaignEdits` parsed from the JSON the TypeScript caller serialised.
pub fn parse_edits(text: &str) -> Result<Edits> {
    let value: Value = serde_json::from_str(text).map_err(|e| EsfError(format!("Invalid JSON: {e}")))?;
    let ownership = match value.get("ownership") {
        Some(Value::Object(_)) => {
            let probe: OwnershipProbe = serde_json::from_str(text).map_err(|e| EsfError(format!("Invalid JSON: {e}")))?;
            probe.0
        }
        _ => Vec::new(),
    };
    Ok(Edits { value, ownership })
}

/// Parsed `CampaignEdits`. `serde_json` maps are sorted, so `ownership` (the one object whose order matters) is read
/// separately in `Object.entries` order.
#[derive(Debug, Clone)]
pub struct Edits {
    pub value: Value,
    /// `Object.entries(edits.ownership)`; empty unless `ownership` is an object.
    pub ownership: Vec<(String, Value)>,
}

impl Edits {
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.value.get(key)
    }
}

/// Reads only the top-level `ownership` object, keeping JavaScript's `Object.entries` order.
struct OwnershipProbe(Vec<(String, Value)>);

impl<'de> Deserialize<'de> for OwnershipProbe {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        struct Top;
        impl<'de> Visitor<'de> for Top {
            type Value = OwnershipProbe;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("an object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<Self::Value, A::Error> {
                let mut entries = Vec::new();
                while let Some(key) = map.next_key::<String>()? {
                    if key == "ownership" {
                        // A later duplicate replaces an earlier one, as in `JSON.parse`.
                        entries = map.next_value::<OrderedEntries>()?.0;
                    } else {
                        map.next_value::<IgnoredAny>()?;
                    }
                }
                Ok(OwnershipProbe(entries))
            }
        }
        deserializer.deserialize_map(Top)
    }
}

/// An object's entries in `Object.entries` order: canonical array-index keys ascending first, then the rest in
/// insertion order; a repeated key keeps its first position and its last value.
struct OrderedEntries(Vec<(String, Value)>);

impl<'de> Deserialize<'de> for OrderedEntries {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        struct Entries;
        impl<'de> Visitor<'de> for Entries {
            type Value = OrderedEntries;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("an object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<Self::Value, A::Error> {
                let mut entries: Vec<(String, Value)> = Vec::new();
                let mut positions: HashMap<String, usize> = HashMap::new();
                while let Some((key, value)) = map.next_entry::<String, Value>()? {
                    match positions.get(&key) {
                        Some(&at) => entries[at].1 = value,
                        None => {
                            positions.insert(key.clone(), entries.len());
                            entries.push((key, value));
                        }
                    }
                }
                let (mut indexed, rest): (Vec<_>, Vec<_>) =
                    entries.into_iter().partition(|(key, _)| array_index_key(key).is_some());
                indexed.sort_by_key(|(key, _)| array_index_key(key));
                indexed.extend(rest);
                Ok(OrderedEntries(indexed))
            }
        }
        deserializer.deserialize_map(Entries)
    }
}

/// A canonical array index (`"0"`, `"42"`; no leading zeros, below 2^32 - 1), which JavaScript orders first.
fn array_index_key(key: &str) -> Option<u32> {
    let parsed: u32 = key.parse().ok()?;
    (parsed != u32::MAX && parsed.to_string() == key).then_some(parsed)
}

#[cfg(test)]
mod order_tests {
    use super::*;

    fn keys(text: &str) -> Vec<String> {
        parse_edits(text).unwrap().ownership.into_iter().map(|(k, _)| k).collect()
    }

    #[test]
    fn ownership_uses_object_entries_order() {
        assert_eq!(
            keys(r#"{"ownership":{"b":1,"10":2,"a":3,"2":4,"01":5,"4294967295":6,"4294967294":7,"-1":8}}"#),
            ["2", "10", "4294967294", "b", "a", "01", "4294967295", "-1"]
        );
    }

    #[test]
    fn ownership_duplicate_key_keeps_first_position_and_last_value() {
        let edits = parse_edits(r#"{"ownership":{"b":1,"a":2,"b":3,"7":1,"7":9}}"#).unwrap();
        let entries: Vec<(&str, &Value)> = edits.ownership.iter().map(|(k, v)| (k.as_str(), v)).collect();
        assert_eq!(entries, [("7", &Value::from(9)), ("b", &Value::from(3)), ("a", &Value::from(2))]);
    }

    #[test]
    fn ownership_ignores_non_objects_and_other_fields() {
        assert!(keys(r#"{"ownership":null,"actions":[]}"#).is_empty());
        assert!(keys(r#"{"ownership":["x"]}"#).is_empty());
        assert_eq!(keys(r#"{"actions":[{"ownership":{"z":1}}],"ownership":{"y":1,"x":2}}"#), ["y", "x"]);
        assert!(parse_edits("{\"a\":}").is_err());
    }
}
