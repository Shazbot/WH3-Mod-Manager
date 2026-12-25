//! Port of `tools/esf/src/esf/compressed.ts`: the LZMA `COMPRESSED_DATA` block of `startpos.esf`.
//!
//! LZMA is `lzma-rust2` 0.25.0, the encoder/decoder `@napi-rs/lzma` 1.5.3 embeds, driven the way its `lzma`
//! namespace does (`LzmaWriter::new_use_header`, `LzmaReader::new_mem_limit(..)`), with a memory limit.

use std::io::{Cursor, Read, Write};

use lzma_rust2::{lzma_get_memory_usage_by_props, LzmaOptions, LzmaReader, LzmaWriter};

use crate::bail;
use crate::cancel::{cancelled_error, checkpoint};
use crate::caab::{
    parse_tables_for, read_caab_header, walk_nodes, StringTables, Value, ValueKind, Visitor,
};
use crate::error::{EsfError, Result};

pub const MARKER_U8_ARRAY: u8 = 0x46;

/// Where the three pieces of a compressed block live in the outer buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompressedEsfBlock {
    /// Raw LZMA stream, no container header of its own.
    pub stream: (usize, usize),
    /// Size the stream decompresses to, from COMPRESSED_DATA_INFO.
    pub uncompressed_size: u32,
    /// 5-byte LZMA properties blob.
    pub props: (usize, usize),
}

/// The byte span of a value in the outer file, marker included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

#[derive(Default)]
pub struct BlockSpans {
    pub stream: Option<(Span, (usize, usize))>,
    pub size: Option<(Span, u32)>,
    pub props: Option<(Span, (usize, usize))>,
}

struct BlockFinder {
    spans: BlockSpans,
}

impl Visitor for BlockFinder {
    fn value(&mut self, value: &Value, stack: &[&str]) -> Result<()> {
        let parent = stack.last().copied();
        let span = Span { start: value.start, end: value.end };
        if parent == Some("COMPRESSED_DATA")
            && value.kind == ValueKind::Array
            && value.marker == MARKER_U8_ARRAY
            && self.spans.stream.is_none()
        {
            self.spans.stream = Some((span, value.payload));
            return Ok(());
        }
        if parent != Some("COMPRESSED_DATA_INFO") {
            return Ok(());
        }
        if value.kind == ValueKind::U32 && self.spans.size.is_none() {
            self.spans.size = Some((span, value.num));
            return Ok(());
        }
        if value.kind == ValueKind::Array && value.marker == MARKER_U8_ARRAY && self.spans.props.is_none() {
            self.spans.props = Some((span, value.payload));
        }
        Ok(())
    }
}

pub fn find_block_spans(buf: &[u8], record_names_offset: usize, tables: &StringTables) -> Result<BlockSpans> {
    let mut finder = BlockFinder { spans: BlockSpans::default() };
    walk_nodes(buf, record_names_offset, tables, &mut finder)?;
    Ok(finder.spans)
}

/// `findCompressedEsfBlock`: None for files that are not wrapped (e.g. `map_data.esf`).
pub fn find_compressed_esf_block(buf: &[u8]) -> Result<Option<CompressedEsfBlock>> {
    let header = read_caab_header(buf)?;
    let tables = parse_tables_for(buf, header.codec_id, header.record_names_offset as usize)?;
    if !tables.record_names.iter().any(|name| name == "COMPRESSED_DATA") {
        return Ok(None);
    }
    let spans = find_block_spans(buf, header.record_names_offset as usize, &tables)?;
    match (spans.stream, spans.size, spans.props) {
        (Some((_, stream)), Some((_, size)), Some((_, props))) => {
            Ok(Some(CompressedEsfBlock { stream, uncompressed_size: size, props }))
        }
        _ => bail!("ESF declares COMPRESSED_DATA but the stream, its size or its LZMA properties could not be read."),
    }
}

const MAGIC_LZ4: u32 = 0x184d_2204;
const MAGIC_ZSTD: u32 = 0xfd2f_b528;

