import { compressFrame, decompressFrame } from "lz4-napi";
import { compress, decompress } from "@mongodb-js/zstd";
import type { CompressionCodecs } from "../../src/compressionAnalysis/analyzer";
import { ZSTD_COMPRESSION_LEVEL } from "../../src/compressionAnalysis/policy";

/**
 * The npm codecs the Rust addon replaced. Tests only: they are the byte-for-byte oracle for the native frames
 * and the injected codecs of the analyzer/compressor policy tests. Production code no longer imports them.
 */
export const createNpmCodecs = (): CompressionCodecs => ({
  lz4Compress: compressFrame,
  lz4Decompress: decompressFrame,
  zstdCompress: (data) => compress(data, ZSTD_COMPRESSION_LEVEL),
  zstdDecompress: decompress,
});
