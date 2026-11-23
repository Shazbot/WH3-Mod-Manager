//! Decode half of `src/vanillaDbCache/{columnCodec,frontCodedBlock}.ts`.
//!
//! The TypeScript readers index typed arrays and `Uint8Array`s out of bounds without throwing (`undefined`
//! coerces to 0), so these ports read missing bytes as 0 where TypeScript does, and error only where it throws
//! (`DataView` reads). Builder output never triggers either; the behaviour is kept for hand-made and fuzzed files.

/// Cap on the rows a numeric or dictionary column may claim (TypeScript would try to allocate it).
pub const MAX_COLUMN_ROWS: f64 = (1u64 << 26) as f64;

pub const NUMERIC_ENCODING_INT_BITPACKED: u8 = 0;
pub const NUMERIC_ENCODING_FLOAT32: u8 = 1;
pub const NUMERIC_ENCODING_FLOAT64: u8 = 2;
pub const ENCODING_DICTIONARY: u8 = 3;

/// `columnCodec.readVarint`: little-endian base 128 as a double; bytes past the end read as 0.
fn read_varint_f64(bytes: &[u8], offset: usize) -> (f64, usize) {
    let mut value = 0.0f64;
    let mut scale = 1.0f64;
    let mut position = offset;
    loop {
        let byte = bytes.get(position).copied().unwrap_or(0);
        position += 1;
        value += f64::from(byte & 0x7f) * scale;
        if byte & 0x80 == 0 {
            return (value, position);
        }
        scale *= 128.0;
    }
}

/// `columnCodec.readBits`: most significant bit first, accumulated as a double like JavaScript.
fn read_bits(bytes: &[u8], bit_offset: usize, bit_width: u32) -> f64 {
    let mut remaining = bit_width;
    let mut position = bit_offset;
    if bit_width <= 53 {
        let mut value = 0u64;
        while remaining > 0 {
            let byte_index = position >> 3;
            let bit_in_byte = (position & 7) as u32;
            let readable = (8 - bit_in_byte).min(remaining);
            let byte = u32::from(bytes.get(byte_index).copied().unwrap_or(0));
            let chunk = (byte >> (8 - bit_in_byte - readable)) & ((1u32 << readable) - 1);
            value = (value << readable) + u64::from(chunk);
            position += readable as usize;
            remaining -= readable;
        }
        return value as f64;
    }
    let mut value = 0.0f64;
    while remaining > 0 {
        let byte_index = position >> 3;
        let bit_in_byte = (position & 7) as u32;
        let readable = (8 - bit_in_byte).min(remaining);
        let byte = u32::from(bytes.get(byte_index).copied().unwrap_or(0));
        let chunk = (byte >> (8 - bit_in_byte - readable)) & ((1u32 << readable) - 1);
        value = value * f64::from(1u32 << readable) + f64::from(chunk);
        position += readable as usize;
        remaining -= readable;
    }
    value
}

const DATA_VIEW_RANGE: &str = "Offset is outside the bounds of the DataView";

fn checked_row_count(row_count: f64) -> Result<usize, String> {
    if row_count > MAX_COLUMN_ROWS {
        return Err(format!("Invalid typed array length: {row_count}"));
    }
    Ok(row_count as usize)
}

/// `decodeI64Column`: exact signed 64-bit values as decimal strings.
pub fn decode_i64_column(bytes: &[u8]) -> Result<Vec<String>, String> {
    Ok(decode_i64_values(bytes)?.iter().map(i64::to_string).collect())
}

pub fn decode_i64_values(bytes: &[u8]) -> Result<Vec<i64>, String> {
    if bytes.len() < 4 {
        return Err("Truncated I64 column count".to_string());
    }
    let count = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    if bytes.len() != 4 + count * 8 {
        return Err("Invalid I64 column length".to_string());
    }
    Ok((0..count)
        .map(|i| i64::from_le_bytes(bytes[4 + i * 8..12 + i * 8].try_into().expect("8 bytes")))
        .collect())
}

