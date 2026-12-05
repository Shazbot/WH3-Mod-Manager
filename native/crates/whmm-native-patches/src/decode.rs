//! `readNativePatchPackEntry` and `decompressNativePatchPayload` (`src/nativePatches/planner.ts`): the bounded read of one
//! indexed pack entry and the payload decoder, function for function. Hand ports: `collectFrameOffsets`,
//! `zstdDeclaredFrameSize`, `xxhash32`, the LZ4 block and frame decoder (every checksum, first frame only). The zstd frame
//! decode itself uses the `zstd` crate with the npm package's stream semantics, inflate uses `flate2`.
//!
//! Entries are plain data (`PackedFile`), so a hand-made index (the parity fixtures) and a real pack index go through the
//! same code. The pack is opened per read and its live length is used (TS `fstatSync`).
use std::fs::File;
use std::io;

use whmm_core::js::number_to_string;
use whmm_core::pack::ReadAt;
use zstd::stream::raw::{Decoder, InBuffer, Operation, OutBuffer};

/// `MAX_TOTAL_PAYLOAD_BYTES` (manifest.ts): the default decoded bound and the stored-size ceiling.
pub const MAX_TOTAL_PAYLOAD_BYTES: f64 = 512.0 * 1024.0 * 1024.0;
const MIB: f64 = 1024.0 * 1024.0;
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

/// A `PackedFile` of the TS index: the fields the reader uses. Numbers are `f64` because a hand index can hold values
/// JavaScript would hold (fractional, negative, past 2^53).
#[derive(Debug, Clone, PartialEq)]
pub struct PackedFile {
    pub name: String,
    pub file_size: f64,
    pub start_pos: f64,
    pub is_compressed: bool,
}

type Res<T> = Result<T, String>;

const ZSTD_MAGIC: [u8; 4] = [0x28, 0xb5, 0x2f, 0xfd];
const LZ4_MAGIC: [u8; 4] = [0x04, 0x22, 0x4d, 0x18];

fn is_safe_integer(value: f64) -> bool {
    value.is_finite() && value.fract() == 0.0 && value.abs() <= MAX_SAFE_INTEGER
}

/// `collectFrameOffsets`: the offsets of `magic` in insertion order (0, then 4, then 0..=min(32, len-4) ascending).
fn collect_frame_offsets(bytes: &[u8], magic: &[u8; 4]) -> Vec<usize> {
    let mut result: Vec<usize> = Vec::new();
    let mut add = |offset: usize| {
        if !result.contains(&offset) {
            result.push(offset);
        }
    };
    if bytes.len() >= 4 && bytes[0..4] == *magic {
        add(0);
    }
    if bytes.len() >= 8 && bytes[4..8] == *magic {
        add(4);
    }
    if bytes.len() >= 4 {
        for index in 0..=32usize.min(bytes.len() - 4) {
            if bytes[index..index + 4] == *magic {
                add(index);
            }
        }
    }
    result
}

/// `zstdDeclaredFrameSize`.
fn zstd_declared_frame_size(bytes: &[u8], offset: usize) -> Res<f64> {
    if offset + 5 > bytes.len() {
        return Err("truncated Zstandard frame header".into());
    }
    let descriptor = bytes[offset + 4];
    let content_size_flag = descriptor >> 6;
    let single_segment = descriptor & 0x20 != 0;
    let dictionary_size = [0usize, 1, 2, 4][(descriptor & 3) as usize];
    let cursor = offset + 5 + usize::from(!single_segment) + dictionary_size;
    let content_size_length = match content_size_flag {
        0 => usize::from(single_segment),
        1 => 2,
        2 => 4,
        _ => 8,
    };
    if content_size_length == 0 {
        return Err("Zstandard frame omits its content size; refusing an unbounded decode".into());
    }
    if cursor + content_size_length > bytes.len() {
        return Err("truncated Zstandard frame content-size field".into());
    }
    let mut size: u64 = 0;
    for i in (0..content_size_length).rev() {
        size = (size << 8) | u64::from(bytes[cursor + i]);
    }
    if content_size_length == 2 {
        size += 256;
    }
    if size > MAX_SAFE_INTEGER as u64 {
        return Err("Zstandard frame content size exceeds the safe integer range".into());
    }
    Ok(size as f64)
}

