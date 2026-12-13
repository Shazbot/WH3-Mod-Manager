//! `removeFactions.ts`: remove a batch of factions from a startpos tree and remap the surviving ids.

use std::collections::{HashMap, HashSet};

use crate::bail;
use crate::cancel::checkpoint;
use crate::caab::{walk_nodes, RecordInfo, StringTables, Value, ValueKind, Visitor};
use crate::edit::cai_faction_ids::{collect_cai_faction_id_spans, read_leading_values};
use crate::edit::cai_military_force_slots::remove_cai_military_force_slots;
use crate::edit::cai_mobile_dependents::{remove_cai_mobile_dependents, MobileDependents};
use crate::edit::cai_mobile_references::{remove_cai_dependent_reference_arrays, remove_cai_mobile_references};
use crate::edit::cai_settlement_references::{remap_cai_settlement_references, CaiSettlementReport};
use crate::edit::cai_technologies::remove_orphan_cai_technologies;
use crate::edit::faction::{
    belief_slots, collect_cai_bdi_component_ids, collect_faction_keys, first_u32_in_group, first_u32_in_record,
    group_has_retained_bdi_component, item_references_key, pair_of, read_faction_belief_values, rewrite_leading_u32,
    rewrite_pair_ids,
};
use crate::edit::faction_id_spans::{collect_faction_array_id_spans, collect_indexed_faction_id_spans};
use crate::edit::faction_keyed_rows::{remap_faction_keyed_rows, FactionKeyedRowsReport};
use crate::edit::ids::{
    decode_u32, encode_ascii, encode_u32, extra_row_order, relationship_group_id, validate_faction_id_permutation,
    ExtraRowOrder, FACTION_ID_BASE, FACTION_INDEXED_RECORDS,
};
use crate::edit::province_faction_ids::remap_province_faction_owners;
use crate::edit::region_faction_ids::remap_region_faction_owners;
use crate::error::Result;
use crate::tree::{Item, RecId, Tree};

/// Faction key held by a region-ownership value (region owner or preview ownership), if `v` is one. Shared with
/// the collector so removal and detection cannot drift.
pub fn region_referenced_faction_key<'a>(v: &Value<'a>, stack: &[&str]) -> Option<&'a str> {
    let last = stack.last().copied();
    let region_reference = matches!(last, Some("REGION") | Some("BUILDING_BASE")) && stack.contains(&"REGIONS_ARRAY");
    let preview_ownership = last == Some("REGION_OWNERSHIPS") && stack.contains(&"REGION_OWNERSHIPS_BY_THEATRE");
    if v.kind != ValueKind::Ascii || !(region_reference || preview_ownership) {
        return None;
    }
    v.text.filter(|t| !t.is_empty())
}

