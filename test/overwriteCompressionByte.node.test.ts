import { mkdir, mkdtemp, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";

import { writeRawPack } from "../src/packCore";
import type { PackGame } from "../src/packCore";
import { readPack, writeCopyPack } from "../src/packFileSerializer";

vi.mock("electron-is-dev", () => ({ default: false }));

let dir: string | undefined;
afterEach(async () => {
  if (dir) await rm(dir, { recursive: true, force: true });
  dir = undefined;
});

type RawEntry = { name: string; buffer: Buffer; is_compressed: boolean; file_name_hash?: number };
const ENTRIES: RawEntry[] = [
  { name: "a\\one.txt", buffer: Buffer.from("first entry"), is_compressed: false },
  { name: "b\\two.bin", buffer: Buffer.from([1, 2, 3, 4, 5, 6, 7]), is_compressed: false },
];
const sourceFor = async (game: PackGame, entries: RawEntry[] = ENTRIES, byteMask = 3) => {
  dir = await mkdtemp(path.join(tmpdir(), "whmm-copy-byte-"));
  await mkdir(dir, { recursive: true });
  const source = path.join(dir, "source.pack");
  await writeRawPack(source, entries, {
    game,
    byteMask,
    refFileCount: 0,
    headerBuffer: Buffer.from([255, 255, 255, 127]),
    dependencies: [],
  });
  return source;
};
const bytesOf = async (packPath: string, game: PackGame) => {
  const pack = await readPack(packPath, { skipParsingTables: true, skipVanillaIndexCache: true, game });
  const raw = await readFile(packPath);
  return pack.packedFiles
    .map((file) => ({
      name: file.name,
      size: file.file_size,
      compressed: file.is_compressed,
      bytes: raw.subarray(file.start_pos, file.start_pos + file.file_size).toString("hex"),
    }))
    .sort((a, b) => a.name.localeCompare(b.name));
};

describe("writeCopyPack follows the source pack's own format", () => {
  it.each<PackGame>(["attila", "rome2", "shogun2", "thrones"])("copies a %s pack and reads it back", async (game) => {
    const source = await sourceFor(game);
    const target = path.join(dir!, "copy.pack");
    const sourceMod = await readPack(source, { skipParsingTables: true, skipVanillaIndexCache: true, game });
    await writeCopyPack(source, target, [], sourceMod);
    expect(await bytesOf(target, game)).toEqual(await bytesOf(source, game));
    expect(await readFile(target)).toEqual(await readFile(source));
  });

  it("reads back an older-format copy with an added entry", async () => {
    const source = await sourceFor("attila");
    const target = path.join(dir!, "copy.pack");
    const sourceMod = await readPack(source, { skipParsingTables: true, skipVanillaIndexCache: true, game: "attila" });
    const added = {
      name: "c\\added.txt",
      file_size: 5,
      start_pos: 0,
      schemaFields: [{ type: "Buffer", fields: [{ type: "Buffer", val: Buffer.from("added") }] }],
    };
    await writeCopyPack(source, target, [added as never], sourceMod);
    const copied = await bytesOf(target, "attila");
    expect(copied.map((file) => [file.name, file.size])).toEqual([
      ["a\\one.txt", 11],
      ["b\\two.bin", 7],
      ["c\\added.txt", 5],
    ]);
    expect(copied.find((file) => file.name === "c\\added.txt")?.bytes).toBe(Buffer.from("added").toString("hex"));
    expect(copied.slice(0, 2)).toEqual(await bytesOf(source, "attila"));
  });

  it("keeps the PFH5 copy byte for byte, compressed entries included", async () => {
    const source = await sourceFor("wh3", [
      { ...ENTRIES[0], is_compressed: true },
      { ...ENTRIES[1], is_compressed: false },
    ]);
    const target = path.join(dir!, "copy.pack");
    const sourceMod = await readPack(source, { skipParsingTables: true, skipVanillaIndexCache: true, game: "wh3" });
    await writeCopyPack(source, target, [], sourceMod);
    expect(await readFile(target)).toEqual(await readFile(source));
    expect((await bytesOf(target, "wh3")).map((file) => file.compressed)).toEqual([true, false]);
  });
});

describe("writeCopyPack with the 0x40 filename hash bit", () => {
  const HASHED = ENTRIES.map((entry, index) => ({ ...entry, file_name_hash: 0xa0b0c0d0 + index }));
  const withHashes = async (packPath: string, game: PackGame) => {
    const pack = await readPack(packPath, { skipParsingTables: true, skipVanillaIndexCache: true, game });
    const raw = await readFile(packPath);
    return pack.packedFiles
      .map((file) => ({
        name: file.name,
        hash: file.file_name_hash,
        bytes: raw.subarray(file.start_pos, file.start_pos + file.file_size).toString("hex"),
      }))
      .sort((a, b) => a.name.localeCompare(b.name));
  };
  const textFile = (name: string, text: string, file_name_hash?: number) => ({
    name,
    file_size: text.length,
    start_pos: 0,
    ...(file_name_hash === undefined ? {} : { file_name_hash }),
    schemaFields: [{ type: "Buffer", fields: [{ type: "Buffer", val: Buffer.from(text) }] }],
  });

  it.each<PackGame>(["wh3", "attila"])("copies a hashed %s pack and reads it back with its hashes", async (game) => {
    const source = await sourceFor(game, HASHED, 0x43);
    const target = path.join(dir!, "copy.pack");
    const sourceMod = await readPack(source, { skipParsingTables: true, skipVanillaIndexCache: true, game });
    await writeCopyPack(source, target, [], sourceMod);
    expect(await withHashes(target, game)).toEqual(await withHashes(source, game));
    expect((await withHashes(target, game)).map((file) => file.hash)).toEqual([0xa0b0c0d0, 0xa0b0c0d1]);
    expect(await readFile(target)).toEqual(await readFile(source));
  });

  it.each<PackGame>(["wh3", "attila"])(
    "keeps a replaced entry's hash and writes an added entry's own hash (%s)",
    async (game) => {
      const source = await sourceFor(game, HASHED, 0x43);
      const target = path.join(dir!, "copy.pack");
      const sourceMod = await readPack(source, { skipParsingTables: true, skipVanillaIndexCache: true, game });
      const replaced = textFile("a\\one.txt", "replaced!");
      const added = textFile("c\\added.txt", "added", 0x11223344);
      await writeCopyPack(source, target, [replaced as never, added as never], sourceMod);
      const copied = await withHashes(target, game);
      expect(copied.map((file) => [file.name, file.hash])).toEqual([
        ["a\\one.txt", 0xa0b0c0d0],
        ["b\\two.bin", 0xa0b0c0d1],
        ["c\\added.txt", 0x11223344],
      ]);
      expect(copied[0].bytes).toBe(Buffer.from("replaced!").toString("hex"));
      expect(copied[2].bytes).toBe(Buffer.from("added").toString("hex"));
    },
  );

  it("refuses an added entry without a hash and leaves no file", async () => {
    const source = await sourceFor("wh3", HASHED, 0x43);
    const target = path.join(dir!, "copy.pack");
    const sourceMod = await readPack(source, { skipParsingTables: true, skipVanillaIndexCache: true, game: "wh3" });
    await expect(
      writeCopyPack(source, target, [textFile("c\\added.txt", "added") as never], sourceMod),
    ).rejects.toThrow(/no filename hash/);
    await expect(readFile(target)).rejects.toThrow();
  });
});
