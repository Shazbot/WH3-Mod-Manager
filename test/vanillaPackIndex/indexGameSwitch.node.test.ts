// A game switch while `getVanillaPackIndex` runs must not change what the index is built from: the identity and the
// pack paths are fixed together, and the packs are read for the game the build started with.
import * as fs from "node:fs/promises";
import * as os from "node:os";
import * as path from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { getNativeBinding } from "../../src/native/loader";
import { writeRawPack } from "../../src/packCore/packFile";
import { asWritable } from "../helpers/writableAppData";

const hooks = vi.hoisted(() => ({
  userData: "",
  /** Held by the next decompress of the index store only (the load from disk). */
  decompressHold: undefined as Promise<void> | undefined,
  decompressCalls: 0,
  compressCalls: 0,
  /** Called before the n-th pack read of the build (1 based), once. */
  beforePackRead: undefined as { n: number; run: () => void } | undefined,
  packReads: 0,
}));

vi.mock("electron", () => ({ app: { getPath: () => hooks.userData } }));
vi.mock("../../src/native/zstd", async (importOriginal) => {
  const original = await importOriginal<typeof import("../../src/native/zstd")>();
  const fromStore = () => /vanillaPackIndex[\\/]store/.test(new Error().stack ?? "");
  return {
    ...original,
    decompress: async (...args: Parameters<typeof original.decompress>) => {
      if (!fromStore()) return original.decompress(...args);
      hooks.decompressCalls++;
      const hold = hooks.decompressHold;
      hooks.decompressHold = undefined;
      await hold;
      return original.decompress(...args);
    },
    compress: async (...args: Parameters<typeof original.compress>) => {
      if (fromStore()) hooks.compressCalls++;
      return original.compress(...args);
    },
  };
});
vi.mock("../../src/vanillaPackFilesCache", async (importOriginal) => {
  const original = await importOriginal<typeof import("../../src/vanillaPackFilesCache")>();
  return {
    ...original,
    getCurrentVanillaPackIndex: async (...args: Parameters<typeof original.getCurrentVanillaPackIndex>) => {
      hooks.packReads++;
      const hook = hooks.beforePackRead;
      if (hook && hook.n === hooks.packReads) {
        hooks.beforePackRead = undefined;
        hook.run();
      }
      return original.getCurrentVanillaPackIndex(...args);
    },
  };
});

const metadata = (game: "wh3" | "attila") => ({
  game,
  byteMask: 3,
  refFileCount: 0,
  headerBuffer: Buffer.from([255, 255, 255, 127]),
  dependencies: [],
});

let dir = "";
const folderOf = { wh3: "", attila: "" };
const packNamesOf = { wh3: ["db.pack"], attila: ["db.pack"] };

const writeGame = async (game: "wh3" | "attila", manifest: string, packs: Record<string, string>) => {
  await fs.mkdir(folderOf[game], { recursive: true });
  for (const [packName, fileName] of Object.entries(packs)) {
    await writeRawPack(
      path.join(folderOf[game], packName),
      [{ name: fileName, buffer: Buffer.from([1]) }],
      metadata(game),
    );
  }
  await fs.writeFile(path.join(folderOf[game], "manifest.txt"), manifest);
};

const load = async () => {
  vi.resetModules();
  const { default: appData } = await import("../../src/appData");
  const store = await import("../../src/vanillaPackIndex/store");
  const format = await import("../../src/vanillaPackIndex/format");
  const { decompress } = await import("../../src/native/zstd");
  const switchTo = (game: "wh3" | "attila") => {
    asWritable(appData).currentGame = game;
    appData.gamesToGameFolderPaths[game] = {
      gamePath: folderOf[game],
      dataFolder: folderOf[game],
      contentFolder: undefined,
      customModFolders: [],
      modSourceOrder: ["data", "workshop"],
    };
    asWritable(appData).allVanillaPackNames = new Set(packNamesOf[game]);
  };
  const onDisk = async (game: "wh3" | "attila") =>
    format.decodeVanillaPackIndex(
      Buffer.from(await decompress(await fs.readFile(store.getVanillaPackIndexFilePath(game)))),
    )!;
  const holds = (index: import("../../src/vanillaPackIndex/format").VanillaPackIndex, file: string) =>
    format.findVanillaPackContaining(index, file);
  return { store, switchTo, onDisk, holds };
};

