import { createHash } from "node:crypto";
import { existsSync } from "node:fs";
import { mkdir, readFile, readdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";

import {
  PartialOverwriteTargetError,
  createOverwritePack,
  findPartialOverwriteTarget,
  prepareLaunchOverwritePacks,
  readPack,
} from "../src/packFileSerializer";
import {
  createEnvironment,
  dbBytes,
  registerSchema,
  restoreEnvironment,
  snapshotDirectory,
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
  await environment?.cleanup();
  environment = undefined;
  restoreEnvironment();
});

const PARTIAL = "db\\main_units_tables\\b_partial";
const COMPLETE = "db\\other_tables\\complete";
const sha = (bytes: Buffer) => createHash("sha256").update(bytes).digest("hex");
/** A DB file with a version marker, the layout real tables use (a rewritten legacy-layout table is one byte too long). */
const versioned = (rows: Array<[string, string]>, declaredRows = rows.length) =>
  Buffer.concat([Buffer.from([0xfc, 0xfd, 0xfe, 0xff, 1, 0, 0, 0, 1]), dbBytes(rows, declaredRows).subarray(1)]);
const partialTable = () =>
  versioned(
    [
      ["p1", "10"],
      ["p2", "20"],
    ],
    3,
  );
const completeTable = () =>
  versioned([
    ["o1", "30"],
    ["o2", "40"],
  ]);

const overwrite = (packFilePath: string, key: string): PackDataOverwrite => ({
  packFilePath,
  columnsId: "key",
  columnIndices: [0],
  columnValues: [key],
  operation: "REMOVE",
});

type ModSpec = { tables: Array<{ name: string; buffer: Buffer }>; overwriteOn: string[] };
/** Packs a.pack..: each with its tables; overwrites target the listed tables of that pack. */
const setup = async (specs: Record<string, ModSpec>) => {
  // Version 1: a version 0 table is written back without its version marker and one byte too long.
  registerSchema("main_units_tables", { ...twoColumnSchema(), version: 1 });
  registerSchema("other_tables", { ...twoColumnSchema(), version: 1 });
  const [first, ...rest] = Object.entries(specs);
  environment = await createEnvironment(
    first[1].tables,
    Object.fromEntries(rest.map(([name, spec]) => [name, spec.tables])),
  );
  // createEnvironment names its first pack source.pack; rebuild it under its own name.
  const packPaths: Record<string, string> = {};
  for (const [name, spec] of Object.entries(specs)) {
    packPaths[name] = path.join(path.dirname(environment.packPath), name);
    await writeTestPack(packPaths[name], spec.tables);
  }
  const overwritesByPath: Record<string, PackDataOverwrite[]> = {};
  for (const [name, spec] of Object.entries(specs)) {
    overwritesByPath[packPaths[name]] = spec.overwriteOn.map((table) => overwrite(table, "o1"));
  }
  const mods = Object.keys(specs).map((name) => ({ name, path: packPaths[name] }));
  const overwritesDirPath = path.join(environment.directory, "whmm_overwrites");
  return { mods, overwritesByPath, overwritesDirPath, packPaths };
};
const clean = (): ModSpec => ({ tables: [{ name: COMPLETE, buffer: completeTable() }], overwriteOn: [COMPLETE] });
const withPartial = (): ModSpec => ({
  tables: [
    { name: PARTIAL, buffer: partialTable() },
    { name: COMPLETE, buffer: completeTable() },
  ],
  overwriteOn: [PARTIAL],
});

describe("overwrite preflight", () => {
  it.each([
    ["first", ["bad.pack", "ok1.pack", "ok2.pack"]],
    ["middle", ["ok1.pack", "bad.pack", "ok2.pack"]],
    ["last", ["ok1.pack", "ok2.pack", "bad.pack"]],
  ])("writes nothing when the %s mod's target is partly read", async (_label, order) => {
    const specs: Record<string, ModSpec> = {};
    for (const name of order) specs[name] = name === "bad.pack" ? withPartial() : clean();
    const { mods, overwritesByPath, overwritesDirPath, packPaths } = await setup(specs);
    const before = await snapshotDirectory(environment!.directory);
    const result = await prepareLaunchOverwritePacks(mods, overwritesByPath, overwritesDirPath);
    expect(result).toHaveProperty("message");
    const message = (result as { message: string }).message;
    expect(message).toContain(PARTIAL);
    expect(message).toContain("bad.pack");
    expect(message).toContain(packPaths["bad.pack"]);
    expect(message).toMatch(/partly read \(.+\)/);
    expect(existsSync(overwritesDirPath)).toBe(false);
    expect(await snapshotDirectory(environment!.directory)).toEqual(before);
  });

  it("leaves existing overwrite files byte for byte", async () => {
    const { mods, overwritesByPath, overwritesDirPath } = await setup({
      "ok.pack": clean(),
      "bad.pack": withPartial(),
    });
    await mkdir(overwritesDirPath, { recursive: true });
    await writeFile(path.join(overwritesDirPath, "ok.pack"), "old overwrite bytes");
    await writeFile(path.join(overwritesDirPath, "bad.pack"), "old bad bytes");
    const before = await snapshotDirectory(overwritesDirPath);
    const result = await prepareLaunchOverwritePacks(mods, overwritesByPath, overwritesDirPath);
    expect(result).toHaveProperty("message");
    expect(await snapshotDirectory(overwritesDirPath)).toEqual(before);
  });

  it("does not block on a partly read table that no overwrite targets", async () => {
    const { mods, overwritesByPath, overwritesDirPath } = await setup({
      "ok.pack": {
        tables: [
          { name: PARTIAL, buffer: partialTable() },
          { name: COMPLETE, buffer: completeTable() },
        ],
        overwriteOn: [COMPLETE],
      },
    });
    const result = await prepareLaunchOverwritePacks(mods, overwritesByPath, overwritesDirPath);
    expect(result).toHaveProperty("packs");
    expect(existsSync(path.join(overwritesDirPath, "ok.pack"))).toBe(true);
  });

  it("ignores mods with an empty overwrite list", async () => {
    const { mods, overwritesByPath, overwritesDirPath } = await setup({
      "bad.pack": { ...withPartial(), overwriteOn: [] },
    });
    const result = await prepareLaunchOverwritePacks(mods, overwritesByPath, overwritesDirPath);
    expect(result).toHaveProperty("packs");
  });

  it("produces the same bytes as before for a complete target", async () => {
    const { mods, overwritesByPath, overwritesDirPath } = await setup({ "ok.pack": clean() });
    const result = await prepareLaunchOverwritePacks(mods, overwritesByPath, overwritesDirPath);
    expect(result).toHaveProperty("packs");
    const bytes = await readFile(path.join(overwritesDirPath, "ok.pack"));
    // Captured from createOverwritePack at the commit before this change, from the same synthetic pack.
    expect(sha(bytes)).toBe("7c85cd7e7161356a87da7ba8887caf74eaac0adf1c393faf571d11395ac4d3e4");
    const reread = await readPack(path.join(overwritesDirPath, "ok.pack"), { tablesToRead: [COMPLETE] });
    expect(reread.packedFiles.find((file) => file.name === COMPLETE)?.schemaFields?.length).toBeGreaterThan(0);
  });
});

