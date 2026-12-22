// Where the mod file actions run (copy to data, symbolic links, backups, the `updateMod` upload folder and the
// custom-folder copy/sync/status): the Rust commands of `mod_file_actions.rs` when the addon is loaded, else the Node
// code that used to sit in `ipcMainListeners.ts`, unchanged. A native failure throws (with the OS `code` and a
// Node-style message) and never falls back to Node. Tests replace `commands` to prove Rust ran or to inject failures.
import * as fs from "node:fs";
import * as fsExtra from "fs-extra";
import { createMainCommands } from "../backend/main";
import type { ModFileActionResult, ModFileStatEntry } from "../backend/bindings";
import { getNativeBinding } from "../native/loader";
import { nativeError, toUtf16Units } from "./launchIoNative";

/** `fs.statSync`'s answer for a path (links followed): a directory, a file with its size, absent, or unreadable. */
export interface ModFileStat {
  kind: "directory" | "file" | "missing" | "error";
  size: number;
}

export interface ModFileCopyItem {
  source: string;
  dest: string;
}

export interface ModFileActionCommands {
  /** True when the commands are the Rust ones. */
  native: boolean;
  /** Copies `source` to `dest` as `fs.copyFile` does (the native one replaces `dest` only with a complete copy), with the last-write time on Windows. Rejects with an `Error` carrying `code`. */
  copy(source: string, dest: string): Promise<void>;
  /** Every copy runs; the result has one entry per item, in input order (`undefined` = success). */
  copyMany(items: ModFileCopyItem[], concurrency?: number): Promise<(Error | undefined)[]>;
  /** Plain `fs.symlink(target, link)`: an existing destination fails with `EEXIST`. */
  symlink(target: string, link: string): Promise<void>;
  /** `fs.link(source, link)`. */
  hardLink(source: string, link: string): Promise<void>;
  /** `fs.mkdir(path, { recursive: true })`. */
  createDirectory(folder: string): Promise<void>;
  /** `fs.stat` per path, never rejecting. */
  statKinds(paths: string[]): Promise<ModFileStat[]>;
  /**
   * Moves `source` over `dest` (`fsExtra.move(..., { overwrite: true })`). Native: one atomic same-volume rename, so
   * `dest` is never missing and stays untouched on failure. Node: fs-extra's remove-then-rename (copy across volumes).
   */
  replace(source: string, dest: string): Promise<void>;
  /** `fsExtra.remove` of one file. Native: a folder or a link is refused (`EISDIR` / `EPERM`); a missing file is fine. */
  removeFile(path: string): Promise<void>;
}

/** libuv's copy of a pool of 4 threads: how many copies of a batch run at once. */
export const COPY_CONCURRENCY = 4;

/** `exists` as `fs.existsSync` answers it: any stat that succeeds. */
export const statExists = (stat: ModFileStat | undefined): boolean =>
  stat?.kind === "file" || stat?.kind === "directory";

const DESCRIPTIONS: Record<string, string> = {
  ENOENT: "no such file or directory",
  EEXIST: "file already exists",
  EACCES: "permission denied",
  EPERM: "operation not permitted",
  EBUSY: "resource busy or locked",
  ENOSPC: "no space left on device",
  EXDEV: "cross-device link not permitted",
  ENOTDIR: "not a directory",
};

/** The Error Node would have thrown: `<CODE>: <description>, <syscall> '<path>' -> '<path>'`. */
const failure = (result: Extract<ModFileActionResult, { status: "error" }>, syscall: string, ...paths: string[]) => {
  const description = result.code ? (DESCRIPTIONS[result.code] ?? result.message) : result.message;
  const where = paths.map((entry) => `'${entry}'`).join(" -> ");
  return nativeError(`${result.code ? `${result.code}: ` : ""}${description}, ${syscall} ${where}`, result.code);
};

