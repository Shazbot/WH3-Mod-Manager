//! Port of `tools/esf/src/esf/codecs/caabBinary.ts`: header, string tables and the streaming node walker.

use std::collections::HashMap;

use crate::bail;
use crate::error::{EsfError, Result};

pub const CODEC_CBAB: u32 = 0x0000_abcb;

const RECORD_FLAG_IS_RECORD: u8 = 0x80;
pub const RECORD_FLAG_HAS_NESTED_BLOCKS: u8 = 0x40;
pub const RECORD_FLAG_HAS_NON_OPTIMIZED_INFO: u8 = 0x20;

/// The error Node's `Buffer` read methods throw for an out-of-range offset.
pub fn oob(len: usize, offset: usize, size: usize) -> EsfError {
    if len < size {
        EsfError("Attempt to access memory outside buffer bounds".to_string())
    } else {
        EsfError(format!(
            "The value of \"offset\" is out of range. It must be >= 0 and <= {}. Received {}",
            len - size,
            offset
        ))
    }
}

fn slice(buf: &[u8], offset: usize, size: usize) -> Result<&[u8]> {
    match offset.checked_add(size) {
        Some(end) if end <= buf.len() => Ok(&buf[offset..end]),
        _ => Err(oob(buf.len(), offset, size)),
    }
}

pub fn read_u16_le(buf: &[u8], offset: usize) -> Result<u16> {
    let b = slice(buf, offset, 2)?;
    Ok(u16::from_le_bytes([b[0], b[1]]))
}

