import { requireNativeBinding, type NativeBinding } from "../native/loader";
import { DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES } from "./types";

/** Payloads smaller than this are decoded on the calling thread; larger ones go to the libuv pool. */
export const NATIVE_DECOMPRESS_SYNC_THRESHOLD_BYTES = 64 * 1024;

export class UnsupportedPackCodecError extends Error {
  readonly code = "UNSUPPORTED_CODEC";

  constructor(message: string, cause?: unknown) {
    super(message, { cause });
    this.name = "UnsupportedPackCodecError";
  }
}

/** A missing addon (or `WHMM_NATIVE=off`) is reported as an unsupported codec, which callers map to `UNSUPPORTED`. */
const requireBinding = (): NativeBinding => {
  try {
    return requireNativeBinding("Pack payload decompression");
  } catch (error) {
    throw new UnsupportedPackCodecError(error instanceof Error ? error.message : String(error), error);
  }
};

const failureMessage = (context: string | undefined, reason: string): string =>
  `Failed to decompress packed payload${context ? ` (${context})` : ""}: ${reason}`;

/**
 * Decompresses supported CA pack payload frames (zstd, LZ4, raw/zlib deflate) in the Rust addon: the sync binding below
 * `NATIVE_DECOMPRESS_SYNC_THRESHOLD_BYTES`, the libuv pool otherwise. Failures are wrapped into one message shape.
 */
export const decompressPackedPayload = async (
  buffer: Buffer,
  context?: string,
  maxOutputBytes = DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES,
): Promise<Buffer> => {
  if (!Number.isSafeInteger(maxOutputBytes) || maxOutputBytes < 0) {
    throw new Error(`maxOutputBytes must be a non-negative safe integer, got ${maxOutputBytes}`);
  }
  const binding = requireBinding();
  try {
    return buffer.length < NATIVE_DECOMPRESS_SYNC_THRESHOLD_BYTES
      ? binding.decompressPackedPayloadSync(buffer, maxOutputBytes)
      : await binding.decompressPackedPayloadAsync(buffer, maxOutputBytes);
  } catch (error) {
    throw new Error(failureMessage(context, error instanceof Error ? error.message : String(error)));
  }
};