fn detect_format(props: &[u8]) -> &'static str {
    if props.len() < 4 {
        return "unknown";
    }
    let magic = u32::from_le_bytes([props[0], props[1], props[2], props[3]]);
    if magic == MAGIC_LZ4 {
        return "lz4";
    }
    if magic == MAGIC_ZSTD {
        return "zstd";
    }
    if props[0] == 0x5d {
        "lzma1"
    } else {
        "unknown"
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Bytes decoded between two cancel checks (one chunk decodes in well under a second).
const DECODE_CHUNK: usize = 8 * 1024 * 1024;

/// The largest dictionary a block may ask for. Only the first properties byte is fixed (`0x5d`); the dictionary size is
/// free. The game and this app write 256 KiB, the usual presets stop at 64 MiB, and liblzma's encoder stops at 1.5 GiB,
/// which is the limit here. (The decoder's window grows with the output, not with this number.)
const MAX_DICTIONARY: u32 = 3 << 29;

/// What a failed decode reports: an I/O error, too much memory, or the cancelled run.
enum DecodeError {
    Io(std::io::Error),
    Memory(String),
    Cancelled,
}

impl From<std::io::Error> for DecodeError {
    fn from(error: std::io::Error) -> Self {
        if error.kind() == std::io::ErrorKind::OutOfMemory {
            DecodeError::Memory(error.to_string())
        } else {
            DecodeError::Io(error)
        }
    }
}

/// `lzma.decompressSync` over `13 header bytes + stream`, stopping one byte past `size` so that a stream that does not
/// end where it should cannot grow without bound.
fn lzma_decompress(header: &[u8; 13], stream: &[u8], size: usize) -> std::result::Result<Vec<u8>, DecodeError> {
    if checkpoint().is_err() {
        return Err(DecodeError::Cancelled);
    }
    let input = Cursor::new(header.to_vec()).chain(stream);
    let mem_limit_kb = lzma_get_memory_usage_by_props(MAX_DICTIONARY, header[0])?;
    let mut reader = LzmaReader::new_mem_limit(input, mem_limit_kb, None)?;
    let limit = size.saturating_add(1);
    let mut out = Vec::new();
    loop {
        if checkpoint().is_err() {
            return Err(DecodeError::Cancelled);
        }
        let want = DECODE_CHUNK.min(limit - out.len());
        if want == 0 {
            return Ok(out);
        }
        // The declared size comes from the file, so memory is reserved as the output arrives.
        if out.capacity() - out.len() < want {
            let target = out.capacity().saturating_mul(2).clamp(out.len() + want, limit);
            out.try_reserve_exact(target - out.len()).map_err(|e| DecodeError::Memory(e.to_string()))?;
        }
        // `take(..).read_to_end` appends exactly what `read_to_end` over the whole stream would, chunk by chunk.
        if (&mut reader).take(want as u64).read_to_end(&mut out)? < want {
            return Ok(out);
        }
    }
}

fn memory_error(reason: String) -> EsfError {
    EsfError(format!("LZMA decompression needs more memory than is available or allowed: {reason}"))
}

/// `decompressEsfBlock`. `buf` is the outer file the block's ranges point into.
pub fn decompress_esf_block(buf: &[u8], block: &CompressedEsfBlock) -> Result<Vec<u8>> {
    let props = &buf[block.props.0..block.props.1];
    let stream = &buf[block.stream.0..block.stream.1];
    if props.len() != 5 {
        bail!("Unexpected LZMA properties length {}; expected 5.", props.len());
    }
    let format = detect_format(props);
    if format != "lzma1" {
        if format == "unknown" {
            bail!("Unrecognised compression format (properties {}).", hex(props));
        }
        bail!("Compressed block uses {format}, which is not supported yet; only LZMA1 is implemented.");
    }

    let mut header = [0u8; 13];
    header[..5].copy_from_slice(props);
    header[5..].copy_from_slice(&(block.uncompressed_size as u64).to_le_bytes());
    let size = block.uncompressed_size as usize;
    let decompressed = match lzma_decompress(&header, stream, size) {
        Ok(out) => out,
        Err(DecodeError::Cancelled) => return Err(cancelled_error()),
        Err(DecodeError::Memory(reason)) => return Err(memory_error(reason)),
        Err(DecodeError::Io(declared)) => {
            // Some blocks declare a size the stream does not reach; retry with the unknown-size marker.
            header[5..].copy_from_slice(&u64::MAX.to_le_bytes());
            match lzma_decompress(&header, stream, size) {
                Ok(out) => out,
                Err(DecodeError::Cancelled) => return Err(cancelled_error()),
                Err(DecodeError::Memory(reason)) => return Err(memory_error(reason)),
                Err(DecodeError::Io(_)) => bail!(
                    "LZMA decompression failed with both the declared size ({}) and an unknown size: {declared}",
                    block.uncompressed_size
                ),
            }
        }
    };
    if decompressed.len() != size {
        bail!("LZMA output size mismatch: got {} bytes, expected {size}.", decompressed.len());
    }
    Ok(decompressed)
}

/// `openEsfBuffer`: the inner bytes when the outer file wraps an LZMA block, else None (use the input as is).
pub fn open_esf_buffer(outer: &[u8]) -> Result<Option<Vec<u8>>> {
    match find_compressed_esf_block(outer)? {
        None => Ok(None),
        Some(block) => Ok(Some(decompress_esf_block(outer, &block)?)),
    }
}

/// Shipped blocks use a 256 KB dictionary, which is liblzma preset 0.
pub const VANILLA_PRESET: u32 = 0;

pub struct CompressedEsfPieces {
    pub stream: Vec<u8>,
    pub props: [u8; 5],
    pub uncompressed_size: usize,
}

/// `compressEsfBlock`: an LZMA "alone" container, split into properties and stream (the 8 byte size is dropped).
pub fn compress_esf_block(inner: &[u8]) -> Result<CompressedEsfPieces> {
    let mut container: Vec<u8> = Vec::new();
    let io = |e: std::io::Error| EsfError(e.to_string());
    let mut writer =
        LzmaWriter::new_use_header(&mut container, &LzmaOptions::with_preset(VANILLA_PRESET), None).map_err(io)?;
    for chunk in inner.chunks(8 * 1024 * 1024) {
        checkpoint()?;
        writer.write_all(chunk).map_err(io)?;
    }
    checkpoint()?;
    writer.finish().map_err(io)?;
    if container.len() < 13 {
        bail!("LZMA container too short ({} bytes).", container.len());
    }
    let mut props = [0u8; 5];
    props.copy_from_slice(&container[..5]);
    let stream = container.split_off(13);
    Ok(CompressedEsfPieces { stream, props, uncompressed_size: inner.len() })
}
