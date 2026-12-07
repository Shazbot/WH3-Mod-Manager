// Checked deletes of user mods. Main resolves the mod itself from its own list for the current game; the renderer's
// object is only an identifier. Every comparison is lexical against the configured roots (users junction `data` and
// libraries onto other drives, so roots are never realpath'ed) and only the final entry is lstat'ed and never followed.
// The checks and removals run in Rust (`mod_files.rs`) when the addon is loaded and in the Node code below otherwise;
// a native failure throws and never falls back to Node. `nodeImpl` exposes the Node code (the parity test uses it).
import * as fs from "node:fs";
import * as path from "node:path";
import { isWorkshopMod } from "../modSources";
import { createMainCommands } from "../backend/main";
import type { Commands } from "../backend/client";
import type { DeleteRootsArgs, ModFilesResult } from "../backend/bindings";
import { getNativeBinding } from "../native/loader";

export type DeleteOutcome = { ok: true } | { ok: false; reason: string };

export interface DeleteRoots {
  gamePath?: string;
  dataFolder?: string;
  contentFolder?: string;
  customModFolders?: string[];
  /** Extra folders that must never be removed (userData). */
  protectedFolders?: string[];
}

type ModFilesCommands = Pick<
  Commands,
  | "modFilesRemoveUserPack"
  | "modFilesRemoveDataEntry"
  | "modFilesRemoveWorkshopFolder"
  | "modFilesRemoveHelperFolder"
  | "modFilesRemoveUploadFolder"
>;

/** Where the removals run: the Rust commands when the addon is available, otherwise the Node code. Tests replace it. */
export const userModDeleteNative: { commands: () => ModFilesCommands | undefined } = {
  commands: () => (getNativeBinding() ? createMainCommands() : undefined),
};

const toUtf16Units = (value: string): number[] => {
  const units: number[] = [];
  for (let index = 0; index < value.length; index += 1) units.push(value.charCodeAt(index));
  return units;
};

const nativeRoots = (roots: DeleteRoots): DeleteRootsArgs => ({
  gamePathUnits: usable(roots.gamePath) ? toUtf16Units(roots.gamePath) : null,
  dataFolderUnits: usable(roots.dataFolder) ? toUtf16Units(roots.dataFolder) : null,
  contentFolderUnits: usable(roots.contentFolder) ? toUtf16Units(roots.contentFolder) : null,
  customModFolderUnits: (roots.customModFolders ?? []).filter(usable).map(toUtf16Units),
  protectedFolderUnits: (roots.protectedFolders ?? []).filter(usable).map(toUtf16Units),
});

const fromNative = (result: ModFilesResult): DeleteOutcome =>
  result.status === "removed" ? { ok: true } : { ok: false, reason: result.reason };

/** JSON cannot carry NaN or Infinity; NaN is "not comparable" in the Node code too, Infinity becomes the largest number. */
const comparable = (value: unknown): number | null =>
  typeof value !== "number" || Number.isNaN(value)
    ? null
    : Math.max(-Number.MAX_VALUE, Math.min(Number.MAX_VALUE, value));

const refuse = (reason: string): DeleteOutcome => ({ ok: false, reason });
const ok: DeleteOutcome = { ok: true };
const usable = (value: unknown): value is string => typeof value === "string" && value.length > 0;

/** Absolute, no `\\?\` prefix, no trailing separator, lower case on Windows. Never touches the disk. */
export const normalizePathForCompare = (value: string): string => {
  const isWindows = process.platform === "win32";
  let text = value;
  if (isWindows) {
    if (text.startsWith("\\\\?\\UNC\\")) text = "\\\\" + text.slice(8);
    else if (text.startsWith("\\\\?\\")) text = text.slice(4);
  }
  let resolved = path.resolve(text);
  const root = path.parse(resolved).root;
  while (resolved.length > root.length && /[\\/]$/.test(resolved)) resolved = resolved.slice(0, -1);
  return isWindows ? resolved.toLowerCase() : resolved;
};

export const isSamePath = (a: string | undefined, b: string | undefined): boolean =>
  usable(a) && usable(b) && normalizePathForCompare(a) === normalizePathForCompare(b);

