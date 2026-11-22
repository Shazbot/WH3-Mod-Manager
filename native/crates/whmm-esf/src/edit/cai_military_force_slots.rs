//! `caiMilitaryForceSlots.ts`: CAI_BUILDING_SLOT v0 direct u32 slot 1 is a MILITARY_FORCE_SLOT id.

use std::collections::HashSet;

use crate::bail;
use crate::edit::cai_faction_ids::read_leading_values;
use crate::error::Result;
use crate::tree::{RecId, Tree};

pub fn remove_cai_military_force_slots(
    tree: &mut Tree,
    source: &[u8],
    removed_slot_ids: &HashSet<i64>,
) -> Result<usize> {
    let mut removed = 0;
    for world in tree.find_records(tree.root, "CAI_WORLD_BUILDING_SLOTS") {
        removed += tree.filter_groups(world, |tree, group, _| {
            let slot = match tree.body(group, "CAI_BUILDING_SLOT") {
                Some(slot) if tree.node(slot).version == 0 => slot,
                _ => bail!("Unsupported AI building-slot row."),
            };
            let values = read_leading_values(tree, slot, source, 3)?;
            if values.len() != 3 || values.iter().any(|v| v.signed) {
                bail!("Malformed AI building-slot campaign references.");
            }
            Ok(values[1].value != 0 && removed_slot_ids.contains(&values[1].value))
        })?;
    }
    Ok(removed)
}

pub fn validate_cai_military_force_slots(tree: &Tree, source: &[u8]) -> Result<()> {
    let mut live: HashSet<i64> = HashSet::new();
    for node in tree.find_records(tree.root, "MILITARY_FORCE_SLOT") {
        match read_leading_values(tree, node, source, 1)?.first() {
            Some(id) if !id.signed => {
                live.insert(id.value);
            }
            _ => bail!("Military-force slot ID missing."),
        }
    }
    for world in tree.find_records(tree.root, "CAI_WORLD_BUILDING_SLOTS") {
        for group in &tree.node(world).groups {
            let slot: RecId = match tree.body(group, "CAI_BUILDING_SLOT") {
                Some(slot) if tree.node(slot).version == 0 => slot,
                _ => bail!("Unsupported AI building-slot row."),
            };
            let values = read_leading_values(tree, slot, source, 2)?;
            match values.get(1) {
                Some(id) if !id.signed && (id.value == 0 || live.contains(&id.value)) => {}
                Some(id) => bail!("AI building slot references missing military-force slot {}.", id.value),
                None => bail!("AI building slot references missing military-force slot undefined."),
            }
        }
    }
    Ok(())
}
