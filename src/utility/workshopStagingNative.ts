// Workshop staging file operations use the Rust backend when available. The stage planner and
// optimizer/compression flow stay in TypeScript; a dispatched native error is never retried in Node.
import { randomUUID } from "node:crypto";
import nodePath from "node:path";
import { createMainCommands, getMainBackend, subscribeBackendEvents } from "../backend/main";
import type { Commands } from "../backend/client";
import type { WorkshopStagingCopyProgress } from "../backend/bindings";
import { getNativeBinding } from "../native/loader";
import { nativeError, rethrowNativeError, toUtf16Units } from "./launchIoNative";

export type WorkshopStagingCommands = Pick<
  Commands,
  | "workshopStagingCleanupRoot"
  | "workshopStagingCopy"
  | "workshopStagingCreateDirectory"
  | "workshopStagingCreateSymlink"
  | "workshopStagingFolderInfo"
  | "workshopStagingInspect"
  | "workshopStagingList"
  | "workshopStagingPlaceCached"
  | "workshopStagingReadText"
  | "workshopStagingReclaimableSize"
  | "workshopStagingRemoveEntry"
  | "workshopStagingWriteText"
>;

/** Tests can replace both seams to exercise command errors and cancellation without a real addon. */
export const workshopStagingNative: {
  commands: () => WorkshopStagingCommands | undefined;
  cancel: (requestId: string) => void;
} = {
  commands: () => (getNativeBinding() ? createMainCommands() : undefined),
  cancel: (requestId) => {
    try {
      getMainBackend().cancel(requestId);
    } catch {
      // The command has already completed or there is no backend to cancel.
    }
  },
};

/** Free-space seam (S11-3); tests replace it to prove Rust ran. */
export const freeBytesNative: { commands: () => Pick<Commands, "modFilesFreeBytes"> | undefined } = {
  commands: () => (getNativeBinding() ? createMainCommands() : undefined),
};

/** Bytes the caller can still use on the volume of `path` (what `fs.statfs` `bavail * bsize` reports); undefined without the addon. */
export const getNativeFreeBytes = async (path: string): Promise<number | undefined> => {
  const commands = freeBytesNative.commands();
  if (!commands) return undefined;
  const result = await commands.modFilesFreeBytes({ pathUnits: toUtf16Units(nodePath.resolve(path)) });
  if (result.status === "error") {
    throw nativeError(`${result.code ? `${result.code}: ` : ""}${result.message}, statfs '${path}'`, result.code);
  }
  return result.bytes ?? 0;
};

export type WorkshopStagingMetadata = Awaited<ReturnType<Commands["workshopStagingInspect"]>>;
export type WorkshopStagingFolderInfo = Awaited<ReturnType<Commands["workshopStagingFolderInfo"]>>;
export type WorkshopStagingPlaceResult = Awaited<ReturnType<Commands["workshopStagingPlaceCached"]>>;

const withCommand = async <T>(run: (commands: WorkshopStagingCommands) => Promise<T>): Promise<T | undefined> => {
  const commands = workshopStagingNative.commands();
  if (!commands) return undefined;
  try {
    return await run(commands);
  } catch (error) {
    return rethrowNativeError(error);
  }
};

const pathUnits = (path: string) => toUtf16Units(nodePath.resolve(path));

export const inspectWorkshopStagingPath = (path: string, followLinks: boolean) =>
  withCommand((commands) => commands.workshopStagingInspect({ pathUnits: pathUnits(path), followLinks }));

export const listWorkshopStagingEntries = (path: string, managedPacksOnly = false) =>
  withCommand(
    async (commands) => (await commands.workshopStagingList({ pathUnits: pathUnits(path), managedPacksOnly })).names,
  );

export const readWorkshopStagingText = (path: string) =>
  withCommand((commands) => commands.workshopStagingReadText({ pathUnits: pathUnits(path) }));

export const writeWorkshopStagingText = (path: string, contents: string) =>
  withCommand(async (commands) => {
    await commands.workshopStagingWriteText({ pathUnits: pathUnits(path), contents });
    return true;
  });

export const createWorkshopStagingDirectory = (path: string) =>
  withCommand(async (commands) => {
    await commands.workshopStagingCreateDirectory({ pathUnits: pathUnits(path) });
    return true;
  });

export const removeWorkshopStagingEntry = (path: string) =>
  withCommand(async (commands) => {
    await commands.workshopStagingRemoveEntry({ pathUnits: pathUnits(path) });
    return true;
  });

export const getWorkshopStagingReclaimableSize = (path: string) =>
  withCommand(async (commands) => (await commands.workshopStagingReclaimableSize({ pathUnits: pathUnits(path) })) ?? 0);

export const getWorkshopStagingFolderInfo = (path: string) =>
  withCommand(async (commands) => {
    const info = await commands.workshopStagingFolderInfo({ pathUnits: pathUnits(path) });
    return { ...info, size: info.size ?? 0 };
  });

