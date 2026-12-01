// `getVanillaPackIndexFile`: the index file path is handed out only when the file on disk holds the index of the
// identity at the moment of the call. Real temp files; only zstd's compress is wrapped, to slow or fail writes.
import * as fs from "node:fs/promises";
import * as os from "node:os";
import * as path from "node:path";
import * as fsSync from "node:fs";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { getNativeBinding } from "../../src/native/loader";
import { writeRawPack } from "../../src/packCore/packFile";

const hooks = vi.hoisted(() => ({
  userData: "",
  gate: undefined as Promise<void> | undefined,
  fail: false,
  compressCalls: 0,
  active: 0,
  maxActive: 0,
  /** Held by the next decompress of the index store only (the load from disk). */
  decompressHold: undefined as Promise<void> | undefined,
  decompressCalls: 0,
  /** Awaited after the next rename of the index file, i.e. once the file is replaced and before the write reports. */
  afterRename: undefined as Promise<void> | undefined,
  renamed: 0,
}));

vi.mock("electron", () => ({ app: { getPath: () => hooks.userData } }));
vi.mock("../../src/native/zstd", async (importOriginal) => {
  const original = await importOriginal<typeof import("../../src/native/zstd")>();
  return {
    ...original,
    decompress: async (...args: Parameters<typeof original.decompress>) => {
      if (!/vanillaPackIndex[\\/]store/.test(new Error().stack ?? "")) return original.decompress(...args);
      hooks.decompressCalls++;
      const hold = hooks.decompressHold;
      hooks.decompressHold = undefined;
      await hold;
      return original.decompress(...args);
    },
    compress: async (...args: Parameters<typeof original.compress>) => {
      // Only the index store's writes are counted, slowed and failed (other caches compress too).
      if (!/vanillaPackIndex[\\/]store/.test(new Error().stack ?? "")) return original.compress(...args);
      hooks.compressCalls++;
      hooks.active++;
      hooks.maxActive = Math.max(hooks.maxActive, hooks.active);
      try {
        await hooks.gate;
        if (hooks.fail) throw new Error("disk full");
        return await original.compress(...args);
      } finally {
        hooks.active--;
      }
    },
  };
});

const metadata = {
  game: "wh3" as const,
  byteMask: 3,
  refFileCount: 0,
  headerBuffer: Buffer.from([255, 255, 255, 127]),
  dependencies: [],
};

let dir = "";
const open = () => {
  let release!: () => void;
  hooks.gate = new Promise<void>((resolve) => (release = resolve));
  return release;
};
const settled = async (promise: Promise<unknown>) => {
  let done = false;
  void promise.then(() => (done = true));
  await new Promise((resolve) => setTimeout(resolve, 60));
  return done;
};

const load = async () => {
  vi.resetModules();
  const { default: appData } = await import("../../src/appData");
  const store = await import("../../src/vanillaPackIndex/store");
  const format = await import("../../src/vanillaPackIndex/format");
  const { decompress } = await import("../../src/native/zstd");
  appData.currentGame = "wh3";
  appData.gamesToGameFolderPaths.wh3 = {
    gamePath: dir,
    dataFolder: dir,
    contentFolder: undefined,
    customModFolders: [],
    modSourceOrder: ["data", "workshop"],
  };
  appData.allVanillaPackNames = new Set(["db.pack"]);
  const file = store.getVanillaPackIndexFilePath("wh3");
  /** The manifest size of the identity the file on disk holds. */
  const manifestSizeOnDisk = async () => {
    const decoded = format.decodeVanillaPackIndex(Buffer.from(await decompress(await fs.readFile(file))))!;
    return (decoded as unknown as { identity: { manifestSize: number } }).identity.manifestSize;
  };
  return { store, file, manifestSizeOnDisk };
};
const setManifest = (text: string) => fs.writeFile(path.join(dir, "manifest.txt"), text);
/** Two identities of the game: the manifest's size and mtime are the key, and a whole-second mtime survives being set again. */
const identities = {
  A: { text: "db.pack\n", mtime: 1_700_000_000 },
  B: { text: "db.pack\n# identity B\n", mtime: 1_700_000_100 },
};
const setIdentity = async (name: keyof typeof identities) => {
  await setManifest(identities[name].text);
  await fs.utimes(path.join(dir, "manifest.txt"), identities[name].mtime, identities[name].mtime);
};
const sizeOf = (name: keyof typeof identities) => Buffer.byteLength(identities[name].text);