/** True when `child` sits exactly one level below `parent` (never a bare prefix match). */
export const isDirectChildOf = (parent: string | undefined, child: string | undefined): boolean => {
  if (!usable(parent) || !usable(child)) return false;
  const normalizedChild = normalizePathForCompare(child);
  const normalizedParent = normalizePathForCompare(parent);
  return normalizedChild !== normalizedParent && path.dirname(normalizedChild) === normalizedParent;
};

const isRootPath = (target: string, roots: DeleteRoots): boolean => {
  const normalized = normalizePathForCompare(target);
  if (normalized === normalizePathForCompare(path.parse(normalized).root)) return true;
  const rootList = [
    roots.gamePath,
    roots.dataFolder,
    usable(roots.dataFolder) ? path.join(roots.dataFolder, "modding") : undefined,
    roots.contentFolder,
    ...(roots.customModFolders ?? []),
    ...(roots.protectedFolders ?? []),
  ];
  return rootList.some((root) => isSamePath(root, target));
};

const uploadFolderRefusal = "only a whmm_uploads_<id> folder can be reset";

const isHelperFolderName = (target: string) => path.basename(target).toLowerCase().startsWith("whmm_");

/** Removes a symlink or junction as a link, never touching its target. */
const removeLink = async (target: string) => {
  try {
    await fs.promises.unlink(target);
  } catch (error) {
    const code = (error as NodeJS.ErrnoException).code;
    if (code !== "EPERM" && code !== "EISDIR" && code !== "EACCES") throw error;
    await fs.promises.rmdir(target);
  }
};

const lstatOrUndefined = async (target: string) => {
  try {
    return await fs.promises.lstat(target);
  } catch {
    return undefined;
  }
};

/** The mod from main's list for a renderer-supplied pack path. */
export const findListedPack = (listedMods: Mod[], requestedPath: unknown): Mod | undefined => {
  if (!usable(requestedPath)) return undefined;
  const key = normalizePathForCompare(requestedPath);
  return listedMods.find((mod) => usable(mod.path) && !mod.isDeleted && normalizePathForCompare(mod.path) === key);
};

/** The Workshop mod of the current game (its folder is directly under the content folder) with this id. */
export const findListedWorkshopMod = (
  listedMods: Mod[],
  workshopId: unknown,
  contentFolder: string | undefined,
): Mod | undefined => {
  if (!usable(workshopId) || !usable(contentFolder)) return undefined;
  return listedMods.find(
    (mod) =>
      isWorkshopMod(mod) &&
      !mod.isDeleted &&
      mod.workshopId === workshopId &&
      usable(mod.path) &&
      isDirectChildOf(contentFolder, path.dirname(mod.path)),
  );
};

/** The listed entry still describes the file on disk (size, and mtime when the entry has them). */
const isListedEntryCurrent = async (mod: Mod): Promise<boolean> => {
  const stats = await lstatOrUndefined(mod.path);
  if (!stats) return false;
  if (typeof mod.size === "number" && mod.size >= 0 && stats.size !== mod.size) return false;
  if (typeof mod.lastChangedLocal === "number" && Math.abs(stats.mtimeMs - mod.lastChangedLocal) > 1) return false;
  return true;
};

/** Delete Mod: a `*.pack` file or link directly in data or data\modding. Folders are never removed. */
const nodeRemoveUserPack = async (mod: Mod | undefined, roots: DeleteRoots): Promise<DeleteOutcome> => {
  if (!mod || !usable(mod.path)) return refuse("the mod is not in the current mod list");
  const dataFolder = roots.dataFolder;
  if (!usable(dataFolder)) return refuse("no data folder is configured");
  if (!mod.path.toLowerCase().endsWith(".pack")) return refuse("only .pack files can be deleted");
  if (isRootPath(mod.path, roots)) return refuse("that path is a protected folder");
  if (!isDirectChildOf(dataFolder, mod.path) && !isDirectChildOf(path.join(dataFolder, "modding"), mod.path)) {
    return refuse("only packs directly in the data folder or its modding folder can be deleted");
  }
  const stats = await lstatOrUndefined(mod.path);
  if (!stats) return refuse("the pack no longer exists");
  if (!stats.isSymbolicLink() && !stats.isFile()) return refuse("the entry is not a pack file");
  if (!(await isListedEntryCurrent(mod))) return refuse("the pack changed since it was listed; rescan and retry");
  if (stats.isSymbolicLink()) await removeLink(mod.path);
  else await fs.promises.unlink(mod.path);
  return ok;
};