/// `factionIdRemapping`: compact original campaign ids once, keeping the special id-1 participant.
pub fn faction_id_remapping(count: usize, removed_indices: &HashSet<usize>) -> HashMap<u32, u32> {
    let mut result = HashMap::new();
    result.insert(1u32, 1u32);
    let mut next = FACTION_ID_BASE;
    for i in 0..count {
        if !removed_indices.contains(&i) {
            result.insert(i as u32 + FACTION_ID_BASE, next);
            next += 1;
        }
    }
    result
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemoveFactionsReport {
    pub requested: Vec<String>,
    pub removed_keys: Vec<String>,
    pub absent_keys: Vec<String>,
    pub factions_before: usize,
    pub factions_after: usize,
    pub characters_removed: usize,
    pub mobiles_removed: usize,
    pub units_removed: usize,
    pub posts_removed: usize,
    pub mobile_dependents: MobileDependents,
    pub relationships_removed: usize,
    pub pairs_removed: usize,
    pub indexed_lists: Vec<(String, usize)>,
    pub faction_id_fields_remapped: usize,
    pub stances_removed: usize,
    pub managers_removed: usize,
    pub inactive_targets_without_manager: Vec<i64>,
    pub historical_maps_removed: usize,
    pub beliefs_removed: usize,
    pub family_removed: usize,
    pub names_removed: usize,
    pub components_removed: usize,
    pub mobile_references_removed: usize,
    pub dependent_references_removed: usize,
    pub ownership_rows_removed: usize,
    pub region_references_transferred: usize,
    pub region_owner_ids_remapped: usize,
    pub province_owner_ids_remapped: usize,
    pub faction_keyed_rows: FactionKeyedRowsReport,
    pub cai_settlement_references: CaiSettlementReport,
    pub cai_military_force_building_slots_removed: usize,
    pub cai_technologies_removed: usize,
    pub transfers: Vec<(String, String)>,
}

fn remove_historical_maps(tree: &mut Tree, source: &[u8], ids: &[i64]) -> Result<usize> {
    let Some(manager) = tree
        .find_first_record(tree.root, "CAI_INFLUENCE_MAP_MANAGER")
        .filter(|m| !tree.node(*m).groups.is_empty())
    else {
        bail!("Influence-map manager missing.");
    };
    let mut rows: Vec<(RecId, Vec<(usize, usize, u32)>)> = Vec::new();
    {
        let group = &tree.node(manager).groups[0];
        for (index, item) in group.iter().enumerate() {
            let Item::Record(id) = item else { continue };
            if !tree.is_named(*id, "CAI_HISTORICAL_INFLUENCE_MAP") {
                continue;
            }
            let Some(Item::Raw { start, end }) = (if index > 0 { group.get(index - 1) } else { None }) else {
                bail!("Historical key missing.");
            };
            let mut values = Vec::new();
            let mut at = *start;
            while at < *end {
                let v = decode_u32(source, at)?;
                let value_end = at + v.width;
                if value_end > *end {
                    bail!("Invalid historical key span.");
                }
                values.push((at, value_end, v.value));
                at = value_end;
            }
            rows.push((*id, values));
        }
    }
    let count = rows.first().and_then(|(_, v)| v.len().checked_sub(2).map(|i| v[i]));
    let count = match count {
        Some(count) if count.2 as usize == rows.len() => count,
        _ => bail!("Historical count mismatch."),
    };
    let matches: Vec<&(RecId, Vec<(usize, usize, u32)>)> = rows
        .iter()
        .filter(|(_, v)| v.last().map_or(false, |last| ids.contains(&(last.2 as i64))))
        .collect();
    if matches.len() != ids.len() {
        bail!("Expected {} historical maps, got {}.", ids.len(), matches.len());
    }
    let mut replacements: Vec<(usize, usize, Box<[u8]>)> =
        vec![(count.0, count.1, encode_u32(count.2 - matches.len() as u32))];
    for (_, values) in &matches {
        let k = values.last().unwrap();
        replacements.push((k.0, k.1, Box::new([])));
    }
    let expected = replacements.len();
    if tree.replace_byte_ranges_in(manager, replacements)? != expected {
        bail!("Historical map rewrite failed.");
    }
    let removed: HashSet<RecId> = matches.iter().map(|(id, _)| *id).collect();
    tree.node_mut(manager).groups[0].retain(|item| !matches!(item, Item::Record(id) if removed.contains(id)));
    Ok(matches.len())
}

struct MobileState {
    key: Option<u32>,
    force: Option<u32>,
    scalar: usize,
}

struct Walk<'a> {
    tables: &'a StringTables,
    keys: &'a [String],
    wanted: &'a HashSet<&'a str>,
    transfers: &'a HashMap<&'a str, &'a str>,
    forces: &'a HashSet<i64>,
    mobile: Option<MobileState>,
    mobile_keys: HashSet<i64>,
    region_replacements: Vec<(usize, usize, Box<[u8]>)>,
}

