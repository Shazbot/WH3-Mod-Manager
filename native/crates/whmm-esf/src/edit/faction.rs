//! The helpers of `removeFaction.ts` that batch removal and verification use.

use std::collections::HashSet;

use crate::bail;
use crate::caab::{read_u32_le, StringTables};
use crate::edit::cai_faction_ids::{read_leading_values, read_leading_values_in_group, ValuePosition};
use crate::edit::ids::{decode_u32, encode_u32, item_data};
use crate::error::Result;
use crate::tree::{Item, RecId, Tree};

fn faction_key_of(tree: &Tree, record: RecId, source: &[u8], tables: &StringTables) -> Result<Option<String>> {
    let Some(group) = tree.node(record).groups.first() else { return Ok(None) };
    for item in group {
        let Item::Raw { start, end } = item else { continue };
        let mut offset = *start;
        while offset + 5 <= *end {
            if source[offset] == 0x0f {
                let text = tables.utf8_by_id.get(&read_u32_le(source, offset + 1)?);
                if let Some(text) = text.filter(|t| !t.is_empty()) {
                    return Ok(Some(text.clone()));
                }
            }
            offset += 1;
        }
    }
    Ok(None)
}

/// `collectFactionKeys`: the key of every FACTION_ARRAY row, in order.
pub fn collect_faction_keys(tree: &Tree, source: &[u8], tables: &StringTables) -> Result<Vec<String>> {
    let Some(faction_array) = tree.find_first_record(tree.root, "FACTION_ARRAY") else {
        bail!("FACTION_ARRAY not found.");
    };
    let mut keys = Vec::new();
    for (index, group) in tree.node(faction_array).groups.iter().enumerate() {
        let key = match tree.first_record(group) {
            Some(record) => faction_key_of(tree, record, source, tables)?,
            None => None,
        };
        match key {
            Some(key) => keys.push(key),
            None => bail!("Could not read the faction key at FACTION_ARRAY index {index}."),
        }
    }
    Ok(keys)
}

/// `pairOf`: the two leading faction ids of a pairwise diplomacy group.
pub fn pair_of(group: &[Item], source: &[u8]) -> Result<Option<(u32, u32)>> {
    let Some(first) = group.first() else { return Ok(None) };
    let Some((buf, start, _)) = item_data(first, source) else { return Ok(None) };
    let a = decode_u32(buf, start)?;
    let b = decode_u32(buf, start + a.width)?;
    Ok(Some((a.value, b.value)))
}

fn slice_from(buf: &[u8], from: usize, to: usize) -> &[u8] {
    let to = to.min(buf.len());
    &buf[from.min(to)..to]
}

/// `rewriteLeadingU32`.
pub fn rewrite_leading_u32(group: &mut [Item], source: &[u8], value: u32) -> Result<()> {
    let Some((buf, start, end)) = group.first().and_then(|first| item_data(first, source)) else {
        bail!("Could not locate a leading faction ID for rewriting.");
    };
    let old = decode_u32(buf, start)?;
    let mut bytes = encode_u32(value).into_vec();
    bytes.extend_from_slice(slice_from(buf, start + old.width, end));
    group[0] = Item::Bytes(bytes.into());
    Ok(())
}

/// `rewritePairIds`.
pub fn rewrite_pair_ids(group: &mut [Item], source: &[u8], a_value: u32, b_value: u32) -> Result<()> {
    let Some((buf, start, end)) = group.first().and_then(|first| item_data(first, source)) else {
        bail!("Could not locate pairwise faction IDs for rewriting.");
    };
    let a = decode_u32(buf, start)?;
    let b = decode_u32(buf, start + a.width)?;
    let mut bytes = encode_u32(a_value).into_vec();
    bytes.extend_from_slice(&encode_u32(b_value));
    bytes.extend_from_slice(slice_from(buf, start + a.width + b.width, end));
    group[0] = Item::Bytes(bytes.into());
    Ok(())
}

/// `itemReferencesKey`: does a raw span (or any record below) hold an ascii value with one of `ids`?
pub fn item_references_key(tree: &Tree, item: &Item, source: &[u8], ids: &HashSet<u32>) -> bool {
    if ids.is_empty() {
        return false;
    }
    match item {
        Item::Raw { start, end } => {
            let mut offset = *start;
            while offset + 5 <= *end {
                if source[offset] == 0x0f {
                    let id = u32::from_le_bytes([source[offset + 1], source[offset + 2], source[offset + 3], source[offset + 4]]);
                    if ids.contains(&id) {
                        return true;
                    }
                }
                offset += 1;
            }
            false
        }
        Item::Record(id) => tree
            .node(*id)
            .groups
            .iter()
            .any(|group| group.iter().any(|child| item_references_key(tree, child, source, ids))),
        Item::Bytes(_) => false,
    }
}

