//! Port of `tools/esf/src/esf/codecs/caabWriter.ts`: serialises a tree back to a complete ESF buffer.

use crate::bail;
use crate::cancel::{checkpoint, Ticker};
use crate::caab::{format_for_codec, CaabHeader, StringTableFormat, StringTables};
use crate::error::{EsfError, Result};
use crate::tree::{Item, RecId, Tree};

const HEADER_BYTE_LENGTH: usize = 16;

/// Minimal big-endian LEB128 length of `value`.
pub fn cauleb128_length(value: usize) -> usize {
    let mut length = 1;
    let mut remaining = value / 128;
    while remaining > 0 {
        length += 1;
        remaining /= 128;
    }
    length
}

/// Appends `value` in exactly `max(width, minimal)` bytes; padding is leading 0x80 bytes.
pub fn write_cauleb128(out: &mut Vec<u8>, value: usize, width: usize) {
    let minimal = cauleb128_length(value);
    let length = width.max(minimal);
    let mut digits = vec![0u8; length];
    let mut remaining = value;
    for index in (0..length).rev() {
        let byte = (remaining % 128) as u8;
        remaining /= 128;
        digits[index] = if index == length - 1 { byte } else { byte | 0x80 };
    }
    out.extend_from_slice(&digits);
}

fn field_width(value: usize, original: usize) -> usize {
    original.max(cauleb128_length(value))
}

fn record_header_length(tree: &Tree, id: RecId) -> usize {
    let node = tree.node(id);
    let name_and_version = if node.uses_non_optimized_header() { 3 } else { 1 };
    let group_count_bytes =
        if node.has_nested_blocks { field_width(node.groups.len(), node.group_count_width) } else { 0 };
    1 + name_and_version + field_width(node.block_size, node.block_size_width) + group_count_bytes
}

fn group_size(tree: &Tree, group: &[Item]) -> usize {
    group
        .iter()
        .map(|item| match item {
            Item::Raw { start, end } => end - start,
            Item::Bytes(data) => data.len(),
            Item::Record(id) => tree.node(*id).total_size,
        })
        .sum()
}

/// `measureRecord`: computes block and total sizes bottom-up, storing them on the nodes. Group sizes are
/// recomputed from the cached child totals when writing instead of being stored per group.
pub fn measure_record(tree: &mut Tree, id: RecId) -> usize {
    let group_total = tree.node(id).groups.len();
    for g in 0..group_total {
        let len = tree.node(id).groups[g].len();
        for i in 0..len {
            let child = match &tree.node(id).groups[g][i] {
                Item::Record(c) => Some(*c),
                _ => None,
            };
            if let Some(child) = child {
                measure_record(tree, child);
            }
        }
    }
    let mut block_size = 0;
    {
        let node = tree.node(id);
        for (index, group) in node.groups.iter().enumerate() {
            let size = group_size(tree, group);
            if node.has_nested_blocks {
                block_size += field_width(size, node.group_size_widths.get(index).copied().unwrap_or(0)) + size;
            } else {
                block_size += size;
            }
        }
    }
    tree.node_mut(id).block_size = block_size;
    let total = record_header_length(tree, id) + block_size;
    tree.node_mut(id).total_size = total;
    total
}

fn write_item(source: &[u8], tree: &Tree, out: &mut Vec<u8>, item: &Item, ticker: &mut Ticker) -> Result<()> {
    match item {
        Item::Raw { start, end } => out.extend_from_slice(&source[*start..*end]),
        Item::Bytes(data) => out.extend_from_slice(data),
        Item::Record(id) => write_record(source, tree, out, *id, ticker)?,
    }
    Ok(())
}

fn write_record(source: &[u8], tree: &Tree, out: &mut Vec<u8>, id: RecId, ticker: &mut Ticker) -> Result<()> {
    ticker.tick()?;
    let node = tree.node(id);
    out.push(node.flags);
    if node.uses_non_optimized_header() {
        out.extend_from_slice(&(node.name_index as u16).to_le_bytes());
        out.push(node.version);
    } else {
        // The marker byte carries the version and the name index's high bit; only the low byte is stored here.
        out.push((node.name_index & 0xff) as u8);
    }
    write_cauleb128(out, node.block_size, node.block_size_width);
    if node.has_nested_blocks {
        write_cauleb128(out, node.groups.len(), node.group_count_width);
    }
    for (index, group) in node.groups.iter().enumerate() {
        if node.has_nested_blocks {
            let size = group_size(tree, group);
            write_cauleb128(out, size, node.group_size_widths.get(index).copied().unwrap_or(0));
        }
        for item in group {
            write_item(source, tree, out, item, ticker)?;
        }
    }
    Ok(())
}