impl Visitor for Walk<'_> {
    fn record_start(&mut self, r: &RecordInfo, s: &[&str]) -> Result<()> {
        if r.name == "CAI_RESOURCE_MOBILE" && s.last().copied() == Some("CAI_WORLD_RESOURCE_MOBILES") {
            self.mobile = Some(MobileState { key: None, force: None, scalar: 0 });
        }
        Ok(())
    }

    fn value(&mut self, v: &Value, s: &[&str]) -> Result<()> {
        if let Some(mobile) = self.mobile.as_mut() {
            if s.last().copied() == Some("CAI_RESOURCE_MOBILE") && v.kind != ValueKind::Array {
                if v.kind == ValueKind::U32 {
                    if mobile.scalar == 0 {
                        mobile.key = Some(v.num);
                    }
                    if mobile.scalar == 9 {
                        mobile.force = Some(v.num);
                    }
                }
                mobile.scalar += 1;
            }
        }
        let Some(key) = region_referenced_faction_key(v, s) else { return Ok(()) };
        if !self.wanted.contains(key) {
            return Ok(());
        }
        let transfer = self.transfers.get(key).copied().filter(|t| !t.is_empty());
        let Some(transfer) = transfer.filter(|t| self.keys.iter().any(|k| k == t) && !self.wanted.contains(t)) else {
            bail!("Region of {key} requires a surviving transfer recipient.");
        };
        let Some(id) = self.tables.first_utf8_id_for_text(transfer) else {
            bail!("Transfer key {transfer} missing from string table.");
        };
        self.region_replacements.push((v.start, v.end, encode_ascii(id)));
        Ok(())
    }

    fn record_end(&mut self, r: &RecordInfo, _stack: &[&str]) -> Result<()> {
        if r.name == "CAI_RESOURCE_MOBILE" {
            if let Some(mobile) = self.mobile.take() {
                if let (Some(force), Some(key)) = (mobile.force, mobile.key) {
                    if self.forces.contains(&(force as i64)) {
                        self.mobile_keys.insert(key as i64);
                    }
                }
            }
        }
        Ok(())
    }
}

fn one(all: &HashMap<String, Vec<RecId>>, name: &str) -> Result<RecId> {
    match all.get(name).and_then(|v| v.first()) {
        Some(id) => Ok(*id),
        None => bail!("{name} missing."),
    }
}

fn index_of(keys: &[String], key: &str) -> Option<usize> {
    keys.iter().position(|k| k == key)
}

