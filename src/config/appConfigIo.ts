import * as fs from "fs";
import * as nodePath from "path";
import { randomBytes } from "crypto";

/** Result of reading one config file. `data` is the raw text, never parsed here. */
export type ConfigFileRead =
  | { status: "ok"; data: string }
  | { status: "missing" }
  | { status: "unreadable"; error: unknown };

const missingCodes = new Set(["ENOENT", "ENOTDIR"]);

export const errorMessage = (error: unknown) => (error instanceof Error ? error.message : String(error));

/** Missing means the file is not there; every other read error (EACCES, EBUSY, EPERM, EISDIR...) is unreadable. */
export const readConfigFile = async (filePath: string): Promise<ConfigFileRead> => {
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
    try {
      await fs.promises.copyFile(filePath, backupPath, fs.constants.COPYFILE_EXCL);
      return backupPath;
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== "EEXIST") throw error;
    }
  }
  throw new Error(`Could not find a free backup name for ${filePath}`);
};

/**
 * Writes `data` to a unique temp file beside `target`, fsyncs it and renames it over the target. The target is
 * never deleted first, so a failure at any step leaves the old file intact. Only this call's temp file is removed
 * on failure.
 */
export const writeFileSafely = async (target: string, data: string): Promise<void> => {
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
  try {
    await fs.promises.copyFile(source, destination, fs.constants.COPYFILE_EXCL);
    return true;
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === "EEXIST") return false;
    throw error;
  }
};
