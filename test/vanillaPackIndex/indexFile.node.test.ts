// `resolveVanillaPackIndex`: the index file path is handed out only when the file on disk holds the index of the
// identity at the moment of the call. Real temp files; only zstd's compress is wrapped, to slow or fail writes.
import * as fs from "node:fs/promises";
import * as os from "node:os";
import * as path from "node:path";
import * as fsSync from "node:fs";
import { createHash } from "node:crypto";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { getNativeBinding } from "../../src/native/loader";
import { writeRawPack } from "../../src/packCore/packFile";
import storeBuildInput from "../fixtures/cacheParity/wvpi/store-build/input.json";
import { assertOrRegenerateGolden, verifyFixtureManifest } from "../helpers/cacheParity/manifest";
import { asWritable } from "../helpers/writableAppData";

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
  buildFail: false,
  buildAttempts: 0,
  beforeRename: undefined as ((from: string, to: string) => Promise<void>) | undefined,
}));

vi.mock("../../src/vanillaPackIndex/format", async (importOriginal) => {
  const original = await importOriginal<typeof import("../../src/vanillaPackIndex/format")>();
  return {
    ...original,
    buildVanillaPackIndex: (...args: Parameters<typeof original.buildVanillaPackIndex>) => {
      hooks.buildAttempts++;
      if (hooks.buildFail) throw new Error("build failed");
      return original.buildVanillaPackIndex(...args);
    },
  };
});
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

type Store = typeof import("../../src/vanillaPackIndex/store");
/** The confirmed file of the current game's request (undefined: not confirmed): what main hands Rust as the path. */
const fileOf = async (store: Store): Promise<string | undefined> =>
  (await store.resolveVanillaPackIndex(store.captureVanillaPackIndexRequest())).arg?.path ?? undefined;

