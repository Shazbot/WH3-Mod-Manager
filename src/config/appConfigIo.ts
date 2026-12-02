import * as fs from "fs";
import * as nodePath from "path";
import { randomBytes } from "crypto";
import { createMainCommands } from "../backend/main";
import type { Commands } from "../backend/client";
import { getNativeBinding } from "../native/loader";

/** Result of reading one config file. `data` is the raw text, never parsed here. */
export type ConfigFileRead =
  | { status: "ok"; data: string }
  | { status: "missing" }
  | { status: "unreadable"; error: unknown };

type ConfigIoCommands = Pick<Commands, "configReadFile" | "configWriteFile" | "configCopyIfAbsent">;

/**
 * Where the file I/O runs: the Rust commands when the addon is available (`WHMM_NATIVE` not off), otherwise the Node
 * code below. A call into the backend that throws is never turned into `missing` and never falls back to Node. Tests
 * replace `commands` to inject failures into the native path.
 */
export const configIoNative: { commands: () => ConfigIoCommands | undefined } = {
  commands: () => (getNativeBinding() ? createMainCommands() : undefined),
};

const toUtf16Units = (value: string): number[] => {
  const units: number[] = [];
  for (let index = 0; index < value.length; index += 1) units.push(value.charCodeAt(index));
  return units;
};

const nativeError = (message: string, code: string | null | undefined): Error =>
  Object.assign(new Error(message), code ? { code } : {});

const missingCodes = new Set(["ENOENT", "ENOTDIR"]);

export const errorMessage = (error: unknown) => (error instanceof Error ? error.message : String(error));

/** Missing means the file is not there; every other read error (EACCES, EBUSY, EPERM, EISDIR...) is unreadable. */
export const readConfigFile = async (filePath: string): Promise<ConfigFileRead> => {
  let native: ConfigIoCommands | undefined;
  try {
    native = configIoNative.commands();
  } catch (error) {
    // the backend could not even be reached: that says nothing about the file, so never missing
    return { status: "unreadable", error };
  }
  if (native) return readConfigFileNative(native, filePath);
  try {
    const data = await fs.promises.readFile(filePath, "utf8");
    // An empty file is what an interrupted write of the old non-fsync writer leaves: treat it as absent
    if (data === "") return { status: "missing" };
    return { status: "ok", data };
  } catch (error) {
    const code = (error as NodeJS.ErrnoException | undefined)?.code;
    if (code && missingCodes.has(code)) return { status: "missing" };
    return { status: "unreadable", error };
  }
};

const readConfigFileNative = async (native: ConfigIoCommands, filePath: string): Promise<ConfigFileRead> => {
  let result;
  try {
    result = await native.configReadFile({ pathUnits: toUtf16Units(filePath) });
  } catch (error) {
    // a backend failure says nothing about the file: unreadable (saves blocked), never missing
    return { status: "unreadable", error };
  }
  if (result.status === "missing") return { status: "missing" };
  if (result.status === "unreadable") return { status: "unreadable", error: nativeError(result.message, result.code) };
  // same empty-file rule as the Node path
  return result.text === "" ? { status: "missing" } : { status: "ok", data: result.text };
};

const pad = (value: number) => String(value).padStart(2, "0");

/** `yyyyMMdd-HHmmss` in local time. */
export const timestampForFileName = (date = new Date()) =>
  `${date.getFullYear()}${pad(date.getMonth() + 1)}${pad(date.getDate())}-${pad(date.getHours())}${pad(
    date.getMinutes(),
  )}${pad(date.getSeconds())}`;

/**
 * Copies a bad config byte-for-byte next to the original as `config_invalid_<timestamp>.json`, never overwriting
 * an existing file (a suffix is added on collision). Returns the path of the copy.
 */
export const backUpInvalidConfig = async (filePath: string): Promise<string> => {
  const folder = nodePath.dirname(filePath);
  const stamp = timestampForFileName();
  for (let attempt = 0; attempt < 1000; attempt++) {
    const suffix = attempt === 0 ? "" : `_${attempt}`;
    const backupPath = nodePath.join(folder, `config_invalid_${stamp}${suffix}.json`);
    if (await copyIfAbsent(filePath, backupPath)) return backupPath;
  }
  throw new Error(`Could not find a free backup name for ${filePath}`);
};

/**
 * Writes `data` to a unique temp file beside `target`, fsyncs it and renames it over the target. The target is
 * never deleted first, so a failure at any step leaves the old file intact. Only this call's temp file is removed
 * on failure.
 */
export const writeFileSafely = async (target: string, data: string): Promise<void> => {
  const native = configIoNative.commands();
  if (native) {
    const result = await native.configWriteFile({ pathUnits: toUtf16Units(target), text: data });
    if (result.status === "error") throw nativeError(result.message, result.code);
    return;
  }
  const tempPath = `${target}.${process.pid}.${randomBytes(6).toString("hex")}.tmp`;
  let handle: fs.promises.FileHandle | undefined;
  try {
    handle = await fs.promises.open(tempPath, "wx");
    await handle.writeFile(data);
    await handle.sync();
    await handle.close();
    handle = undefined;
    await fs.promises.rename(tempPath, target);
  } catch (error) {
    if (handle) await handle.close().catch(() => undefined);
    await fs.promises.rm(tempPath, { force: true }).catch(() => undefined);
    throw error;
  }
};

/** Copies `source` to `destination` unless the destination exists. Returns whether a copy was made. */
export const copyIfAbsent = async (source: string, destination: string): Promise<boolean> => {
  const native = configIoNative.commands();
  if (native) {
    return native.configCopyIfAbsent({
      sourceUnits: toUtf16Units(source),
      destinationUnits: toUtf16Units(destination),
    });
  }
  try {
    await fs.promises.copyFile(source, destination, fs.constants.COPYFILE_EXCL);
    return true;
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === "EEXIST") return false;
    throw error;
  }
};
