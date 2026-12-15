import { mkdtemp, readFile, rm, truncate, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";

import appData from "../src/appData";
import { writeRawPack } from "../src/packCore";
import { readPackIndexNative } from "../src/packCore/nativePackReader";
import { readPack } from "../src/packFileSerializer";
import { writableAppData } from "./helpers/writableAppData";

vi.mock("electron-is-dev", () => ({ default: false }));
vi.mock("electron", () => {
  const stub = (): unknown =>
    new Proxy(function () {}, {
      get: (_target, property) => (property === "then" ? undefined : stub()),
      apply: () => undefined,
      construct: () => ({}),
    });
  return {
    app: {
      getPath: () => tmpdir(),
      getVersion: () => "0.0.0",
      getName: () => "wh3mm",
      getAppPath: () => process.cwd(),
      getLocale: () => "en-US",
      isPackaged: false,
      on: () => undefined,
      once: () => undefined,
      whenReady: () => Promise.resolve(),
      setAppUserModelId: () => undefined,
    },
    ipcMain: stub(),
    BrowserWindow: stub(),
    dialog: stub(),
    shell: stub(),
    default: stub(),
  };
});

const originalGame = appData.currentGame;
let dir: string | undefined;
afterEach(async () => {
  writableAppData().currentGame = originalGame;
  appData.packsData = [];
  if (dir) await rm(dir, { recursive: true, force: true });
  dir = undefined;
});

const ENTRIES = [
  { name: "a\\one.txt", buffer: Buffer.from("first entry"), is_compressed: false },
  { name: "b\\two.bin", buffer: Buffer.from([1, 2, 3, 4, 5, 6, 7]), is_compressed: false },
];
const makePack = async (name: string) => {
  dir ??= await mkdtemp(path.join(tmpdir(), "whmm-bad-index-"));
  const packPath = path.join(dir, name);
  await writeRawPack(packPath, ENTRIES, {
    game: "wh3",
    byteMask: 3,
    refFileCount: 0,
    headerBuffer: Buffer.from([255, 255, 255, 127]),
    dependencies: [],
  });
  return packPath;
};
/** Header field offsets: 20 is the file index size. */
const patchIndexSize = async (packPath: string, delta: number) => {
  const bytes = await readFile(packPath);
  bytes.writeInt32LE(bytes.readInt32LE(20) + delta, 20);
  await writeFile(packPath, bytes);
};

const BAD = {
  "index size too large": async (packPath: string) => patchIndexSize(packPath, 3),
  "index size too small": async (packPath: string) => patchIndexSize(packPath, -3),
  "payload beyond the file size": async (packPath: string) => truncate(packPath, (await readFile(packPath)).length - 2),
};

describe("readPack on a pack whose index does not fit", () => {
  it.each(Object.keys(BAD) as (keyof typeof BAD)[])("rejects with the pack name: %s", async (kind) => {
    writableAppData().currentGame = "wh3";
    const packPath = await makePack("bad.pack");
    await BAD[kind](packPath);
    await expect(readPack(packPath, { skipParsingTables: true, skipVanillaIndexCache: true })).rejects.toThrow(
      /Invalid pack .*bad\.pack: /,
    );
    // Same meaning in the Rust index reader (only when the addon is loaded).
    let native: unknown;
    let nativeMessage = "";
    try {
      native = readPackIndexNative(packPath, { game: "wh3" });
    } catch (error) {
      nativeMessage = (error as Error).message;
    }
    if (native !== undefined || nativeMessage) expect(nativeMessage).toMatch(/Invalid pack .*bad\.pack: /);
  });

  it("still reads a missing file as an empty pack and a good pack in full", async () => {
    writableAppData().currentGame = "wh3";
    const good = await makePack("good.pack");
    const read = await readPack(good, { skipParsingTables: true, skipVanillaIndexCache: true });
    expect(read.packedFiles.map((file) => file.name)).toEqual(["a\\one.txt", "b\\two.bin"]);
    const missing = await readPack(path.join(dir!, "missing.pack"), { skipParsingTables: true });
    expect(missing.packedFiles).toEqual([]);
  });

  it("the mod load skips the bad pack and still reads the others", async () => {
    writableAppData().currentGame = "wh3";
    const first = await makePack("first.pack");
    const bad = await makePack("bad.pack");
    const last = await makePack("last.pack");
    await patchIndexSize(bad, 3);
    // The test setup mocks packsDataLoader; this test needs the real loader.
    const { readModsByPath } = await vi.importActual<typeof import("../src/packsDataLoader")>("../src/packsDataLoader");
    const packs = await readModsByPath(
      [first, bad, last],
      { skipParsingTables: true, skipVanillaIndexCache: true },
      true,
      false,
    );
    expect(packs.map((pack) => pack.name)).toEqual(["first.pack", "last.pack"]);
    expect(packs.every((pack) => pack.packedFiles.length === 2)).toBe(true);
  });
});