/// `xxhash32` (seed 0) over `bytes[start..end]`.
pub fn xxhash32(bytes: &[u8], start: usize, end: usize) -> u32 {
    const P1: u32 = 0x9e37_79b1;
    const P2: u32 = 0x85eb_ca77;
    const P3: u32 = 0xc2b2_ae3d;
    const P4: u32 = 0x27d4_eb2f;
    const P5: u32 = 0x1656_67b1;
    let round = |accumulator: u32, input: u32| accumulator.wrapping_add(input.wrapping_mul(P2)).rotate_left(13).wrapping_mul(P1);
    let word = |at: usize| u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
    let mut cursor = start;
    let mut hash: u32;
    if end - start >= 16 {
        let mut v1 = P1.wrapping_add(P2);
        let mut v2 = P2;
        let mut v3 = 0u32;
        let mut v4 = 0u32.wrapping_sub(P1);
        let limit = end - 16;
        loop {
            v1 = round(v1, word(cursor));
            v2 = round(v2, word(cursor + 4));
            v3 = round(v3, word(cursor + 8));
            v4 = round(v4, word(cursor + 12));
            cursor += 16;
            if cursor > limit {
                break;
            }
        }
        hash = v1.rotate_left(1).wrapping_add(v2.rotate_left(7)).wrapping_add(v3.rotate_left(12)).wrapping_add(v4.rotate_left(18));
    } else {
        hash = P5;
    }
    hash = hash.wrapping_add((end - start) as u32);
    while cursor + 4 <= end {
        hash = hash.wrapping_add(word(cursor).wrapping_mul(P3)).rotate_left(17).wrapping_mul(P4);
        cursor += 4;
    }
    while cursor < end {
        hash = hash.wrapping_add(u32::from(bytes[cursor]).wrapping_mul(P5)).rotate_left(11).wrapping_mul(P1);
        cursor += 1;
    }
    hash ^= hash >> 15;
    hash = hash.wrapping_mul(P2);
    hash ^= hash >> 13;
    hash = hash.wrapping_mul(P3);
    hash ^= hash >> 16;
    hash
}

/// `decompressLz4Block`: returns the new written length. `output` is at least `max_length` long.
fn decompress_lz4_block(compressed: &[u8], output: &mut [u8], initial_length: usize, max_length: usize, dictionary_start: usize) -> Res<usize> {
    let mut input = 0usize;
    let mut written = initial_length;
    while input < compressed.len() {
        let token = compressed[input];
        input += 1;
        let mut literal_length = usize::from(token >> 4);
        if literal_length == 15 {
            let mut extension = 255usize;
            while extension == 255 {
                if input >= compressed.len() {
                    return Err("truncated LZ4 literal length".into());
                }
                extension = usize::from(compressed[input]);
                input += 1;
                literal_length += extension;
            }
        }
        if input + literal_length > compressed.len() || written + literal_length > max_length {
            return Err("LZ4 literals exceed the encoded input or output limit".into());
        }
        output[written..written + literal_length].copy_from_slice(&compressed[input..input + literal_length]);
        input += literal_length;
        written += literal_length;
        if input == compressed.len() {
            break;
        }
        if input + 2 > compressed.len() {
            return Err("truncated LZ4 match offset".into());
        }
        let distance = usize::from(u16::from_le_bytes([compressed[input], compressed[input + 1]]));
        input += 2;
        if distance == 0 || distance > written - dictionary_start {
            return Err("invalid LZ4 match offset".into());
        }
        let mut match_length = usize::from(token & 0x0f);
        if match_length == 15 {
            let mut extension = 255usize;
            while extension == 255 {
                if input >= compressed.len() {
                    return Err("truncated LZ4 match length".into());
                }
                extension = usize::from(compressed[input]);
                input += 1;
                match_length += extension;
            }
        }
        match_length += 4;
        if written + match_length > max_length {
            return Err("LZ4 match exceeds the decoded output limit".into());
        }
        let source = written - distance;
        for offset in 0..match_length {
            output[written + offset] = output[source + offset];
        }
        written += match_length;
    }
    if input != compressed.len() {
        return Err("LZ4 block has trailing bytes".into());
    }
    Ok(written)
}

