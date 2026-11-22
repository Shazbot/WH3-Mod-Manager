//! `caiTechnologies.ts`: CAI_TECHNOLOGY v0's first u32 is its owning research-tree BDI component.

use std::collections::HashSet;

use crate::bail;
use crate::edit::cai_faction_ids::read_leading_values;
use crate::error::Result;
use crate::tree::{Item, Tree};

fn tree_ids(tree: &Tree, source: &[u8]) -> Result<HashSet<i64>> {
    let mut ids = HashSet::new();
    for world in tree.find_records(tree.root, "CAI_WORLD_TECHNOLOGY_TREES") {
        for node in tree.find_records(world, "CAI_BDI_COMPONENT") {
            match read_leading_values(tree, node, source, 1)?.first() {
                Some(id) if !id.signed => {
                    ids.insert(id.value);
                }
                _ => bail!("AI research-tree component ID missing."),
            }
        }
    }
    Ok(ids)
}

fn parent_id(tree: &Tree, group: &[Item], source: &[u8]) -> Result<i64> {
    let row = match tree.body(group, "CAI_TECHNOLOGY") {
        Some(row) if tree.node(row).version == 0 => row,
        _ => bail!("Unsupported AI technology row."),
    };
    match read_leading_values(tree, row, source, 1)?.first() {
        Some(id) if !id.signed && id.value != 0 => Ok(id.value),
        _ => bail!("AI technology research-tree ID missing."),
    }
}

/// `removeOrphanCaiTechnologies`.
pub fn remove_orphan_cai_technologies(tree: &mut Tree, source: &[u8]) -> Result<usize> {
    let live = tree_ids(tree, source)?;
    let mut removed = 0;
    for world in tree.find_records(tree.root, "CAI_WORLD_TECHNOLOGIES") {
        removed += tree.filter_groups(world, |tree, group, _| Ok(!live.contains(&parent_id(tree, group, source)?)))?;
    }
    Ok(removed)
}

pub fn validate_cai_technology_trees(tree: &Tree, source: &[u8]) -> Result<()> {
    let live = tree_ids(tree, source)?;
    for world in tree.find_records(tree.root, "CAI_WORLD_TECHNOLOGIES") {
        for group in &tree.node(world).groups {
            let id = parent_id(tree, group, source)?;
            if !live.contains(&id) {
                bail!("AI technology references missing research tree {id}.");
            }
        }
    }
    Ok(())
}
