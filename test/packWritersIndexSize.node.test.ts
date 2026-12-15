import { createHash } from "node:crypto";
import { mkdtemp, readdir, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";

import appData from "../src/appData";
import type { PackGame } from "../src/packCore";
import { writeRawPack } from "../src/packCore";
import { readPack, renamePackedFilesWithOptions, writePackLegacy, writePackStream } from "../src/packFileSerializer";
import { writableAppData } from "./helpers/writableAppData";

vi.mock("electron-is-dev", () => ({ default: false }));

const originalGame = appData.currentGame;
let dir: string | undefined;
afterEach(async () => {
  writableAppData().currentGame = originalGame;
  if (dir) await rm(dir, { recursive: true, force: true });
  dir = undefined;
});

const sha = (bytes: Buffer) => createHash("sha256").update(bytes).digest("hex");
const FILES = [
  { name: "b\\two.bin", bytes: Buffer.from([1, 2, 3, 4, 5, 6, 7]) },
  { name: "a\\one.txt", bytes: Buffer.from("first entry") },
];
// writePackStream hangs in flush() on an empty queue, so every stream write here has a dependency pack to flush.
const DEPENDENCIES = ["dep.pack"];
const newFiles = () => FILES.map((file) => ({ name: file.name, buffer: file.bytes, file_size: file.bytes.length }));
const readBack = async (packPath: string, game: PackGame) => {
  const pack = await readPack(packPath, { skipParsingTables: true, skipVanillaIndexCache: true, game });
  const raw = await readFile(packPath);
  return pack.packedFiles
    .map((file) => ({
      name: file.name,
      size: file.file_size,
      bytes: raw.subarray(file.start_pos, file.start_pos + file.file_size).toString("hex"),
    }))
    .sort((a, b) => a.name.localeCompare(b.name));
};
const expected = FILES.map((file) => ({
  name: file.name,
  size: file.bytes.length,
  bytes: file.bytes.toString("hex"),
})).sort((a, b) => a.name.localeCompare(b.name));

// SHA-256 of the PFH5 (wh3) output recorded on the code before the fix.
const WH3_HASH = {
  stream: "5c9dd0f44d51687aa10f919dbea575ee5a141876c04b88aa1de1925913b2c81d",
  legacy: "5c9dd0f44d51687aa10f919dbea575ee5a141876c04b88aa1de1925913b2c81d",
  streamAppend: "315014f5dbe6ce6096e3cd9ecb2a5312f823e64a78ac7f21e76c78f8512ffa46",
};

const writers = {
  stream: writePackStream,
  legacy: writePackLegacy,
};

for (const [writerName, writer] of Object.entries(writers) as [keyof typeof writers, typeof writePackStream][]) {
  describe(`${writerName} writer index size`, () => {
    it.each<PackGame>(["attila", "shogun2", "wh3"])("writes a %s pack that reads back", async (game) => {
      dir = await mkdtemp(path.join(tmpdir(), "whmm-index-size-"));
      writableAppData().currentGame = game;
      const target = path.join(dir, "out.pack");
      await writer(newFiles() as never, target, undefined, DEPENDENCIES);
      expect(await readBack(target, game)).toEqual(expected);
      if (game === "wh3") expect(sha(await readFile(target))).toBe(WH3_HASH[writerName]);
    });
  });
}

describe("writePackStream appending to an existing pack", () => {
  it.each<PackGame>(["attila", "shogun2", "wh3"])("keeps the old entries in a %s pack", async (game) => {
    dir = await mkdtemp(path.join(tmpdir(), "whmm-index-size-"));
    writableAppData().currentGame = game;
    const source = path.join(dir, "source.pack");
    await writeRawPack(source, [{ name: "c\\old.txt", buffer: Buffer.from("old"), is_compressed: false }], {
      game,
      byteMask: 3,
      refFileCount: 0,
      headerBuffer: Buffer.from([255, 255, 255, 127]),
      dependencies: [],
    });
    const existing = await readPack(source, { skipParsingTables: true, skipVanillaIndexCache: true, game });
    await writePackStream(newFiles() as never, source, existing, DEPENDENCIES);
    const back = await readBack(source, game);
    expect(back.map((file) => file.name)).toEqual(["a\\one.txt", "b\\two.bin", "c\\old.txt"]);
    expect(back.find((file) => file.name === "c\\old.txt")?.bytes).toBe(Buffer.from("old").toString("hex"));
    if (game === "wh3") expect(sha(await readFile(source))).toBe(WH3_HASH.streamAppend);
  });
});

describe("renamePackedFilesWithOptions", () => {
  it.each<PackGame>(["attila", "shogun2", "wh3"])("keeps a %s pack readable", async (game) => {
    dir = await mkdtemp(path.join(tmpdir(), "whmm-index-size-"));
    writableAppData().currentGame = game;
    const target = path.join(dir, "rename.pack");
    await writeRawPack(
      target,
      [...FILES]
        .sort((a, b) => a.name.localeCompare(b.name))
        .map((file) => ({ name: file.name, buffer: file.bytes, is_compressed: false })),
      { game, byteMask: 3, refFileCount: 0, headerBuffer: Buffer.from([255, 255, 255, 127]), dependencies: [] },
    );
    await renamePackedFilesWithOptions(target, "one", "uno", false);
    const back = await readBack(target, game);
    expect(back.map((file) => [file.name, file.size])).toEqual([
      ["a\\uno.txt", 11],
      ["b\\two.bin", 7],
    ]);
    expect(back.find((file) => file.name === "a\\uno.txt")?.bytes).toBe(FILES[1].bytes.toString("hex"));
    if (game === "wh3")
      expect(sha(await readFile(target))).toBe("786431bcb40f921ee865b2221e6fbbd8ea8f170343f652e0d39594a8060e24b5");
  });
});

describe("renamePackedFilesWithOptions with the 0x40 filename hash bit", () => {
  const HASHES = [0xa0b0c0d0, 0xa0b0c0d1];
  const hashedPack = async (game: PackGame) => {
    dir = await mkdtemp(path.join(tmpdir(), "whmm-rename-hash-"));
    writableAppData().currentGame = game;
    const target = path.join(dir, "rename.pack");
    await writeRawPack(
      target,
      [...FILES]
        .sort((a, b) => a.name.localeCompare(b.name))
        .map((file, index) => ({
          name: file.name,
          buffer: file.bytes,
          is_compressed: false,
          file_name_hash: HASHES[index],
        })),
      { game, byteMask: 0x43, refFileCount: 0, headerBuffer: Buffer.from([255, 255, 255, 127]), dependencies: [] },
    );
    return target;
  };
  const hashesOf = async (packPath: string, game: PackGame) => {
    const pack = await readPack(packPath, { skipParsingTables: true, skipVanillaIndexCache: true, game });
    return pack.packedFiles.map((file) => [file.name, file.file_name_hash]).sort();
  };

  it.each<PackGame>(["wh3", "attila"])("keeps every hash when no entry is renamed (%s)", async (game) => {
    const target = await hashedPack(game);
    const before = await readFile(target);
    await renamePackedFilesWithOptions(target, "nomatch", "x", false, true);
    expect(await hashesOf(target, game)).toEqual([
      ["a\\one.txt", HASHES[0]],
      ["b\\two.bin", HASHES[1]],
    ]);
    expect(await readFile(target)).toEqual(before);
  });

  it.each<PackGame>(["wh3", "attila"])("refuses a rename that would need a new hash (%s)", async (game) => {
    const target = await hashedPack(game);
    const before = await readFile(target);
    await expect(renamePackedFilesWithOptions(target, "one", "uno", false)).rejects.toThrow(/filename hash/);
    expect(await readFile(target)).toEqual(before);
    expect(await readdir(dir!)).toEqual(["rename.pack"]);
  });
});