fn le_u32(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

/// `decompressLz4FrameBounded`: the first frame at `offset` only; bytes after its end mark are ignored.
fn decompress_lz4_frame_bounded(bytes: &[u8], offset: usize, max_output_bytes: f64) -> Res<Vec<u8>> {
    let mut cursor = offset;
    if cursor + 7 > bytes.len() || le_u32(bytes, cursor) != 0x184d_2204 {
        return Err("truncated LZ4 frame header".into());
    }
    cursor += 4;
    let descriptor_start = cursor;
    let flags = bytes[cursor];
    cursor += 1;
    let block_descriptor = bytes[cursor];
    cursor += 1;
    if flags >> 6 != 1 || flags & 0x02 != 0 || block_descriptor & 0x8f != 0 {
        return Err("unsupported or invalid LZ4 frame descriptor".into());
    }
    let block_max_code = (block_descriptor >> 4) & 7;
    let block_max_size = [0usize, 0, 0, 0, 64 * 1024, 256 * 1024, 1024 * 1024, 4 * 1024 * 1024][usize::from(block_max_code)];
    if block_max_size == 0 {
        return Err("invalid LZ4 maximum block size".into());
    }
    let independent_blocks = flags & 0x20 != 0;
    let block_checksum = flags & 0x10 != 0;
    let has_content_size = flags & 0x08 != 0;
    let content_checksum = flags & 0x04 != 0;
    let mut declared_size: Option<usize> = None;
    if has_content_size {
        if cursor + 8 > bytes.len() {
            return Err("truncated LZ4 content size".into());
        }
        let size = u64::from_le_bytes(bytes[cursor..cursor + 8].try_into().unwrap());
        if size > MAX_SAFE_INTEGER as u64 || size as f64 > max_output_bytes {
            return Err("LZ4 content size exceeds the decoded output limit".into());
        }
        declared_size = Some(size as usize);
        cursor += 8;
    }
    if flags & 0x01 != 0 {
        if cursor + 4 > bytes.len() {
            return Err("truncated LZ4 dictionary ID".into());
        }
        return Err("LZ4 dictionary frames are not supported".into());
    }
    if cursor >= bytes.len() {
        return Err("truncated LZ4 header checksum".into());
    }
    let expected_header_checksum = ((xxhash32(bytes, descriptor_start, cursor) >> 8) & 0xff) as u8;
    let actual = bytes[cursor];
    cursor += 1;
    if actual != expected_header_checksum {
        return Err("LZ4 header checksum mismatch".into());
    }

    // From here on the bound is used as a buffer size too; any bound past the address space behaves as "unbounded".
    let max_out: usize = if max_output_bytes >= usize::MAX as f64 { usize::MAX } else { max_output_bytes as usize };
    let mut output = vec![0u8; declared_size.unwrap_or(64 * 1024).max(1).min(max_out.max(1))];
    let mut output_length = 0usize;
    let ensure_output = |output: &mut Vec<u8>, required: usize| -> Res<()> {
        if required > max_out {
            return Err(format!("LZ4 frame exceeds the {}-byte output limit", number_to_string(max_output_bytes)));
        }
        if required <= output.len() {
            return Ok(());
        }
        let mut next_size = output.len().max(1);
        while next_size < required {
            next_size = max_out.min(required.max(next_size.saturating_mul(2)));
        }
        output.resize(next_size, 0);
        Ok(())
    };
    loop {
        if cursor + 4 > bytes.len() {
            return Err("truncated LZ4 block header".into());
        }
        let block_header = le_u32(bytes, cursor);
        cursor += 4;
        if block_header == 0 {
            break;
        }
        let uncompressed = block_header & 0x8000_0000 != 0;
        let block_size = (block_header & 0x7fff_ffff) as usize;
        if block_size == 0 || block_size > block_max_size || cursor + block_size > bytes.len() {
            return Err("invalid or truncated LZ4 block".into());
        }
        let block_start = cursor;
        let block_end = block_start + block_size;
        let prior_dictionary_start = if independent_blocks { output_length } else { output_length.saturating_sub(64 * 1024) };
        if uncompressed {
            ensure_output(&mut output, output_length + block_size)?;
            output[output_length..output_length + block_size].copy_from_slice(&bytes[block_start..block_end]);
            output_length += block_size;
        } else {
            // Reserve the declared frame bound, or the largest representable frame, before block decode.
            let block_ceiling = max_out.min(output_length + block_max_size);
            ensure_output(&mut output, block_ceiling)?;
            output_length = decompress_lz4_block(&bytes[block_start..block_end], &mut output, output_length, block_ceiling, prior_dictionary_start)?;
        }
        cursor = block_end;
        if block_checksum {
            if cursor + 4 > bytes.len() {
                return Err("truncated LZ4 block checksum".into());
            }
            if le_u32(bytes, cursor) != xxhash32(bytes, block_start, block_end) {
                return Err("LZ4 block checksum mismatch".into());
            }
            cursor += 4;
        }
    }
    if content_checksum {
        if cursor + 4 > bytes.len() {
            return Err("truncated LZ4 content checksum".into());
        }
        if le_u32(bytes, cursor) != xxhash32(&output, 0, output_length) {
            return Err("LZ4 content checksum mismatch".into());
        }
    }
    if let Some(declared) = declared_size {
        if output_length != declared {
            return Err(format!("LZ4 decoded {output_length} bytes, expected {declared}"));
        }
    }
    output.truncate(output_length);
    Ok(output)
}

/// `decompressZstd` of `src/native/zstd.ts` (every frame, concatenated; a truncated frame yields the partial output; the
/// engine text carries the `zstd: ` prefix) with the output memory capped: at most `keep` bytes are kept, the rest is
/// decoded and only counted, so the reported length stays the exact decoded length.
fn zstd_decompress_counted(data: &[u8], keep: usize) -> Res<(Vec<u8>, usize)> {
    let fail = |error: io::Error| format!("zstd: {error}");
    let mut decoder = Decoder::new().map_err(fail)?;
    let mut input = InBuffer::around(data);
    let mut chunk = vec![0u8; zstd::zstd_safe::DCtx::out_size()];
    let mut out: Vec<u8> = Vec::new();
    let mut total = 0usize;
    loop {
        let before = input.pos();
        let mut output = OutBuffer::around(&mut chunk[..]);
        decoder.run(&mut input, &mut output).map_err(fail)?;
        let written = output.pos();
        total += written;
        if out.len() <= keep {
            out.extend_from_slice(&chunk[..written]);
        }
        // Same exit as the C++ loop of the npm package: input consumed and the last chunk did not fill the buffer.
        if input.pos() >= data.len() && written < chunk.len() {
            break;
        }
        // Not in the npm loop: a decoder that neither reads nor writes would spin forever there.
        if written == 0 && input.pos() == before {
            break;
        }
    }
    Ok((out, total))
}

/// Node's `inflateRawSync` / `inflateSync` with `maxOutputLength`. The texts are the engine's (D-NP-ENGINE-TEXT) except
/// that they never contain "; " (the join separator of the caller).
fn inflate(payload: &[u8], zlib_header: bool, max: f64) -> Res<Vec<u8>> {
    use flate2::{Decompress, FlushDecompress, Status};
    if !(1.0..=MAX_SAFE_INTEGER).contains(&max) {
        return Err(format!(
            "The value of \"options.maxOutputLength\" is out of range. It must be >= 1 and <= 9007199254740991. Received {}",
            number_to_string(max)
        ));
    }
    let mut decoder = Decompress::new(zlib_header);
    let mut out: Vec<u8> = Vec::new();
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        let in_before = decoder.total_in();
        let out_before = decoder.total_out();
        let status = decoder.decompress(&payload[in_before as usize..], &mut chunk, FlushDecompress::None).map_err(|e| e.to_string())?;
        let consumed = decoder.total_in() - in_before;
        let produced = (decoder.total_out() - out_before) as usize;
        out.extend_from_slice(&chunk[..produced]);
        if out.len() as f64 > max {
            return Err(format!("Cannot create a Buffer larger than {} bytes", number_to_string(max)));
        }
        if status == Status::StreamEnd {
            return Ok(out);
        }
        if consumed == 0 && produced == 0 {
            return Err("unexpected end of file".into());
        }
    }
}