beforeEach(async () => {
  dir = await fs.mkdtemp(path.join(os.tmpdir(), "whmm-index-file-"));
  hooks.userData = path.join(dir, "userdata");
  await fs.mkdir(hooks.userData);
  Object.assign(hooks, {
    ...{ gate: undefined, fail: false, compressCalls: 0, active: 0, maxActive: 0 },
    ...{ decompressHold: undefined, decompressCalls: 0, afterRename: undefined, renamed: 0 },
  });
  const realRename = fsSync.promises.rename;
  vi.spyOn(fsSync.promises, "rename").mockImplementation(async (from, to) => {
    await realRename(from, to);
    if (!/vanilla-pack-index/.test(String(to))) return;
    hooks.renamed++;
    await hooks.afterRename;
  });
  await writeRawPack(path.join(dir, "db.pack"), [{ name: "db\\t_tables\\data__", buffer: Buffer.from([1]) }], metadata);
  await setManifest("db.pack\n");
});
afterEach(async () => {
  vi.restoreAllMocks();
  await fs.rm(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
});

describe.skipIf(!getNativeBinding())("getVanillaPackIndexFile", { timeout: 30_000 }, () => {
  it("waits for a slow write when the file is missing, also for a caller that already has the index in memory", async () => {
    const { store, file } = await load();
    const release = open();
    const first = store.getVanillaPackIndexFile();
    await vi.waitFor(() => expect(hooks.compressCalls).toBe(1), { timeout: 20_000 });
    const second = store.getVanillaPackIndexFile(); // the index is cached by now, the file is not there
    expect(await settled(first)).toBe(false);
    expect(await settled(second)).toBe(false);
    release();
    expect(await first).toBe(file);
    expect(await second).toBe(file);
    expect(hooks.compressCalls).toBe(1); // one write for both
    await fs.access(file);
  });

  it("never returns an old file of another identity before its replacement is written", async () => {
    const { store, file, manifestSizeOnDisk } = await load();
    expect(await store.getVanillaPackIndexFile()).toBe(file);
    const oldSize = await manifestSizeOnDisk();
    await setManifest("db.pack\n# a game update\n");
    const release = open();
    const pending = store.getVanillaPackIndexFile();
    expect(await settled(pending)).toBe(false);
    expect(await manifestSizeOnDisk()).toBe(oldSize);
    release();
    expect(await pending).toBe(file);
    expect(await manifestSizeOnDisk()).toBe((await fs.stat(path.join(dir, "manifest.txt"))).size);
  });

  it("answers undefined after a failed write, with or without an old file, and retries on the next call", async () => {
    const { store, file, manifestSizeOnDisk } = await load();
    hooks.fail = true;
    expect(await store.getVanillaPackIndexFile()).toBeUndefined();
    await expect(fs.access(file)).rejects.toThrow();
    hooks.fail = false;
    expect(await store.getVanillaPackIndexFile()).toBe(file);
    const oldSize = await manifestSizeOnDisk();

    await setManifest("db.pack\n# another update\n");
    hooks.fail = true;
    expect(await store.getVanillaPackIndexFile()).toBeUndefined();
    expect(await manifestSizeOnDisk()).toBe(oldSize); // the old file is still there, and was not handed out
    hooks.fail = false;
    expect(await store.getVanillaPackIndexFile()).toBe(file);
    expect(await manifestSizeOnDisk()).toBe((await fs.stat(path.join(dir, "manifest.txt"))).size);
  });

  it("writes once for concurrent callers", async () => {
    const { store, file } = await load();
    const release = open();
    const calls = [store.getVanillaPackIndexFile(), store.getVanillaPackIndexFile(), store.getVanillaPackIndexFile()];
    await new Promise((resolve) => setTimeout(resolve, 30));
    release();
    expect(await Promise.all(calls)).toEqual([file, file, file]);
    expect(hooks.compressCalls).toBe(1);
  });

  it("serializes the writes of two identities of one game and ends with the newer file", async () => {
    const { store, file, manifestSizeOnDisk } = await load();
    const release = open();
    const a = store.getVanillaPackIndexFile();
    await vi.waitFor(() => expect(hooks.compressCalls).toBe(1), { timeout: 20_000 });
    await setManifest("db.pack\n# the second identity\n");
    const b = store.getVanillaPackIndexFile();
    await new Promise((resolve) => setTimeout(resolve, 30));
    release();
    await Promise.all([a, b]);
    expect(hooks.maxActive).toBe(1); // the shared temporary file is never written twice at once
    expect(await manifestSizeOnDisk()).toBe((await fs.stat(path.join(dir, "manifest.txt"))).size);
    expect(await b).toBe(file);
  });

  it("does not record a file it read before another identity's write replaced it", async () => {
    await setIdentity("A");
    const first = await load();
    expect(await first.store.getVanillaPackIndexFile()).toBe(first.file); // identity A is on disk
    const { store, file, manifestSizeOnDisk } = await load(); // a new session: nothing in memory

    let release!: () => void;
    hooks.decompressHold = new Promise<void>((resolve) => (release = resolve));
    const a = store.getVanillaPackIndexFile(); // reads A's file, held before it is decoded
    await vi.waitFor(() => expect(hooks.decompressCalls).toBeGreaterThan(0), { timeout: 20_000 });
    await setIdentity("B");
    expect(await store.getVanillaPackIndexFile()).toBe(file); // B is written over A's file meanwhile
    release();
    expect(await a).toBe(file);
    expect(await manifestSizeOnDisk()).toBe(sizeOf("A")); // what A was handed is A's index, not B's
  });

  it("does not hand out the old identity while a write of another one has replaced the file but not reported", async () => {
    await setIdentity("A");
    const { store, file, manifestSizeOnDisk } = await load();
    expect(await store.getVanillaPackIndexFile()).toBe(file); // A confirmed on disk
    await setIdentity("B");
    const renamedBefore = hooks.renamed;
    let release!: () => void;
    hooks.afterRename = new Promise<void>((resolve) => (release = resolve));
    const b = store.getVanillaPackIndexFile();
    await vi.waitFor(() => expect(hooks.renamed).toBeGreaterThan(renamedBefore), { timeout: 20_000 }); // the file holds B now
    await setIdentity("A"); // asking for A again
    const c = store.getVanillaPackIndexFile();
    expect(await settled(c)).toBe(false); // must wait for A to be written back, not answer from the stale "A is on disk"
    hooks.afterRename = undefined;
    release();
    expect(await c).toBe(file);
    expect(await manifestSizeOnDisk()).toBe(sizeOf("A"));
    await b;
  });

  it("does not record a file it read before a write that started earlier replaced it, even if the write has not reported when the load ends", async () => {
    await setIdentity("A");
    const first = await load();
    expect(await first.store.getVanillaPackIndexFile()).toBe(first.file); // identity A is on disk
    const { store, file, manifestSizeOnDisk } = await load(); // a new session: nothing in memory
    const started: Array<Promise<unknown>> = [];
    let releaseWrite: () => void = () => undefined;
    let releaseDecompress: () => void = () => undefined;
    let releaseRename: () => void = () => undefined;
    try {
      await setIdentity("B");
      const compressBefore = hooks.compressCalls;
      releaseWrite = open(); // B's write waits before the rename
      const b = store.getVanillaPackIndexFile(); // B's own load finds A's file, so B is built and written
      started.push(b);
      await vi.waitFor(() => expect(hooks.compressCalls).toBe(compressBefore + 1), { timeout: 20_000 }); // B's write has started
      await setIdentity("A");
      const decompressBefore = hooks.decompressCalls;
      hooks.decompressHold = new Promise<void>((resolve) => (releaseDecompress = resolve)); // taken by A's load only: B's load has already decompressed
      const a = store.getVanillaPackIndexFile(); // reads A's file, held before it is decoded
      started.push(a);
      await vi.waitFor(() => expect(hooks.decompressCalls).toBe(decompressBefore + 1), { timeout: 20_000 });
      const renamedBefore = hooks.renamed;
      hooks.afterRename = new Promise<void>((resolve) => (releaseRename = resolve)); // B's rename happens, its report is held
      releaseWrite();
      await vi.waitFor(() => expect(hooks.renamed).toBeGreaterThan(renamedBefore), { timeout: 20_000 }); // the file holds B
      releaseDecompress(); // A's load ends: it read A's file before the rename, B's write has not reported
      expect(await settled(a)).toBe(false); // must wait for A to be written back, not be handed B's file
      hooks.afterRename = undefined;
      releaseRename();
      expect(await a).toBe(file);
      expect(await manifestSizeOnDisk()).toBe(sizeOf("A")); // the file holds A when A's call is answered
      await b;
    } finally {
      // Release everything, then let the started calls finish (their errors do not matter) before the folder is removed.
      hooks.afterRename = undefined;
      hooks.decompressHold = undefined;
      releaseWrite();
      releaseDecompress();
      releaseRename();
      await Promise.allSettled(started);
    }
  });

  it("keeps the earlier identity on record when a write of another one fails before replacing the file", async () => {
    await setIdentity("A");
    const { store, file, manifestSizeOnDisk } = await load();
    expect(await store.getVanillaPackIndexFile()).toBe(file);
    await setIdentity("B");
    hooks.fail = true;
    expect(await store.getVanillaPackIndexFile()).toBeUndefined();
    hooks.fail = false;
    await setIdentity("A");
    const writes = hooks.compressCalls;
    expect(await store.getVanillaPackIndexFile()).toBe(file);
    expect(hooks.compressCalls).toBe(writes); // A's file was untouched, so no rewrite
    expect(await manifestSizeOnDisk()).toBe(sizeOf("A"));
  });

  it("does not write when the index loads from disk", async () => {
    const first = await load();
    expect(await first.store.getVanillaPackIndexFile()).toBe(first.file);
    hooks.compressCalls = 0;
    const second = await load(); // a new session: nothing in memory
    expect(await second.store.getVanillaPackIndexFile()).toBe(second.file);
    expect(hooks.compressCalls).toBe(0);
  });

  it("rewrites a file that was deleted after it was confirmed, and answers undefined if that fails", async () => {
    const { store, file } = await load();
    expect(await store.getVanillaPackIndexFile()).toBe(file);
    await fs.rm(file);
    expect(await store.getVanillaPackIndexFile()).toBe(file);
    expect(hooks.compressCalls).toBe(2);
    await fs.rm(file);
    hooks.fail = true;
    expect(await store.getVanillaPackIndexFile()).toBeUndefined();
  });

  it("answers undefined without a data folder, and never rejects", async () => {
    const { store } = await load();
    const { default: appData } = await import("../../src/appData");
    appData.gamesToGameFolderPaths.wh3 = undefined as never;
    expect(await store.getVanillaPackIndexFile()).toBeUndefined();
  });
});
