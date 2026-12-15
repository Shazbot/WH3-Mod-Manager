import * as fs from "node:fs/promises";
import * as os from "node:os";
import * as path from "node:path";
import { expect, it, vi } from "vitest";
import appData from "../../src/appData";
import { writeGeneratedPack } from "../../src/backend/generatedPack";
import { getNativeBinding } from "../../src/native/loader";
import golden from "../fixtures/packWriteGeneratedGolden.json";
import { writePack } from "../../src/packFileSerializer";
import { LocVersion } from "../../src/packFileTypes";
import { writableAppData } from "../helpers/writableAppData";

vi.mock("electron", () => ({
  app: { getPath: () => os.tmpdir(), getVersion: () => "0.0.0", getAppPath: () => process.cwd() },
}));

const files = [
  { name: "script\\z.lua", buffer: Buffer.from([1, 2, 255]) },
  { name: "script\\é.lua", buffer: Buffer.alloc(0) },
  { name: "script\\z.lua", buffer: Buffer.from("second") },
  { name: "script\\\ue000.lua", buffer: Buffer.from("private") },
  { name: "script\\\ud800.lua", buffer: Buffer.from("surrogate") },
  { name: "script\\😀.lua", buffer: Buffer.from("astral") },
];
const cases = [
  { key: "new", game: "wh3", entries: files },
  { key: "replacement", game: "rome2", entries: files },
  { key: "empty", game: "wh3", entries: [] },
] as const;

it.skipIf(!getNativeBinding())("matches the complete packs captured from the TypeScript writer", async () => {
  const dir = await fs.mkdtemp(path.join(os.tmpdir(), "whmm-b2-parity-"));
  const oldGame = appData.currentGame;
  try {
    for (const { key, game, entries } of cases) {
      writableAppData().currentGame = game;
      const target = path.join(dir, key + ".pack");
      if (key === "replacement") await writePack([{ name: "old.txt", buffer: Buffer.from("old") }], target);
      await expect(writeGeneratedPack([...entries], target)).resolves.toEqual({ savedPath: target });
      expect(await fs.readFile(target), key).toEqual(Buffer.from(golden[key], "base64"));
    }

    const target = path.join(dir, "replacement.pack");
    const before = await fs.readFile(target);
    await expect(writeGeneratedPack([...files, { name: "bad.txt" }], target)).rejects.toThrow("bad.txt");
    expect(await fs.readFile(target)).toEqual(before);

    const loc = { name: "text\\db\\generated.loc", schemaFields: [], tableSchema: LocVersion };
    const tsPath = path.join(dir, "schema-ts.pack");
    const rustPath = path.join(dir, "schema-rust.pack");
    await writePack([{ ...loc }], tsPath);
    await writeGeneratedPack([loc], rustPath);
    expect(await fs.readFile(rustPath)).toEqual(await fs.readFile(tsPath));
  } finally {
    writableAppData().currentGame = oldGame;
    await fs.rm(dir, { recursive: true, force: true });
  }
});

it.runIf(process.env.WHMM_NATIVE === "off")("reports that generated writes require the addon", async () => {
  const dir = await fs.mkdtemp(path.join(os.tmpdir(), "whmm-b2-disabled-"));
  try {
    await expect(writeGeneratedPack([], path.join(dir, "disabled.pack"))).rejects.toThrow(/WHMM_NATIVE=off/);
    expect(await fs.readdir(dir)).toEqual([]);
  } finally {
    await fs.rm(dir, { recursive: true, force: true });
  }
});