/// `decompressNativePatchPayload`: zstd frames, then the first LZ4 frame, then inflate, strictly in that order; every failed
/// attempt contributes one message.
pub fn decompress_native_patch_payload(bytes: &[u8], max_output_bytes: f64, context: &str) -> Res<Vec<u8>> {
    let mut errors: Vec<String> = Vec::new();
    for offset in collect_frame_offsets(bytes, &ZSTD_MAGIC) {
        let attempt = (|| -> Res<Vec<u8>> {
            let declared_size = zstd_declared_frame_size(bytes, offset)?;
            if declared_size > max_output_bytes {
                return Err(format!("declared size {} exceeds {}", number_to_string(declared_size), number_to_string(max_output_bytes)));
            }
            // `declared_size <= max`: keeping `max + 1` bytes is enough to tell an over-long output from a good one.
            let keep = if max_output_bytes >= usize::MAX as f64 { usize::MAX } else { max_output_bytes as usize };
            let (output, length) = zstd_decompress_counted(&bytes[offset..], keep)?;
            if length as f64 > max_output_bytes || length as f64 != declared_size {
                return Err(format!("decoded size {length} disagrees with declared size {}", number_to_string(declared_size)));
            }
            Ok(output)
        })();
        match attempt {
            Ok(output) => return Ok(output),
            Err(message) => errors.push(message),
        }
    }
    for offset in collect_frame_offsets(bytes, &LZ4_MAGIC) {
        match decompress_lz4_frame_bounded(bytes, offset, max_output_bytes) {
            Ok(output) => return Ok(output),
            Err(message) => errors.push(message),
        }
    }
    for offset in [4usize, 0, 8, 12, 16] {
        if offset >= bytes.len() {
            continue;
        }
        for zlib_header in [false, true] {
            match inflate(&bytes[offset..], zlib_header, max_output_bytes) {
                Ok(output) => return Ok(output),
                Err(message) => errors.push(message),
            }
        }
    }
    let mut representative: Vec<&str> = errors.iter().take(3).map(String::as_str).collect();
    representative.extend(errors.iter().skip(errors.len().saturating_sub(3)).map(String::as_str));
    Err(format!(
        "failed to decode packed payload {context} within {} bytes: {}",
        number_to_string(max_output_bytes),
        representative.join("; ")
    ))
}

