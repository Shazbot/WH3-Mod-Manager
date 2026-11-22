import * as fs from "node:fs";
import * as nodePath from "node:path";
import * as os from "node:os";
import { randomBytes } from "node:crypto";
import {
  createDefaultCompressionCodecs,
  PACK_COMPRESSION_HEADER_BYTES,
  parsePFH5Header,
  parsePFH5Index,
  PFH5_HEADER_BYTES,
  type CompressionCodecs,
} from "./analyzer";
import type { CompressionAnalysisProgress, CompressionPackAnalysis, CompressPackResponse } from "./types";
import {
  passesCompressionThreshold,
  passesRigidModelV2CompressionThreshold,
  ZSTD_COMPRESSION_LEVEL,
} from "./policy";
import { getNativeBinding, getNativeMode } from "../native/loader";

const COPY_CHUNK_BYTES = 8 * 1024 * 1024;

export interface CompressPackOptions {
  codecs?: Partial<CompressionCodecs>;
  now?: () => Date;
  /** Write the compressed result here instead of replacing the analyzed pack. No persistent backup is made. */
  outputPath?: string;
  /** Abort before or during a rewrite. The original pack remains untouched until replacement. */
  signal?: AbortSignal;
  /** Reports per-file rewrite progress. Consumer errors are ignored. */
  onProgress?: (progress: CompressionAnalysisProgress) => void;
  /**
   * When false, replace the analyzed pack with a temporary rollback path instead of creating a
   * persistent whmm_backups copy. This is used by automatic Workshop staging, where the pack is
   * already a disposable copy and the original Workshop file must never be touched.
   *
   * The default remains true for the manual compression action.
   */
  createBackup?: boolean;
  /**
   * Test hook: replaces the native `compressPayload` used by the parallel pipeline. Ignored when `codecs`
   * are injected (injected codecs always select the sequential TypeScript loop).
   */
  nativeCompress?: (data: Buffer, codec: "LZ4" | "ZSTD", zstdLevel: number) => Promise<Buffer>;
}

/** `compressPayload` rejects with this text when the Rust round trip is not byte-identical. */
const NATIVE_ROUND_TRIP_MISMATCH = "WHMM_ROUND_TRIP_MISMATCH";
/** Upper bound for entries compressed concurrently (the libuv pool has 4 threads by default and also serves reads). */
const MAX_PIPELINE_ENTRIES = 4;
/** Upper bound for bytes of originals held by in-flight pipeline entries. One larger entry still runs alone. */
const PIPELINE_BYTE_BUDGET = 512 * 1024 * 1024;

let warnedNativeCompressFailure = false;

const errorMessage = (error: unknown): string => (error instanceof Error ? error.message : String(error));

const makeAbortError = () => {
  const error = new Error("Compression canceled");
  error.name = "AbortError";
  return error;
};

const throwIfAborted = (signal?: AbortSignal): void => {
  if (!signal?.aborted) return;
  throw signal.reason ?? makeAbortError();
};

const reportProgress = (options: CompressPackOptions, progress: CompressionAnalysisProgress): void => {
  try {
    options.onProgress?.(progress);
  } catch {
    // Progress reporting must not affect the compression transaction.
  }
};

const wrapCompressedPayload = (originalSize: number, compressedFrame: Buffer): Buffer => {
  if (!Number.isSafeInteger(originalSize) || originalSize < 0 || originalSize > 0xffffffff) {
    throw new Error(`Compressed payload source size is outside the PFH5 u32 range: ${originalSize}`);
  }
  const payload = Buffer.allocUnsafe(PACK_COMPRESSION_HEADER_BYTES + compressedFrame.length);
  payload.writeUInt32LE(originalSize, 0);
  compressedFrame.copy(payload, PACK_COMPRESSION_HEADER_BYTES);
  return payload;
};

const writeAll = async (
  file: fs.promises.FileHandle,
  data: Buffer,
  position: number,
  signal?: AbortSignal,
): Promise<void> => {
  let written = 0;
  while (written < data.length) {
    throwIfAborted(signal);
    const result = await file.write(data, written, data.length - written, position + written);
    if (result.bytesWritten === 0) throw new Error(`short write at ${position + written}`);
    written += result.bytesWritten;
  }
};

const readAll = async (
  file: fs.promises.FileHandle,
  length: number,
  position: number,
  signal?: AbortSignal,
): Promise<Buffer> => {
  const data = Buffer.alloc(length);
  let read = 0;
  while (read < length) {
    throwIfAborted(signal);
    const result = await file.read(data, read, length - read, position + read);
    if (result.bytesRead === 0) throw new Error(`short read at ${position + read}`);
    read += result.bytesRead;
  }
  return data;
};

