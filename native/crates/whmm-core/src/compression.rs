//! Port of `decompressPackedPayload` (src/packCore/compression.ts). The search order, offsets and cap
//! semantics mirror the TypeScript implementation exactly; keep them in sync.
use std::cell::RefCell;
use std::fmt;
use std::io::Read;

use flate2::{Decompress, FlushDecompress, Status};

const ZSTD_MAGIC: [u8; 4] = [0x28, 0xb5, 0x2f, 0xfd];
const LZ4_MAGIC: [u8; 4] = [0x04, 0x22, 0x4d, 0x18];

/// Carries the last codec error message (what the TS version reports after "Failed to decompress...").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecompressError(pub String);

impl fmt::Display for DecompressError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for DecompressError {}

enum CodecError {
    Oversize,
    Other(String),
}

fn oversize_message(max: usize) -> String {
    format!("decompressed payload exceeds {max} bytes")
}

/// Where a codec puts what it decodes: all of it, or only its start and its length.
trait Output: Default {
    /// Whether the thread keeps its zstd context afterwards. Only for scans of many payloads: the context holds a window
    /// of up to several MiB, which the long-lived threads of the app should not hold on to.
    const KEEP_CONTEXT: bool = false;
    fn push(&mut self, bytes: &[u8]);
    fn len(&self) -> usize;
}

impl Output for Vec<u8> {
    fn push(&mut self, bytes: &[u8]) {
        self.extend_from_slice(bytes);
    }
    fn len(&self) -> usize {
        Vec::len(self)
    }
}

/// The first bytes of a payload and how long all of it is.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct PayloadHead<const N: usize> {
    pub head: Vec<u8>,
    pub length: usize,
}

impl<const N: usize> Output for PayloadHead<N> {
    const KEEP_CONTEXT: bool = true;
    fn push(&mut self, bytes: &[u8]) {
        let wanted = N.saturating_sub(self.head.len()).min(bytes.len());
        self.head.extend_from_slice(&bytes[..wanted]);
        self.length += bytes.len();
    }
    fn len(&self) -> usize {
        self.length
    }
}

/// What the codecs need besides their output, kept per thread. The zstd context holds the window of the last payload;
/// reusing it saves allocating and faulting in that memory for every file (see [`Output::KEEP_CONTEXT`]).
struct Scratch {
    zstd: Option<zstd::stream::raw::Decoder<'static>>,
    chunk: Vec<u8>,
}

thread_local! {
    static SCRATCH: RefCell<Scratch> = const {
        RefCell::new(Scratch { zstd: None, chunk: Vec::new() })
    };
}

fn with_chunk<T>(run: impl FnOnce(&mut Scratch) -> T) -> T {
    SCRATCH.with_borrow_mut(|scratch| {
        scratch.chunk.resize(64 * 1024, 0);
        run(scratch)
    })
}

/// Reads at most `max` bytes; more is an oversize error.
fn read_capped<O: Output>(mut reader: impl Read, max: usize) -> Result<O, CodecError> {
    with_chunk(|scratch| {
        let mut out = O::default();
        loop {
            match reader.read(&mut scratch.chunk) {
                Ok(0) => return Ok(out),
                Ok(read) => out.push(&scratch.chunk[..read]),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(CodecError::Other(e.to_string())),
            }
            if out.len() > max {
                return Err(CodecError::Oversize);
            }
        }
    })
}

/// Node's zlib output chunk size. Its sync loop only stops at the end of a frame when the last output
/// chunk was not full, so a total that is a multiple of this size makes it start decoding the next frame.
const NODE_CHUNK: usize = 16 * 1024;

/// Mirrors Node's `zstdDecompressSync`: decodes the first frame (plus following frames only in the
/// chunk-boundary quirk above), ignores other trailing bytes, and returns whatever was produced when the
/// input ends mid-frame (no error for truncation). Node rejects `maxOutputLength` below 1.
fn zstd_decode<O: Output>(payload: &[u8], max: usize) -> Result<O, CodecError> {
    use zstd::stream::raw::{Decoder, Operation};
    if max == 0 {
        return Err(CodecError::Other("maxOutputLength must be >= 1".to_string()));
    }
    with_chunk(|scratch| {
        let other = |e: std::io::Error| CodecError::Other(e.to_string());
        let mut fresh = None;
        let slot = if O::KEEP_CONTEXT { &mut scratch.zstd } else { &mut fresh };
        let decoder = match slot {
            Some(decoder) => {
                decoder.reinit().map_err(other)?;
                decoder
            }
            empty => empty.insert(Decoder::new().map_err(other)?),
        };
        let chunk = &mut scratch.chunk;
        let mut out = O::default();
        let mut pos = 0usize;
        loop {
            let status = decoder
                .run_on_buffers(&payload[pos..], chunk)
                .map_err(other)?;
            pos += status.bytes_read;
            out.push(&chunk[..status.bytes_written]);
            if out.len() > max {
                return Err(CodecError::Oversize);
            }
            if status.remaining == 0 {
                if out.len() == 0 || out.len() % NODE_CHUNK != 0 || pos >= payload.len() {
                    return Ok(out);
                }
                decoder.reinit().map_err(other)?;
            } else if status.bytes_read == 0 && status.bytes_written == 0 {
                return Ok(out);
            }
        }
    })
}