/// Node's text for a failed `openSync` (`ENOENT: no such file or directory, open '<path>'`).
pub fn node_open_error(path: &str, error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::NotFound => format!("ENOENT: no such file or directory, open '{path}'"),
        io::ErrorKind::PermissionDenied => format!("EACCES: permission denied, open '{path}'"),
        _ => format!("{error}, open '{path}'"),
    }
}

/// `short_read_by` (diagnostic harness only) makes the read of the stored bytes come back that many bytes short, as the TS
/// harness stubs `readSync` for its short-read fixture. `open_path` reads another file than the one the messages name (a
/// flow run that substitutes a staged pack for the logical path).
#[derive(Clone, Copy, Default)]
pub struct ReadHooks<'a> {
    pub short_read_by: usize,
    pub open_path: Option<&'a str>,
    /// Called with the path of the pack file before it is opened (the planner records which packs it reads).
    pub on_open: Option<&'a dyn Fn(&str)>,
}

/// `readNativePatchPackEntry`: one indexed entry with the bounded-read checks, in the TS order.
pub fn read_native_patch_pack_entry(pack_path: &str, entry: &PackedFile, max_decoded_bytes: f64, expected_decoded_bytes: Option<f64>) -> Res<Vec<u8>> {
    read_native_patch_pack_entry_with(pack_path, entry, max_decoded_bytes, expected_decoded_bytes, ReadHooks::default())
}