export const cleanupWorkshopStagingRoot = (path: string) =>
  withCommand((commands) => commands.workshopStagingCleanupRoot({ pathUnits: pathUnits(path) }));

const reportCopyProgress = (
  requestId: string,
  onBytesCopied: ((bytesCopied: number) => void) | undefined,
): { unsubscribe: () => void; delivered: () => number; finish: () => void } => {
  let latest = 0;
  let finished = false;
  const finish = () => {
    finished = true;
  };
  const unsubscribe = subscribeBackendEvents((name, payloadJson) => {
    if (finished || name !== "workshop_staging_copy_progress") return;
    let progress: WorkshopStagingCopyProgress;
    try {
      progress = JSON.parse(payloadJson) as WorkshopStagingCopyProgress;
    } catch {
      return;
    }
    if (
      progress.requestId !== requestId ||
      typeof progress.bytesCopied !== "number" ||
      !Number.isFinite(progress.bytesCopied)
    )
      return;
    latest = Math.max(latest, progress.bytesCopied);
    try {
      onBytesCopied?.(latest);
    } catch {
      // Progress listeners are best effort and must not fail the copy.
    }
  });
  return { unsubscribe, delivered: () => latest, finish };
};

const runCancellable = async <T>(
  signal: AbortSignal | undefined,
  run: (commands: WorkshopStagingCommands, requestId: string) => Promise<T>,
  onCompleted?: (result: T) => number | undefined,
  onBytesCopied?: (bytesCopied: number) => void,
): Promise<T | undefined> => {
  const commands = workshopStagingNative.commands();
  if (!commands) return undefined;
  if (signal?.aborted) throw nativeError("Workshop mod staging was canceled.", "CANCELLED");
  const requestId = randomUUID();
  const progress = onBytesCopied ? reportCopyProgress(requestId, onBytesCopied) : undefined;
  let canceled = false;
  const cancel = () => {
    canceled = true;
    progress?.finish();
    workshopStagingNative.cancel(requestId);
  };
  signal?.addEventListener("abort", cancel, { once: true });
  try {
    const pending = run(commands, requestId);
    if (signal?.aborted) cancel();
    const result = await pending;
    const completedBytes = onCompleted?.(result);
    if (
      !canceled &&
      !signal?.aborted &&
      completedBytes !== undefined &&
      completedBytes > (progress?.delivered() ?? 0)
    ) {
      try {
        onBytesCopied?.(completedBytes);
      } catch {
        // Progress callbacks cannot fail staging.
      }
    }
    return result;
  } catch (error) {
    return rethrowNativeError(error);
  } finally {
    // N-API event delivery is non-blocking. Ignore queued progress after completion/abort so it
    // cannot publish stale byte counts after the command's final result.
    progress?.finish();
    progress?.unsubscribe();
    signal?.removeEventListener("abort", cancel);
  }
};

export const copyWorkshopStagingFile = (
  sourcePath: string,
  destinationPath: string,
  sourceSize: number,
  sourceMtimeMs: number,
  signal?: AbortSignal,
  onBytesCopied?: (bytesCopied: number) => void,
) =>
  runCancellable(
    signal,
    (commands, requestId) =>
      commands.workshopStagingCopy(
        {
          sourcePathUnits: pathUnits(sourcePath),
          destinationPathUnits: pathUnits(destinationPath),
          sourceSize,
          sourceMtimeMs,
        },
        requestId,
      ),
    (result) => result.bytesCopied ?? undefined,
    onBytesCopied,
  );

export const placeWorkshopStagingCachedPack = (
  sourcePath: string,
  destinationPath: string,
  sourceSize: number,
  sourceMtimeMs: number,
  signal?: AbortSignal,
  onBytesCopied?: (bytesCopied: number) => void,
) =>
  runCancellable(
    signal,
    async (commands, requestId) => {
      const result = await commands.workshopStagingPlaceCached(
        {
          sourcePathUnits: pathUnits(sourcePath),
          destinationPathUnits: pathUnits(destinationPath),
          sourceSize,
          sourceMtimeMs,
        },
        requestId,
      );
      if (result.method !== "copy" && result.method !== "hard link") {
        throw nativeError(`Unexpected Workshop staging placement method: ${result.method}`, "STAGING_FAILED");
      }
      return result as WorkshopStagingPlaceResult & { method: "copy" | "hard link" };
    },
    (result) => (result.method === "copy" ? (result.bytesCopied ?? undefined) : undefined),
    onBytesCopied,
  );

export const createWorkshopStagingSymlink = (sourcePath: string, destinationPath: string, signal?: AbortSignal) =>
  runCancellable(signal, async (commands, requestId) => {
    await commands.workshopStagingCreateSymlink(
      { sourcePathUnits: pathUnits(sourcePath), destinationPathUnits: pathUnits(destinationPath) },
      requestId,
    );
    return true;
  });
