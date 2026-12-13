//! `verifyRemoval.ts`: structural validation of a rewritten startpos after faction removal.

use std::collections::HashSet;

use crate::bail;
use crate::cancel::checkpoint;
use crate::caab::{parse_tables_for, read_caab_header, walk_nodes, Value, ValueKind, Visitor};
use crate::edit::cai_faction_ids::collect_cai_faction_id_spans;
use crate::edit::cai_military_force_slots::validate_cai_military_force_slots;
use crate::edit::cai_mobile_references::validate_cai_mobile_references;
use crate::edit::cai_settlement_references::validate_cai_settlement_owners;
use crate::edit::cai_technologies::validate_cai_technology_trees;
use crate::edit::faction::{collect_faction_keys, validate_cai_faction_belief_references};
use crate::edit::faction_id_spans::{collect_faction_array_id_spans, collect_indexed_faction_id_spans};
use crate::edit::faction_keyed_rows::validate_faction_keyed_rows;
use crate::edit::ids::{relationship_group_id, validate_faction_id_permutation, FACTION_ID_BASE};
use crate::edit::province_faction_ids::collect_province_faction_owners;
use crate::edit::region_faction_ids::collect_region_faction_owners;
use crate::error::Result;
use crate::tree::build_tree;

struct RemovedReferences<'a> {
    removed: &'a HashSet<String>,
}

impl Visitor for RemovedReferences<'_> {
    fn value(&mut self, value: &Value, stack: &[&str]) -> Result<()> {
        if value.kind != ValueKind::Ascii {
            return Ok(());
        }
        if let Some(key) = value.text.filter(|t| !t.is_empty()) {
            if self.removed.contains(&key.to_lowercase()) {
                bail!("Unresolved reference to {key}: {}", stack.join("/"));
            }
        }
        Ok(())
    }
}

/// `verify`: throws the first structural problem found in `inner`.
pub fn verify(inner: &[u8], removed_keys: &[String], expected_count: usize) -> Result<()> {
    let header = read_caab_header(inner)?;
    let offset = header.record_names_offset as usize;
    let tables = parse_tables_for(inner, header.codec_id, offset)?;
    let tree = build_tree(inner, offset, &tables)?;
    checkpoint()?;
    let keys = collect_faction_keys(&tree, inner, &tables)?;
    if keys.len() != expected_count {
        bail!("Expected {expected_count} factions, found {}.", keys.len());
    }
    let removed: HashSet<String> = removed_keys.iter().map(|k| k.to_lowercase()).collect();
    if keys.iter().any(|k| removed.contains(&k.to_lowercase())) {
        bail!("A removed faction remains in FACTION_ARRAY.");
    }
    walk_nodes(inner, offset, &tables, &mut RemovedReferences { removed: &removed })?;
    checkpoint()?;

    let max_id = keys.len() as u32 + FACTION_ID_BASE - 1;
    for region in collect_region_faction_owners(inner, offset, &tables)? {
        if region.owner_id > max_id {
            bail!(
                "Region {} has out-of-range owner faction {}.",
                region.region_key.as_deref().unwrap_or("null"),
                region.owner_id
            );
        }
    }
    for province in collect_province_faction_owners(inner, offset, &tables)? {
        if province.owner_id > max_id {
            bail!("Province {} has out-of-range faction {}.", province.province_id, province.owner_id);
        }
    }
    validate_faction_keyed_rows(&tree, inner, max_id)?;
    validate_cai_mobile_references(inner, offset, &tables)?;
    validate_cai_settlement_owners(inner, offset, &tables)?;
    validate_cai_military_force_slots(&tree, inner)?;
    validate_cai_technology_trees(&tree, inner)?;
    validate_cai_faction_belief_references(&tree, inner)?;
    let Some(faction_array) = tree.find_first_record(tree.root, "FACTION_ARRAY") else {
        bail!("FACTION_ARRAY missing after write.");
    };
    collect_faction_array_id_spans(inner, offset, &tables, keys.len())?;
    collect_indexed_faction_id_spans(inner, offset, &tables, keys.len())?;
    if let Some(trade_routes) = tree.find_first_record(tree.root, "INTERNATIONAL_TRADE_ROUTES") {
        validate_faction_id_permutation(&tree.node(trade_routes).groups, inner, "INTERNATIONAL_TRADE_ROUTES", keys.len())?;
    }
    for (index, group) in tree.node(faction_array).groups.iter().enumerate() {
        let Some(record) = tree.first_record(group) else {
            bail!("Faction {index} record missing after write.");
        };
        let Some(relationship) = tree.find_first_record(record, "OLD_DIPLOMACY_RELATIONSHIP") else {
            bail!("Faction {} has no diplomacy relationships.", keys[index]);
        };
        let rows = &tree.node(relationship).groups;
        let ids = rows.iter().map(|g| relationship_group_id(g, inner)).collect::<Result<Vec<_>>>()?;
        let expected_ids: Vec<u32> = (0..keys.len() as u32)
            .map(|i| i + FACTION_ID_BASE)
            .filter(|id| *id != index as u32 + FACTION_ID_BASE)
            .collect();
        if ids != expected_ids {
            bail!("Faction {} has an incomplete or misordered diplomacy row.", keys[index]);
        }
    }

    let manager = tree.find_first_record(tree.root, "DIPLOMACY_MANAGER");
    let pairwise = manager.and_then(|m| tree.find_first_record(m, "DIPLOMACY_RELATIONSHIP"));
    let Some(pairwise) = pairwise else {
        bail!("Pairwise diplomacy missing after write.");
    };
    let expected_pairs = (keys.len() * (keys.len() + 1)) / 2;
    let pair_groups = tree.node(pairwise).groups.len();
    if pair_groups != expected_pairs {
        bail!("Pairwise diplomacy has {pair_groups} entries; expected {expected_pairs}.");
    }

    let Some(world_factions) = tree.find_first_record(tree.root, "CAI_WORLD_FACTIONS") else {
        bail!("CAI_WORLD_FACTIONS missing after write.");
    };
    let world_rows = tree.node(world_factions).groups.len();
    if world_rows != keys.len() && world_rows != keys.len() + 1 {
        bail!("CAI_WORLD_FACTIONS has {world_rows} rows for {} factions.", keys.len());
    }
    let cai_ids = collect_cai_faction_id_spans(inner, offset, &tables)?;
    let mut expected: Vec<u32> = (0..keys.len() as u32).map(|i| i + FACTION_ID_BASE).collect();
    if world_rows == keys.len() + 1 {
        expected.push(1);
    }
    if cai_ids.len() != expected.len() || cai_ids.iter().zip(&expected).any(|(row, e)| row.value != *e) {
        // `findIndex` over the actual rows; -1 when only the lengths differ.
        let mismatch: i64 = cai_ids
            .iter()
            .enumerate()
            .find(|(i, row)| expected.get(*i).map_or(true, |e| row.value != *e))
            .map_or(-1, |(i, _)| i as i64);
        bail!("CAI_WORLD_FACTIONS faction IDs are incomplete or misordered at row {mismatch}.");
    }
    Ok(())
}