pub fn read_native_patch_pack_entry_with(
    pack_path: &str,
    entry: &PackedFile,
    max_decoded_bytes: f64,
    expected_decoded_bytes: Option<f64>,
    hooks: ReadHooks,
) -> Res<Vec<u8>> {
    let open_path = hooks.open_path.unwrap_or(pack_path);
    if let Some(on_open) = hooks.on_open {
        on_open(open_path);
    }
    let file = File::open(open_path).map_err(|error| node_open_error(open_path, &error))?;
    if !is_safe_integer(entry.file_size) || entry.file_size < 0.0 || !is_safe_integer(entry.start_pos) || entry.start_pos < 0.0 {
        return Err(format!("invalid index range for {} in {pack_path}", entry.name));
    }
    let max_stored_bytes = (MAX_TOTAL_PAYLOAD_BYTES + MIB).min(max_decoded_bytes + MIB);
    if entry.file_size > max_stored_bytes {
        return Err(format!("stored payload {} exceeds the bounded read limit ({} bytes)", entry.name, number_to_string(entry.file_size)));
    }
    let size = file.metadata().map_err(|error| error.to_string())?.len();
    if entry.start_pos + entry.file_size > size as f64 {
        return Err(format!("index range for {} extends beyond {pack_path}", entry.name));
    }
    if !entry.is_compressed && entry.file_size > max_decoded_bytes {
        return Err(format!("uncompressed payload {} exceeds the {}-byte limit", entry.name, number_to_string(max_decoded_bytes)));
    }
    let length = entry.file_size as usize;
    let mut bytes = vec![0u8; length];
    let mut read = 0usize;
    while read < length {
        let count = file.read_at(&mut bytes[read..], entry.start_pos as u64 + read as u64).map_err(|error| error.to_string())?;
        if count == 0 {
            break;
        }
        read += count;
    }
    let read = read.saturating_sub(hooks.short_read_by);
    if read != length {
        return Err(format!("short read for {} in {pack_path}: {read}/{length}", entry.name));
    }
    let decoded = if entry.is_compressed {
        decompress_native_patch_payload(&bytes, max_decoded_bytes, &format!("{pack_path}:{}", entry.name))?
    } else {
        bytes
    };
    if let Some(expected) = expected_decoded_bytes {
        if decoded.len() as f64 != expected {
            return Err(format!("payload {} has {} decoded bytes, expected {}", entry.name, decoded.len(), number_to_string(expected)));
        }
    }
    Ok(decoded)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xxhash32_known_vectors() {
        let hash = |text: &[u8]| xxhash32(text, 0, text.len());
        assert_eq!(hash(b""), 0x02cc_5d05);
        assert_eq!(hash(b"a"), 0x550d_7456);
        assert_eq!(hash(b"abc"), 0x32d1_53ff);
        assert_eq!(hash(b"Nobody inspects the spammish repetition"), 0xe229_3b2f);
        // A sub-range hashes like the same bytes alone.
        assert_eq!(xxhash32(b"xxabcxx", 2, 5), 0x32d1_53ff);
    }

    #[test]
    fn frame_offsets_follow_the_ts_insertion_order() {
        let mut bytes = vec![0u8; 40];
        bytes[0..4].copy_from_slice(&ZSTD_MAGIC);
        bytes[4..8].copy_from_slice(&ZSTD_MAGIC);
        bytes[20..24].copy_from_slice(&ZSTD_MAGIC);
        bytes[33..37].copy_from_slice(&ZSTD_MAGIC);
        // 33 lies past the scanned window (0..=32); 0 and 4 come first, then ascending.
        assert_eq!(collect_frame_offsets(&bytes, &ZSTD_MAGIC), vec![0, 4, 20]);
        assert!(collect_frame_offsets(&[1, 2, 3], &ZSTD_MAGIC).is_empty());
        let mut at_four = vec![9u8; 8];
        at_four[4..8].copy_from_slice(&LZ4_MAGIC);
        assert_eq!(collect_frame_offsets(&at_four, &LZ4_MAGIC), vec![4]);
    }

    #[test]
    fn zstd_declared_sizes() {
        // single segment, flag 0: one size byte
        assert_eq!(zstd_declared_frame_size(&[0x28, 0xb5, 0x2f, 0xfd, 0x20, 0x05], 0), Ok(5.0));
        // flag 1: two bytes plus 256, window byte present
        assert_eq!(zstd_declared_frame_size(&[0x28, 0xb5, 0x2f, 0xfd, 0x40, 0x00, 0x2c, 0x00], 0), Ok(300.0));
        // no size
        assert!(zstd_declared_frame_size(&[0x28, 0xb5, 0x2f, 0xfd, 0x00, 0x58], 0).unwrap_err().starts_with("Zstandard frame omits its content size"));
        assert_eq!(zstd_declared_frame_size(&[0x28, 0xb5, 0x2f, 0xfd], 0).unwrap_err(), "truncated Zstandard frame header");
        assert_eq!(zstd_declared_frame_size(&[0x28, 0xb5, 0x2f, 0xfd, 0x40, 0x00], 0).unwrap_err(), "truncated Zstandard frame content-size field");
        // flag 3: eight bytes, past the safe integers
        let mut huge = vec![0x28, 0xb5, 0x2f, 0xfd, 0xe0];
        huge.extend_from_slice(&[0xff; 8]);
        assert_eq!(zstd_declared_frame_size(&huge, 0).unwrap_err(), "Zstandard frame content size exceeds the safe integer range");
    }

    fn lz4_frame(flags: u8, bd: u8, content_size: Option<u64>, blocks: &[(bool, &[u8])], content: Option<&[u8]>) -> Vec<u8> {
        let mut out = LZ4_MAGIC.to_vec();
        let mut descriptor = vec![flags, bd];
        if let Some(size) = content_size {
            descriptor.extend_from_slice(&size.to_le_bytes());
        }
        out.extend_from_slice(&descriptor);
        out.push(((xxhash32(&descriptor, 0, descriptor.len()) >> 8) & 0xff) as u8);
        for (stored, data) in blocks {
            let header = data.len() as u32 | if *stored { 0x8000_0000 } else { 0 };
            out.extend_from_slice(&header.to_le_bytes());
            out.extend_from_slice(data);
            if flags & 0x10 != 0 {
                out.extend_from_slice(&xxhash32(data, 0, data.len()).to_le_bytes());
            }
        }
        out.extend_from_slice(&0u32.to_le_bytes());
        if let Some(content) = content {
            out.extend_from_slice(&xxhash32(content, 0, content.len()).to_le_bytes());
        }
        out
    }

    #[test]
    fn lz4_stored_and_compressed_blocks_with_every_checksum() {
        // flags: version 01, independent blocks, block checksum, content size, content checksum
        let flags = 0b0110_0000 | 0x10 | 0x08 | 0x04;
        let frame = lz4_frame(flags, 0x40, Some(5), &[(true, b"hello")], Some(b"hello"));
        assert_eq!(decompress_lz4_frame_bounded(&frame, 0, 100.0).unwrap(), b"hello");
        // token 0x1f: 1 literal 'a' then a match of length 4+15+... with offset 1: "a" + 20 x 'a'
        let block = [0x1f, b'a', 0x01, 0x00, 0x01];
        let frame = lz4_frame(0b0110_0000, 0x40, None, &[(false, &block)], None);
        assert_eq!(decompress_lz4_frame_bounded(&frame, 0, 100.0).unwrap(), vec![b'a'; 21]);
        assert_eq!(decompress_lz4_frame_bounded(&frame, 0, 10.0).unwrap_err(), "LZ4 match exceeds the decoded output limit");
        // tamper: block checksum, content checksum, header checksum, content size
        let good = lz4_frame(flags, 0x40, Some(5), &[(true, b"hello")], Some(b"hello"));
        let mut bad_block = good.clone();
        let at = bad_block.len() - 16;
        bad_block[at] ^= 1; // a checksum byte of the block
        assert!(decompress_lz4_frame_bounded(&bad_block, 0, 100.0).is_err());
        let mut bad_content = good.clone();
        *bad_content.last_mut().unwrap() ^= 1;
        assert_eq!(decompress_lz4_frame_bounded(&bad_content, 0, 100.0).unwrap_err(), "LZ4 content checksum mismatch");
        let mut bad_header = good.clone();
        bad_header[4 + 2 + 8] ^= 1;
        assert_eq!(decompress_lz4_frame_bounded(&bad_header, 0, 100.0).unwrap_err(), "LZ4 header checksum mismatch");
        assert_eq!(decompress_lz4_frame_bounded(&good, 0, 4.0).unwrap_err(), "LZ4 content size exceeds the decoded output limit");
        let wrong_size = lz4_frame(0b0110_0000 | 0x08, 0x40, Some(6), &[(true, b"hello")], None);
        assert_eq!(decompress_lz4_frame_bounded(&wrong_size, 0, 100.0).unwrap_err(), "LZ4 decoded 5 bytes, expected 6");
        // only the first frame is decoded; bytes after the end mark are ignored
        let mut two = good.clone();
        two.extend_from_slice(&good);
        assert_eq!(decompress_lz4_frame_bounded(&two, 0, 100.0).unwrap(), b"hello");
    }

    #[test]
    fn lz4_refusals() {
        assert_eq!(decompress_lz4_frame_bounded(&LZ4_MAGIC, 0, 10.0).unwrap_err(), "truncated LZ4 frame header");
        let reserved_flag = lz4_frame(0b0110_0010, 0x40, None, &[], None);
        assert_eq!(decompress_lz4_frame_bounded(&reserved_flag, 0, 10.0).unwrap_err(), "unsupported or invalid LZ4 frame descriptor");
        let block_code_3 = lz4_frame(0b0110_0000, 0x30, None, &[], None);
        assert_eq!(decompress_lz4_frame_bounded(&block_code_3, 0, 10.0).unwrap_err(), "invalid LZ4 maximum block size");
        // dictionary flag (needs the 4 ID bytes to get past the truncation check)
        let mut dictionary = LZ4_MAGIC.to_vec();
        dictionary.extend_from_slice(&[0b0110_0001, 0x40, 0, 0, 0, 0, 0]);
        assert_eq!(decompress_lz4_frame_bounded(&dictionary, 0, 10.0).unwrap_err(), "LZ4 dictionary frames are not supported");
        // independent blocks: a match may not reach into the previous block
        let first = [0x10, b'a'];
        let reaching = [0x01, 0x01, 0x00];
        let frame = lz4_frame(0b0110_0000, 0x40, None, &[(false, &first), (false, &reaching)], None);
        assert_eq!(decompress_lz4_frame_bounded(&frame, 0, 100.0).unwrap_err(), "invalid LZ4 match offset");
        // linked blocks may
        let linked = lz4_frame(0b0100_0000, 0x40, None, &[(false, &first), (false, &reaching)], None);
        assert_eq!(decompress_lz4_frame_bounded(&linked, 0, 100.0).unwrap(), b"aaaaaa");
    }

    #[test]
    fn payload_error_joins_the_first_and_last_three_messages() {
        let message = decompress_native_patch_payload(&[0xaa; 9], 100.0, "p:n").unwrap_err();
        let tail = message.strip_prefix("failed to decode packed payload p:n within 100 bytes: ").unwrap();
        // 10 inflate attempts (offsets 4,0,8 are < 9; 12 and 16 are skipped: 3 offsets x 2 = 6 messages), joined 3 + 3.
        assert_eq!(tail.split("; ").count(), 6);
        assert_eq!(decompress_native_patch_payload(&[], 100.0, "p:n").unwrap_err(), "failed to decode packed payload p:n within 100 bytes: ");
        // fewer than six messages repeat: one LZ4 failure -> three + three of the same message
        let lz4_only = decompress_native_patch_payload(&LZ4_MAGIC, 100.0, "p:n").unwrap_err();
        assert!(lz4_only.contains("truncated LZ4 frame header; "));
    }

    #[test]
    fn zstd_frame_is_decoded_and_its_size_checked() {
        let data = b"hello decoder hello decoder".to_vec();
        let frame = zstd::bulk::compress(&data, 3).unwrap();
        assert_eq!(decompress_native_patch_payload(&frame, 100.0, "p:n").unwrap(), data);
        let over = decompress_native_patch_payload(&frame, 10.0, "p:n").unwrap_err();
        assert!(over.contains("declared size 27 exceeds 10"), "{over}");
        // The stream decoder of the npm package stops after the first small frame: the same result as the TS golden.
        let mut two = frame.clone();
        two.extend_from_slice(&frame);
        assert_eq!(decompress_native_patch_payload(&two, 100.0, "p:n").unwrap(), data);
        // A truncated frame yields the partial output, which then disagrees with the declared size.
        let truncated = decompress_native_patch_payload(&frame[..frame.len() - 3], 100.0, "p:n").unwrap_err();
        assert!(truncated.contains(" disagrees with declared size 27"), "{truncated}");
    }

    fn temp_pack(name: &str, bytes: &[u8]) -> String {
        let path = std::env::temp_dir().join(format!("whmm-decode-{}-{name}", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        path.to_string_lossy().into_owned()
    }

    #[test]
    fn bounded_read_checks_run_in_the_ts_order() {
        let path = temp_pack("bounded.pack", b"hello decoder");
        let entry = |file_size: f64, start_pos: f64, is_compressed: bool| PackedFile { name: "n".into(), file_size, start_pos, is_compressed };
        let read = |entry: &PackedFile, max: f64| read_native_patch_pack_entry(&path, entry, max, None);
        assert_eq!(read(&entry(13.0, 0.0, false), MAX_TOTAL_PAYLOAD_BYTES).unwrap(), b"hello decoder");
        assert_eq!(read(&entry(1.5, 0.0, false), 100.0).unwrap_err(), format!("invalid index range for n in {path}"));
        assert_eq!(read(&entry(13.0, -1.0, false), 100.0).unwrap_err(), format!("invalid index range for n in {path}"));
        assert_eq!(read(&entry(9_007_199_254_740_992.0, 0.0, false), 100.0).unwrap_err(), format!("invalid index range for n in {path}"));
        assert_eq!(read(&entry(2_097_152.0, 0.0, true), 10.0).unwrap_err(), "stored payload n exceeds the bounded read limit (2097152 bytes)");
        assert_eq!(read(&entry(20.0, 0.0, false), 100.0).unwrap_err(), format!("index range for n extends beyond {path}"));
        assert_eq!(read(&entry(13.0, 0.0, false), 10.0).unwrap_err(), "uncompressed payload n exceeds the 10-byte limit");
        assert_eq!(read_native_patch_pack_entry(&path, &entry(13.0, 0.0, false), 100.0, Some(5.0)).unwrap_err(), "payload n has 13 decoded bytes, expected 5");
        let short = read_native_patch_pack_entry_with(&path, &entry(13.0, 0.0, false), 100.0, None, ReadHooks { short_read_by: 1, ..ReadHooks::default() });
        assert_eq!(short.unwrap_err(), format!("short read for n in {path}: 12/13"));
        let missing = format!("{path}.missing");
        assert_eq!(read_native_patch_pack_entry(&missing, &entry(1.0, 0.0, false), 100.0, None).unwrap_err(), format!("ENOENT: no such file or directory, open '{missing}'"));
        let _ = std::fs::remove_file(&path);
    }
}