pub fn read_u32_le(buf: &[u8], offset: usize) -> Result<u32> {
    let b = slice(buf, offset, 4)?;
    Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

pub fn read_u24_be(buf: &[u8], offset: usize) -> Result<u32> {
    let b = slice(buf, offset, 3)?;
    Ok(((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32)
}

pub fn read_i8(buf: &[u8], offset: usize) -> Result<i8> {
    Ok(slice(buf, offset, 1)?[0] as i8)
}

pub fn read_i16_le(buf: &[u8], offset: usize) -> Result<i16> {
    let b = slice(buf, offset, 2)?;
    Ok(i16::from_le_bytes([b[0], b[1]]))
}

/// `buffer[offset]`: JavaScript yields `undefined` out of range; every caller then fails a later bounds check, so
/// 0 is returned here.
pub fn byte_at(buf: &[u8], offset: usize) -> u8 {
    buf.get(offset).copied().unwrap_or(0)
}

fn read_sized_utf8(buf: &[u8], offset: usize) -> Result<(String, usize)> {
    if offset + 2 > buf.len() {
        bail!("Invalid sized UTF-8 string at offset {offset}.");
    }
    let length = u16::from_le_bytes([buf[offset], buf[offset + 1]]) as usize;
    let start = offset + 2;
    let end = start + length;
    if end > buf.len() {
        bail!("Out-of-bounds UTF-8 string read at offset {offset} (length {length}).");
    }
    Ok((String::from_utf8_lossy(&buf[start..end]).into_owned(), end))
}

fn read_sized_utf8_u32(buf: &[u8], offset: usize) -> Result<(String, usize)> {
    if offset + 4 > buf.len() {
        bail!("Invalid u32-sized UTF-8 string at offset {offset}.");
    }
    let length = read_u32_le(buf, offset)? as usize;
    let start = offset + 4;
    let end = start + length;
    if end > buf.len() {
        bail!("Out-of-bounds u32-sized UTF-8 string read at offset {offset} (length {length}).");
    }
    Ok((String::from_utf8_lossy(&buf[start..end]).into_owned(), end))
}

/// `Buffer.toString("utf16le", start, end)`: pairs of bytes become code units (a trailing odd byte is dropped);
/// lone surrogates survive, so keeping the units is lossless.
fn utf16_units(bytes: &[u8]) -> Vec<u16> {
    bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect()
}

fn read_sized_utf16(buf: &[u8], offset: usize) -> Result<(Vec<u16>, usize)> {
    if offset + 2 > buf.len() {
        bail!("Invalid sized UTF-16 string at offset {offset}.");
    }
    let chars = u16::from_le_bytes([buf[offset], buf[offset + 1]]) as usize;
    let start = offset + 2;
    let end = start + chars * 2;
    if end > buf.len() {
        bail!("Out-of-bounds UTF-16 string read at offset {offset} (chars {chars}).");
    }
    Ok((utf16_units(&buf[start..end]), end))
}

fn read_sized_utf16_u32(buf: &[u8], offset: usize) -> Result<(Vec<u16>, usize)> {
    if offset + 4 > buf.len() {
        bail!("Invalid u32-sized UTF-16 string at offset {offset}.");
    }
    let chars = read_u32_le(buf, offset)? as usize;
    let start = offset + 4;
    let end = start + chars * 2;
    if end > buf.len() {
        bail!("Out-of-bounds u32-sized UTF-16 string read at offset {offset} (chars {chars}).");
    }
    Ok((utf16_units(&buf[start..end]), end))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaabHeader {
    pub codec_id: u32,
    pub unknown1: u32,
    pub creation_date: u32,
    pub record_names_offset: u32,
}

pub fn read_caab_header(buf: &[u8]) -> Result<CaabHeader> {
    if buf.len() < 16 {
        bail!("Invalid ESF file: expected at least 16 bytes.");
    }
    Ok(CaabHeader {
        codec_id: read_u32_le(buf, 0)?,
        unknown1: read_u32_le(buf, 4)?,
        creation_date: read_u32_le(buf, 8)?,
        record_names_offset: read_u32_le(buf, 12)?,
    })
}

/// The three tables of the file tail. Entries keep file order and their explicit ids; `utf8_by_id` is the TS
/// `utf8ById` map (a later entry replaces an earlier one with the same id).
#[derive(Debug, Clone, Default)]
pub struct StringTables {
    pub record_names: Vec<String>,
    pub utf16: Vec<(u32, Vec<u16>)>,
    pub utf8: Vec<(u32, String)>,
    pub utf8_by_id: HashMap<u32, String>,
}

impl StringTables {
    /// `[...utf8ById].find(([, text]) => text === wanted)?.[0]`: the first id (in Map insertion order, i.e. first
    /// appearance in the table) whose final text equals `wanted`.
    pub fn first_utf8_id_for_text(&self, wanted: &str) -> Option<u32> {
        let mut seen = std::collections::HashSet::new();
        for (id, _) in &self.utf8 {
            if seen.insert(*id) && self.utf8_by_id.get(id).map(String::as_str) == Some(wanted) {
                return Some(*id);
            }
        }
        None
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum StringTableFormat {
    Caab,
    Cbab,
}

pub fn format_for_codec(codec_id: u32) -> StringTableFormat {
    if codec_id == CODEC_CBAB {
        StringTableFormat::Cbab
    } else {
        StringTableFormat::Caab
    }
}

pub fn parse_string_tables(buf: &[u8], record_names_offset: usize, format: StringTableFormat) -> Result<StringTables> {
    if record_names_offset < 16 || record_names_offset > buf.len() {
        bail!("Invalid CAAB string table offset {record_names_offset}.");
    }
    let mut offset = record_names_offset;
    if offset + 2 > buf.len() {
        bail!("Invalid CAAB record-names header.");
    }
    let record_names_count = u16::from_le_bytes([buf[offset], buf[offset + 1]]) as usize;
    offset += 2;

    let mut tables = StringTables::default();
    for _ in 0..record_names_count {
        let (text, next) = read_sized_utf8(buf, offset)?;
        tables.record_names.push(text);
        offset = next;
    }

    if offset + 4 > buf.len() {
        bail!("Invalid CAAB UTF-16 string-table header.");
    }
    let utf16_count = read_u32_le(buf, offset)? as usize;
    offset += 4;
    for index in 0..utf16_count {
        let (text, next) = if format == StringTableFormat::Caab {
            read_sized_utf16(buf, offset)?
        } else {
            read_sized_utf16_u32(buf, offset)?
        };
        offset = next;
        if offset + 4 > buf.len() {
            bail!("Invalid CAAB UTF-16 string-table index at entry {index}.");
        }
        let id = read_u32_le(buf, offset)?;
        offset += 4;
        tables.utf16.push((id, text));
    }

    if offset + 4 > buf.len() {
        bail!("Invalid CAAB UTF-8 string-table header.");
    }
    let utf8_count = read_u32_le(buf, offset)? as usize;
    offset += 4;
    for index in 0..utf8_count {
        let (text, next) = if format == StringTableFormat::Caab {
            read_sized_utf8(buf, offset)?
        } else {
            read_sized_utf8_u32(buf, offset)?
        };
        offset = next;
        if offset + 4 > buf.len() {
            bail!("Invalid CAAB UTF-8 string-table index at entry {index}.");
        }
        let id = read_u32_le(buf, offset)?;
        offset += 4;
        tables.utf8_by_id.insert(id, text.clone());
        tables.utf8.push((id, text));
    }

    if offset != buf.len() {
        bail!("Invalid CAAB file tail: expected EOF at {}, got {offset}.", buf.len());
    }
    Ok(tables)
}

/// Parses with the table layout the header's codec id selects (`parseCbabStringTables` for 0xabcb, else CAAB).
pub fn parse_tables_for(buf: &[u8], codec_id: u32, record_names_offset: usize) -> Result<StringTables> {
    parse_string_tables(buf, record_names_offset, format_for_codec(codec_id))
}

/// Big-endian LEB128 as `readCauleb128` in caabBinary.ts: at most 5 bytes, value must fit u32.
pub fn read_cauleb128(buf: &[u8], offset: usize) -> Result<(u64, usize)> {
    let mut value: u64 = 0;
    let mut cursor = offset;
    let mut index = 0;
    while index < 5 && cursor < buf.len() {
        let byte = buf[cursor];
        cursor += 1;
        value = value * 128 + (byte & 0x7f) as u64;
        if byte & 0x80 == 0 {
            if value > 0xffff_ffff {
                bail!("CAULEB128 integer at offset {offset} exceeds u32 range ({value}).");
            }
            return Ok((value, cursor));
        }
        index += 1;
    }
    bail!("Invalid CAULEB128 integer at offset {offset}.")
}

/// The variants of `readCauleb128` in caabTree.ts / factionIdSpans.ts: same scan, no u32 range check.
pub fn read_cauleb128_unchecked(buf: &[u8], offset: usize, message: impl FnOnce() -> String) -> Result<(u64, usize)> {
    let mut value: u64 = 0;
    let mut cursor = offset;
    let mut index = 0;
    while index < 5 && cursor < buf.len() {
        let byte = buf[cursor];
        cursor += 1;
        value = value * 128 + (byte & 0x7f) as u64;
        if byte & 0x80 == 0 {
            return Ok((value, cursor));
        }
        index += 1;
    }
    Err(EsfError(message()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueKind {
    /// Marker 0x08 and the 0x14..=0x18 short forms (`type === "u32"`).
    U32,
    /// Marker 0x0f; `id` is in `num`, `text` the utf8 table entry.
    Ascii,
    /// Any other scalar (`kind === "value"` with another type).
    Other,
    /// Byte arrays (`kind === "array"`); payload range in `payload`.
    Array,
}

#[derive(Debug, Clone, Copy)]
pub struct Value<'a> {
    pub marker: u8,
    pub kind: ValueKind,
    /// The u32 value (`U32`) or the string id (`Ascii`).
    pub num: u32,
    pub text: Option<&'a str>,
    /// Array payload `start..end` into the buffer.
    pub payload: (usize, usize),
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, Copy)]
pub struct RecordInfo<'a> {
    pub name: &'a str,
    pub version: u8,
    pub flags: u8,
    pub group_count: u64,
    pub start_offset: usize,
    pub block_start_offset: usize,
    pub block_end_offset: usize,
}

pub trait Visitor {
    fn record_start(&mut self, _record: &RecordInfo, _stack: &[&str]) -> Result<()> {
        Ok(())
    }
    fn record_end(&mut self, _record: &RecordInfo, _stack: &[&str]) -> Result<()> {
        Ok(())
    }
    fn value(&mut self, _value: &Value, _stack: &[&str]) -> Result<()> {
        Ok(())
    }
}

struct Walker<'a, 'v> {
    buf: &'a [u8],
    nodes_end: usize,
    names: &'a [String],
    utf8: &'a HashMap<u32, String>,
    visitor: &'v mut dyn Visitor,
    stack: Vec<&'a str>,
    ticker: crate::cancel::Ticker,
}

fn read_int24_le(buf: &[u8], offset: usize) -> Result<i32> {
    let b = slice(buf, offset, 3)?;
    let mut value = (b[0] as i32) | ((b[1] as i32) << 8) | ((b[2] as i32) << 16);
    if value & 0x80_0000 != 0 {
        value |= -0x100_0000;
    }
    Ok(value)
}

impl<'a, 'v> Walker<'a, 'v> {
    fn parse_node(&mut self, mut offset: usize, is_root: bool) -> Result<usize> {
        self.ticker.tick()?;
        let buf = self.buf;
        let nodes_end = self.nodes_end;
        if offset >= nodes_end {
            bail!("Invalid CAAB node offset {offset} (nodes end {nodes_end}).");
        }
        let marker_offset = offset;
        let marker = buf[offset];
        offset += 1;

        if marker & RECORD_FLAG_IS_RECORD != 0 {
            let has_nested = marker & RECORD_FLAG_HAS_NESTED_BLOCKS != 0;
            let has_non_optimized = marker & RECORD_FLAG_HAS_NON_OPTIMIZED_INFO != 0 || is_root;
            let name_index: usize;
            let version: u8;
            if has_non_optimized {
                if offset + 3 > nodes_end {
                    bail!("Invalid CAAB record header at {marker_offset}.");
                }
                name_index = read_u16_le(buf, offset)? as usize;
                version = buf[offset + 2];
                offset += 3;
            } else {
                version = (marker & 0x1e) >> 1;
                if offset + 1 > nodes_end {
                    bail!("Invalid CAAB optimized record header at {marker_offset}.");
                }
                name_index = (((marker & 0x01) as usize) << 8) | buf[offset] as usize;
                offset += 1;
            }
            let Some(name) = self.names.get(name_index) else {
                bail!("CAAB record name index {name_index} out of range at offset {marker_offset}.");
            };
            let name: &'a str = name.as_str();

            let (block_size, next) = read_cauleb128(buf, offset)?;
            offset = next;
            let mut group_count: u64 = 1;
            if has_nested {
                let (count, next) = read_cauleb128(buf, offset)?;
                group_count = count;
                offset = next;
            }
            let block_start = offset;
            let block_end = block_start + block_size as usize;
            if block_end > nodes_end {
                bail!("CAAB record {name} exceeds node range at offset {marker_offset}.");
            }
            let info = RecordInfo {
                name,
                version,
                flags: marker,
                group_count,
                start_offset: marker_offset,
                block_start_offset: block_start,
                block_end_offset: block_end,
            };
            self.visitor.record_start(&info, &self.stack)?;
            self.stack.push(name);

            let mut group_index: u64 = 0;
            while group_index < group_count {
                let mut group_end = block_end;
                if has_nested {
                    let (size, next) = read_cauleb128(buf, offset)?;
                    offset = next;
                    group_end = offset + size as usize;
                }
                if group_end > block_end {
                    bail!("CAAB record {name} group {group_index} exceeds block bounds.");
                }
                while offset < group_end {
                    offset = self.parse_node(offset, false)?;
                }
                if offset != group_end {
                    bail!("CAAB record {name} group {group_index} size mismatch.");
                }
                group_index += 1;
            }
            if offset != block_end {
                bail!("CAAB record {name} block size mismatch.");
            }
            self.stack.pop();
            self.visitor.record_end(&info, &self.stack)?;
            return Ok(offset);
        }

        let mut kind = ValueKind::Other;
        let mut num: u32 = 0;
        let mut text: Option<&'a str> = None;
        let mut payload = (0usize, 0usize);
        match marker {
            0x02 => {
                read_i8(buf, offset)?;
                offset += 1;
            }
            0x03 => {
                read_i16_le(buf, offset)?;
                offset += 2;
            }
            0x04 | 0x0a | 0x21 | 0x25 => {
                read_u32_le(buf, offset)?;
                offset += 4;
            }
            0x05 | 0x09 | 0x0b => {
                slice(buf, offset, 8)?;
                offset += 8;
            }
            0x06 | 0x23 => {
                offset += 1;
            }
            0x07 | 0x24 => {
                read_u16_le(buf, offset)?;
                offset += 2;
            }
            0x08 => {
                kind = ValueKind::U32;
                num = read_u32_le(buf, offset)?;
                offset += 4;
            }
            0x0c => {
                slice(buf, offset, 8)?;
                offset += 8;
            }
            0x0d => {
                slice(buf, offset, 12)?;
                offset += 12;
            }
            0x0e => {
                read_u32_le(buf, offset)?;
                offset += 4;
            }
            0x0f => {
                let id = read_u32_le(buf, offset)?;
                kind = ValueKind::Ascii;
                num = id;
                text = self.utf8.get(&id).map(String::as_str);
                offset += 4;
            }
            0x10 => {
                read_i16_le(buf, offset)?;
                offset += 2;
            }
            0x12 | 0x13 | 0x1d => {}
            0x14 => {
                kind = ValueKind::U32;
            }
            0x15 => {
                kind = ValueKind::U32;
                num = 1;
            }
            0x16 => {
                kind = ValueKind::U32;
                num = byte_at(buf, offset) as u32;
                offset += 1;
            }
            0x17 => {
                kind = ValueKind::U32;
                num = read_u16_le(buf, offset)? as u32;
                offset += 2;
            }
            0x18 => {
                kind = ValueKind::U32;
                num = read_u24_be(buf, offset)?;
                offset += 3;
            }
            0x19 => {}
            0x1a => {
                read_i8(buf, offset)?;
                offset += 1;
            }
            0x1b => {
                read_i16_le(buf, offset)?;
                offset += 2;
            }
            0x1c => {
                read_int24_le(buf, offset)?;
                offset += 3;
            }
            0x26 => {
                let first = byte_at(buf, offset);
                offset += 1;
                if first % 8 == 0 && first != 0 {
                    offset += first as usize;
                } else {
                    offset += 7;
                }
                if offset < nodes_end && buf[offset] == 0x9c {
                    offset += 1;
                }
            }
            0x41..=0x50 | 0x52..=0x5d => {
                let (size, next) = read_cauleb128(buf, offset)?;
                let payload_start = next;
                let payload_end = payload_start + size as usize;
                if payload_end > nodes_end {
                    bail!("CAAB array marker 0x{marker:x} at {marker_offset} exceeds node range.");
                }
                kind = ValueKind::Array;
                payload = (payload_start, payload_end);
                offset = payload_end;
            }
            _ => bail!("Unsupported CAAB node marker 0x{marker:x} at offset {marker_offset}."),
        }
        if offset > nodes_end {
            bail!("CAAB node marker 0x{marker:x} at {marker_offset} exceeds node range.");
        }
        let value = Value { marker, kind, num, text, payload, start: marker_offset, end: offset };
        self.visitor.value(&value, &self.stack)?;
        Ok(offset)
    }
}

/// `walkCaabNodes`. Callbacks receive the path of enclosing record names (for `record_*` the parent path).
pub fn walk_nodes(
    buf: &[u8],
    record_names_offset: usize,
    tables: &StringTables,
    visitor: &mut dyn Visitor,
) -> Result<()> {
    let mut walker = Walker {
        buf,
        nodes_end: record_names_offset,
        names: &tables.record_names,
        utf8: &tables.utf8_by_id,
        visitor,
        stack: Vec::new(),
        ticker: crate::cancel::Ticker::new(),
    };
    let offset = walker.parse_node(16, true)?;
    if offset != record_names_offset {
        bail!("CAAB node parse ended at {offset}, expected {record_names_offset}.");
    }
    Ok(())
}