fn lz4_decode<O: Output>(payload: &[u8], max: usize) -> Result<O, CodecError> {
    read_capped(lz4_flex::frame::FrameDecoder::new(payload), max)
}

fn inflate<O: Output>(payload: &[u8], zlib_header: bool, max: usize) -> Result<O, CodecError> {
    if max == 0 {
        return Err(CodecError::Other("maxOutputLength must be >= 1".to_string()));
    }
    let mut d = Decompress::new(zlib_header);
    with_chunk(|scratch| {
        let chunk = &mut scratch.chunk;
        let mut out = O::default();
        loop {
            let in_before = d.total_in();
            let out_before = d.total_out();
            let status = d
                .decompress(&payload[in_before as usize..], chunk, FlushDecompress::None)
                .map_err(|e| CodecError::Other(e.to_string()))?;
            let consumed = d.total_in() - in_before;
            let produced = (d.total_out() - out_before) as usize;
            out.push(&chunk[..produced]);
            if out.len() > max {
                return Err(CodecError::Oversize);
            }
            if status == Status::StreamEnd {
                return Ok(out);
            }
            if consumed == 0 && produced == 0 {
                return Err(CodecError::Other("unexpected end of file".to_string()));
            }
        }
    })
}

fn msg(e: CodecError, max: usize) -> String {
    match e {
        CodecError::Oversize => oversize_message(max),
        CodecError::Other(m) => m,
    }
}

/// Decompresses a CA pack payload, trying zstd, LZ4 frame, magicless zstd, then raw/zlib inflate at
/// several offsets. Output longer than `max_output` is an error; output equal to it is allowed.
pub fn decompress_packed_payload(input: &[u8], max_output: usize) -> Result<Vec<u8>, DecompressError> {
    decompress(input, max_output)
}

/// Decodes the usual pack payload (the logical size, then exactly one zstd frame) into the start of `out`, which only
/// ever grows, and gives the logical size. `None`: anything else, or more than `max_output` bytes; the caller then uses
/// [`decompress_packed_payload`].
pub(crate) fn decompress_usual_payload(
    decoder: &mut Option<zstd::bulk::Decompressor<'static>>,
    input: &[u8],
    out: &mut Vec<u8>,
    max_output: usize,
) -> Option<usize> {
    let (size, frame) = input.split_first_chunk::<4>()?;
    let size = u32::from_le_bytes(*size) as usize;
    if size > max_output
        || !frame.starts_with(&ZSTD_MAGIC)
        || zstd::zstd_safe::find_frame_compressed_size(frame) != Ok(frame.len())
    {
        return None;
    }
    if out.len() < size {
        out.resize(size, 0);
    }
    let decoder = match decoder {
        Some(decoder) => decoder,
        empty => empty.insert(zstd::bulk::Decompressor::new().ok()?),
    };
    let written = decoder.decompress_to_buffer(frame, &mut out[..size]).ok()?;
    (written == size).then_some(size)
}

/// [`decompress_packed_payload`] for a caller that wants the first `N` bytes and the length: the whole payload is still
/// decoded, so it fails on exactly the same inputs, but it is not kept.
pub fn decompress_packed_payload_head<const N: usize>(
    input: &[u8],
    max_output: usize,
) -> Result<PayloadHead<N>, DecompressError> {
    decompress(input, max_output)
}