/// `decodeNumericColumn`.
pub fn decode_numeric_column(bytes: &[u8]) -> Result<Vec<f64>, String> {
    let (row_count, after_row_count) = read_varint_f64(bytes, 0);
    let encoding = bytes.get(after_row_count).copied();
    let mut offset = after_row_count + 1;
    let rows = checked_row_count(row_count)?;

    match encoding {
        Some(NUMERIC_ENCODING_INT_BITPACKED) => {
            let Some(raw) = bytes.get(offset..offset + 8) else { return Err(DATA_VIEW_RANGE.to_string()) };
            let minimum = f64::from_le_bytes(raw.try_into().expect("8 bytes"));
            offset += 8;
            // A missing width byte is `undefined`: every row then reads zero bits.
            let bit_width = bytes.get(offset).copied().map(u32::from).unwrap_or(0);
            offset += 1;
            let mut values = Vec::with_capacity(rows);
            for row in 0..rows {
                values.push(minimum + read_bits(bytes, offset * 8 + row * bit_width as usize, bit_width));
            }
            Ok(values)
        }
        Some(NUMERIC_ENCODING_FLOAT32) => {
            let mut values = Vec::with_capacity(rows);
            for row in 0..rows {
                let start = offset + row * 4;
                let Some(raw) = bytes.get(start..start + 4) else { return Err(DATA_VIEW_RANGE.to_string()) };
                values.push(f64::from(f32::from_le_bytes(raw.try_into().expect("4 bytes"))));
            }
            Ok(values)
        }
        Some(NUMERIC_ENCODING_FLOAT64) => {
            let mut values = Vec::with_capacity(rows);
            for row in 0..rows {
                let start = offset + row * 8;
                let Some(raw) = bytes.get(start..start + 8) else { return Err(DATA_VIEW_RANGE.to_string()) };
                values.push(f64::from_le_bytes(raw.try_into().expect("8 bytes")));
            }
            Ok(values)
        }
        other => Err(format!(
            "Unknown numeric column encoding: {}",
            other.map_or("undefined".to_string(), |e| e.to_string())
        )),
    }
}

/// `decodeDictionaryColumn`: one pool id per row.
pub fn decode_dictionary_column(bytes: &[u8]) -> Result<Vec<u32>, String> {
    let (row_count, after_row_count) = read_varint_f64(bytes, 0);
    let encoding = bytes.get(after_row_count).copied();
    if encoding != Some(ENCODING_DICTIONARY) {
        return Err(format!(
            "Expected a dictionary column, got encoding {}",
            encoding.map_or("undefined".to_string(), |e| e.to_string())
        ));
    }
    let mut offset = after_row_count + 1;
    let (distinct_count, after_distinct) = read_varint_f64(bytes, offset);
    offset = after_distinct;
    let distinct_len = checked_row_count(distinct_count)?;
    let rows = checked_row_count(row_count)?;

    let mut distinct_ids = Vec::with_capacity(distinct_len.min(bytes.len() + 1));
    let mut previous = 0.0f64;
    for _ in 0..distinct_len {
        let (delta, next) = read_varint_f64(bytes, offset);
        previous += delta;
        // Stored into a Uint32Array: modulo 2^32.
        distinct_ids.push(previous as u64 as u32);
        offset = next;
    }

    let bit_width = bytes.get(offset).copied().map(u32::from).unwrap_or(0);
    offset += 1;
    let mut ids = Vec::with_capacity(rows);
    for row in 0..rows {
        let index = read_bits(bytes, offset * 8 + row * bit_width as usize, bit_width);
        // An index past the end is `undefined`, stored into a Uint32Array as 0.
        let id = if index < distinct_ids.len() as f64 { distinct_ids[index as usize] } else { 0 };
        ids.push(id);
    }
    Ok(ids)
}

/// `frontCodedBlock.readVarint`: i32 arithmetic with the shift count taken modulo 32; a `None` offset is JS `NaN`.
pub fn read_varint_u32(bytes: &[u8], offset: Option<usize>) -> (u32, Option<usize>) {
    let Some(mut position) = offset else { return (0, None) };
    let mut value = 0u32;
    let mut shift = 0u32;
    loop {
        let byte = bytes.get(position).copied().unwrap_or(0);
        position += 1;
        value |= u32::from(byte & 0x7f) << (shift & 31);
        if byte & 0x80 == 0 {
            return (value, Some(position));
        }
        shift += 7;
    }
}

/// One front-coded entry step shared by every walker: `value = value.slice(0, shared) + suffix`, in UTF-16 units.
/// Returns the offset after the entry.
pub fn front_coded_step(bytes: &[u8], offset: Option<usize>, value: &mut Vec<u16>) -> Option<usize> {
    let (shared, after_shared) = read_varint_u32(bytes, offset);
    let (suffix_length, after_length) = read_varint_u32(bytes, after_shared);
    value.truncate(shared as usize);
    let after_length = after_length?;
    let end = after_length.saturating_add(suffix_length as usize);
    let start = after_length.min(bytes.len());
    let stop = end.min(bytes.len());
    if start < stop {
        value.extend(String::from_utf8_lossy(&bytes[start..stop]).encode_utf16());
    }
    Some(end)
}

/// `forEachFrontCodedEntry` over `count` entries starting at byte 0.
pub fn front_coded_entries(bytes: &[u8], count: usize, mut visit: impl FnMut(usize, &[u16])) {
    let mut offset = Some(0usize);
    let mut value: Vec<u16> = Vec::new();
    for rank in 0..count {
        offset = front_coded_step(bytes, offset, &mut value);
        visit(rank, &value);
    }
}