/// `groupHasRetainedBdiComponent`.
pub fn group_has_retained_bdi_component(
    tree: &Tree,
    group: &[Item],
    source: &[u8],
    retained: &HashSet<i64>,
) -> Result<bool> {
    if retained.is_empty() {
        return Ok(false);
    }
    for item in group {
        if let Item::Record(id) = item {
            if tree.is_named(*id, "CAI_BDI_COMPONENT")
                && read_leading_values(tree, *id, source, 1)?.iter().any(|v| !v.signed && retained.contains(&v.value))
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// `firstU32InGroup`: the first raw/bytes item's leading u32, None when it does not decode.
pub fn first_u32_in_group(group: &[Item], source: &[u8]) -> Option<i64> {
    let first = group.iter().find(|item| !matches!(item, Item::Record(_)))?;
    let (buf, start, _) = item_data(first, source)?;
    decode_u32(buf, start).ok().map(|d| d.value as i64)
}

/// `firstU32InRecord`: the first leading value (any sign) of the named record in the group.
pub fn first_u32_in_record(tree: &Tree, group: &[Item], record_name: &str, source: &[u8]) -> Result<Option<i64>> {
    let Some(record) = tree.body(group, record_name) else { return Ok(None) };
    Ok(read_leading_values(tree, record, source, 1)?.first().map(|v| v.value))
}

/// `CAI_FACTION_BELIEF_ID_SLOTS`, in the object's key order.
pub const CAI_FACTION_BELIEF_ID_SLOTS: [(&str, &[usize]); 10] = [
    ("CAI_ATTITUDE_ANALYSIS", &[0, 1]),
    ("CAI_DIRECT_ATTITUDE_ANALYSIS", &[0, 1]),
    ("CAI_INTERACTION_LOG", &[0, 1]),
    ("CAI_FACTION_STRENGTH_ANALYSIS", &[0]),
    ("CAI_BASIC_REGION_GROUP_ANALYSIS", &[0]),
    ("CAI_DIPLOMATIC_ANALYSIS", &[0]),
    ("CAI_RESPECT_ANALYSIS", &[1]),
    ("CAI_OWNED_REGIONS_ANALYSIS", &[0]),
    ("CAI_ACTIVE_RECRUITMENT_ANALYSIS", &[0]),
    ("CAI_IMPORTANT_FACTION_ANALYSIS", &[0]),
];

pub fn belief_slots(name: &str) -> Option<&'static [usize]> {
    CAI_FACTION_BELIEF_ID_SLOTS.iter().find(|(n, _)| *n == name).map(|(_, s)| *s)
}

fn array_width(marker: u8) -> Option<usize> {
    match marker {
        0x56 => Some(1),
        0x57 => Some(2),
        0x58 => Some(3),
        0x48 => Some(4),
        _ => None,
    }
}

/// `readFactionBeliefValues`: the native basic-region-group loader reads three object arrays before its owner.
pub fn read_faction_belief_values(tree: &Tree, record: RecId, source: &[u8], limit: usize) -> Result<Vec<ValuePosition>> {
    if !tree.is_named(record, "CAI_BASIC_REGION_GROUP_ANALYSIS") {
        return read_leading_values(tree, record, source, limit);
    }
    let node = tree.node(record);
    if node.version != 0 {
        bail!("Unsupported CAI_BASIC_REGION_GROUP_ANALYSIS version.");
    }
    let Some(Item::Raw { start, end }) = node.groups.first().and_then(|g| g.first()) else {
        bail!("Basic region-group prefix is missing.");
    };
    let (mut at, span_end) = (*start, *end);
    for _ in 0..3 {
        let marker = source.get(at).copied();
        at += 1;
        let Some(width) = marker.and_then(array_width) else {
            bail!("Invalid basic region-group object array.");
        };
        let mut length: usize = 0;
        let mut finished = false;
        let mut count = 0;
        while count < 5 && at < span_end {
            let byte = source[at];
            at += 1;
            length = length * 128 + (byte & 0x7f) as usize;
            if byte & 0x80 == 0 {
                finished = true;
                break;
            }
            count += 1;
        }
        if !finished || length % width != 0 || at + length > span_end {
            bail!("Truncated basic region-group object array.");
        }
        at += length;
    }
    read_leading_values_in_group(&[Item::Raw { start: at, end: span_end }], source, limit)
}

/// `validateCaiFactionBeliefReferences`.
pub fn validate_cai_faction_belief_references(tree: &Tree, source: &[u8]) -> Result<usize> {
    let Some(world) = tree.find_first_record(tree.root, "CAI_WORLD_FACTIONS") else {
        bail!("CAI_WORLD_FACTIONS missing.");
    };
    let mut live: HashSet<i64> = HashSet::new();
    for group in &tree.node(world).groups {
        if let Some(id) = first_u32_in_record(tree, group, "OWNED_DIRECT", source)? {
            live.insert(id);
        }
    }
    let mut checked = 0;
    let names: HashSet<&str> = CAI_FACTION_BELIEF_ID_SLOTS.iter().map(|(n, _)| *n).collect();
    let rows_by_name = tree.find_records_by_name(tree.root, &names);
    for (name, slots) in CAI_FACTION_BELIEF_ID_SLOTS {
        for &row in &rows_by_name[name] {
            let limit = slots.iter().max().copied().unwrap() + 1;
            let values = read_faction_belief_values(tree, row, source, limit)?;
            for &slot in slots {
                match values.get(slot) {
                    Some(id) if !id.signed && (id.value == 0 || live.contains(&id.value)) => {}
                    Some(id) => bail!("{name} references missing AI faction {}.", id.value),
                    None => bail!("{name} references missing AI faction undefined."),
                }
                checked += 1;
            }
        }
    }
    Ok(checked)
}

/// `collectCaiBdiComponentIds`: unsigned leading id of every CAI_BDI_COMPONENT below `node`.
pub fn collect_cai_bdi_component_ids(tree: &Tree, node: RecId, source: &[u8]) -> Result<HashSet<i64>> {
    let mut ids = HashSet::new();
    for component in tree.find_records(node, "CAI_BDI_COMPONENT") {
        match read_leading_values(tree, component, source, 1)?.first() {
            Some(id) if !id.signed => {
                ids.insert(id.value);
            }
            _ => bail!("A CAI_BDI_COMPONENT record has no readable unsigned component ID."),
        }
    }
    Ok(ids)
}