const copyRange = async (
  source: fs.promises.FileHandle,
  destination: fs.promises.FileHandle,
  sourcePosition: number,
  destinationPosition: number,
  length: number,
  signal?: AbortSignal,
): Promise<void> => {
  const chunk = Buffer.allocUnsafe(Math.min(COPY_CHUNK_BYTES, Math.max(1, length)));
  let copied = 0;
  while (copied < length) {
    throwIfAborted(signal);
    const bytes = Math.min(chunk.length, length - copied);
    const read = await source.read(chunk, 0, bytes, sourcePosition + copied);
    if (read.bytesRead !== bytes) throw new Error(`short payload read at ${sourcePosition + copied}`);
    await writeAll(destination, chunk.subarray(0, bytes), destinationPosition + copied, signal);
    copied += bytes;
  }
};

const timestampForFileName = (date: Date): string => date.toISOString().replace(/[:.]/g, "-");

const comparablePath = (filePath: string): string => {
  const resolvedPath = nodePath.resolve(filePath);
  return process.platform === "win32" ? resolvedPath.toLowerCase() : resolvedPath;
};

const areSamePath = (firstPath: string, secondPath: string): boolean =>
  comparablePath(firstPath) === comparablePath(secondPath);

const reserveBackupPath = async (backupFolder: string, packName: string, now: Date): Promise<string> => {
  const extension = nodePath.extname(packName);
  const stem = extension ? packName.slice(0, -extension.length) : packName;
  const timestamp = timestampForFileName(now);
  for (let suffix = 0; suffix < 1000; suffix++) {
    const collisionSuffix = suffix === 0 ? "" : `-${suffix}`;
    const candidate = nodePath.join(backupFolder, `${stem}.${timestamp}${collisionSuffix}${extension}`);
    try {
      await fs.promises.access(candidate);
    } catch {
      return candidate;
    }
  }
  throw new Error("Could not allocate a unique backup file name");
};

const replaceWithoutPersistentBackup = async (
  tempPath: string,
  targetPath: string,
  signal: AbortSignal | undefined,
  rollbackLabel: string,
): Promise<void> => {
  const rollbackPath = nodePath.join(
    nodePath.dirname(targetPath),
    `.${nodePath.basename(targetPath)}.${rollbackLabel}-${process.pid}-${randomBytes(6).toString("hex")}.tmp`,
  );
  let targetWasMoved = false;
  let preserveRollback = false;

  try {
    throwIfAborted(signal);
    try {
      await fs.promises.rename(targetPath, rollbackPath);
      targetWasMoved = true;
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== "ENOENT") throw error;
    }

    try {
      // Once the existing target has moved, a cancellation must still restore it below.
      throwIfAborted(signal);
      await fs.promises.rename(tempPath, targetPath);
    } catch (error) {
      if (targetWasMoved) {
        try {
          await fs.promises.rename(rollbackPath, targetPath);
          targetWasMoved = false;
        } catch (restoreError) {
          try {
            await fs.promises.copyFile(rollbackPath, targetPath);
            targetWasMoved = false;
            await fs.promises.unlink(rollbackPath).catch(() => undefined);
          } catch (copyError) {
            preserveRollback = true;
            throw new Error(
              `Failed to replace ${targetPath} and restore the original: ${errorMessage(copyError)}; rename restoration error: ${errorMessage(restoreError)}; replacement error: ${errorMessage(error)}`,
            );
          }
        }
      }
      throw error;
    }
  } finally {
    if (!preserveRollback) await fs.promises.unlink(rollbackPath).catch(() => undefined);
  }
};


interface PipelineContext {
  source: fs.promises.FileHandle;
  destination: fs.promises.FileHandle;
  entries: ReturnType<typeof parsePFH5Index>;
  analysis: CompressionPackAnalysis;
  includeRigidModelV2: boolean;
  index: Buffer;
  dataStart: number;
  packPath: string;
  options: CompressPackOptions;
  codecs: CompressionCodecs;
  nativeCompress: (data: Buffer, codec: "LZ4" | "ZSTD", zstdLevel: number) => Promise<Buffer>;
  compare: boolean;
}

const tsCompressFrame = async (
  codecs: CompressionCodecs,
  name: string,
  codec: "LZ4" | "ZSTD",
  original: Buffer,
): Promise<Buffer> => {
  const frame = Buffer.from(codec === "LZ4" ? await codecs.lz4Compress(original) : await codecs.zstdCompress(original));
  const decompressed = Buffer.from(
    codec === "LZ4" ? await codecs.lz4Decompress(frame) : await codecs.zstdDecompress(frame),
  );
  if (!decompressed.equals(original)) throw new Error(`${name}: compression round trip was not byte-identical`);
  return frame;
};