const nativeCommands = (): ModFileActionCommands => {
  const backend = createMainCommands();
  const run = async (work: Promise<ModFileActionResult>, syscall: string, ...paths: string[]): Promise<void> => {
    const result = await work;
    if (result.status === "error") throw failure(result, syscall, ...paths);
  };
  return {
    native: true,
    copy: (source, dest) =>
      run(
        backend.modFilesCopy({
          sourceUnits: toUtf16Units(source),
          destUnits: toUtf16Units(dest),
        }),
        "copyfile",
        source,
        dest,
      ),
    copyMany: async (items, concurrency = COPY_CONCURRENCY) => {
      const { results } = await backend.modFilesCopyMany({
        items: items.map((item) => ({
          sourceUnits: toUtf16Units(item.source),
          destUnits: toUtf16Units(item.dest),
        })),
        concurrency,
      });
      return results.map((result, index) =>
        result.status === "error" ? failure(result, "copyfile", items[index].source, items[index].dest) : undefined,
      );
    },
    symlink: (target, link) =>
      run(
        backend.modFilesSymlink({
          targetUnits: toUtf16Units(target),
          linkUnits: toUtf16Units(link),
        }),
        "symlink",
        target,
        link,
      ),
    hardLink: (source, link) =>
      run(
        backend.modFilesHardLink({
          sourceUnits: toUtf16Units(source),
          linkUnits: toUtf16Units(link),
        }),
        "link",
        source,
        link,
      ),
    createDirectory: (folder) =>
      run(backend.modFilesCreateDirectory({ pathUnits: toUtf16Units(folder) }), "mkdir", folder),
    statKinds: async (paths) => {
      if (paths.length === 0) return [];
      const { entries } = await backend.modFilesStatKinds({
        pathsUnits: paths.map(toUtf16Units),
      });
      return entries.map((entry: ModFileStatEntry) => ({
        kind: entry.kind,
        size: entry.size ?? 0,
      }));
    },
    replace: (source, dest) =>
      run(
        backend.modFilesReplace({
          sourceUnits: toUtf16Units(source),
          destUnits: toUtf16Units(dest),
        }),
        "rename",
        source,
        dest,
      ),
    removeFile: (path) => run(backend.modFilesRemoveFile({ pathUnits: toUtf16Units(path) }), "unlink", path),
  };
};

/** The Node code of the handlers before S11-1, moved here as it was (`copyFile`, `fsExtra.symlink`, `linkSync`, ...). */
const nodeCommands = (): ModFileActionCommands => ({
  native: false,
  copy: (source, dest) => fs.promises.copyFile(source, dest),
  copyMany: async (items) => {
    const results = await Promise.allSettled(items.map((item) => fs.promises.copyFile(item.source, item.dest)));
    return results.map((result) =>
      result.status === "rejected"
        ? result.reason instanceof Error
          ? result.reason
          : new Error(String(result.reason))
        : undefined,
    );
  },
  symlink: async (target, link) => {
    await fsExtra.symlink(target, link);
  },
  hardLink: async (source, link) => {
    fs.linkSync(source, link);
  },
  createDirectory: async (folder) => {
    fs.mkdirSync(folder, { recursive: true });
  },
  statKinds: async (paths) =>
    paths.map((entry): ModFileStat => {
      try {
        const stats = fs.statSync(entry);
        return stats.isDirectory() ? { kind: "directory", size: 0 } : { kind: "file", size: stats.size };
      } catch (error) {
        return {
          kind: (error as NodeJS.ErrnoException).code === "ENOENT" ? "missing" : "error",
          size: 0,
        };
      }
    }),
  replace: async (source, dest) => {
    await fsExtra.move(source, dest, { overwrite: true });
  },
  removeFile: async (path) => {
    await fsExtra.remove(path);
  },
});

/** Tests replace `commands` to inject failures into the native path or to prove it ran. */
export const modFileActionsNative: { commands: () => ModFileActionCommands } = {
  commands: () => (getNativeBinding() ? nativeCommands() : nodeCommands()),
};