/// The same cleanup as single removal, with one id map and shared source scans.
pub fn remove_factions(
    source: &[u8],
    record_names_offset: usize,
    tables: &StringTables,
    tree: &mut Tree,
    faction_keys: &[String],
    transfers: &[(String, String)],
) -> Result<RemoveFactionsReport> {
    let mut requested: Vec<String> = Vec::new();
    for key in faction_keys {
        if !requested.contains(key) {
            requested.push(key.clone());
        }
    }
    let requested_set: HashSet<&str> = requested.iter().map(String::as_str).collect();
    let keys = collect_faction_keys(tree, source, tables)?;
    let before = keys.len();
    let removed_indices_list: Vec<usize> =
        keys.iter().enumerate().filter(|(_, k)| requested_set.contains(k.as_str())).map(|(i, _)| i).collect();
    let removed_indices: HashSet<usize> = removed_indices_list.iter().copied().collect();
    let removed_keys: Vec<String> = removed_indices_list.iter().map(|&i| keys[i].clone()).collect();
    if removed_indices.is_empty() {
        bail!("None of the requested factions are present.");
    }
    let remap = faction_id_remapping(before, &removed_indices);
    let removed_ids: HashSet<u32> = removed_indices.iter().map(|&i| i as u32 + FACTION_ID_BASE).collect();
    let wanted: HashSet<&str> = removed_keys.iter().map(String::as_str).collect();
    let string_ids: HashSet<u32> =
        tables.utf8_by_id.iter().filter(|(_, key)| wanted.contains(key.as_str())).map(|(id, _)| *id).collect();
    let transfer_map: HashMap<&str, &str> = transfers.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();

    checkpoint()?;
    let all = tree.index_by_name();
    let nodes = |name: &str| -> Vec<RecId> { all.get(name).cloned().unwrap_or_default() };
    let factions = one(&all, "FACTION_ARRAY")?;
    let world = one(&all, "CAI_WORLD_FACTIONS")?;
    let component_ids_before = collect_cai_bdi_component_ids(tree, tree.root, source)?;

    let world_row = |tree: &Tree, index: usize| -> Result<Vec<Item>> {
        match tree.node(world).groups.get(index) {
            Some(group) => Ok(group.clone()),
            None => bail!("Cannot read properties of undefined (reading 'find')"),
        }
    };
    let mut cai_owners: Vec<i64> = Vec::new();
    for &i in &removed_indices_list {
        let group = world_row(tree, i)?;
        let Some(id) = first_u32_in_record(tree, &group, "OWNED_DIRECT", source)? else {
            bail!("CAI faction owner missing at {i}.");
        };
        if !cai_owners.contains(&id) {
            cai_owners.push(id);
        }
    }
    if cai_owners.len() != removed_indices.len() {
        bail!("Duplicate CAI faction owners.");
    }
    let cai_owner_set: HashSet<i64> = cai_owners.iter().copied().collect();
    let mut cai_owner_transfers: HashMap<i64, i64> = HashMap::new();
    for (from, to) in transfers {
        let old_index = index_of(&keys, from);
        let recipient_index = index_of(&keys, to);
        let (Some(old_index), Some(recipient_index)) = (old_index, recipient_index) else {
            bail!("Invalid AI owner transfer {from} -> {to}.");
        };
        if wanted.contains(to.as_str()) {
            bail!("Invalid AI owner transfer {from} -> {to}.");
        }
        let owner = first_u32_in_record(tree, &world_row(tree, old_index)?, "OWNED_DIRECT", source)?;
        let recipient = first_u32_in_record(tree, &world_row(tree, recipient_index)?, "OWNED_DIRECT", source)?;
        let (Some(owner), Some(recipient)) = (owner, recipient) else {
            bail!("AI owner transfer key missing.");
        };
        cai_owner_transfers.insert(owner, recipient);
    }

    checkpoint()?;
    let mut characters: HashSet<i64> = HashSet::new();
    let mut forces: HashSet<i64> = HashSet::new();
    let mut units: HashSet<i64> = HashSet::new();
    let mut military_force_slots: HashSet<i64> = HashSet::new();
    for &i in &removed_indices_list {
        let Some(group) = tree.node(factions).groups.get(i) else {
            bail!("Cannot read properties of undefined (reading 'groups')");
        };
        for item in group {
            let Item::Record(item) = item else { continue };
            for (name, set) in [
                ("CHARACTER", &mut characters),
                ("MILITARY_FORCE", &mut forces),
                ("MILITARY_FORCE_SLOT", &mut military_force_slots),
                ("UNIT", &mut units),
            ] {
                for n in tree.find_records(*item, name) {
                    if let Some(v) = read_leading_values(tree, n, source, 1)?.first() {
                        set.insert(v.value);
                    }
                }
            }
        }
    }

    let mut walk = Walk {
        tables,
        keys: &keys,
        wanted: &wanted,
        transfers: &transfer_map,
        forces: &forces,
        mobile: None,
        mobile_keys: HashSet::new(),
        region_replacements: Vec::new(),
    };
    walk_nodes(source, record_names_offset, tables, &mut walk)?;
    checkpoint()?;
    let mobile_keys = std::mem::take(&mut walk.mobile_keys);
    let region_replacements = std::mem::take(&mut walk.region_replacements);
    drop(walk);
    let region_references_transferred = region_replacements.len();
    if !region_replacements.is_empty() {
        tree.replace_byte_ranges(region_replacements)?;
    }
    let mut owner_transfers: HashMap<u32, u32> = HashMap::new();
    for (from, to) in transfers {
        let old_index = index_of(&keys, from);
        let recipient_index = index_of(&keys, to);
        let (Some(old_index), Some(recipient_index)) = (old_index, recipient_index) else {
            bail!("Invalid region transfer {from} -> {to}.");
        };
        if wanted.contains(to.as_str()) {
            bail!("Invalid region transfer {from} -> {to}.");
        }
        owner_transfers.insert(old_index as u32 + FACTION_ID_BASE, recipient_index as u32 + FACTION_ID_BASE);
    }
    let region_owner_ids_remapped =
        remap_region_faction_owners(tree, source, record_names_offset, tables, &remap, &owner_transfers)?;
    let province_owner_ids_remapped =
        remap_province_faction_owners(tree, source, record_names_offset, tables, &remap, &owner_transfers)?;
    checkpoint()?;
    let faction_keyed_rows = remap_faction_keyed_rows(tree, source, &remap, &removed_ids)?;

    let world_characters = one(&all, "CAI_WORLD_CHARACTERS")?;
    let world_units = one(&all, "CAI_WORLD_UNITS")?;
    let mobiles = one(&all, "CAI_WORLD_RESOURCE_MOBILES")?;
    let characters_removed = tree.filter_groups(world_characters, |tree, g, _| {
        let Some(n) = tree.body(g, "CAI_CHARACTER") else { return Ok(false) };
        Ok(read_leading_values(tree, n, source, 4)?.get(3).map_or(false, |v| characters.contains(&v.value)))
    })?;

    let mut retained: HashSet<i64> = HashSet::new();
    let empty: HashSet<i64> = HashSet::new();
    for (container, name, id_slot, deleted) in [
        (world_characters, "CAI_CHARACTER", -1i64, &empty),
        (world_units, "CAI_UNIT", 1, &units),
        (mobiles, "CAI_RESOURCE_MOBILE", 0, &mobile_keys),
    ] {
        for g in &tree.node(container).groups {
            let Some(n) = tree.body(g, name) else { continue };
            let values = read_leading_values(tree, n, source, 32)?;
            if id_slot >= 0 && values.get(id_slot as usize).map_or(false, |v| deleted.contains(&v.value)) {
                continue;
            }
            for v in &values {
                if !v.signed && v.value > 0 {
                    retained.insert(v.value);
                }
            }
        }
    }

    checkpoint()?;
    let mobile_before = collect_cai_bdi_component_ids(tree, mobiles, source)?;
    let mobiles_removed = tree.filter_groups(mobiles, |tree, g, _| {
        let Some(n) = tree.body(g, "CAI_RESOURCE_MOBILE") else { return Ok(false) };
        let key = read_leading_values(tree, n, source, 1)?.first().map(|v| v.value);
        if !key.map_or(false, |k| mobile_keys.contains(&k)) {
            return Ok(false);
        }
        Ok(!group_has_retained_bdi_component(tree, g, source, &retained)?)
    })?;
    let units_removed = tree.filter_groups(world_units, |tree, g, _| {
        let Some(n) = tree.body(g, "CAI_UNIT") else { return Ok(false) };
        let id = read_leading_values(tree, n, source, 2)?.get(1).map(|v| v.value);
        if !id.map_or(false, |k| units.contains(&k)) {
            return Ok(false);
        }
        Ok(!group_has_retained_bdi_component(tree, g, source, &retained)?)
    })?;
    let posts = one(&all, "CAI_CHARACTER_POSTS")?;
    let posts_removed = tree.filter_groups(posts, |tree, g, _| {
        Ok(first_u32_in_record(tree, g, "OWNED_DIRECT", source)?.map_or(false, |id| cai_owner_set.contains(&id)))
    })?;
    checkpoint()?;
    let mobile_after = collect_cai_bdi_component_ids(tree, mobiles, source)?;
    let removed_mobiles: HashSet<i64> = mobile_before.difference(&mobile_after).copied().collect();
    let mobile_dependents = remove_cai_mobile_dependents(tree, source, &removed_mobiles)?;

    let mut explicit: Vec<(u32, usize, usize)> = Vec::new();
    explicit.extend(
        collect_faction_array_id_spans(source, record_names_offset, tables, before)?
            .iter()
            .map(|s| (s.value, s.start, s.end)),
    );
    explicit.extend(
        collect_indexed_faction_id_spans(source, record_names_offset, tables, before)?
            .iter()
            .map(|s| (s.value, s.start, s.end)),
    );
    explicit.extend(
        collect_cai_faction_id_spans(source, record_names_offset, tables)?.iter().map(|s| (s.value, s.start, s.end)),
    );

    let mut relationships_removed = 0;
    let faction_group_count = tree.node(factions).groups.len();
    checkpoint()?;
    for i in 0..faction_group_count {
        if removed_indices.contains(&i) {
            continue;
        }
        let Some(n) = tree.first_record(&tree.node(factions).groups[i]) else {
            bail!("Faction row missing.");
        };
        let Some(rel) = tree.find_first_record(n, "OLD_DIPLOMACY_RELATIONSHIP") else {
            bail!("Diplomacy row missing.");
        };
        relationships_removed +=
            tree.filter_groups(rel, |_, row, _| Ok(removed_ids.contains(&relationship_group_id(row, source)?)))?;
        let row_count = tree.node(rel).groups.len();
        for r in 0..row_count {
            let id = relationship_group_id(&tree.node(rel).groups[r], source)?;
            let Some(&next) = remap.get(&id) else {
                bail!("Unknown relationship faction {id}.");
            };
            if next != id {
                rewrite_leading_u32(&mut tree.node_mut(rel).groups[r], source, next)?;
            }
        }
    }

    let diplomacy = one(&all, "DIPLOMACY_MANAGER")?;
    let Some(pairwise) = tree.find_first_record(diplomacy, "DIPLOMACY_RELATIONSHIP") else {
        bail!("Cannot read properties of null (reading 'groups')");
    };
    let pairs_removed = tree.filter_groups(pairwise, |_, g, _| {
        let Some((a, b)) = pair_of(g, source)? else { bail!("Pair missing.") };
        Ok(removed_ids.contains(&a) || removed_ids.contains(&b))
    })?;
    let pair_count = tree.node(pairwise).groups.len();
    checkpoint()?;
    for g in 0..pair_count {
        let Some((pa, pb)) = pair_of(&tree.node(pairwise).groups[g], source)? else {
            bail!("Cannot read properties of null (reading 'a')");
        };
        let (Some(&a), Some(&b)) = (remap.get(&pa), remap.get(&pb)) else {
            bail!("Unknown pair faction ID.");
        };
        if a != pa || b != pb {
            rewrite_pair_ids(&mut tree.node_mut(pairwise).groups[g], source, a, b)?;
        }
    }

    checkpoint()?;
    let mut indexed_lists: Vec<(String, usize)> = Vec::new();
    for name in FACTION_INDEXED_RECORDS {
        if name == "CAI_FACTION_STRATEGIC_STANCE" || name == "CAI_BDI_COMPONENT_BLOCK_OWNS" {
            continue;
        }
        for n in nodes(name) {
            let group_count = tree.node(n).groups.len();
            if group_count == before || group_count == before + 1 {
                let leading = group_count == before + 1 && extra_row_order(name) == Some(ExtraRowOrder::Leading);
                let offset = if leading { 1 } else { 0 };
                tree.filter_groups(n, |_, _, i| Ok(i >= offset && removed_indices.contains(&(i - offset))))?;
                match indexed_lists.iter_mut().find(|(k, _)| k == name) {
                    Some(entry) => entry.1 += 1,
                    None => indexed_lists.push((name.to_string(), 1)),
                }
            }
        }
    }
    let mut stances_removed = 0;
    for n in nodes("CAI_FACTION_STRATEGIC_STANCE") {
        stances_removed += tree
            .filter_groups(n, |_, g, _| Ok(first_u32_in_group(g, source).map_or(false, |id| cai_owner_set.contains(&id))))?;
    }

    checkpoint()?;
    // Dormant/dummy factions have world rows but no interface manager.
    let interface_managers = one(&all, "CAI_INTERFACE_MANAGERS")?;
    let mut manager_owners: Vec<Option<i64>> = Vec::new();
    for group in &tree.node(interface_managers).groups {
        manager_owners.push(first_u32_in_record(tree, group, "CAI_FACTION_MANAGER", source)?);
    }
    let unique: HashSet<Option<i64>> = manager_owners.iter().copied().collect();
    if manager_owners.iter().any(|id| id.is_none()) || unique.len() != manager_owners.len() {
        bail!("Invalid or duplicate AI manager owner key.");
    }
    let existing_manager_owners: HashSet<i64> = manager_owners.iter().flatten().copied().collect();
    let inactive_targets_without_manager: Vec<i64> =
        cai_owners.iter().copied().filter(|id| !existing_manager_owners.contains(id)).collect();
    let managers_removed = tree.filter_groups(interface_managers, |tree, g, _| {
        Ok(first_u32_in_record(tree, g, "CAI_FACTION_MANAGER", source)?.map_or(false, |id| cai_owner_set.contains(&id)))
    })?;

    if let Some(&trade) = nodes("INTERNATIONAL_TRADE_ROUTES").first() {
        let ids = validate_faction_id_permutation(
            &tree.node(trade).groups,
            source,
            "INTERNATIONAL_TRADE_ROUTES",
            before,
        )?;
        tree.filter_groups(trade, |_, _, i| Ok(removed_ids.contains(&ids[i])))?;
        let group_total = tree.node(trade).groups.len();
        for g in 0..group_total {
            let Some(id) = first_u32_in_group(&tree.node(trade).groups[g], source) else {
                bail!("Cannot read properties of undefined (reading 'get')");
            };
            let id = id as u32;
            let Some(&next) = remap.get(&id) else {
                bail!("Could not locate a leading faction ID for rewriting.");
            };
            if id != next {
                rewrite_leading_u32(&mut tree.node_mut(trade).groups[g], source, next)?;
            }
        }
    }

    checkpoint()?;
    let mut replacements: Vec<(usize, usize, Box<[u8]>)> = Vec::new();
    for (value, start, end) in &explicit {
        if removed_ids.contains(value) || remap.get(value) == Some(value) {
            continue;
        }
        let Some(&id) = remap.get(value) else {
            bail!("Unknown faction ID {value}.");
        };
        replacements.push((*start, *end, encode_u32(id)));
    }
    let faction_id_fields_remapped = replacements.len();
    tree.replace_byte_ranges(replacements)?;
    let historical_maps_removed = remove_historical_maps(tree, source, &cai_owners)?;

    let mut beliefs_removed = 0;
    for pool in nodes("CAI_BDI_POOL_BELIEFS") {
        beliefs_removed += tree.filter_groups(pool, |tree, g, _| {
            let mut matched = false;
            for item in g {
                let Item::Record(n) = item else { continue };
                let Some(slots) = belief_slots(tree.name(*n)) else { continue };
                let limit = slots.iter().max().copied().unwrap() + 1;
                let vals = read_faction_belief_values(tree, *n, source, limit)?;
                if slots.iter().any(|&slot| vals.get(slot).map_or(false, |v| !v.signed && cai_owner_set.contains(&v.value))) {
                    matched = true;
                    break;
                }
            }
            if !matched {
                return Ok(false);
            }
            Ok(!group_has_retained_bdi_component(tree, g, source, &retained)?)
        })?;
    }

    let mut family_removed = 0;
    if let Some(&family) = nodes("FAMILY_TREE").first() {
        if !tree.node(family).groups.is_empty() {
            let count = read_leading_values(tree, family, source, 1)?.first().map(|v| v.value);
            let group = &tree.node(family).groups[0];
            let actual = group.iter().filter(|n| tree.record_named(n, "FAMILY_MEMBER").is_some()).count();
            if count != Some(actual as i64) {
                bail!("Family count mismatch.");
            }
            let kept: Vec<Item> = group
                .iter()
                .filter(|n| {
                    let remove =
                        tree.record_named(n, "FAMILY_MEMBER").is_some() && item_references_key(tree, n, source, &string_ids);
                    if remove {
                        family_removed += 1;
                    }
                    !remove
                })
                .cloned()
                .collect();
            tree.node_mut(family).groups[0] = kept;
            if family_removed > 0 {
                rewrite_leading_u32(&mut tree.node_mut(family).groups[0], source, (actual - family_removed) as u32)?;
            }
        }
    }
    let name_manager = nodes("CHARACTER_NAME_MANAGER").first().copied();
    let name_factions = name_manager.and_then(|m| tree.find_first_record(m, "FACTIONS"));
    let names_removed = match name_factions {
        Some(nf) => tree.filter_groups(nf, |tree, g, _| {
            Ok(g.iter().any(|n| item_references_key(tree, n, source, &string_ids)))
        })?,
        None => 0,
    };
    tree.filter_groups(factions, |_, _, i| Ok(removed_indices.contains(&i)))?;
    let cai_military_force_building_slots_removed = remove_cai_military_force_slots(tree, source, &military_force_slots)?;
    let cai_technologies_removed = remove_orphan_cai_technologies(tree, source)?;
    let after_components = collect_cai_bdi_component_ids(tree, tree.root, source)?;
    let removed_components: HashSet<i64> = component_ids_before.difference(&after_components).copied().collect();
    let cai_settlement_references = remap_cai_settlement_references(
        tree,
        source,
        record_names_offset,
        tables,
        &cai_owner_transfers,
        &removed_components,
    )?;
    let mobile_references_removed =
        remove_cai_mobile_references(tree, source, record_names_offset, tables, &removed_components)?;
    let dependent_references_removed =
        remove_cai_dependent_reference_arrays(tree, source, record_names_offset, tables, &removed_components)?;
    let mut ownership_rows_removed = 0;
    for n in tree.find_records(tree.root, "CAI_BDI_COMPONENT_BLOCK_OWNS") {
        ownership_rows_removed += tree.filter_groups(n, |_, g, _| {
            Ok(first_u32_in_group(g, source).map_or(false, |id| removed_components.contains(&id)))
        })?;
    }

    Ok(RemoveFactionsReport {
        requested: requested.clone(),
        removed_keys: removed_keys.clone(),
        absent_keys: requested.iter().filter(|k| !wanted.contains(k.as_str())).cloned().collect(),
        factions_before: before,
        factions_after: tree.node(factions).groups.len(),
        characters_removed,
        mobiles_removed,
        units_removed,
        posts_removed,
        mobile_dependents,
        relationships_removed,
        pairs_removed,
        indexed_lists,
        faction_id_fields_remapped,
        stances_removed,
        managers_removed,
        inactive_targets_without_manager,
        historical_maps_removed,
        beliefs_removed,
        family_removed,
        names_removed,
        components_removed: removed_components.len(),
        mobile_references_removed,
        dependent_references_removed,
        ownership_rows_removed,
        region_references_transferred,
        region_owner_ids_remapped,
        province_owner_ids_remapped,
        faction_keyed_rows,
        cai_settlement_references,
        cai_military_force_building_slots_removed,
        cai_technologies_removed,
        transfers: transfers.to_vec(),
    })
}
