//! `factionKeyedRows.ts`: sparse tables whose leading u32 is a campaign faction id.

use std::collections::{HashMap, HashSet};

use crate::bail;
use crate::edit::ids::{decode_u32, encode_u32, item_data};
use crate::error::Result;
use crate::tree::{Item, RecId, Tree};

pub const FACTION_KEYED_ROW_VERSIONS: [(&str, u8); 11] = [
    ("FACTION_CHARACTER_TAGS", 0),
    ("FACTION_STRATEGIC_THREAT_SCORE_PER_FACTION", 0),
    ("FACTION_COOKING_INFO", 3),
    ("FACTION_POOLED_RESOURCE_THRESHOLD_OPERATION_SETS", 0),
    ("FACTION_POOLED_RESOURCE_CONSTRAINT_EFFECTS", 0),
    ("FACTION_UNIT_LIST_ALLOWANCE_INFO", 0),
    ("FACTION_PROVINCE_GOVERNORSHIP_DATA", 0),
    ("FACTION_PLAGUE_COMPOSITION_DATA", 0),
    ("FACTION_AGENT_PLAGUE_DATA", 0),
    ("FACTION_PRISON", 0),
    ("FACTION_TRESPASS_PERMISSIONS", 0),
];

fn keyed_nodes(tree: &Tree) -> HashMap<String, Vec<RecId>> {
    let names: HashSet<&str> = FACTION_KEYED_ROW_VERSIONS.iter().map(|(n, _)| *n).collect();
    tree.find_records_by_name(tree.root, &names)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FactionKeyedRowsReport {
    pub removed: usize,
    pub remapped: usize,
}

/// `remapFactionKeyedRows`.
pub fn remap_faction_keyed_rows(
    tree: &mut Tree,
    source: &[u8],
    mapping: &HashMap<u32, u32>,
    removed_ids: &HashSet<u32>,
) -> Result<FactionKeyedRowsReport> {
    let mut report = FactionKeyedRowsReport::default();
    let by_name = keyed_nodes(tree);
    for (name, version) in FACTION_KEYED_ROW_VERSIONS {
        for &node in &by_name[name] {
            if tree.node(node).version != version {
                bail!("Unsupported {name} version {}.", tree.node(node).version);
            }
            let (groups, widths) = {
                let n = tree.node_mut(node);
                (std::mem::take(&mut n.groups), std::mem::take(&mut n.group_size_widths))
            };
            let mut kept_groups = Vec::with_capacity(groups.len());
            let mut kept_widths = Vec::with_capacity(groups.len());
            let mut seen: HashSet<u32> = HashSet::new();
            for (i, mut group) in groups.into_iter().enumerate() {
                let Some(owner_index) =
                    group.iter().position(|item| matches!(item, Item::Raw { .. } | Item::Bytes(_)))
                else {
                    bail!("{name} row has no leading faction ID.");
                };
                let (data, old, next_bytes) = {
                    let (buf, start, end) = item_data(&group[owner_index], source).unwrap();
                    let data = &buf[start..end];
                    let old = decode_u32(data, 0)?;
                    (data.to_vec(), old, ())
                };
                let _ = next_bytes;
                if !seen.insert(old.value) {
                    bail!("Duplicate faction-keyed row owner {} in {name}.", old.value);
                }
                if removed_ids.contains(&old.value) {
                    report.removed += 1;
                    continue;
                }
                let Some(&next) = mapping.get(&old.value) else {
                    bail!("Unknown faction-keyed row owner {} in {name}.", old.value);
                };
                if next != old.value {
                    let mut bytes = encode_u32(next).into_vec();
                    bytes.extend_from_slice(&data[old.width.min(data.len())..]);
                    group[owner_index] = Item::Bytes(bytes.into());
                    report.remapped += 1;
                }
                kept_groups.push(group);
                kept_widths.push(widths.get(i).copied().unwrap_or(0));
            }
            let n = tree.node_mut(node);
            n.groups = kept_groups;
            n.group_size_widths = kept_widths;
        }
    }
    Ok(report)
}

/// `validateFactionKeyedRows`.
pub fn validate_faction_keyed_rows(tree: &Tree, source: &[u8], maximum_faction_id: u32) -> Result<()> {
    let by_name = keyed_nodes(tree);
    for (name, version) in FACTION_KEYED_ROW_VERSIONS {
        for &node in &by_name[name] {
            if tree.node(node).version != version {
                bail!("Unsupported {name} version {}.", tree.node(node).version);
            }
            let mut seen: HashSet<u32> = HashSet::new();
            for group in &tree.node(node).groups {
                let Some((buf, start, _)) = group
                    .iter()
                    .find(|item| matches!(item, Item::Raw { .. } | Item::Bytes(_)))
                    .and_then(|item| item_data(item, source))
                else {
                    bail!("{name} owner missing.");
                };
                let id = decode_u32(buf, start)?.value;
                if id < 1 || id > maximum_faction_id || !seen.insert(id) {
                    bail!("Invalid faction-keyed row owner {id} in {name}.");
                }
            }
        }
    }
    Ok(())
}