/** Clean data / Clean symbolic links: a `*.pack` file or link whose parent is exactly the data folder (or modding). */
const nodeRemoveDataEntry = async (
  entryPath: string,
  roots: DeleteRoots,
  allowModding: boolean,
): Promise<DeleteOutcome> => {
  const dataFolder = roots.dataFolder;
  if (!usable(entryPath) || !usable(dataFolder)) return refuse("no data folder is configured");
  if (!entryPath.toLowerCase().endsWith(".pack")) return refuse("only .pack files can be deleted");
  const inScope =
    isDirectChildOf(dataFolder, entryPath) ||
    (allowModding && isDirectChildOf(path.join(dataFolder, "modding"), entryPath));
  if (!inScope || isRootPath(entryPath, roots)) return refuse("the entry is not directly in the data folder");
  const stats = await lstatOrUndefined(entryPath);
  if (!stats) return refuse("the entry no longer exists");
  if (!stats.isSymbolicLink() && !stats.isFile()) return refuse("the entry is not a file or link");
  await fs.promises.unlink(entryPath);
  return ok;
};

/**
 * Unsubscribe / force resubscribe. Only `<content>\<numeric id>` is removed: as a link when it is one, otherwise
 * recursively (nested links inside it are removed as links by Node's rm, never followed).
 */
const nodeRemoveWorkshopFolder = async (mod: Mod, roots: DeleteRoots): Promise<DeleteOutcome> => {
  const contentFolder = roots.contentFolder;
  if (!usable(contentFolder)) return refuse("no content folder is configured");
  if (!usable(mod.path)) return refuse("the mod has no path");
  const folder = path.dirname(mod.path);
  if (!isDirectChildOf(contentFolder, folder)) return refuse("the mod is not in the current game's content folder");
  const folderName = path.basename(folder);
  if (!/^\d+$/.test(folderName)) return refuse(`the folder name "${folderName}" is not a numeric Workshop id`);
  const target = path.join(contentFolder, folderName);
  if (isRootPath(target, roots) || isHelperFolderName(target)) return refuse("that path is a protected folder");
  const stats = await lstatOrUndefined(target);
  if (!stats) return refuse("the folder no longer exists");
  if (stats.isSymbolicLink()) await removeLink(target);
  else if (stats.isDirectory()) await fs.promises.rm(target, { recursive: true, force: true });
  else return refuse("the entry is not a folder");
  return ok;
};

/** Removes a fixed helper folder (or link of that name) that main built itself, e.g. `<game>\whmm_overwrites`. */
const nodeRemoveHelperFolder = async (target: string): Promise<void> => {
  const stats = await lstatOrUndefined(target);
  if (!stats) return;
  if (stats.isSymbolicLink()) await removeLink(target);
  else if (stats.isDirectory()) await fs.promises.rm(target, { recursive: true, force: true });
};

/** The `updateMod` upload-folder reset: only `whmm_uploads_<digits>` (or a link of that name) is removed. */
const nodeResetUploadFolder = async (uploadFolder: string): Promise<DeleteOutcome> => {
  if (!/^whmm_uploads_\d+$/.test(path.basename(uploadFolder))) return refuse(uploadFolderRefusal);
  await nodeRemoveHelperFolder(uploadFolder);
  return ok;
};

/** The Node implementations, as they run with `WHMM_NATIVE=off`. */
export const nodeImpl = {
  removeUserPack: nodeRemoveUserPack,
  removeDataEntry: nodeRemoveDataEntry,
  removeWorkshopFolder: nodeRemoveWorkshopFolder,
  removeHelperFolder: nodeRemoveHelperFolder,
  resetUploadFolder: nodeResetUploadFolder,
};

/** Delete Mod: `mod` is the listed mod (the lookup stays in the caller). */
export const removeUserPack = async (mod: Mod | undefined, roots: DeleteRoots): Promise<DeleteOutcome> => {
  const native = userModDeleteNative.commands();
  if (!native) return nodeRemoveUserPack(mod, roots);
  if (!mod || !usable(mod.path)) return refuse("the mod is not in the current mod list");
  return fromNative(
    await native.modFilesRemoveUserPack({
      roots: nativeRoots(roots),
      pathUnits: toUtf16Units(mod.path),
      size: typeof mod.size === "number" && mod.size >= 0 ? comparable(mod.size) : null,
      lastChangedLocal: comparable(mod.lastChangedLocal),
    }),
  );
};

