//! Byte-exact ports of `src/vanillaDbCache/{checksum,columnCodec,frontCodedBlock}.ts` (encode side only).

pub const FRONT_CODED_CHECKPOINT_INTERVAL: usize = 64;
/// `VANILLA_DB_CACHE_DICTIONARY_PROBE_BYTES`.
pub const DICTIONARY_PROBE_BYTES: usize = 2048;

const NUMERIC_ENCODING_INT_BITPACKED: u8 = 0;
const NUMERIC_ENCODING_FLOAT32: u8 = 1;
const NUMERIC_ENCODING_FLOAT64: u8 = 2;
const ENCODING_DICTIONARY: u8 = 3;
const MAX_BITPACKED_WIDTH: u32 = 32;

/// FNV-1a over bytes (`checksumBytes`).
pub fn checksum_bytes(bytes: &[u8]) -> u32 {
    let mut hash: u32 = 0x811c9dc5;
    for &b in bytes {
        hash ^= u32::from(b);
        hash = hash.wrapping_mul(0x01000193);
    }
    hash
}

fn write_varint(out: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        out.push((value & 0x7f) as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

/// Bits needed to hold 0..=span; zero when span is zero.
fn bit_width_for(span: u64) -> u32 {
    64 - span.leading_zeros()
}

fn packed_byte_length(count: usize, bit_width: u32) -> usize {
    (count * bit_width as usize).div_ceil(8)
}

/// Appends `count` values of `bit_width` bits each, most significant bit first (`writeBits`).
fn pack_bits(out: &mut Vec<u8>, values: impl Iterator<Item = u64>, count: usize, bit_width: u32) {
    let start = out.len();
    out.resize(start + packed_byte_length(count, bit_width), 0);
    if bit_width == 0 {
        return;
    }
    let mut bit_offset = 0usize;
    for value in values {
        for bit in (0..bit_width).rev() {
            if (value >> bit) & 1 == 1 {
                out[start + (bit_offset >> 3)] |= 0x80 >> (bit_offset & 7);
            }
            bit_offset += 1;
        }
    }
}

/// `encodeI64Column`: u32 row count then signed little-endian 64-bit values.
pub fn encode_i64_column(values: &[i64]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + values.len() * 8);
    out.extend_from_slice(&(values.len() as u32).to_le_bytes());
    for v in values {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

/// Integer-valued and not -0 (`isExactInteger`).
fn is_exact_integer(v: f64) -> bool {
    v.is_finite() && v.fract() == 0.0 && !(v == 0.0 && v.is_sign_negative())
}

/// `encodeNumericColumn`: bit-packed integers, else float32, else float64.
pub fn encode_numeric_column(values: &[f64]) -> Vec<u8> {
    let row_count = values.len();
    let mut all_integers = true;
    let mut all_float32 = true;
    let mut minimum = f64::INFINITY;
    let mut maximum = f64::NEG_INFINITY;
    for &v in values {
        if all_integers && !is_exact_integer(v) {
            all_integers = false;
        }
        // Math.fround round trip; NaN never compares equal, like JS.
        if all_float32 && f64::from(v as f32) != v {
            all_float32 = false;
        }
        if v < minimum {
            minimum = v;
        }
        if v > maximum {
            maximum = v;
        }
    }

    let span = if row_count == 0 { 0.0 } else { maximum - minimum };
    let mut out = Vec::new();
    if all_integers && row_count > 0 && span <= 4294967295.0 {
        let bit_width = bit_width_for(span as u64);
        if bit_width <= MAX_BITPACKED_WIDTH {
            write_varint(&mut out, row_count as u64);
            out.push(NUMERIC_ENCODING_INT_BITPACKED);
            out.extend_from_slice(&minimum.to_le_bytes());
            out.push(bit_width as u8);
            pack_bits(&mut out, values.iter().map(|&v| (v - minimum) as u64), row_count, bit_width);
            return out;
        }
    }

    let use_float32 = all_float32 && row_count > 0;
    write_varint(&mut out, row_count as u64);
    out.push(if use_float32 { NUMERIC_ENCODING_FLOAT32 } else { NUMERIC_ENCODING_FLOAT64 });
    // NaN bit patterns are kept as they are: V8's DataView writes whatever payload and sign it holds.
    for &v in values {
        if use_float32 {
            out.extend_from_slice(&(v as f32).to_le_bytes());
        } else {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
    out
}

/// `encodeDictionaryColumn`: distinct pool ids sorted and delta coded, then a bit-packed index per row.
pub fn encode_dictionary_column(pool_ids_per_row: &[u32]) -> Vec<u8> {
    let row_count = pool_ids_per_row.len();
    let mut distinct: Vec<u32> = pool_ids_per_row.to_vec();
    distinct.sort_unstable();
    distinct.dedup();
    let bit_width = bit_width_for(distinct.len().saturating_sub(1) as u64);

    let mut out = Vec::new();
    write_varint(&mut out, row_count as u64);
    out.push(ENCODING_DICTIONARY);
    write_varint(&mut out, distinct.len() as u64);
    let mut previous = 0u32;
    for &id in &distinct {
        write_varint(&mut out, u64::from(id - previous));
        previous = id;
    }
    out.push(bit_width as u8);
    pack_bits(
        &mut out,
        pool_ids_per_row.iter().map(|id| distinct.binary_search(id).expect("id is in its own dictionary") as u64),
        row_count,
        bit_width,
    );
    out
}

pub struct FrontCodedBlock {
    pub bytes: Vec<u8>,
    /// Byte offset of the first entry of each chunk of `FRONT_CODED_CHECKPOINT_INTERVAL`.
    pub checkpoints: Vec<u32>,
    pub count: usize,
}

/// Shared prefix in UTF-16 code units, backing off rather than splitting a surrogate pair.
pub fn shared_prefix_length(previous: &[u16], current: &[u16]) -> usize {
    let limit = previous.len().min(current.len());
    let mut shared = 0;
    while shared < limit && previous[shared] == current[shared] {
        shared += 1;
    }
    if shared > 0 && (0xd800..=0xdbff).contains(&previous[shared - 1]) {
        shared -= 1;
    }
    shared
}

/// `buildFrontCodedBlock`: values must already be sorted by UTF-16 code unit order.
pub fn build_front_coded_block<S: AsRef<[u16]>>(sorted_values: &[S]) -> FrontCodedBlock {
    let mut bytes = Vec::new();
    let mut checkpoints = Vec::with_capacity(sorted_values.len().div_ceil(FRONT_CODED_CHECKPOINT_INTERVAL));
    let mut previous: &[u16] = &[];
    for (rank, value) in sorted_values.iter().enumerate() {
        let value = value.as_ref();
        if rank % FRONT_CODED_CHECKPOINT_INTERVAL == 0 {
            checkpoints.push(bytes.len() as u32);
        }
        let shared = if rank % FRONT_CODED_CHECKPOINT_INTERVAL == 0 { 0 } else { shared_prefix_length(previous, value) };
        // TextEncoder replaces lone surrogates with U+FFFD, as from_utf16_lossy does.
        let suffix = String::from_utf16_lossy(&value[shared..]);
        write_varint(&mut bytes, shared as u64);
        write_varint(&mut bytes, suffix.len() as u64);
        bytes.extend_from_slice(suffix.as_bytes());
        previous = value;
    }
    FrontCodedBlock { bytes, checkpoints, count: sorted_values.len() }
}

pub fn checkpoint_bytes(checkpoints: &[u32]) -> Vec<u8> {
    checkpoints.iter().flat_map(|c| c.to_le_bytes()).collect()
}
