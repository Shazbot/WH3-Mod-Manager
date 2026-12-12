// S6 safety helpers still used by the thin staging-info and cleanup adapters.
import nodePath from "node:path";

import { createMainCommands } from "../backend/main";
import type { Commands } from "../backend/client";
import { getNativeBinding } from "../native/loader";
import { nativeError, rethrowNativeError, toUtf16Units } from "./launchIoNative";

export type WorkshopStagingCommands = Pick<Commands, "workshopStagingCleanupRoot" | "workshopStagingFolderInfo">;

export const workshopStagingNative: { commands: () => WorkshopStagingCommands | undefined } = {
  commands: () => (getNativeBinding() ? createMainCommands() : undefined),
};
const pathUnits = (path: string) => toUtf16Units(nodePath.resolve(path));

const withCommand = async <T>(run: (value: WorkshopStagingCommands) => Promise<T>): Promise<T | undefined> => {
  const value = workshopStagingNative.commands();
  if (!value) return undefined;
  try {
    return await run(value);
  } catch (error) {
    return rethrowNativeError(error);
  }
};

export type WorkshopStagingFolderInfo = Awaited<ReturnType<Commands["workshopStagingFolderInfo"]>>;

export const getWorkshopStagingFolderInfo = (path: string) =>
  withCommand((value) => value.workshopStagingFolderInfo({ pathUnits: pathUnits(path) }));

export const cleanupWorkshopStagingRoot = (path: string) =>
  withCommand((value) => value.workshopStagingCleanupRoot({ pathUnits: pathUnits(path) }));

/** Free-space query shared with mod-file operations; the older Node planner no longer consumes this seam. */
export const freeBytesNative: { commands: () => Pick<Commands, "modFilesFreeBytes"> | undefined } = {
  commands: () => (getNativeBinding() ? createMainCommands() : undefined),
};

export const getNativeFreeBytes = async (path: string): Promise<number | undefined> => {
  const value = freeBytesNative.commands();
  if (!value) return undefined;
  const result = await value.modFilesFreeBytes({ pathUnits: pathUnits(path) });
  if (result.status === "error") {
    throw nativeError(`${result.code ? `${result.code}: ` : ""}${result.message}, statfs '${path}'`, result.code);
  }
  return result.bytes ?? 0;
};
