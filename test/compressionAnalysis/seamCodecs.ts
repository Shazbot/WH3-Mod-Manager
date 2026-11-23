import * as zlib from "node:zlib";
import type { CompressionCodecs } from "../../src/compressionAnalysis/analyzer";
import { ZSTD_COMPRESSION_LEVEL } from "../../src/compressionAnalysis/policy";
import { requireNativeBinding } from "../../src/native/loader";

const MAX_OUTPUT = 1024 ** 3;

/**
 * Codecs for the analyzer/compressor test seam (the sequential TypeScript loop), backed by the Rust addon: the loop is
 * compared with the native pipeline, and the frame bytes themselves are pinned by the frozen goldens
 * (`test/fixtures/nativeCodecGoldens.json`, see `test/native/zstdCodec.node.test.ts`).
 */
export const createNativeSeamCodecs = (): CompressionCodecs => ({
  lz4Compress: (data) => requireNativeBinding("test seam").compressPayload(data, "LZ4", ZSTD_COMPRESSION_LEVEL),
  lz4Decompress: (data) => requireNativeBinding("test seam").decompressPackedPayloadAsync(data, MAX_OUTPUT),
  zstdCompress: (data) => requireNativeBinding("test seam").compressPayload(data, "ZSTD", ZSTD_COMPRESSION_LEVEL),
  zstdDecompress: (data) => requireNativeBinding("test seam").decompressPackedPayloadAsync(data, MAX_OUTPUT),
});

/** Addon-independent lossless codecs (not frame-compatible with the real ones) for tests that run under WHMM_NATIVE=off. */
export const createStubCodecs = (): CompressionCodecs => ({
  lz4Compress: async (data) => zlib.deflateRawSync(data),
  lz4Decompress: async (data) => zlib.inflateRawSync(data),
  zstdCompress: async (data) => zlib.zstdCompressSync(data),
  zstdDecompress: async (data) => zlib.zstdDecompressSync(data),
});
