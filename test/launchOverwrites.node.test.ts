import { createHash } from "node:crypto";
import { existsSync } from "node:fs";
import { mkdir, readFile, readdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";

import {
  createOverwritePack,
  prepareLaunchOverwritePacks,
  readPackedFileBuffersFromIndex,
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
/** The same layout declaring another file version. */
const versionedAs = (version: number, rows: Array<[string, string]>) => {
  const bytes = versioned(rows);
  bytes.writeInt32LE(version, 4);
  return bytes;
};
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

/** Tables the app cannot read, one per reason; each schema is registered by `registerUnreadable`. */
const UNREADABLE = {
  unsupported: {
    name: "db\\weird_tables\\data",
    table: () =>
      versioned([
        ["w1", "1"],
        ["w2", "2"],
        ["w3", "3"],
      ]),
    reason: /could not be read \(its schema version 1 has the unsupported field type NoSuchCodecType\)/,
  },
  older: {
    // Schema version 3 is the only one, so file version 1 is lower than the newest but unlisted.
    name: "db\\old_tables\\data",
    table: () =>
      versionedAs(1, [
        ["w1", "1"],
        ["w2", "2"],
      ]),
    reason: /could not be read \(no schema version matches its file version 1\)/,
  },
  newer: {
    name: "db\\new_tables\\data",
    table: () =>
      versionedAs(5, [
        ["w1", "1"],
        ["w2", "2"],
      ]),
    reason: /could not be read \(no schema version matches its file version 5\)/,
  },
  unmarked: {
    // A legacy-layout file has no version marker and the schema has no version 0.
    name: "db\\bare_tables\\data",
    table: () =>
      dbBytes([
        ["w1", "1"],
        ["w2", "2"],
      ]),
    reason: /could not be read \(it has no version marker and no schema version 0 exists\)/,
  },
} as const;
const registerUnreadable = () => {
  const [key, val] = twoColumnSchema().fields;
  registerSchema("weird_tables", { version: 1, fields: [{ ...key, field_type: "NoSuchCodecType" as any }, val] });
  registerSchema("old_tables", { ...twoColumnSchema(), version: 3 });
  registerSchema("new_tables", { ...twoColumnSchema(), version: 1 });
  registerSchema("bare_tables", { ...twoColumnSchema(), version: 1 });
};
const unreadableSpec = (kind: keyof typeof UNREADABLE): ModSpec => ({
  tables: [
    { name: UNREADABLE[kind].name, buffer: UNREADABLE[kind].table() },
    { name: COMPLETE, buffer: completeTable() },
  ],
  overwriteOn: [UNREADABLE[kind].name],
});

describe("overwrites of tables the app could not read", () => {
  const cases = (["unsupported", "older", "newer", "unmarked"] as const).flatMap((kind) =>
    (["first", "middle", "last"] as const).map((position) => [kind, position] as const),
  );
  it.each(cases)("%s: writes nothing when the %s mod's target cannot be read", async (kind, position) => {
    registerUnreadable();
    const order = {
      first: ["bad.pack", "ok1.pack", "ok2.pack"],
      middle: ["ok1.pack", "bad.pack", "ok2.pack"],
      last: ["ok1.pack", "ok2.pack", "bad.pack"],
    }[position];
    const specs: Record<string, ModSpec> = {};
    for (const name of order) specs[name] = name === "bad.pack" ? unreadableSpec(kind) : clean();
    const { mods, overwritesByPath, overwritesDirPath, packPaths } = await setup(specs);
    const before = await snapshotDirectory(environment!.directory);
    const result = await prepareLaunchOverwritePacks(mods, overwritesByPath, overwritesDirPath);
    expect(result).toHaveProperty("message");
    const message = (result as { message: string }).message;
    expect(message).toContain(`'${UNREADABLE[kind].name}'`);
    expect(message).toContain("bad.pack");
    expect(message).toContain(packPaths["bad.pack"]);
    expect(message).toMatch(UNREADABLE[kind].reason);
    // A table that was never read is not "partly read".
    expect(message).not.toContain("partly read");
    expect(existsSync(overwritesDirPath)).toBe(false);
    expect(await snapshotDirectory(environment!.directory)).toEqual(before);
  });

  it("leaves existing overwrite files byte for byte", async () => {
    registerUnreadable();
    const { mods, overwritesByPath, overwritesDirPath } = await setup({
      "ok.pack": clean(),
      "bad.pack": unreadableSpec("older"),
    });
    await mkdir(overwritesDirPath, { recursive: true });
    await writeFile(path.join(overwritesDirPath, "ok.pack"), "old overwrite bytes");
    await writeFile(path.join(overwritesDirPath, "bad.pack"), "old bad bytes");
    const before = await snapshotDirectory(overwritesDirPath);
    expect(await prepareLaunchOverwritePacks(mods, overwritesByPath, overwritesDirPath)).toHaveProperty("message");
    expect(await snapshotDirectory(overwritesDirPath)).toEqual(before);
  });

  it("does not block on an unreadable table that no overwrite targets, and keeps its bytes", async () => {
    registerUnreadable();
    const kinds = ["unsupported", "older", "newer", "unmarked"] as const;
    const { mods, overwritesByPath, overwritesDirPath } = await setup({
      "ok.pack": {
        tables: [
          ...kinds.map((kind) => ({ name: UNREADABLE[kind].name, buffer: UNREADABLE[kind].table() })),
          { name: COMPLETE, buffer: completeTable() },
        ],
        overwriteOn: [COMPLETE],
      },
    });
    const result = await prepareLaunchOverwritePacks(mods, overwritesByPath, overwritesDirPath);
    expect(result).toHaveProperty("packs");
    const output = await readPack(path.join(overwritesDirPath, "ok.pack"), { skipParsingTables: true });
    const raw = await readPackedFileBuffersFromIndex(
      output,
      output.packedFiles.map((file) => file.name),
    );
    for (const kind of kinds) expect(raw.get(UNREADABLE[kind].name)?.equals(UNREADABLE[kind].table()), kind).toBe(true);
  });

  it("ignores an unreadable table in a mod with an empty overwrite list", async () => {
    registerUnreadable();
    const { mods, overwritesByPath, overwritesDirPath } = await setup({
      "bad.pack": { ...unreadableSpec("unsupported"), overwriteOn: [] },
    });
    expect(await prepareLaunchOverwritePacks(mods, overwritesByPath, overwritesDirPath)).toHaveProperty("packs");
  });

  it("still rebuilds a genuinely empty table", async () => {
    const { mods, overwritesByPath, overwritesDirPath } = await setup({
      "ok.pack": { tables: [{ name: COMPLETE, buffer: versioned([]) }], overwriteOn: [COMPLETE] },
    });
    const result = await prepareLaunchOverwritePacks(mods, overwritesByPath, overwritesDirPath);
    expect(result).toHaveProperty("packs");
    const bytes = await readFile(path.join(overwritesDirPath, "ok.pack"));
    // Captured from createOverwritePack at the commit before this change.
    expect(sha(bytes)).toBe("11bf2566cae85d08d3a4adb2a486bb3cfc66a988887b8e3cafbaebefeee084a6");
  });
});

describe("createOverwritePack's own check", () => {
  const ok = async () => {
    const env = await setup({ "ok.pack": clean() });
    const packPath = env.packPaths["ok.pack"];
    await mkdir(env.overwritesDirPath, { recursive: true });
    // The launch preflight sees a readable table.
    expect(
      await createOverwritePack(
        packPath,
        path.join(env.overwritesDirPath, "probe.pack"),
        env.overwritesByPath[packPath],
      ).then(
        () => "ok",
        () => "refused",
      ),
    ).toBe("ok");
    const target = path.join(env.overwritesDirPath, "ok.pack");
    await writeFile(target, "existing target");
    return { ...env, packPath, target };
  };
  const refuses = async (env: Awaited<ReturnType<typeof ok>>, message: RegExp) => {
    const before = await snapshotDirectory(env.overwritesDirPath);
    await expect(createOverwritePack(env.packPath, env.target, env.overwritesByPath[env.packPath])).rejects.toThrow(
      message,
    );
    expect(await snapshotDirectory(env.overwritesDirPath)).toEqual(before);
    expect(await readdir(env.overwritesDirPath)).toEqual(["ok.pack", "probe.pack"]);
  };

  it("refuses a pack that became partly read after the preflight, before touching its target", async () => {
    const env = await ok();
    await writeTestPack(env.packPath, [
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
    await refuses(env, /partly read/);
  });
  it("refuses a table whose file version no schema lists, before touching its target", async () => {
    const env = await ok();
    await writeTestPack(env.packPath, [{ name: COMPLETE, buffer: versionedAs(7, [["o1", "30"]]) }]);
    await refuses(env, /no schema version matches its file version 7/);
  });
  it("refuses a table whose schema gained an unsupported field type, before touching its target", async () => {
    const env = await ok();
    const [key, val] = twoColumnSchema().fields;
    registerSchema("other_tables", { version: 1, fields: [{ ...key, field_type: "NoSuchCodecType" as any }, val] });
    await refuses(env, /unsupported field type NoSuchCodecType/);
  });
});

describe("overwrites of tables with no schema", () => {
  it("leaves a table of an unknown DB name as it was, and does not refuse it", async () => {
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
    const raw = await readPackedFileBuffersFromIndex(output, [unknown]);
    expect(raw.get(unknown)?.equals(unknownBytes)).toBe(true);
  });
});