beforeEach(async () => {
  dir = await fs.mkdtemp(path.join(os.tmpdir(), "whmm-index-switch-"));
  hooks.userData = path.join(dir, "userdata");
  await fs.mkdir(hooks.userData);
  folderOf.wh3 = path.join(dir, "a-wh3");
  folderOf.attila = path.join(dir, "b-attila");
  Object.assign(hooks, {
    decompressHold: undefined,
    decompressCalls: 0,
    compressCalls: 0,
    beforePackRead: undefined,
    packReads: 0,
  });
});
afterEach(async () => {
  await fs.rm(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
});

describe.skipIf(!getNativeBinding())("getVanillaPackIndex across a game switch", { timeout: 30_000 }, () => {
  it("indexes the packs of the game the call started with, in memory and in its file", async () => {
    packNamesOf.wh3 = ["db.pack"];
    packNamesOf.attila = ["db.pack"];
    await writeGame("wh3", "db.pack\n", { "db.pack": "db\\a_tables\\data__" });
    await writeGame("attila", "db.pack\n# attila\n", { "db.pack": "db\\b_tables\\data__" });
    const first = await load();
    first.switchTo("wh3");
    await first.store.getVanillaPackIndex(); // an older identity of wh3 is on disk now
    await fs.writeFile(path.join(folderOf.wh3, "manifest.txt"), "db.pack\n# a game update\n");

    const second = await load();
    second.switchTo("wh3");
    hooks.decompressCalls = 0;
    let release!: () => void;
    hooks.decompressHold = new Promise<void>((resolve) => (release = resolve));
    const building = second.store.getVanillaPackIndex();
    await vi.waitFor(() => expect(hooks.decompressCalls).toBe(1), { timeout: 20_000 });
    second.switchTo("attila"); // while the load of wh3's file is held
    release();
    const index = await building;

    expect(index).toBeDefined();
    expect(index!.identity.game).toBe("wh3");
    expect(index!.identity.dataFolder).toBe(folderOf.wh3);
    expect(second.holds(index!, "db\\a_tables\\data__")).toBe("db.pack");
    expect(second.holds(index!, "db\\b_tables\\data__")).toBeUndefined();
    const saved = await second.onDisk("wh3");
    expect(saved.identity).toEqual(index!.identity);
    expect(second.holds(saved, "db\\a_tables\\data__")).toBe("db.pack");
    expect(second.holds(saved, "db\\b_tables\\data__")).toBeUndefined();

    // The other game builds only its own packs, under its own identity and file.
    const other = await second.store.getVanillaPackIndex();
    expect(other!.identity.game).toBe("attila");
    expect(second.holds(other!, "db\\b_tables\\data__")).toBe("db.pack");
    expect(second.holds(other!, "db\\a_tables\\data__")).toBeUndefined();
    expect(second.holds(await second.onDisk("attila"), "db\\a_tables\\data__")).toBeUndefined();

    // The next session loads wh3's right index from disk: no build.
    const compressed = hooks.compressCalls;
    const next = await load();
    next.switchTo("wh3");
    const reloaded = await next.store.getVanillaPackIndex();
    expect(hooks.compressCalls).toBe(compressed);
    expect(next.holds(reloaded!, "db\\a_tables\\data__")).toBe("db.pack");
    expect(next.holds(reloaded!, "db\\b_tables\\data__")).toBeUndefined();
  });

  it("reads every pack of the build for the game it started with, also after a switch in the middle", async () => {
    packNamesOf.wh3 = ["db.pack", "extra.pack"];
    packNamesOf.attila = ["db.pack"];
    await writeGame("wh3", "db.pack\nextra.pack\n", {
      "db.pack": "db\\a_tables\\data__",
      "extra.pack": "ui\\a_only.png",
    });
    await writeGame("attila", "db.pack\n", { "db.pack": "db\\b_tables\\data__" });
    const t = await load();
    t.switchTo("wh3");
    // Before the second pack is read, the current game becomes attila (a different pack header).
    hooks.beforePackRead = { n: 2, run: () => t.switchTo("attila") };
    const index = await t.store.getVanillaPackIndex();

    expect(hooks.beforePackRead).toBeUndefined(); // the switch happened inside the build
    expect(index).toBeDefined();
    expect(t.holds(index!, "db\\a_tables\\data__")).toBe("db.pack");
    expect(t.holds(index!, "ui\\a_only.png")).toBe("extra.pack");
    const saved = await t.onDisk("wh3");
    expect(t.holds(saved, "ui\\a_only.png")).toBe("extra.pack");
  });
});
