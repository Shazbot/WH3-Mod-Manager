//! The helpers of `addFaction.ts` that faction removal uses.

use std::collections::HashSet;

use crate::bail;
use crate::caab::{read_u16_le, read_u32_le, read_u24_be};
use crate::error::{EsfError, Result};
use crate::tree::Item;

/// Faction ids in the diplomacy matrix are the FACTION_ARRAY index plus two.
pub const FACTION_ID_BASE: u32 = 2;

pub const FACTION_INDEXED_RECORDS: [&str; 12] = [
    "FACTION_INFOS",
    "SPYING_ARRAY",
    "FACTION_TARGETS",
    "FACTION_FAVOUR_POINTS",
    "FACTION_STRATEGIC_THREAT_DATA",
    "CAI_WORLD_TECHNOLOGY_TREES",
    "CAI_WORLD_GOVERNORSHIPS",
    "CAMPAIGN_PLAYER_SETUP",
    "CAI_FACTION_STRATEGIC_STANCE",
    "CAI_WORLD_FACTIONS",
    "CAI_BDI_COMPONENT_BLOCK_OWNS",
    "FACTION_PLAGUES_DATA",
];

pub const EXPLICIT_FACTION_ID_INDEXED_RECORDS: [&str; 4] =
    ["FACTION_STRATEGIC_THREAT_DATA", "FACTION_FAVOUR_POINTS", "FACTION_TARGETS", "FACTION_PLAGUES_DATA"];

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ExtraRowOrder {
    Leading,
    Trailing,
}

/// Position of the extra id-1 participant in records with N+1 groups.
pub fn extra_row_order(name: &str) -> Option<ExtraRowOrder> {
    match name {
        "CAI_WORLD_FACTIONS" => Some(ExtraRowOrder::Trailing),
        "CAI_BDI_COMPONENT_BLOCK_OWNS" | "FACTION_PLAGUES_DATA" => Some(ExtraRowOrder::Leading),
        _ => None,
    }
}

const MARKER_ASCII: u8 = 0x0f;
const MARKER_U32_ZERO: u8 = 0x14;
const MARKER_U32_ONE: u8 = 0x15;
const MARKER_U32_BYTE: u8 = 0x16;
const MARKER_U32_16BIT: u8 = 0x17;
const MARKER_U32_24BIT: u8 = 0x18;
const MARKER_U32: u8 = 0x08;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecodedU32 {
    pub value: u32,
    /// Byte length of the encoded value, marker included.
    pub width: usize,
}

/// `decodeU32`: one of the u32-family encodings.
pub fn decode_u32(buf: &[u8], offset: usize) -> Result<DecodedU32> {
    let Some(&marker) = buf.get(offset) else {
        return Err(EsfError("Cannot read properties of undefined (reading 'toString')".to_string()));
    };
    let next = |i: usize| buf.get(offset + i).copied().unwrap_or(0) as u32;
    Ok(match marker {
        MARKER_U32_ZERO => DecodedU32 { value: 0, width: 1 },
        MARKER_U32_ONE => DecodedU32 { value: 1, width: 1 },
        MARKER_U32_BYTE => DecodedU32 { value: next(1), width: 2 },
        MARKER_U32_16BIT => DecodedU32 { value: read_u16_le(buf, offset + 1)? as u32, width: 3 },
        MARKER_U32_24BIT => DecodedU32 { value: read_u24_be(buf, offset + 1)?, width: 4 },
        MARKER_U32 => DecodedU32 { value: read_u32_le(buf, offset + 1)?, width: 5 },
        _ => bail!("Expected a u32 value at offset {offset}, found marker 0x{marker:x}."),
    })
}

/// `encodeU32`: the narrowest form the file itself uses for that magnitude.
pub fn encode_u32(value: u32) -> Box<[u8]> {
    if value == 0 {
        return Box::new([MARKER_U32_ZERO]);
    }
    if value == 1 {
        return Box::new([MARKER_U32_ONE]);
    }
    if value <= 0xff {
        return Box::new([MARKER_U32_BYTE, value as u8]);
    }
    if value <= 0xffff {
        let b = (value as u16).to_le_bytes();
        return Box::new([MARKER_U32_16BIT, b[0], b[1]]);
    }
    if value <= 0xff_ffff {
        return Box::new([MARKER_U32_24BIT, (value >> 16) as u8, (value >> 8) as u8, value as u8]);
    }
    let b = value.to_le_bytes();
    Box::new([MARKER_U32, b[0], b[1], b[2], b[3]])
}

pub fn encode_ascii(string_id: u32) -> Box<[u8]> {
    let b = string_id.to_le_bytes();
    Box::new([MARKER_ASCII, b[0], b[1], b[2], b[3]])
}

/// The bytes a raw or bytes item stands for: `(buffer, start offset in it, end offset in it)`.
pub fn item_data<'a>(item: &'a Item, source: &'a [u8]) -> Option<(&'a [u8], usize, usize)> {
    match item {
        Item::Raw { start, end } => Some((source, *start, *end)),
        Item::Bytes(data) => Some((data, 0, data.len())),
        Item::Record(_) => None,
    }
}

/// `relationshipGroupId`: the leading faction id of a group.
pub fn relationship_group_id(group: &[Item], source: &[u8]) -> Result<u32> {
    match group.first() {
        None => bail!("Relationship group is empty."),
        Some(Item::Raw { start, .. }) => Ok(decode_u32(source, *start)?.value),
        Some(Item::Bytes(data)) => Ok(decode_u32(data, 0)?.value),
        Some(Item::Record(_)) => bail!("Relationship group starts with a record."),
    }
}

/// `validateFactionIdPermutation`.
pub fn validate_faction_id_permutation(
    groups: &[Vec<Item>],
    source: &[u8],
    record_name: &str,
    faction_count: usize,
) -> Result<Vec<u32>> {
    let ids = groups.iter().map(|g| relationship_group_id(g, source)).collect::<Result<Vec<_>>>()?;
    let expected: HashSet<u32> = (0..faction_count as u32).map(|i| i + FACTION_ID_BASE).collect();
    let unique: HashSet<u32> = ids.iter().copied().collect();
    if ids.len() != faction_count || unique.len() != faction_count || ids.iter().any(|id| !expected.contains(id)) {
        bail!("{record_name} faction IDs are incomplete, duplicated, or outside the expected range.");
    }
    Ok(ids)
}