describe("createOverwritePack's own check", () => {
  it("refuses a pack that became partly read after the preflight, before touching its target", async () => {
    const { mods, overwritesByPath, packPaths, overwritesDirPath } = await setup({ "ok.pack": clean() });
    const preflight = await readPack(packPaths["ok.pack"], { tablesToRead: [COMPLETE] });
    expect(findPartialOverwriteTarget(preflight, overwritesByPath[packPaths["ok.pack"]])).toBeUndefined();
    // The file changes between the preflight and the write.
    await writeTestPack(packPaths["ok.pack"], [
      {
        name: COMPLETE,
        buffer: versioned(
          [
            ["o1", "30"],
            ["o2", "40"],
          ],
          5,
        ),
      },
    ]);
    await mkdir(overwritesDirPath, { recursive: true });
    const target = path.join(overwritesDirPath, mods[0].name);
    await writeFile(target, "existing target");
    const before = await snapshotDirectory(overwritesDirPath);
    await expect(
      createOverwritePack(packPaths["ok.pack"], target, overwritesByPath[packPaths["ok.pack"]]),
    ).rejects.toBeInstanceOf(PartialOverwriteTargetError);
    expect(await snapshotDirectory(overwritesDirPath)).toEqual(before);
    expect(await readdir(overwritesDirPath)).toEqual(["ok.pack"]);
  });
});

describe("overwrites of tables that were not parsed (out of scope; recorded behaviour)", () => {
  it("leaves a table of an unknown DB name as it was, and does not call it partial", async () => {
    const unknown = "db\\not_a_real_tables\\data";
    const unknownBytes = dbBytes([
      ["u1", "1"],
      ["u2", "2"],
    ]);
    const { mods, overwritesByPath, overwritesDirPath } = await setup({
      "ok.pack": {
        tables: [
          { name: unknown, buffer: unknownBytes },
          { name: COMPLETE, buffer: completeTable() },
        ],
        overwriteOn: [unknown, COMPLETE],
      },
    });
    const result = await prepareLaunchOverwritePacks(mods, overwritesByPath, overwritesDirPath);
    expect(result).toHaveProperty("packs");
    const output = await readPack(path.join(overwritesDirPath, "ok.pack"), { skipParsingTables: true });
    const entry = output.packedFiles.find((file) => file.name === unknown)!;
    expect(entry.file_size).toBe(unknownBytes.length);
  });

  it("rebuilds a table whose field type has no codec as an empty one (data loss, out of scope)", async () => {
    // The reader leaves such a table unparsed (no rows), but the overwrite still finds its schema version and
    // rebuilds it from zero rows. Not partial in the sense of this guard: nothing says rows were lost.
    const weird = "db\\weird_tables\\data";
    registerSchema("weird_tables", {
      version: 1,
      fields: [{ ...twoColumnSchema().fields[0], field_type: "NoSuchCodecType" as any }, twoColumnSchema().fields[1]],
    });
    const weirdBytes = versioned([
      ["w1", "1"],
      ["w2", "2"],
      ["w3", "3"],
    ]);
    const { mods, overwritesByPath, overwritesDirPath } = await setup({
      "ok.pack": {
        tables: [
          { name: weird, buffer: weirdBytes },
          { name: COMPLETE, buffer: completeTable() },
        ],
        overwriteOn: [weird, COMPLETE],
      },
    });
    overwritesByPath[mods[0].path] = [overwrite(weird, "w1"), overwrite(COMPLETE, "o1")];
    const result = await prepareLaunchOverwritePacks(mods, overwritesByPath, overwritesDirPath);
    expect(result).toHaveProperty("packs");
    const output = await readPack(path.join(overwritesDirPath, "ok.pack"), { skipParsingTables: true });
    const entry = output.packedFiles.find((file) => file.name === weird)!;
    console.log("UNSUPPORTED-TYPE TABLE SIZE before/after:", weirdBytes.length, entry.file_size);
    expect(entry.file_size).toBeLessThan(weirdBytes.length);
  });
});