/** Produces the compressed frame (round trip verified) for one entry, natively when possible. */
const produceFrame = async (
  ctx: PipelineContext,
  name: string,
  codec: "LZ4" | "ZSTD",
  original: Buffer,
): Promise<Buffer> => {
  let nativeFrame: Buffer | undefined;
  try {
    nativeFrame = Buffer.from(await ctx.nativeCompress(original, codec, ZSTD_COMPRESSION_LEVEL));
  } catch (error) {
    if (errorMessage(error).includes(NATIVE_ROUND_TRIP_MISMATCH)) {
      throw new Error(`${name}: compression round trip was not byte-identical`);
    }
    if (!warnedNativeCompressFailure) {
      warnedNativeCompressFailure = true;
      console.warn(`Native compression failed, using the TypeScript codecs: ${errorMessage(error)}`);
    }
  }
  if (nativeFrame && !ctx.compare) return nativeFrame;
  const tsFrame = await tsCompressFrame(ctx.codecs, name, codec, original);
  if (nativeFrame && !nativeFrame.equals(tsFrame)) {
    console.warn(
      `Native ${codec} frame differs from the TypeScript frame for ${name} (native ${nativeFrame.length} bytes, TypeScript ${tsFrame.length} bytes)`,
    );
  }
  return tsFrame;
};

/**
 * Ordered, bounded pipeline: up to `N` eligible entries are read and compressed concurrently, while one
 * in-order writer copies uncompressed entries, patches the index and writes payloads at the same positions as
 * the sequential loop. The reported error is the one of the earliest failing entry; later in-flight failures
 * are discarded. Rust compression cannot be interrupted, so after a failure or abort the pipeline stops
 * scheduling and waits for in-flight tasks (at most `N`) to settle before the caller closes the files.
 */
const runNativePipeline = async (
  ctx: PipelineContext,
): Promise<{ outputPosition: number; compressedFileCount: number }> => {
  const { entries, analysis, options, source, destination } = ctx;
  const maxInFlight = Math.max(1, Math.min(MAX_PIPELINE_ENTRIES, os.availableParallelism() - 1));
  const eligible = (entryIndex: number): boolean => {
    const entry = entries[entryIndex];
    const result = analysis.fileResults[entryIndex];
    return (
      !entry.isCompressed &&
      result.status === "accepted" &&
      (!result.isRigidModelV2 || ctx.includeRigidModelV2) &&
      !!result.selectedCodec
    );
  };

  const jobs = new Map<number, Promise<{ original: Buffer; frame: Buffer }>>();
  const settled: Promise<unknown>[] = [];
  let inFlight = 0;
  let inFlightBytes = 0;
  let nextToSchedule = 0;
  let stopped = false;

  const pump = (): void => {
    while (!stopped && !options.signal?.aborted) {
      while (nextToSchedule < entries.length && !eligible(nextToSchedule)) nextToSchedule++;
      if (nextToSchedule >= entries.length) return;
      const entryIndex = nextToSchedule;
      const entry = entries[entryIndex];
      if (inFlight > 0 && (inFlight >= maxInFlight || inFlightBytes + entry.fileSize > PIPELINE_BYTE_BUDGET)) return;
      nextToSchedule++;
      inFlight++;
      inFlightBytes += entry.fileSize;
      const codec = analysis.fileResults[entryIndex].selectedCodec as "LZ4" | "ZSTD";
      const job = (async () => {
        const original = await readAll(source, entry.fileSize, entry.payloadOffset, options.signal);
        throwIfAborted(options.signal);
        return { original, frame: await produceFrame(ctx, entry.name, codec, original) };
      })();
      // The writer awaits in order; a failure of a later entry must not surface as an unhandled rejection.
      settled.push(job.catch(() => undefined));
      jobs.set(entryIndex, job);
    }
  };

  let outputPosition = ctx.dataStart;
  let compressedFileCount = 0;
  try {
    for (const [entryIndex, entry] of entries.entries()) {
      throwIfAborted(options.signal);
      pump();
      reportProgress(options, {
        phase: "file",
        packIndex: 0,
        packCount: 1,
        fileIndex: entryIndex,
        fileCount: entries.length,
        packPath: ctx.packPath,
        packName: nodePath.basename(ctx.packPath),
        fileName: entry.name,
      });
      const result = analysis.fileResults[entryIndex];
      if (!eligible(entryIndex)) {
        await copyRange(source, destination, entry.payloadOffset, outputPosition, entry.fileSize, options.signal);
        outputPosition += entry.fileSize;
        continue;
      }

      const job = jobs.get(entryIndex);
      if (!job) throw new Error(`${entry.name}: compression pipeline did not schedule the entry`);
      const { original, frame } = await job;
      jobs.delete(entryIndex);
      inFlight--;
      inFlightBytes -= entry.fileSize;
      pump();
      throwIfAborted(options.signal);
      const compressed = wrapCompressedPayload(original.length, frame);
      const stillEligible = result.isRigidModelV2
        ? result.selectedCodec === "LZ4" && passesRigidModelV2CompressionThreshold(original.length, compressed.length)
        : passesCompressionThreshold(original.length, compressed.length);
      if (!stillEligible) throw new Error(`${entry.name}: compression no longer meets the safety threshold`);
      ctx.index.writeUInt32LE(compressed.length, entry.fileSizeIndexOffset);
      ctx.index.writeUInt8(1, entry.compressionFlagIndexOffset);
      await writeAll(destination, compressed, outputPosition, options.signal);
      outputPosition += compressed.length;
      compressedFileCount++;
    }
  } finally {
    stopped = true;
    await Promise.all(settled);
  }
  return { outputPosition, compressedFileCount };
};

