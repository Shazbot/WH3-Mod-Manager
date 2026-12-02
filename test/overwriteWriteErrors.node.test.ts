import { existsSync, readFileSync } from "node:fs";
import { mkdir, readdir, stat, writeFile } from "node:fs/promises";
import path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";

import { addFakeUpdate, prepareLaunchOverwritePacks, readPack, writeCopyPack } from "../src/packFileSerializer";
import {
  createEnvironment,
  dbBytes,
  registerSchema,
  restoreEnvironment,
  twoColumnSchema,
  writeTestPack,
  type TestEnvironment,
} from "./helpers/partialFlowFixtures";

vi.mock("../src/native/zstd", () => ({
  decompress: vi.fn(async (input: Uint8Array) => input),
}));
vi.mock("electron-is-dev", () => ({
  default: false,
}));

let environment: TestEnvironment | undefined;
afterEach(async () => {
  vi.restoreAllMocks();
  await environment?.cleanup();
  environment = undefined;
  restoreEnvironment();
});

const TABLE = "db\\other_tables\\complete";
const versioned = (rows: Array<[string, string]>) =>
  Buffer.concat([Buffer.from([0xfc, 0xfd, 0xfe, 0xff, 1, 0, 0, 0, 1]), dbBytes(rows).subarray(1)]);
const overwrite = (): PackDataOverwrite => ({
  packFilePath: TABLE,
  columnsId: "key",
  columnIndices: [0],
  columnValues: ["o1"],
  operation: "REMOVE",
});
const setup = async () => {
  registerSchema("other_tables", { ...twoColumnSchema(), version: 1 });
  const tables = [
    {
      name: TABLE,
      buffer: versioned([
        ["o1", "30"],
        ["o2", "40"],
      ]),
    },
  ];
  environment = await createEnvironment(tables, {});
  const dir = path.dirname(environment.packPath);
  const mods = [
    { name: "a.pack", path: path.join(dir, "a.pack") },
    { name: "b.pack", path: path.join(dir, "b.pack") },
  ];
  for (const mod of mods) await writeTestPack(mod.path, tables);
  return {
    mods,
    overwritesByPath: Object.fromEntries(mods.map((mod) => [mod.path, [overwrite()]])),
    overwritesDirPath: path.join(environment.directory, "whmm_overwrites"),
  };
};

describe("writeCopyPack failures", () => {
  it("rejects and removes the partial target when the write fails midway", async () => {
    const { mods } = await setup();
    const source = await readPack(mods[0].path, { skipParsingTables: true });
    const target = path.join(environment!.directory, "partial.pack");
    // An added file without a buffer fails after the header and index are already on disk.
    const broken = {
      name: "x.txt",
      file_size: 1,
      start_pos: 0,
      schemaFields: [{ type: "Buffer", fields: [] }],
    };
    await expect(
      writeCopyPack(mods[0].path, target, [broken as unknown as Parameters<typeof writeCopyPack>[2][number]], source),
    ).rejects.toThrow();
    expect(existsSync(target)).toBe(false);
  });

  it("rejects when the target can't be opened and leaves what is at that path alone", async () => {
    const { mods } = await setup();
    const target = path.join(environment!.directory, "folder.pack");
    await mkdir(target);
    await writeFile(path.join(target, "keep.txt"), "kept");
    await expect(writeCopyPack(mods[0].path, target, [])).rejects.toThrow();
    expect(await readdir(target)).toEqual(["keep.txt"]);
    await expect(writeCopyPack(mods[0].path, path.join(target, "no", "out.pack"), [])).rejects.toThrow();
  });

  it("makes addFakeUpdate reject without leaving a file", async () => {
    const { mods } = await setup();
    const target = path.join(environment!.directory, "missing-dir", "fake.pack");
    await expect(addFakeUpdate(mods[0].path, target)).rejects.toThrow();
    expect(existsSync(target)).toBe(false);
  });
});

describe("prepareLaunchOverwritePacks write failures", () => {
  it("stops with a message, removes the packs it wrote and never returns a partial pack", async () => {
    const { mods, overwritesByPath, overwritesDirPath } = await setup();
    await mkdir(path.join(overwritesDirPath, "b.pack"), { recursive: true });
    const result = await prepareLaunchOverwritePacks(mods, overwritesByPath, overwritesDirPath);
    expect(result).not.toHaveProperty("packs");
    expect((result as { message: string }).message).toMatch(/Could not write the data overwrite pack for b\.pack/);
    expect(existsSync(path.join(overwritesDirPath, "a.pack"))).toBe(false);
    expect((await stat(path.join(overwritesDirPath, "b.pack"))).isDirectory()).toBe(true);
  });

  it("reports an overwrite write failure through the launch error path", () => {
    const handler = readFileSync(path.join(process.cwd(), "src", "ipcMainListeners.ts"), "utf8");
    const start = handler.indexOf("await prepareLaunchOverwritePacks(");
    const block = handler.slice(start, start + 800);
    expect(block).toContain('"message" in overwriteResult');
    expect(block).toContain("reportGameLaunchError(overwriteResult.message)");
  });
});
