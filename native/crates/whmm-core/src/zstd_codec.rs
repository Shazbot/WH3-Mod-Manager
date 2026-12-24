//! Plain zstd `compress` / `decompress` with the semantics of the npm zstd package 7 (the npm package this replaced):
//! `ZSTD_compress` at the given level (libzstd 1.5.6, see the version test in `codec_bench.rs`) and a
//! `ZSTD_decompressStream` loop that accepts frames without a content size and concatenated frames.
use std::io::Read as _;

use zstd::stream::raw::{Decoder, InBuffer, Operation, OutBuffer};

/// Level the npm package used when none was passed.
pub const DEFAULT_LEVEL: i32 = 3;

/// One simple-API frame, byte-identical to `ZSTD_compress(.., level)`.
pub fn compress(data: &[u8], level: i32) -> Result<Vec<u8>, String> {
    zstd::bulk::compress(data, level).map_err(|e| e.to_string())
}

/// Mirrors the npm decoder loop: stream until the input is consumed and the output buffer is flushed. Truncated input
/// is not an error (the partial output is returned), trailing bytes that are not a frame are.
pub fn decompress(data: &[u8]) -> Result<Vec<u8>, String> {
    let mut decoder = Decoder::new().map_err(|e| e.to_string())?;
    let mut input = InBuffer::around(data);
    let mut chunk = vec![0u8; zstd::zstd_safe::DCtx::out_size()];
    let mut out = Vec::new();
    loop {
        let mut output = OutBuffer::around(&mut chunk[..]);
        decoder.run(&mut input, &mut output).map_err(|e| e.to_string())?;
        let written = output.pos();
        out.extend_from_slice(&chunk[..written]);
        // Same exit as the C++ loop: input consumed and the last chunk did not fill the buffer.
        if input.pos() >= data.len() && written < chunk.len() {
            break;
        }
    }
    Ok(out)
}

/// Decode complete frames for persistent data, rejecting a truncated frame.
pub fn decompress_complete(data: &[u8]) -> Result<Vec<u8>, String> {
    zstd::stream::decode_all(data).map_err(|error| error.to_string())
}

/// Decode complete frames of at most `limit` bytes, for a file whose contents are not trusted.
pub fn decompress_bounded(data: &[u8], limit: u64) -> Result<Vec<u8>, String> {
    let decoder = zstd::stream::read::Decoder::new(data).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    decoder
        .take(limit.saturating_add(1))
        .read_to_end(&mut out)
        .map_err(|e| e.to_string())?;
    if out.len() as u64 > limit {
        return Err(format!("Decompressed data exceeds {limit} bytes"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(n: usize) -> Vec<u8> {
        (0..n).map(|i| ((i * 7 + i / 13) % 251) as u8).collect()
    }

    #[test]
    fn round_trips_at_levels() {
        for level in [1, 3, 19] {
            for n in [0, 1, 1000, 300_000] {
                let data = sample(n);
                assert_eq!(decompress(&compress(&data, level).unwrap()).unwrap(), data, "level {level} n {n}");
            }
        }
    }

    #[test]
    fn decodes_concatenated_frames() {
        let a = sample(5000);
        let b = sample(131_072 + 17);
        let mut joined = compress(&a, 3).unwrap();
        joined.extend(compress(&b, 1).unwrap());
        let mut expected = a;
        expected.extend(b);
        assert_eq!(decompress(&joined).unwrap(), expected);
    }

    #[test]
    fn decodes_frame_without_content_size() {
        // Streaming encoder omits the content size from the header.
        let data = sample(200_000);
        let mut encoder = zstd::stream::write::Encoder::new(Vec::new(), 3).unwrap();
        std::io::Write::write_all(&mut encoder, &data).unwrap();
        let frame = encoder.finish().unwrap();
        assert_eq!(decompress(&frame).unwrap(), data);
    }

    #[test]
    fn empty_input_is_empty_output_and_garbage_errors() {
        assert!(decompress(&[]).unwrap().is_empty());
        assert!(decompress(&[1, 2, 3, 4, 5, 6, 7, 8]).is_err());
        let mut frame = compress(&sample(100), 3).unwrap();
        frame.extend_from_slice(&[9, 9, 9, 9]);
        assert!(decompress(&frame).is_err());
    }

    #[test]
    fn truncated_frame_returns_partial_output() {
        let frame = compress(&sample(100_000), 3).unwrap();
        let partial = decompress(&frame[..frame.len() / 2]).unwrap();
        assert!(partial.len() < 100_000);
    }
}