/** Clean data / Clean symbolic links. */
export const removeDataEntry = async (
  entryPath: string,
  roots: DeleteRoots,
  allowModding: boolean,
): Promise<DeleteOutcome> => {
  const native = userModDeleteNative.commands();
  if (!native) return nodeRemoveDataEntry(entryPath, roots, allowModding);
  return fromNative(
    await native.modFilesRemoveDataEntry({
      roots: nativeRoots(roots),
      pathUnits: usable(entryPath) ? toUtf16Units(entryPath) : [],
      allowModding,
    }),
  );
};

/** Unsubscribe / force resubscribe. */
export const removeWorkshopFolder = async (mod: Mod, roots: DeleteRoots): Promise<DeleteOutcome> => {
  const native = userModDeleteNative.commands();
  if (!native) return nodeRemoveWorkshopFolder(mod, roots);
  return fromNative(
    await native.modFilesRemoveWorkshopFolder({
      roots: nativeRoots(roots),
      modPathUnits: usable(mod.path) ? toUtf16Units(mod.path) : [],
    }),
  );
};

export const removeHelperFolder = async (target: string): Promise<void> => {
  const native = userModDeleteNative.commands();
  if (!native) return nodeRemoveHelperFolder(target);
  await native.modFilesRemoveHelperFolder({ pathUnits: usable(target) ? toUtf16Units(target) : [] });
};

/** Clears `<folder>\whmm_uploads_<id>` before `updateMod` rebuilds it. Anything with another name is refused. */
export const resetUploadFolder = async (uploadFolder: string): Promise<DeleteOutcome> => {
  const native = userModDeleteNative.commands();
  if (!native) return nodeResetUploadFolder(uploadFolder);
  return fromNative(await native.modFilesRemoveUploadFolder({ pathUnits: toUtf16Units(uploadFolder) }));
};

/**
 * Synchronous on purpose (C3): the game/data-folder check in `onPackDeleted` and this unlink must have no await
 * between them, and the native commands are async, so with the addon loaded this is the sync native export
 * `removeDataLinkPointingAt` (S11-3); without it the Node body below runs.
 * Removes `<dataFolder>\<name>` only when it is a link whose target (resolved against the data folder)
 * is the deleted pack.
 */
export const removeDataLinkPointingAt = (dataFolder: string, deletedPackPath: string): DeleteOutcome => {
  const binding = getNativeBinding();
  if (binding) {
    const result = binding.removeDataLinkPointingAt(toUtf16Units(dataFolder), toUtf16Units(deletedPackPath));
    if (result.ok) return ok;
    if (result.reason) return refuse(result.reason);
    throw Object.assign(new Error(result.message ?? "unlink failed"), { code: result.code ?? undefined });
  }
  const linkPath = path.join(dataFolder, path.basename(deletedPackPath));
  let target: string;
  try {
    target = fs.readlinkSync(linkPath);
  } catch {
    return refuse("no link of that name in data");
  }
  if (!isSamePath(path.resolve(dataFolder, target), deletedPackPath)) {
    return refuse("the link in data points at a different pack");
  }
  fs.unlinkSync(linkPath);
  return ok;
};

/** A pack folder the scan lists: data, data\\modding, a custom folder or one of its direct child folders. */
export const isInScannedModFolder = (packPath: string, roots: DeleteRoots): boolean => {
  const folder = path.dirname(packPath);
  const scanned = [roots.dataFolder, usable(roots.dataFolder) ? path.join(roots.dataFolder, "modding") : undefined];
  if (scanned.some((root) => isSamePath(root, folder))) return true;
  return (roots.customModFolders ?? []).some((root) => isSamePath(root, folder) || isDirectChildOf(root, folder));
};

/** `<resolved mod's folder>\whmm_uploads_<id>` for a numeric Workshop id; undefined otherwise. */
export const uploadFolderFor = (listedMod: Mod, workshopId: unknown): string | undefined => {
  if (typeof workshopId !== "string" || !/^\d+$/.test(workshopId)) return undefined;
  return path.join(path.dirname(listedMod.path), "whmm_uploads_" + workshopId);
};
