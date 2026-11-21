import fs from "fs";
import os from "os";
import path from "path";
import { afterAll, describe, expect, it } from "vitest";
import { comparePackedFileNames } from "../src/utility/packFileSorting";
import { readFromExistingPack, readPack, writePack } from "../src/packFileSerializer";

const names = [
  "animation\\x.anim",
  "animation\\x.{669y9r}.snd.meta",
  "ui\\def_dark-steed",
  "ui\\def_dark_steed",
  "text\\wh_dlc07.loc",
  "text\\wh2_main.loc",
  "db\\a_tables\\a.xml",
  "db\\a_tables_foo.xml",
];

describe("comparePackedFileNames", () => {
  it("returns exactly -1, 0 or 1", () => {
    expect(comparePackedFileNames("a", "b")).toBe(-1);
    expect(comparePackedFileNames("b", "a")).toBe(1);
    expect(comparePackedFileNames("a", "a")).toBe(0);
  });

  it("uses byte order on punctuation the locale collator disagrees on", () => {
    expect(comparePackedFileNames("x.anim", "x.{669y9r}.snd.meta")).toBe(-1);
    expect(comparePackedFileNames("def_dark-steed", "def_dark_steed")).toBe(-1);
    expect(comparePackedFileNames("wh2_main", "wh_dlc07")).toBe(-1);
  });
});

describe("pack round trip", () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "whmm-sort-"));
  afterAll(() => fs.rmSync(dir, { recursive: true, force: true }));

  it("writes, reads and looks up files in byte order", async () => {
    const file = path.join(dir, "sorted.pack");
    await writePack(
      names.map((name) => ({ name, buffer: Buffer.from(name) })),
      file,
    );
    const expected = [...names].sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));

    const pack = await readPack(file, { skipParsingTables: true });
    expect(pack.packedFiles.map((pf) => pf.name)).toEqual(expected);

    const filtered = await readPack(file, { skipParsingTables: true, filesToRead: names });
    for (const name of names) {
      expect(filtered.packedFiles.find((pf) => pf.name === name)?.buffer?.toString()).toBe(name);
    }

    const existing = await readPack(file, { skipParsingTables: true });
    const reread = await readFromExistingPack(existing, { skipParsingTables: true, filesToRead: names });
    for (const name of names) {
      expect(reread.packedFiles.find((pf) => pf.name === name)?.buffer?.toString()).toBe(name);
    }
  });
});