fn range_error(value: usize, max: u64) -> EsfError {
    EsfError(format!("The value of \"value\" is out of range. It must be >= 0 and <= {max}. Received {value}"))
}

fn measure_tail(tables: &StringTables, format: StringTableFormat) -> usize {
    let size_prefix = if format == StringTableFormat::Caab { 2 } else { 4 };
    let mut total = 2;
    for name in &tables.record_names {
        total += 2 + name.len();
    }
    total += 4;
    for (_, text) in &tables.utf16 {
        total += size_prefix + text.len() * 2 + 4;
    }
    total += 4;
    for (_, text) in &tables.utf8 {
        total += size_prefix + text.len() + 4;
    }
    total
}

fn write_tail(out: &mut Vec<u8>, tables: &StringTables, format: StringTableFormat) -> Result<()> {
    if tables.record_names.len() > 0xffff {
        return Err(range_error(tables.record_names.len(), 0xffff));
    }
    out.extend_from_slice(&(tables.record_names.len() as u16).to_le_bytes());
    for name in &tables.record_names {
        if name.len() > 0xffff {
            return Err(range_error(name.len(), 0xffff));
        }
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(name.as_bytes());
    }

    out.extend_from_slice(&(tables.utf16.len() as u32).to_le_bytes());
    for (id, text) in &tables.utf16 {
        // UTF-16 lengths are counted in characters.
        if format == StringTableFormat::Caab {
            if text.len() > 0xffff {
                return Err(range_error(text.len(), 0xffff));
            }
            out.extend_from_slice(&(text.len() as u16).to_le_bytes());
        } else {
            out.extend_from_slice(&(text.len() as u32).to_le_bytes());
        }
        for unit in text {
            out.extend_from_slice(&unit.to_le_bytes());
        }
        out.extend_from_slice(&id.to_le_bytes());
    }

    out.extend_from_slice(&(tables.utf8.len() as u32).to_le_bytes());
    for (id, text) in &tables.utf8 {
        if format == StringTableFormat::Caab {
            if text.len() > 0xffff {
                return Err(range_error(text.len(), 0xffff));
            }
            out.extend_from_slice(&(text.len() as u16).to_le_bytes());
        } else {
            out.extend_from_slice(&(text.len() as u32).to_le_bytes());
        }
        out.extend_from_slice(text.as_bytes());
        out.extend_from_slice(&id.to_le_bytes());
    }
    Ok(())
}

/// `writeCaabBuffer`. Record headers are rebuilt from their parsed fields; value runs are copied from `source`.
pub fn write_caab_buffer(header: &CaabHeader, tables: &StringTables, tree: &mut Tree, source: &[u8]) -> Result<Vec<u8>> {
    checkpoint()?;
    let format = format_for_codec(header.codec_id);
    let root = tree.root;
    let node_bytes = measure_record(tree, root);
    checkpoint()?;
    let tail_bytes = measure_tail(tables, format);
    let total = HEADER_BYTE_LENGTH + node_bytes + tail_bytes;
    let record_names_offset = HEADER_BYTE_LENGTH + node_bytes;
    if record_names_offset > u32::MAX as usize {
        return Err(range_error(record_names_offset, u32::MAX as u64));
    }

    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&header.codec_id.to_le_bytes());
    out.extend_from_slice(&header.unknown1.to_le_bytes());
    out.extend_from_slice(&header.creation_date.to_le_bytes());
    out.extend_from_slice(&(record_names_offset as u32).to_le_bytes());

    write_record(source, tree, &mut out, root, &mut Ticker::new())?;
    if out.len() != record_names_offset {
        bail!("Node section wrote {} bytes, measured {node_bytes}.", out.len() - HEADER_BYTE_LENGTH);
    }
    let after_nodes = out.len();
    checkpoint()?;
    write_tail(&mut out, tables, format)?;
    if out.len() != total {
        bail!("Tail wrote {} bytes, measured {tail_bytes}.", out.len() - after_nodes);
    }
    Ok(out)
}