fn decompress<O: Output>(input: &[u8], max_output: usize) -> Result<O, DecompressError> {
    let len = input.len();
    let mut offsets: Vec<usize> = Vec::new();
    let mut zstd_offsets: Vec<usize> = Vec::new();
    let mut lz4_offsets: Vec<usize> = Vec::new();
    let add = |offsets: &mut Vec<usize>, o: usize| {
        if o < len && !offsets.contains(&o) {
            offsets.push(o);
        }
    };
    add(&mut offsets, 4);
    add(&mut offsets, 0);
    if len >= 4 {
        for index in 0..=(len - 4).min(32) {
            let head = &input[index..index + 4];
            if head == ZSTD_MAGIC {
                add(&mut offsets, index);
                zstd_offsets.push(index);
            }
            if head == LZ4_MAGIC {
                add(&mut offsets, index);
                lz4_offsets.push(index);
            }
        }
    }
    add(&mut offsets, 8);
    add(&mut offsets, 12);
    add(&mut offsets, 16);

    let mut last_error: Option<String> = None;
    let mut oversized: Vec<usize> = Vec::new();

    for &offset in &offsets {
        let payload = &input[offset..];
        if payload.len() < 4 || payload[..4] != ZSTD_MAGIC {
            continue;
        }
        match zstd_decode(payload, max_output) {
            Ok(v) => return Ok(v),
            Err(e) => {
                if matches!(e, CodecError::Oversize) {
                    oversized.push(offset);
                }
                last_error = Some(msg(e, max_output));
            }
        }
    }
    for &offset in &offsets {
        let payload = &input[offset..];
        if payload.len() < 4 || payload[..4] != LZ4_MAGIC {
            continue;
        }
        match lz4_decode(payload, max_output) {
            Ok(v) => return Ok(v),
            Err(e) => last_error = Some(msg(e, max_output)),
        }
    }
    for &offset in &offsets {
        if zstd_offsets.contains(&offset) || lz4_offsets.contains(&offset) || oversized.contains(&offset) {
            continue;
        }
        let payload = &input[offset..];
        if payload.len() < 4 {
            continue;
        }
        match zstd_decode(payload, max_output) {
            Ok(v) => return Ok(v),
            Err(e) => last_error = Some(msg(e, max_output)),
        }
    }
    for &offset in &offsets {
        let payload = &input[offset..];
        if payload.len() < 2 {
            continue;
        }
        if let Ok(v) = inflate(payload, false, max_output) {
            return Ok(v);
        }
        match inflate::<O>(payload, true, max_output) {
            Ok(v) => return Ok(v),
            Err(e) => last_error = Some(msg(e, max_output)),
        }
    }
    Err(DecompressError(last_error.unwrap_or_else(|| "undefined".to_string())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use std::io::Write;

    fn compress(kind: u8, data: &[u8]) -> Vec<u8> {
        match kind {
            0 => zstd::encode_all(data, 3).unwrap(),
            1 => {
                let mut e = lz4_flex::frame::FrameEncoder::new(Vec::new());
                e.write_all(data).unwrap();
                e.finish().unwrap()
            }
            2 => {
                let mut e = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
                e.write_all(data).unwrap();
                e.finish().unwrap()
            }
            _ => {
                let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
                e.write_all(data).unwrap();
                e.finish().unwrap()
            }
        }
    }

    proptest! {
        #[test]
        fn round_trip(data in proptest::collection::vec(any::<u8>(), 1..4096), kind in 0u8..4,
                      prefix in proptest::sample::select(vec![0usize, 4, 8, 16]),
                      prefix_bytes in proptest::collection::vec(any::<u8>(), 16)) {
            // Inflate has no magic, and offset 4 is tried first, so arbitrary data there can decode
            // spuriously (inherent to the algorithm, same in TS). Use a 4-byte prefix or zero padding.
            let prefix = if kind >= 2 { prefix.max(4) } else { prefix };
            let mut payload = if kind >= 2 && prefix != 4 { vec![0u8; prefix] } else { prefix_bytes[..prefix].to_vec() };
            payload.extend(compress(kind, &data));
            let out = decompress_packed_payload(&payload, data.len()).unwrap();
            prop_assert_eq!(out, data);
        }

        /// The head of a payload fails on the same inputs as the whole of it, damaged ones included.
        #[test]
        fn head_agrees_with_the_whole(data in proptest::collection::vec(any::<u8>(), 1..4096), kind in 0u8..4,
                                      damage in any::<proptest::sample::Index>(), cap in 0usize..8192) {
            let mut payload = vec![0u8; 4];
            payload.extend(compress(kind, &data));
            let at = damage.index(payload.len());
            payload[at] ^= 0x5a;
            let whole = decompress_packed_payload(&payload, cap);
            let head = decompress_packed_payload_head::<148>(&payload, cap);
            match (whole, head) {
                (Ok(whole), Ok(head)) => {
                    prop_assert_eq!(head.length, whole.len());
                    prop_assert_eq!(&head.head[..], &whole[..whole.len().min(148)]);
                }
                (Err(whole), Err(head)) => prop_assert_eq!(whole, head),
                (whole, head) => prop_assert!(false, "{whole:?} and {head:?}"),
            }
        }

        #[test]
        fn arbitrary_bytes_never_panic(data in proptest::collection::vec(any::<u8>(), 0..2048), cap in 0usize..4096) {
            if let Ok(out) = decompress_packed_payload(&data, cap) {
                prop_assert!(out.len() <= cap);
            }
        }
    }

    #[test]
    fn cap_boundaries() {
        let data = vec![7u8; 1000];
        for kind in 0..4 {
            let c = compress(kind, &data);
            assert!(decompress_packed_payload(&c, 1000).is_ok(), "kind {kind}");
            assert!(decompress_packed_payload(&c, 999).is_err(), "kind {kind}");
        }
    }

    #[test]
    fn empty_and_tiny_fail() {
        assert!(decompress_packed_payload(&[], 10).is_err());
        assert!(decompress_packed_payload(&[1], 10).is_err());
        assert!(decompress_packed_payload(&[1, 2, 3], 10).is_err());
    }
}
