// Rust-backed read-only pack reader (Milestone 2), used by async GUI serializer index and selected-payload reads.
import { getNativeBinding, type NativePackReaderHandle } from "../native/loader";
import { DEFAULT_MAX_INDEX_BYTES, type CorePack, type CorePackEntry, type PackCoreContext } from "./types";

const resolveMaxIndexBytes = (context: PackCoreContext): number => {
  const maxIndexBytes = context.maxIndexBytes ?? DEFAULT_MAX_INDEX_BYTES;
  if (!Number.isSafeInteger(maxIndexBytes) || maxIndexBytes < 0) {
    throw new Error(`maxIndexBytes must be a non-negative safe integer, got ${maxIndexBytes}`);
  }
  return maxIndexBytes;
};

/** Open Rust handle. Close it when done; reads share no cursor. */
export type NativePackReader = NativePackReaderHandle;

/** `readPackIndex` through Rust; undefined when the binding is unavailable (use the TS path). */
export const readPackIndexNative = (packPath: string, context: PackCoreContext): CorePack | undefined => {
  const binding = getNativeBinding();
  if (!binding) return undefined;
  const reader = binding.NativePackReader.open(packPath, context.game, resolveMaxIndexBytes(context));
  try {
    return reader.toCorePack();
  } finally {
    reader.close();
  }
};

export interface NativePackIndexMetadata {
  fileSize: number;
  header: Pick<
    CorePack["header"],
    "signature" | "byteMask" | "refFileCount" | "dependencyIndexSize" | "fileCount" | "fileIndexSize" | "headerBuffer"
  >;
  dependencies: string[];
  entries: CorePackEntry[];
}

/** Async Rust metadata read using a compact buffer instead of one N-API object per entry. */
export const readPackIndexMetadataNativeAsync = async (
  packPath: string,
  context: PackCoreContext,
): Promise<NativePackIndexMetadata | undefined> => {
  const reader = await openNativePackReaderAsync(packPath, context);
  if (!reader) return undefined;
  try {
    return await readPackIndexMetadataFromReaderNativeAsync(reader);
  } finally {
    reader.close();
  }
};

/** Reads compact metadata from a retained handle so its offsets remain paired with later payload reads. */
export const readPackIndexMetadataFromReaderNativeAsync = async (
  reader: NativePackReader,
): Promise<NativePackIndexMetadata> => decodePackMetadataBuffer(await reader.metadataBufferAsync());

const decodePackMetadataBuffer = (buffer: Buffer): NativePackIndexMetadata => {
  let position = 0;
  const ensure = (length: number) => {
    if (length < 0 || position + length > buffer.length) throw new Error("Truncated native pack index buffer");
  };
  const readU32 = () => {
    ensure(4);
    const value = buffer.readUInt32LE(position);
    position += 4;
    return value;
  };
  const readI32 = () => {
    ensure(4);
    const value = buffer.readInt32LE(position);
    position += 4;
    return value;
  };
  const readU64 = () => {
    ensure(8);
    const low = buffer.readUInt32LE(position);
    const high = buffer.readUInt32LE(position + 4);
    position += 8;
    const value = low + high * 0x1_0000_0000;
    if (!Number.isSafeInteger(value)) throw new Error("Native pack index contains an unsafe integer");
    return value;
  };
  const readString = () => {
    const length = readU32();
    ensure(length);
    const value = buffer.toString("utf8", position, position + length);
    position += length;
    return value;
  };
  ensure(8);
  if (buffer.subarray(0, 8).toString("ascii") !== "WHMMIDX1") throw new Error("Unsupported native pack index buffer");
  position = 8;
  const fileSize = readU64();
  ensure(4 + 20 + 4);
  const signature = Buffer.from(buffer.subarray(position, position + 4));
  position += 4;
  const byteMask = readI32();
  const refFileCount = readI32();
  const dependencyIndexSize = readI32();
  const fileCount = readI32();
  const fileIndexSize = readI32();
  const headerBuffer = Buffer.from(buffer.subarray(position, position + 4));
  position += 4;
  const dependencyCount = readU32();
  const dependencies = new Array<string>(dependencyCount);
  for (let index = 0; index < dependencyCount; index++) dependencies[index] = readString();
  const entryCount = readU32();
  const entries = new Array<CorePackEntry>(entryCount);
  for (let index = 0; index < entryCount; index++) {
    const name = readString();
    const file_size = readU32();
    const start_pos = readU64();
    ensure(2);
    const is_compressed = buffer[position++] === 1;
    const hasHash = buffer[position++];
    if (hasHash > 1) throw new Error("Invalid native pack index hash marker");
    const entry: CorePackEntry = {
      name,
      file_size,
      start_pos,
      is_compressed,
    };
    if (hasHash) entry.file_name_hash = readU32();
    entries[index] = entry;
  }
  if (position !== buffer.length) throw new Error("Unexpected trailing native pack index buffer bytes");
  return {
    fileSize,
    header: {
      signature,
      byteMask,
      refFileCount,
      dependencyIndexSize,
      fileCount,
      fileIndexSize,
      headerBuffer,
    },
    dependencies,
    entries,
  };
};

/** Opens a Rust-owned reader; undefined when the binding is unavailable. */
export const openNativePackReader = (packPath: string, context: PackCoreContext): NativePackReader | undefined => {
  const binding = getNativeBinding();
  if (!binding) return undefined;
  return binding.NativePackReader.open(packPath, context.game, resolveMaxIndexBytes(context));
};

/** Opens a Rust-owned reader without doing index IO on Electron's main thread. */
export const openNativePackReaderAsync = async (
  packPath: string,
  context: PackCoreContext,
): Promise<NativePackReader | undefined> => {
  const binding = getNativeBinding();
  if (!binding) return undefined;
  return binding.NativePackReader.openAsync(packPath, context.game, resolveMaxIndexBytes(context));
};
