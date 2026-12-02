import { existsSync, readFileSync } from "node:fs";
import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";

import { createOverwritePack, prepareLaunchOverwritePacks, readPack } from "../src/packFileSerializer";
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
  await environment?.cleanup();
  environment = undefined;
  restoreEnvironment();
});

const KEPT = "db\\other_tables\\complete";
const GONE = "db\\other_tables\\renamed_away";
const GONE_TOO = "db\\other_tables\\removed";
const versioned = (rows: Array<[string, string]>) =>
  Buffer.concat([Buffer.from([0xfc, 0xfd, 0xfe, 0xff, 1, 0, 0, 0, 1]), dbBytes(rows).subarray(1)]);
const overwrite = (packFilePath: string): PackDataOverwrite => ({
  packFilePath,
  columnsId: "key",
  columnIndices: [0],
  columnValues: ["o1"],
  operation: "REMOVE",
});
const setup = async (targets: string[]) => {
  registerSchema("other_tables", { ...twoColumnSchema(), version: 1 });
  const tables = [
    {
      name: KEPT,
      buffer: versioned([
        ["o1", "30"],
        ["o2", "40"],
      ]),
    },
  ];
  environment = await createEnvironment(tables, {});
  const modPath = path.join(path.dirname(environment.packPath), "mod.pack");
  await writeTestPack(modPath, tables);
  return {
    modPath,
    mods: [{ name: "mod.pack", path: modPath }],
    overwritesByPath: { [modPath]: targets.map(overwrite) },
    overwritesDirPath: path.join(environment.directory, "whmm_overwrites"),
  };
};
const rowsOf = async (packPath: string) => {
  const pack = await readPack(packPath, { tablesToRead: [KEPT] });
  return pack.packedFiles.find((file) => file.name == KEPT)?.schemaFields?.length;
};

describe("createOverwritePack with missing target tables", () => {
  it("writes nothing and reports every table when all are gone, without a TypeError", async () => {
    const { modPath, overwritesByPath, overwritesDirPath } = await setup([GONE, GONE_TOO]);
    await mkdir(overwritesDirPath, { recursive: true });
    const target = path.join(overwritesDirPath, "mod.pack");
    const result = await createOverwritePack(modPath, target, overwritesByPath[modPath]);
    expect(result.written).toBe(false);
    expect(result.skipped.map((entry) => entry.table)).toEqual([GONE, GONE_TOO]);
    expect(existsSync(target)).toBe(false);
  });
});

describe("prepareLaunchOverwritePacks with missing target tables", () => {
  it("skips the mod with a warning when all its targets are gone, and removes a stale pack", async () => {
    const { mods, overwritesByPath, overwritesDirPath } = await setup([GONE, GONE_TOO]);
    await mkdir(overwritesDirPath, { recursive: true });
    await writeFile(path.join(overwritesDirPath, "mod.pack"), "stale overwrite from an earlier launch");
    const result = await prepareLaunchOverwritePacks(mods, overwritesByPath, overwritesDirPath);
    expect(result).toHaveProperty("packs", []);
    const { warnings } = result as { warnings: string[] };
    expect(warnings).toHaveLength(1);
    expect(warnings[0]).toContain("mod.pack");
    expect(warnings[0]).toContain(GONE);
    expect(warnings[0]).toContain(GONE_TOO);
    expect(warnings[0]).toContain("original mod is loaded");
    expect(existsSync(path.join(overwritesDirPath, "mod.pack"))).toBe(false);
  });

  it("applies the tables that remain and warns about the missing one", async () => {
    const { mods, overwritesByPath, overwritesDirPath } = await setup([KEPT, GONE]);
    const result = await prepareLaunchOverwritePacks(mods, overwritesByPath, overwritesDirPath);
    const { packs, warnings } = result as { packs: Array<{ name: string }>; warnings: string[] };
    expect(packs.map((pack) => pack.name)).toEqual(["mod.pack"]);
    expect(warnings).toHaveLength(1);
    expect(warnings[0]).toContain(GONE);
    expect(warnings[0]).not.toContain(KEPT);
    expect(warnings[0]).not.toContain("original mod is loaded");
    // The REMOVE of "o1" was applied: one row (two fields) is left, of two rows.
    expect(await rowsOf(path.join(overwritesDirPath, "mod.pack"))).toBe(2);
    expect(await rowsOf(mods[0].path)).toBe(4);
  });

  it("has no warnings when every target exists", async () => {
    const { mods, overwritesByPath, overwritesDirPath } = await setup([KEPT]);
    const result = await prepareLaunchOverwritePacks(mods, overwritesByPath, overwritesDirPath);
    expect(result).toMatchObject({ warnings: [] });
    expect((result as { packs: unknown[] }).packs).toHaveLength(1);
  });
});

describe("the startGame handler", () => {
  const handler = readFileSync(path.join(process.cwd(), "src", "ipcMainListeners.ts"), "utf8");
  const start = handler.indexOf("await prepareLaunchOverwritePacks(");
  const block = handler.slice(start, start + 2200);

  it("shows the overwrite warnings as toasts", () => {
    expect(block).toContain("for (const warning of overwriteResult.warnings)");
    expect(block).toMatch(/addToast[\s\S]*type: "warning"[\s\S]*messages: \[warning\]/);
  });

  it("loads the original of a mod that got no overwrite pack", () => {
    expect(block).toContain("overwrittenPaths");
    expect(block).toMatch(/enabledModsToLoad = sortedMods\.filter\(/);
    expect(block.indexOf("enabledModsToLoad =")).toBeLessThan(block.indexOf("buildExtraWorkingDirectoryLine("));
  });
});
