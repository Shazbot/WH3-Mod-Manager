//! `caiMobileDependents.ts`: beliefs and influence maps of mobiles removed from CAI_WORLD.

use std::collections::HashSet;

use crate::bail;
use crate::edit::cai_faction_ids::read_leading_values;
use crate::edit::ids::{decode_u32, encode_u32};
use crate::error::Result;
use crate::tree::{Item, RecId, Tree};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MobileDependents {
    pub beliefs_removed: usize,
    pub maps_removed: usize,
}

struct Row {
    basic: RecId,
    extended: RecId,
}

pub fn remove_cai_mobile_dependents(
    tree: &mut Tree,
    source: &[u8],
    removed_mobile_ids: &HashSet<i64>,
) -> Result<MobileDependents> {
    let mut beliefs_removed = 0;
    for pool in tree.find_records(tree.root, "CAI_BDI_POOL_BELIEFS") {
        let group_count = tree.node(pool).groups.len();
        for i in (0..group_count).rev() {
            let analysis = tree.body(&tree.node(pool).groups[i], "CAI_RESOURCE_MOBILE_MILITARY_STRENGTH_ANALYSIS");
            let id = match analysis {
                Some(analysis) => read_leading_values(tree, analysis, source, 1)?.first().map(|v| v.value),
                None => None,
            };
            match id {
                Some(id) if removed_mobile_ids.contains(&id) => {}
                _ => continue,
            }
            let node = tree.node_mut(pool);
            node.groups.remove(i);
            if i < node.group_size_widths.len() {
                node.group_size_widths.remove(i);
            }
            beliefs_removed += 1;
        }
    }
    if removed_mobile_ids.is_empty() {
        return Ok(MobileDependents { beliefs_removed, maps_removed: 0 });
    }
    let Some(manager) = tree.find_first_record(tree.root, "CAI_INFLUENCE_MAP_MANAGER").filter(|m| !tree.node(*m).groups.is_empty())
    else {
        bail!("Missing resource influence-map group.");
    };
    let mut rows: Vec<Row> = Vec::new();
    let mut all_values: Vec<Vec<(usize, usize, u32)>> = Vec::new();
    {
        let group = &tree.node(manager).groups[0];
        for i in 0..group.len() {
            let Item::Record(basic) = &group[i] else { continue };
            if !tree.is_named(*basic, "CAI_RESOURCE_INFLUENCE_MAP") {
                continue;
            }
            let raw = if i > 0 { group.get(i - 1) } else { None };
            let extended = group.get(i + 1);
            let (Some(Item::Raw { start, end }), Some(Item::Record(extended))) = (raw, extended) else {
                bail!("Resource influence-map key/basic/extended triplet is malformed.");
            };
            if !tree.is_named(*extended, "CAI_EXTENDED_RESOURCE_INFLUENCE_MAP") {
                bail!("Resource influence-map key/basic/extended triplet is malformed.");
            }
            let mut values = Vec::new();
            let mut at = *start;
            while at < *end {
                let value = decode_u32(source, at)?;
                let value_end = at + value.width;
                if value_end > *end {
                    bail!("Resource influence-map key exceeds raw span.");
                }
                values.push((at, value_end, value.value));
                at = value_end;
            }
            rows.push(Row { basic: *basic, extended: *extended });
            all_values.push(values);
        }
    }
    let first = all_values.first();
    let count = first.and_then(|v| v.len().checked_sub(2).map(|i| v[i]));
    match count {
        Some(count) if count.2 as usize == rows.len() => {
            let matches: Vec<usize> = (0..rows.len())
                .filter(|&r| match all_values[r].last() {
                    Some(last) => removed_mobile_ids.contains(&(last.2 as i64)),
                    None => false,
                })
                .collect();
            if matches.is_empty() {
                return Ok(MobileDependents { beliefs_removed, maps_removed: 0 });
            }
            let mut replacements: Vec<(usize, usize, Box<[u8]>)> =
                vec![(count.0, count.1, encode_u32(count.2 - matches.len() as u32))];
            for &r in &matches {
                let key = all_values[r].last().unwrap();
                replacements.push((key.0, key.1, Box::new([])));
            }
            let expected = replacements.len();
            if tree.replace_byte_ranges_in(manager, replacements)? != expected {
                bail!("Could not rewrite resource influence-map keys and count.");
            }
            let removed: HashSet<RecId> = matches.iter().flat_map(|&r| [rows[r].basic, rows[r].extended]).collect();
            tree.node_mut(manager).groups[0]
                .retain(|item| !matches!(item, Item::Record(id) if removed.contains(id)));
            Ok(MobileDependents { beliefs_removed, maps_removed: matches.len() })
        }
        _ => bail!("Resource influence-map count does not match its triplets."),
    }
}
