//! Port of `tools/esf/src/esf/recompress.ts`: rebuild a compressed ESF around a new inner file.

use crate::bail;
use crate::cancel::checkpoint;
use crate::caab::{parse_tables_for, read_caab_header};
use crate::compressed::{
    compress_esf_block, decompress_esf_block, find_block_spans, find_compressed_esf_block, MARKER_U8_ARRAY,
};
use crate::error::Result;
use crate::tree::build_tree;
use crate::writer::{cauleb128_length, write_caab_buffer, write_cauleb128};

const MARKER_U32: u8 = 0x08;

fn encode_u8_array(payload: &[u8]) -> Box<[u8]> {
    let mut out = Vec::with_capacity(1 + cauleb128_length(payload.len()) + payload.len());
    out.push(MARKER_U8_ARRAY);
    write_cauleb128(&mut out, payload.len(), 0);
    out.extend_from_slice(payload);
    out.into()
}

fn encode_u32_full(value: u32) -> Box<[u8]> {
    let mut out = vec![MARKER_U32];
    out.extend_from_slice(&value.to_le_bytes());
    out.into()
}

pub struct RepackResult {
    pub buffer: Vec<u8>,
    pub uncompressed_size: usize,
    pub compressed_size: usize,
    pub original_compressed_size: usize,
}

/// `repackCompressedEsf`: swaps the stream, its declared size and its properties, then recomputes block sizes.
pub fn repack_compressed_esf(outer: &[u8], inner: &[u8]) -> Result<RepackResult> {
    let Some(original) = find_compressed_esf_block(outer)? else {
        bail!("Input is not a compressed ESF; there is nothing to repack.");
    };
    let header = read_caab_header(outer)?;
    let tables = parse_tables_for(outer, header.codec_id, header.record_names_offset as usize)?;
    let spans = find_block_spans(outer, header.record_names_offset as usize, &tables)?;
    let (Some((stream_span, _)), Some((size_span, _)), Some((props_span, _))) =
        (spans.stream, spans.size, spans.props)
    else {
        bail!("Could not locate the compressed stream, its size and its properties in the outer ESF.");
    };
    checkpoint()?;
    let pieces = compress_esf_block(inner)?;
    checkpoint()?;

    let mut tree = build_tree(outer, header.record_names_offset as usize, &tables)?;
    let replacements = [
        ("compressed stream", stream_span, encode_u8_array(&pieces.stream)),
        ("uncompressed size", size_span, encode_u32_full(pieces.uncompressed_size as u32)),
        ("LZMA properties", props_span, encode_u8_array(&pieces.props)),
    ];
    for (label, span, data) in replacements {
        if !tree.replace_byte_range(span.start, span.end, &data)? {
            bail!("Could not splice the {label} at [{}, {}).", span.start, span.end);
        }
    }
    let buffer = write_caab_buffer(&header, &tables, &mut tree, outer)?;
    Ok(RepackResult {
        buffer,
        uncompressed_size: pieces.uncompressed_size,
        compressed_size: pieces.stream.len(),
        original_compressed_size: original.stream.1 - original.stream.0,
    })
}

/// `repackAndVerify`: repack, reopen the result and check it decompresses to `inner`.
pub fn repack_and_verify(outer: &[u8], inner: &[u8]) -> Result<RepackResult> {
    let result = repack_compressed_esf(outer, inner)?;
    checkpoint()?;
    let Some(reopened) = find_compressed_esf_block(&result.buffer)? else {
        bail!("Repacked file no longer reports a compressed block.");
    };
    let decoded = decompress_esf_block(&result.buffer, &reopened)?;
    checkpoint()?;
    if decoded != inner {
        bail!(
            "Repacked stream decompresses to {} bytes that differ from the {} bytes written.",
            decoded.len(),
            inner.len()
        );
    }
    Ok(result)
}