const load = async () => {
  vi.resetModules();
  const { default: appData } = await import("../../src/appData");
  const store = await import("../../src/vanillaPackIndex/store");
  const format = await import("../../src/vanillaPackIndex/format");
  const { decompress } = await import("../../src/native/zstd");
  asWritable(appData).currentGame = "wh3";
  appData.gamesToGameFolderPaths.wh3 = {
    gamePath: dir,
    dataFolder: dir,
    contentFolder: undefined,
    customModFolders: [],
    modSourceOrder: ["data", "workshop"],
  };
  asWritable(appData).allVanillaPackNames = new Set(["db.pack"]);
  const file = store.getVanillaPackIndexFilePath("wh3");
  /** The manifest size of the identity the file on disk holds. */
  const manifestSizeOnDisk = async () => {
    const decoded = format.decodeVanillaPackIndex(Buffer.from(await decompress(await fs.readFile(file))))!;
    return (decoded as unknown as { identity: { manifestSize: number } }).identity.manifestSize;
  };
  return { store, file, manifestSizeOnDisk };
};
/** The manifest size the index file holds in its identity. */
const manifestSizeOnFile = async (file: string): Promise<number> => {
  const { decompress } = await import("../../src/native/zstd");
  const format = await import("../../src/vanillaPackIndex/format");
  const decoded = format.decodeVanillaPackIndex(Buffer.from(await decompress(await fs.readFile(file))))!;
  return (decoded as unknown as { identity: { manifestSize: number } }).identity.manifestSize;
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
    ...{
      decompressHold: undefined,
      decompressCalls: 0,
      afterRename: undefined,
      renamed: 0,
      buildFail: false,
      beforeRename: undefined,
    },
  });
  const realRename = fsSync.promises.rename;
  vi.spyOn(fsSync.promises, "rename").mockImplementation(async (from, to) => {
    await hooks.beforeRename?.(String(from), String(to));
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

describe.skipIf(!getNativeBinding())("resolveVanillaPackIndex", { timeout: 30_000 }, () => {
  it("waits for a slow write when the file is missing, also for a caller that already has the index in memory", async () => {
    const { store, file } = await load();
    const release = open();
    const first = fileOf(store);
    await vi.waitFor(() => expect(hooks.compressCalls).toBe(1), { timeout: 20_000 });
    const second = fileOf(store); // the index is cached by now, the file is not there
    expect(await settled(first)).toBe(false);
    expect(await settled(second)).toBe(false);
    release();
    expect(await first).toBe(file);
    expect(await second).toBe(file);
    expect(hooks.compressCalls).toBe(1); // one write for both
    await fs.access(file);
  });

  it("builds one TS index from real synthetic packs with load order, UTF-16 sort, skipped and missing packs", async () => {
    verifyFixtureManifest(path.join(process.cwd(), "test/fixtures/cacheParity/manifest.json"));
    const { store, file } = await load();
    const packNames = storeBuildInput.manifestOrder;
    for (const pack of storeBuildInput.packs) {
      const packPath = path.join(dir, pack.packName);
      if ("malformed" in pack && pack.malformed) {
        await fs.writeFile(packPath, Buffer.from("not a pack"));
      } else {
        await writeRawPack(
          packPath,
          (pack.fileNames ?? []).map((name, index) => ({ name, buffer: Buffer.from([index + 1]) })),
          metadata,
        );
      }
    }
    const manifestText = `${packNames.join("\n")}\n`;
    await fs.writeFile(path.join(dir, "manifest.txt"), manifestText);
    await fs.utimes(
      path.join(dir, "manifest.txt"),
      storeBuildInput.manifestMtimeSeconds,
      storeBuildInput.manifestMtimeSeconds,
    );

    const { default: appData } = await import("../../src/appData");
    asWritable(appData).allVanillaPackNames = new Set(packNames);
    const resolved = await store.resolveVanillaPackIndex(store.captureVanillaPackIndexRequest());
    expect(resolved.arg?.path).toBe(file);

    const { decompress } = await import("../../src/native/zstd");
    const { collectVanillaFilesUnderPrefix, decodeVanillaPackIndex, encodeVanillaPackIndex } =
      await import("../../src/vanillaPackIndex/format");
    const raw = Buffer.from(await decompress(await fs.readFile(file)));
    const index = decodeVanillaPackIndex(raw)!;
    const entries = [...collectVanillaFilesUnderPrefix(index, "")];
    const entriesWithIds = entries.map(([filePath, packName], rank) => ({
      filePath,
      packId: index.packIdByRank[rank],
      packName,
    }));
    const normalizedRaw = encodeVanillaPackIndex({
      ...index,
      identity: { ...index.identity, dataFolder: "<TMP>" },
    });
    assertOrRegenerateGolden(path.join(process.cwd(), "test/fixtures/cacheParity/wvpi/store-build/golden.json"), {
      identity: { ...index.identity, dataFolder: "<TMP>" },
      packNames: index.packNames,
      entries: entriesWithIds,
      checkpoints: Array.from(index.block.checkpoints),
      normalizedRawSha256: createHash("sha256").update(normalizedRaw).digest("hex"),
    });
  });

  it("never returns an old file of another identity before its replacement is written", async () => {
    const { store, file, manifestSizeOnDisk } = await load();
    expect(await fileOf(store)).toBe(file);
    const oldSize = await manifestSizeOnDisk();
    await setManifest("db.pack\n# a game update\n");
    const release = open();
    const pending = fileOf(store);
    expect(await settled(pending)).toBe(false);
    expect(await manifestSizeOnDisk()).toBe(oldSize);
    release();
    expect(await pending).toBe(file);
    expect(await manifestSizeOnDisk()).toBe((await fs.stat(path.join(dir, "manifest.txt"))).size);
  });

  it("answers undefined after a failed write, with or without an old file, and retries on the next call", async () => {
    const { store, file, manifestSizeOnDisk } = await load();
    hooks.fail = true;
    expect(await fileOf(store)).toBeUndefined();
    await expect(fs.access(file)).rejects.toThrow();
    hooks.fail = false;
    expect(await fileOf(store)).toBe(file);
    const oldSize = await manifestSizeOnDisk();

    await setManifest("db.pack\n# another update\n");
    hooks.fail = true;
    expect(await fileOf(store)).toBeUndefined();
    expect(await manifestSizeOnDisk()).toBe(oldSize); // the old file is still there, and was not handed out
    hooks.fail = false;
    expect(await fileOf(store)).toBe(file);
    expect(await manifestSizeOnDisk()).toBe((await fs.stat(path.join(dir, "manifest.txt"))).size);
  });

  it("writes once for concurrent callers", async () => {
    const { store, file } = await load();
    const release = open();
    const calls = [fileOf(store), fileOf(store), fileOf(store)];
    await new Promise((resolve) => setTimeout(resolve, 30));
    release();
    expect(await Promise.all(calls)).toEqual([file, file, file]);
    expect(hooks.compressCalls).toBe(1);
  });

  it("serializes the writes of two identities of one game and ends with the newer file", async () => {
    const { store, file, manifestSizeOnDisk } = await load();
    const release = open();
    const a = fileOf(store);
    await vi.waitFor(() => expect(hooks.compressCalls).toBe(1), { timeout: 20_000 });
    await setManifest("db.pack\n# the second identity\n");
    const b = fileOf(store);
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
    expect(await fileOf(first.store)).toBe(first.file); // identity A is on disk
    const { store, file, manifestSizeOnDisk } = await load(); // a new session: nothing in memory

    const decompressBefore = hooks.decompressCalls;
    let release!: () => void;
    hooks.decompressHold = new Promise<void>((resolve) => (release = resolve));
    const a = fileOf(store); // reads A's file, held before it is decoded
    try {
      await vi.waitFor(() => expect(hooks.decompressCalls).toBe(decompressBefore + 1), { timeout: 20_000 });
      await setIdentity("B");
      expect(await fileOf(store)).toBe(file); // B is written over A's file meanwhile
      release();
      expect(await a).toBe(file);
      expect(await manifestSizeOnDisk()).toBe(sizeOf("A")); // what A was handed is A's index, not B's
    } finally {
      hooks.decompressHold = undefined;
      release();
      await a;
    }
  });

  it("does not hand out the old identity while a write of another one has replaced the file but not reported", async () => {
    await setIdentity("A");
    const { store, file, manifestSizeOnDisk } = await load();
    expect(await fileOf(store)).toBe(file); // A confirmed on disk
    await setIdentity("B");
    const renamedBefore = hooks.renamed;
    let release!: () => void;
    hooks.afterRename = new Promise<void>((resolve) => (release = resolve));
    const b = fileOf(store);
    await vi.waitFor(() => expect(hooks.renamed).toBeGreaterThan(renamedBefore), { timeout: 20_000 }); // the file holds B now
    await setIdentity("A"); // asking for A again
    const c = fileOf(store);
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
    expect(await fileOf(first.store)).toBe(first.file); // identity A is on disk
    const { store, file, manifestSizeOnDisk } = await load(); // a new session: nothing in memory
    const started: Array<Promise<unknown>> = [];
    let releaseWrite: () => void = () => undefined;
    let releaseDecompress: () => void = () => undefined;
    let releaseRename: () => void = () => undefined;
    try {
      await setIdentity("B");
      const compressBefore = hooks.compressCalls;
      releaseWrite = open(); // B's write waits before the rename
      const b = fileOf(store); // B's own load finds A's file, so B is built and written
      started.push(b);
      await vi.waitFor(() => expect(hooks.compressCalls).toBe(compressBefore + 1), { timeout: 20_000 }); // B's write has started
      await setIdentity("A");
      const decompressBefore = hooks.decompressCalls;
      hooks.decompressHold = new Promise<void>((resolve) => (releaseDecompress = resolve)); // taken by A's load only: B's load has already decompressed
      const a = fileOf(store); // reads A's file, held before it is decoded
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
    expect(await fileOf(store)).toBe(file);
    await setIdentity("B");
    hooks.fail = true;
    expect(await fileOf(store)).toBeUndefined();
    hooks.fail = false;
    await setIdentity("A");
    const writes = hooks.compressCalls;
    expect(await fileOf(store)).toBe(file);
    expect(hooks.compressCalls).toBe(writes); // A's file was untouched, so no rewrite
    expect(await manifestSizeOnDisk()).toBe(sizeOf("A"));
  });

  it("does not write when the index loads from disk", async () => {
    const first = await load();
    expect(await fileOf(first.store)).toBe(first.file);
    hooks.compressCalls = 0;
    const second = await load(); // a new session: nothing in memory
    expect(await fileOf(second.store)).toBe(second.file);
    expect(hooks.compressCalls).toBe(0);
  });

  it("rewrites a file that was deleted after it was confirmed, and answers undefined if that fails", async () => {
    const { store, file } = await load();
    expect(await fileOf(store)).toBe(file);
    await fs.rm(file);
    expect(await fileOf(store)).toBe(file);
    expect(hooks.compressCalls).toBe(2);
    await fs.rm(file);
    hooks.fail = true;
    expect(await fileOf(store)).toBeUndefined();
  });

  it("answers undefined without a data folder, and never rejects", async () => {
    const { store } = await load();
    const { default: appData } = await import("../../src/appData");
    appData.gamesToGameFolderPaths.wh3 = undefined as never;
    expect(await fileOf(store)).toBeUndefined();
  });

  it("gives the identity and the confirmed path of ONE request, with a confirmation number", async () => {
    const { store, file } = await load();
    const manifestStat = await fs.stat(path.join(dir, "manifest.txt"));
    const resolved = await store.resolveVanillaPackIndex(store.captureVanillaPackIndexRequest());
    expect(resolved.arg).toEqual({
      identity: {
        game: "wh3",
        dataFolder: dir,
        manifestSize: manifestStat.size,
        manifestMtimeMs: manifestStat.mtimeMs,
        packCount: 1,
      },
      path: file,
    });
    expect(resolved.index).toBeDefined();
    expect(resolved.confirmation).toBeGreaterThan(0);
    // asked again with nothing changed: the same file keeps its number
    expect((await store.resolveVanillaPackIndex(store.captureVanillaPackIndexRequest())).confirmation).toBe(
      resolved.confirmation,
    );
  });

  it("gives null only when no index can exist", async () => {
    const { store } = await load();
    await fs.rm(path.join(dir, "manifest.txt"));
    expect((await store.resolveVanillaPackIndex(store.captureVanillaPackIndexRequest())).arg).toBeNull();
    await setManifest("db.pack\n");
    const { default: appData } = await import("../../src/appData");
    asWritable(appData).allVanillaPackNames = new Set();
    expect((await store.resolveVanillaPackIndex(store.captureVanillaPackIndexRequest())).arg).toBeNull();
    asWritable(appData).allVanillaPackNames = new Set(["db.pack"]);
    appData.gamesToGameFolderPaths.wh3 = undefined as never;
    expect((await store.resolveVanillaPackIndex(store.captureVanillaPackIndexRequest())).arg).toBeNull();
  });

  it("gives the identity with a null path after a failed build and after a blocked one", async () => {
    const { store } = await load();
    hooks.buildFail = true;
    const failed = await store.resolveVanillaPackIndex(store.captureVanillaPackIndexRequest());
    expect(failed.index).toBeUndefined();
    expect(failed.arg).toMatchObject({ identity: { game: "wh3", dataFolder: dir }, path: null });
    expect(failed.confirmation).toBeUndefined();
    // the policy stops the builds after its limit: the attempts do not grow any more, and the answer stays the same
    const attempts = () => hooks.buildAttempts;
    let last = -1;
    for (let round = 0; round < 8 && attempts() !== last; round++) {
      last = attempts();
      await store.resolveVanillaPackIndex(store.captureVanillaPackIndexRequest());
    }
    expect(attempts()).toBe(last);
    expect(attempts()).toBeGreaterThan(0);
    for (let round = 0; round < 3; round++) {
      const blocked = await store.resolveVanillaPackIndex(store.captureVanillaPackIndexRequest());
      expect(blocked.index).toBeUndefined();
      expect(blocked.arg).toMatchObject({ identity: { game: "wh3", dataFolder: dir }, path: null });
    }
    expect(attempts()).toBe(last); // blocked: no build was tried for them
  });

  it("keeps the game of the capture when the game is switched after it was captured, before resolving starts", async () => {
    const { store, file } = await load();
    const { default: appData } = await import("../../src/appData");
    const other = path.join(dir, "other-game");
    await fs.mkdir(other);
    await writeRawPack(path.join(other, "db.pack"), [{ name: "db\\other_tables\\data__", buffer: Buffer.from([1]) }], {
      ...metadata,
      game: "wh3",
    });
    await fs.writeFile(path.join(other, "manifest.txt"), "db.pack\n# other\n");
    const switchToOther = () => {
      asWritable(appData).currentGame = "attila";
      appData.gamesToGameFolderPaths.attila = {
        gamePath: other,
        dataFolder: other,
        contentFolder: undefined,
        customModFolders: [],
        modSourceOrder: ["data", "workshop"],
      };
      asWritable(appData).allVanillaPackNames = new Set(["db.pack"]);
    };
    // before resolving starts: captured, then switched
    const request = store.captureVanillaPackIndexRequest();
    switchToOther();
    const resolved = await store.resolveVanillaPackIndex(request);
    expect(resolved.arg).toMatchObject({ identity: { game: "wh3", dataFolder: dir }, path: file });
    expect(request.packPaths()).toEqual([path.join(dir, "db.pack")]);
  });

  it("keeps the game of the capture when the game is switched while the request waits for the file", async () => {
    const first = await load();
    expect(await fileOf(first.store)).toBe(first.file); // the file holds the current identity
    await setManifest("db.pack\n# a game update\n"); // the game update: the file now holds an OLD identity
    const { store, file } = await load();
    const { default: appData } = await import("../../src/appData");
    let release!: () => void;
    hooks.decompressHold = new Promise<void>((resolve) => (release = resolve));
    const pending = store.resolveVanillaPackIndex(store.captureVanillaPackIndexRequest());
    await vi.waitFor(() => expect(hooks.decompressCalls).toBeGreaterThan(0), { timeout: 20_000 });
    asWritable(appData).currentGame = "attila";
    appData.gamesToGameFolderPaths.attila = {
      gamePath: "x",
      dataFolder: path.join(dir, "elsewhere"),
      contentFolder: undefined,
      customModFolders: [],
      modSourceOrder: ["data", "workshop"],
    };
    asWritable(appData).allVanillaPackNames = new Set(["zzz.pack"]);
    release();
    const resolved = await pending;
    expect(resolved.arg).toMatchObject({ identity: { game: "wh3", dataFolder: dir }, path: file });
    expect(await manifestSizeOnFile(first.file)).toBe((await fs.stat(path.join(dir, "manifest.txt"))).size);
  });

  it("uses the identity fixed by the request even if the manifest changes after it", async () => {
    const { store, file } = await load();
    const request = store.captureVanillaPackIndexRequest();
    const fixed = request.identity();
    await setIdentity("B");
    const resolved = await store.resolveVanillaPackIndex(request);
    expect(resolved.arg).toEqual({ identity: fixed, path: file });
    expect(await manifestSizeOnFile(file)).toBe(fixed!.manifestSize);
  });

  it("does not confirm a file another process replaced (a new stamp), writes it again, and numbers it anew", async () => {
    const { store, file } = await load();
    const first = await store.resolveVanillaPackIndex(store.captureVanillaPackIndexRequest());
    expect(store.getConfirmedVanillaPackIndexNumber()).toBe(first.confirmation);
    const bytes = await fs.readFile(file);
    await fs.writeFile(file, bytes);
    await fs.utimes(file, 1_800_000_000, 1_800_000_000);
    expect(store.getConfirmedVanillaPackIndexNumber()).toBeUndefined();
    hooks.compressCalls = 0;
    const second = await store.resolveVanillaPackIndex(store.captureVanillaPackIndexRequest());
    expect(hooks.compressCalls).toBe(1);
    expect(second.arg?.path).toBe(file);
    expect(second.confirmation).toBeGreaterThan(first.confirmation!);
    expect(store.getConfirmedVanillaPackIndexNumber()).toBe(second.confirmation);
  });

  it("does not confirm a file that was replaced during its load (the two stats differ)", async () => {
    const first = await load();
    expect(await fileOf(first.store)).toBe(first.file);
    const { store, file } = await load(); // a new session: nothing in memory, the file holds identity A
    let release!: () => void;
    hooks.decompressHold = new Promise<void>((resolve) => (release = resolve));
    hooks.compressCalls = 0;
    const pending = store.resolveVanillaPackIndex(store.captureVanillaPackIndexRequest());
    await vi.waitFor(() => expect(hooks.decompressCalls).toBeGreaterThan(0), { timeout: 20_000 });
    await fs.utimes(file, 1_800_000_000, 1_800_000_000); // replaced (same bytes, new stamp) while it is being read
    release();
    const resolved = await pending;
    expect(resolved.arg?.path).toBe(file);
    expect(hooks.compressCalls).toBe(1); // not recorded by the load, so it was written again to be confirmed
  });

  it("takes the stamp of the written file before the rename, and the renamed file has it", async () => {
    const { store, file } = await load();
    const seen: { size: number; mtimeMs: number }[] = [];
    hooks.beforeRename = async (from, to) => {
      if (!/vanilla-pack-index/.test(to)) return;
      const stat = await fs.stat(from);
      seen.push({ size: stat.size, mtimeMs: stat.mtimeMs });
    };
    const resolved = await store.resolveVanillaPackIndex(store.captureVanillaPackIndexRequest());
    const after = await fs.stat(file);
    expect(seen).toHaveLength(1);
    expect(seen[0]).toEqual({ size: after.size, mtimeMs: after.mtimeMs });
    expect(store.getConfirmedVanillaPackIndexNumber()).toBe(resolved.confirmation);
  });

  it("does not confirm a file replaced after the rename, before the write reports (the stamp is taken before the rename)", async () => {
    const { store, file } = await load();
    let releaseRename!: () => void;
    hooks.afterRename = new Promise<void>((resolve) => (releaseRename = resolve));
    // (no retry: the normal call would write the replaced file again and confirm that one)
    const pending = store.resolveVanillaPackIndex(store.captureVanillaPackIndexRequest(), { retryFailedSave: false });
    await vi.waitFor(() => expect(hooks.renamed).toBe(1), { timeout: 20_000 });
    await fs.utimes(file, 1_800_000_000, 1_800_000_000); // another process replaced the renamed file
    releaseRename();
    const resolved = await pending;
    expect(resolved.arg?.path).toBeNull();
    expect(resolved.confirmation).toBeUndefined();
    expect(store.getConfirmedVanillaPackIndexNumber()).toBeUndefined();
  });

  it("numbers only go up, and a record restored after a failed write keeps its old number", async () => {
    const { store, file } = await load();
    await setIdentity("A");
    const a = await store.resolveVanillaPackIndex(store.captureVanillaPackIndexRequest());
    await setIdentity("B");
    hooks.fail = true;
    const failed = await store.resolveVanillaPackIndex(store.captureVanillaPackIndexRequest());
    expect(failed.arg?.path).toBeNull();
    expect(failed.confirmation).toBeUndefined();
    // the file still holds A: back to A, nothing is written, the old number is still its number
    await setIdentity("A");
    hooks.fail = false;
    hooks.compressCalls = 0;
    const again = await store.resolveVanillaPackIndex(store.captureVanillaPackIndexRequest());
    expect(again.arg?.path).toBe(file);
    expect(again.confirmation).toBe(a.confirmation);
    expect(hooks.compressCalls).toBe(0);
    await setIdentity("B");
    const b = await store.resolveVanillaPackIndex(store.captureVanillaPackIndexRequest());
    expect(b.confirmation).toBeGreaterThan(a.confirmation!);
  });

  it("does not retry a failed write when asked not to (the viewer), but still waits for one in progress", async () => {
    const { store } = await load();
    hooks.fail = true;
    const once = await store.resolveVanillaPackIndex(store.captureVanillaPackIndexRequest());
    expect(once.arg?.path).toBeNull();
    const writes = hooks.compressCalls;
    for (let click = 0; click < 3; click++) {
      const viewer = await store.resolveVanillaPackIndex(store.captureVanillaPackIndexRequest(), {
        retryFailedSave: false,
      });
      expect(viewer.arg?.path).toBeNull();
    }
    expect(hooks.compressCalls).toBe(writes);
    hooks.fail = false;
    const release = open();
    const building = store.resolveVanillaPackIndex(store.captureVanillaPackIndexRequest(), { retryFailedSave: false });
    expect(await settled(building)).toBe(true); // nothing in progress: no write is started by this call
    release();
    expect((await building).arg?.path).toBeNull();
    // a write in progress is waited for
    const slow = open();
    const writing = store.resolveVanillaPackIndex(store.captureVanillaPackIndexRequest());
    await vi.waitFor(() => expect(hooks.compressCalls).toBe(writes + 1), { timeout: 20_000 });
    const viewer = store.resolveVanillaPackIndex(store.captureVanillaPackIndexRequest(), { retryFailedSave: false });
    expect(await settled(viewer)).toBe(false);
    slow();
    expect((await viewer).arg?.path).toBeTruthy();
    await writing;
  });

  it("answers the synchronous check with stats only: no load, build or save, and it never throws", async () => {
    const { store, file } = await load();
    expect(store.getConfirmedVanillaPackIndexNumber()).toBeUndefined();
    expect([hooks.decompressCalls, hooks.compressCalls]).toEqual([0, 0]);
    const resolved = await store.resolveVanillaPackIndex(store.captureVanillaPackIndexRequest());
    const calls = [hooks.decompressCalls, hooks.compressCalls];
    expect(store.getConfirmedVanillaPackIndexNumber()).toBe(resolved.confirmation);
    await fs.rm(file);
    expect(store.getConfirmedVanillaPackIndexNumber()).toBeUndefined();
    await fs.rm(path.join(dir, "manifest.txt"));
    expect(store.getConfirmedVanillaPackIndexNumber()).toBeUndefined();
    const { default: appData } = await import("../../src/appData");
    appData.gamesToGameFolderPaths.wh3 = undefined as never;
    expect(store.getConfirmedVanillaPackIndexNumber()).toBeUndefined();
    expect([hooks.decompressCalls, hooks.compressCalls]).toEqual(calls);
  });
});