/**
 * Rewrites one analyzed PFH5 pack. The original index bytes are retained and only the file sizes
 * and compression flags are patched, preserving hashes and any other pack metadata byte-for-byte.
 */
export const compressAnalyzedPack = async (
  packPath: string,
  analysis: CompressionPackAnalysis,
  gameFolder: string,
  includeRigidModelV2: boolean,
  options: CompressPackOptions = {},
): Promise<CompressPackResponse> => {
  if (!analysis.success) return { success: false, error: "The pack did not pass compression analysis." };
  if (nodePath.resolve(packPath) !== nodePath.resolve(analysis.packPath)) {
    return { success: false, error: "The analysis does not belong to the requested pack." };
  }
  throwIfAborted(options.signal);

  const defaults = createDefaultCompressionCodecs();
  const codecs: CompressionCodecs = {
    lz4Compress: options.codecs?.lz4Compress ?? defaults.lz4Compress,
    lz4Decompress: options.codecs?.lz4Decompress ?? defaults.lz4Decompress,
    zstdCompress: options.codecs?.zstdCompress ?? defaults.zstdCompress,
    zstdDecompress: options.codecs?.zstdDecompress ?? defaults.zstdDecompress,
  };
  const sourceStat = await fs.promises.stat(packPath);
  throwIfAborted(options.signal);
  if (!sourceStat.isFile() || sourceStat.size !== analysis.currentSize) {
    return { success: false, error: "The pack changed after it was analyzed. Run the analysis again." };
  }

  const outputPath = options.outputPath ?? packPath;
  const isInPlace = areSamePath(packPath, outputPath);
  if (!isInPlace) await fs.promises.mkdir(nodePath.dirname(outputPath), { recursive: true });

  const tempPath = nodePath.join(
    nodePath.dirname(outputPath),
    `.${nodePath.basename(outputPath)}.whmm-compress-${process.pid}-${randomBytes(6).toString("hex")}.tmp`,
  );
  let source: fs.promises.FileHandle | undefined;
  let destination: fs.promises.FileHandle | undefined;
  let backupPath: string | undefined;
  try {
    throwIfAborted(options.signal);
    source = await fs.promises.open(packPath, "r");
    destination = await fs.promises.open(tempPath, "wx+");
    const headerBuffer = await readAll(source, PFH5_HEADER_BYTES, 0, options.signal);
    const header = parsePFH5Header(headerBuffer, sourceStat.size);
    const indexStart = PFH5_HEADER_BYTES + header.dependencyIndexSize;
    const index = await readAll(source, header.packedFileIndexSize, indexStart, options.signal);
    const entries = parsePFH5Index(index, header);
    if (
      entries.length !== analysis.fileResults.length ||
      entries.some((entry, entryIndex) => entry.name !== analysis.fileResults[entryIndex]?.fileName)
    ) {
      throw new Error("The pack index changed after it was analyzed. Run the analysis again.");
    }

    let outputPosition = header.dataStart;
    let compressedFileCount = 0;
    const nativeCompress =
      !options.codecs && getNativeMode() !== "off"
        ? (options.nativeCompress ?? getNativeBinding()?.compressPayload)
        : undefined;
    if (nativeCompress) {
      ({ outputPosition, compressedFileCount } = await runNativePipeline({
        source,
        destination,
        entries,
        analysis,
        includeRigidModelV2,
        index,
        dataStart: header.dataStart,
        packPath,
        options,
        codecs,
        nativeCompress,
        compare: getNativeMode() === "compare",
      }));
    } else {
      for (const [entryIndex, entry] of entries.entries()) {
        throwIfAborted(options.signal);
        reportProgress(options, {
          phase: "file",
          packIndex: 0,
          packCount: 1,
          fileIndex: entryIndex,
          fileCount: entries.length,
          packPath,
          packName: nodePath.basename(packPath),
          fileName: entry.name,
        });
        const result = analysis.fileResults[entryIndex];
        const shouldCompress =
          !entry.isCompressed &&
          result.status === "accepted" &&
          (!result.isRigidModelV2 || includeRigidModelV2) &&
          !!result.selectedCodec;
        if (!shouldCompress) {
          await copyRange(source, destination, entry.payloadOffset, outputPosition, entry.fileSize, options.signal);
          outputPosition += entry.fileSize;
          continue;
        }

        const original = await readAll(source, entry.fileSize, entry.payloadOffset, options.signal);
        const compressedFrame = Buffer.from(
          result.selectedCodec === "LZ4" ? await codecs.lz4Compress(original) : await codecs.zstdCompress(original),
        );
        throwIfAborted(options.signal);
        const decompressed = Buffer.from(
          result.selectedCodec === "LZ4"
            ? await codecs.lz4Decompress(compressedFrame)
            : await codecs.zstdDecompress(compressedFrame),
        );
        throwIfAborted(options.signal);
        if (!decompressed.equals(original))
          throw new Error(`${entry.name}: compression round trip was not byte-identical`);
        const compressed = wrapCompressedPayload(original.length, compressedFrame);
        const stillEligible = result.isRigidModelV2
          ? result.selectedCodec === "LZ4" && passesRigidModelV2CompressionThreshold(original.length, compressed.length)
          : passesCompressionThreshold(original.length, compressed.length);
        if (!stillEligible) throw new Error(`${entry.name}: compression no longer meets the safety threshold`);
        index.writeUInt32LE(compressed.length, entry.fileSizeIndexOffset);
        index.writeUInt8(1, entry.compressionFlagIndexOffset);
        await writeAll(destination, compressed, outputPosition, options.signal);
        outputPosition += compressed.length;
        compressedFileCount++;
      }
    }
    reportProgress(options, {
      phase: "file",
      packIndex: 0,
      packCount: 1,
      fileIndex: entries.length,
      fileCount: entries.length,
      packPath,
      packName: nodePath.basename(packPath),
    });

    if (compressedFileCount === 0) {
      throwIfAborted(options.signal);
      return { success: false, error: "This pack has no eligible files to compress with the selected options." };
    }
    const prefix = await readAll(source, header.dataStart, 0, options.signal);
    index.copy(prefix, indexStart);
    await writeAll(destination, prefix, 0, options.signal);
    await destination.truncate(outputPosition);
    await destination.sync();
    await destination.close();
    destination = undefined;
    await source.close();
    source = undefined;

    if (!isInPlace) {
      await replaceWithoutPersistentBackup(tempPath, outputPath, options.signal, "whmm-copy-rollback");
    } else if (options.createBackup === false) {
      // Keep a same-directory rollback entry until the replacement has committed. Renaming the
      // original away first makes a failed replacement unable to leave a partially copied pack;
      // the helper restores the exact original bytes before returning the failure.
      await replaceWithoutPersistentBackup(tempPath, packPath, options.signal, "whmm-staging-rollback");
    } else {
      throwIfAborted(options.signal);
      const backupFolder = nodePath.join(gameFolder, "whmm_backups");
      await fs.promises.mkdir(backupFolder, { recursive: true });
      backupPath = await reserveBackupPath(backupFolder, nodePath.basename(packPath), options.now?.() ?? new Date());
      await fs.promises.copyFile(packPath, backupPath, fs.constants.COPYFILE_EXCL);
      try {
        await fs.promises.copyFile(tempPath, packPath);
      } catch (error) {
        await fs.promises.copyFile(backupPath, packPath);
        throw error;
      }
    }
    const compressedSize = (await fs.promises.stat(outputPath)).size;
    return {
      success: true,
      packPath: outputPath,
      backupPath,
      originalSize: sourceStat.size,
      compressedSize,
      compressedFileCount,
    };
  } catch (error) {
    if (options.signal?.aborted) throw error;
    return { success: false, backupPath, error: errorMessage(error) };
  } finally {
    await destination?.close().catch(() => undefined);
    await source?.close().catch(() => undefined);
    await fs.promises.unlink(tempPath).catch(() => undefined);
  }
};
