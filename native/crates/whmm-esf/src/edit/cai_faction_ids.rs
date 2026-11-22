//! `caiFactionIds.ts`: CAI_FACTION id spans and the leading-value decoder.

use crate::bail;
use crate::caab::{
    read_i16_le, read_i8, read_u16_le, read_u24_be, read_u32_le, walk_nodes, RecordInfo, StringTables, Value,
    ValueKind, Visitor,
};
use crate::error::Result;
use crate::tree::{Item, RecId, Tree};

#[derive(Debug, Clone, Copy)]
pub struct CaiFactionIdSpan {
    pub value: u32,
    pub start: usize,
    pub end: usize,
}

const CAI_FACTION_ID_SLOT: usize = 1;

struct Collector {
    rows: Vec<CaiFactionIdSpan>,
    current: Option<(usize, Option<CaiFactionIdSpan>)>, // (u32Count, idSpan)
}

impl Visitor for Collector {
    fn record_start(&mut self, record: &RecordInfo, stack: &[&str]) -> Result<()> {
        if record.name != "CAI_FACTION" || stack.last().copied() != Some("CAI_WORLD_FACTIONS") {
            return Ok(());
        }
        if self.current.is_some() {
            bail!("Nested CAI_FACTION rows are not supported.");
        }
        self.current = Some((0, None));
        Ok(())
    }

    fn value(&mut self, value: &Value, stack: &[&str]) -> Result<()> {
        let Some(current) = self.current.as_mut() else { return Ok(()) };
        if !stack.contains(&"CAI_FACTION") || value.kind != ValueKind::U32 {
            return Ok(());
        }
        if current.0 == CAI_FACTION_ID_SLOT {
            current.1 = Some(CaiFactionIdSpan { value: value.num, start: value.start, end: value.end });
        }
        current.0 += 1;
        Ok(())
    }

    fn record_end(&mut self, record: &RecordInfo, stack: &[&str]) -> Result<()> {
        if record.name != "CAI_FACTION" || stack.last().copied() != Some("CAI_WORLD_FACTIONS") {
            return Ok(());
        }
        match self.current.take().and_then(|c| c.1) {
            Some(span) => self.rows.push(span),
            None => bail!("CAI_FACTION row {} has no readable faction ID.", self.rows.len()),
        }
        Ok(())
    }
}

/// `collectCaiFactionIdSpans`.
pub fn collect_cai_faction_id_spans(
    source: &[u8],
    record_names_offset: usize,
    tables: &StringTables,
) -> Result<Vec<CaiFactionIdSpan>> {
    let mut collector = Collector { rows: Vec::new(), current: None };
    walk_nodes(source, record_names_offset, tables, &mut collector)?;
    Ok(collector.rows)
}

#[derive(Debug, Clone, Copy)]
pub struct ValuePosition {
    pub slot: usize,
    pub start: usize,
    pub end: usize,
    pub value: i64,
    pub signed: bool,
}

struct DecodedInt {
    value: i64,
    width: usize,
    signed: bool,
}

/// These rows mix the u32 and i32 marker families; 24 bit unsigned is big endian, signed little endian.
fn decode_int(buf: &[u8], offset: usize) -> Result<Option<DecodedInt>> {
    let Some(&marker) = buf.get(offset) else { return Ok(None) };
    let next = |i: usize| buf.get(offset + i).copied().unwrap_or(0);
    let unsigned = |value: i64, width: usize| Some(DecodedInt { value, width, signed: false });
    let signed = |value: i64, width: usize| Some(DecodedInt { value, width, signed: true });
    Ok(match marker {
        0x14 => unsigned(0, 1),
        0x15 => unsigned(1, 1),
        0x16 => unsigned(next(1) as i64, 2),
        0x17 => unsigned(read_u16_le(buf, offset + 1)? as i64, 3),
        0x18 => unsigned(read_u24_be(buf, offset + 1)? as i64, 4),
        0x08 => unsigned(read_u32_le(buf, offset + 1)? as i64, 5),
        0x19 => signed(0, 1),
        0x1a => signed(read_i8(buf, offset + 1)? as i64, 2),
        0x1b => signed(read_i16_le(buf, offset + 1)? as i64, 3),
        0x1c => {
            let mut v = (next(1) as i32) | ((next(2) as i32) << 8) | ((next(3) as i32) << 16);
            if v & 0x80_0000 != 0 {
                v |= -0x100_0000;
            }
            signed(v as i64, 4)
        }
        _ => None,
    })
}

/// `readLeadingValues` over one group: the leading u32-family values of its raw spans (records and replaced bytes
/// are skipped), stopping at the first value that is not u32-family.
pub fn read_leading_values_in_group(group: &[Item], source: &[u8], limit: usize) -> Result<Vec<ValuePosition>> {
    let mut out: Vec<ValuePosition> = Vec::new();
    for item in group {
        let Item::Raw { start, end } = item else { continue };
        let mut offset = *start;
        while offset < *end && out.len() < limit {
            let Some(decoded) = decode_int(source, offset)? else { return Ok(out) };
            out.push(ValuePosition {
                slot: out.len(),
                start: offset,
                end: offset + decoded.width,
                value: decoded.value,
                signed: decoded.signed,
            });
            offset += decoded.width;
        }
        if out.len() >= limit {
            break;
        }
    }
    Ok(out)
}

/// `readLeadingValues(record, ...)`: reads the record's first group.
pub fn read_leading_values(tree: &Tree, record: RecId, source: &[u8], limit: usize) -> Result<Vec<ValuePosition>> {
    match tree.node(record).groups.first() {
        Some(group) => read_leading_values_in_group(group, source, limit),
        None => Ok(Vec::new()),
    }
}
