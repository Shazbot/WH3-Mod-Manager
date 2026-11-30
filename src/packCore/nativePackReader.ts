// Rust-backed read-only pack reader (Milestone 2). Not used by production code paths yet: it exists
// for the differential tests and the benchmark, and as the base for the M3 batch job.
import { getNativeBinding, type NativePackReaderHandle } from "../native/loader";
import { DEFAULT_MAX_INDEX_BYTES, type CorePack, type PackCoreContext } from "./types";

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
