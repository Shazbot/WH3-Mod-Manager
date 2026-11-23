// No electron import: shared by the Electron main process and the headless CLI/MCP.
import { requireNativeBinding } from "./loader";

/** Level the former npm zstd package used when none was passed. */
export const DEFAULT_ZSTD_LEVEL = 3;

const asBuffer = (data: Uint8Array): Buffer =>
  Buffer.isBuffer(data) ? data : Buffer.from(data.buffer, data.byteOffset, data.byteLength);

/**
 * Drop-in for the npm zstd package `compress`: one frame, byte-identical output, runs on the libuv pool. Rejects with the
 * addon-unavailable error (see `requireNativeBinding`) when the Rust addon is missing or `WHMM_NATIVE=off`.
 */
export const compress = async (data: Uint8Array, level: number = DEFAULT_ZSTD_LEVEL): Promise<Buffer> => {
  const binding = requireNativeBinding("zstd compression");
  try {
    return await binding.zstdCompress(asBuffer(data), level);
  } catch (error) {
    throw new Error(`zstd: ${error instanceof Error ? error.message : String(error)}`);
  }
};

/** Drop-in for the npm zstd package `decompress`: every frame, concatenated frames and frames without a content size. */
export const decompress = async (data: Uint8Array): Promise<Buffer> => {
  const binding = requireNativeBinding("zstd decompression");
  try {
    return await binding.zstdDecompress(asBuffer(data));
  } catch (error) {
    throw new Error(`zstd: ${error instanceof Error ? error.message : String(error)}`);
  }
};
