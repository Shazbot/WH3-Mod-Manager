// The hoisted DB reference loop in findPackTableReferencesOptimized must match the frozen oracle
// (test/helpers/missingRefsReference.ts) exactly: return value (with order), console.log calls, registries.
import * as util from "node:util";
import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";

vi.mock("electron-is-dev", () => ({ default: false }));

import appData from "../../src/appData";
import { emptyAllCompatDataCollections } from "../../src/modCompat/packFileCompatManager";
import { findPackTableReferencesOptimized } from "../../src/modCompat/missingDBTableReferences";
import { packToTablesWithUniqueIds } from "../../src/modCompat/uniqueDBTableIndices";
import { packFileAnalysisErrors } from "../../src/modCompat/fileSyntaxChecks";
import { DBNameToDBVersions, gameToDBFieldsThatReference, gameToReferences } from "../../src/schema";
import type { DBField, DBRefOrigin, DBVersion, Pack, PackedFile, SchemaField } from "../../src/packFileTypes";
import { findPackTableReferencesOptimizedReference } from "../helpers/missingRefsReference";

const field = (name: string, field_type: string): DBField =>
  ({
    name,
    field_type,
    is_key: false,
    default_value: "",
    is_filename: false,
    is_reference: [],
    description: "",
    ca_order: 0,
    is_bitwise: 0,
    enum_values: {},
  }) as DBField;

// column index: 0 id, 1 ref_a, 2 both, 3 ref_nv, 4 num_ref, 5 plain, 6 own_num, 7 ref_b, 8 ref_a2, 9 ref_missing
const COLUMNS: [string, string][] = [
  ["id", "StringU8"],
  ["ref_a", "StringU8"],
  ["both", "StringU8"],
  ["ref_nv", "StringU8"],
  ["num_ref", "I32"],
  ["plain", "StringU8"],
  ["own_num", "I32"],
  ["ref_b", "StringU8"],
  ["ref_a2", "OptionalStringU8"],
  ["ref_missing", "StringU8"],
];
const srcVersion: DBVersion = { version: 0, fields: COLUMNS.map(([n, t]) => field(n, t)) };
const vkVersion: DBVersion = { version: 0, fields: [field("key", "StringU8"), field("key2", "StringU8")] };
const akVersion: DBVersion = { version: 0, fields: [field("key", "StringU8")] };

const POOL = ["a", "b", "c", "dup", "", "a|b", "x:y", "\0", "a\0b", '"q"', '","', "1:a", "a:1", "7", "constructor", "é"];

const rng = (seed: number) => () => {
  seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
  return seed / 2 ** 32;
};

interface Chaos {
  throwOwn?: number; // id-cell with empty `fields` as I32-like crash: own_num cell with fields []
  throwBoth?: number; // `both` cell whose fields[2].val is undefined
  throwRefOnly?: number; // num_ref cell with fields []
  throwRefStr?: number; // ref_a cell whose fields[2].val is undefined
}

const stringCell = (value: string, r: () => number, bad: boolean): SchemaField => {
  if (bad) return { type: "StringU8", fields: [{ type: "String", val: "x" }, { type: "String", val: "y" }, { type: "String", val: undefined as never }] };
  const style = r();
  if (style < 0.15) return { type: "StringU8", fields: [{ type: "String", val: "k" }, { type: "String", val: value }] };
  if (style < 0.3) return { type: "StringU8", fields: [{ type: "String", val: "k" }, { type: "String", val: "" }, { type: "String", val: value }] };
  return { type: "StringU8", fields: [{ type: "String", val: value }] };
};

const pick = (r: () => number) => POOL[Math.floor(r() * POOL.length)];

const srcTable = (name: string, rows: number, r: () => number, chaos: Chaos): PackedFile => {
  const schemaFields: SchemaField[] = [];
  for (let i = 0; i < rows; i++) {
    for (let j = 0; j < COLUMNS.length; j++) {
      const isNumber = COLUMNS[j][1] === "I32";
      if (isNumber) {
        const crash = j === 4 ? chaos.throwRefOnly : chaos.throwOwn;
        if (crash && r() < crash) schemaFields.push({ type: "I32", fields: [] });
        else schemaFields.push({ type: "I32", fields: [{ type: "I32", val: Math.floor(r() * 4) }] });
      } else {
        const bad = (j === 2 && !!chaos.throwBoth && r() < chaos.throwBoth) || (j === 1 && !!chaos.throwRefStr && r() < chaos.throwRefStr);
        schemaFields.push(stringCell(pick(r), r, bad));
      }
    }
  }
  return { name, file_size: 1, start_pos: 0, version: 0, schemaFields } as PackedFile;
};

const vkTable = (name: string, rows: number, r: () => number): PackedFile => {
  const schemaFields: SchemaField[] = [];
  for (let i = 0; i < rows; i++) {
    schemaFields.push(stringCell(pick(r), r, false), stringCell(pick(r), r, false));
  }
  return { name, file_size: 1, start_pos: 0, version: 0, schemaFields } as PackedFile;
};

const makePack = (name: string, packedFiles: PackedFile[]): Pack =>
  ({ name, path: `/mods/${name}`, packedFiles, readTables: "all" }) as Pack;

// A fresh, identical set of packs per call (seeded), so the oracle and the new code never share objects.
const buildPacks = (seed: number, chaos: Chaos, rows = 40): Pack[] => {
  const r = rng(seed);
  const vanilla = makePack("vanilla.pack", [
    vkTable("db\\vk_tables\\v", 6, r),
    srcTable("db\\src_tables\\v", 20, r, {}),
  ]);
  const modA = makePack("a.pack", [
    srcTable("db\\src_tables\\a", rows, r, chaos),
    srcTable("db\\src_tables\\b", rows, r, chaos),
    srcTable("db\\src_tables\\a", rows, r, chaos), // same file name twice in one pack
    vkTable("db\\vk_tables\\a", 10, r),
    { name: "db\\empty_tables\\x", file_size: 1, start_pos: 0, version: 0, schemaFields: [] } as PackedFile,
    { name: "db\\unknown_tables\\x", file_size: 1, start_pos: 0, version: 0, schemaFields: [{ type: "I32", fields: [] }] } as PackedFile,
    { name: "script\\x.txt", file_size: 1, start_pos: 0 } as PackedFile,
  ]);
  const modB = makePack("b.pack", [srcTable("db\\src_tables\\a", rows, r, chaos), srcTable("db\\src_tables\\c", 1, r, chaos)]);
  const partial = srcTable("db\\src_tables\\p", 3, r, chaos);
  partial.schemaFields!.length -= 4; // short trailing row is dropped by chunkSchemaIntoRows
  const modC = makePack("c.pack", [partial, srcTable("db\\src_tables\\z", 0, r, chaos)]);
  return [modA, vanilla, modB, modC];
};

const normalize = (arg: unknown): unknown =>
  arg instanceof Error ? `${arg.name}: ${arg.message}` : util.inspect(arg, { depth: 8, maxArrayLength: null, maxStringLength: null });

const snapshot = () => ({
  unique: JSON.stringify(packToTablesWithUniqueIds),
  errors: JSON.stringify(packFileAnalysisErrors),
});

type Impl = (packs: Pack[]) => ReturnType<typeof findPackTableReferencesOptimized>;

const run = (impl: Impl, packs: Pack[]) => {
  const logs: unknown[][] = [];
  const spy = vi.spyOn(console, "log").mockImplementation((...args: unknown[]) => void logs.push(args.map(normalize)));
  vi.spyOn(console, "time").mockImplementation(() => undefined);
  vi.spyOn(console, "timeEnd").mockImplementation(() => undefined);
  emptyAllCompatDataCollections();
  try {
    const result = impl(packs);
    return { json: JSON.stringify(result), result, logs, ...snapshot() };
  } finally {
    spy.mockRestore();
    vi.restoreAllMocks();
  }
};

const saved: Record<string, unknown> = {};
beforeAll(() => {
  saved.game = appData.currentGame;
  saved.vp = appData.vanillaPacks;
  saved.vn = appData.vanillaPacksDBFileNames;
  saved.dbv = DBNameToDBVersions.wh3;
  saved.refs = gameToReferences.wh3;
  saved.thatRef = gameToDBFieldsThatReference.wh3;
  appData.currentGame = "wh3";
  DBNameToDBVersions.wh3 = { src_tables: [srcVersion], vk_tables: [vkVersion], ak_tables: [akVersion] };
  gameToReferences.wh3 = { src_tables: ["id", "both", "own_num"], vk_tables: ["key", "key2"] };
  gameToDBFieldsThatReference.wh3 = {
    src_tables: {
      ref_a: ["vk_tables", "key"],
      both: ["vk_tables", "key"],
      ref_nv: ["ak_tables", "key"],
      num_ref: ["vk_tables", "key"],
      ref_b: ["vk_tables", "key2"],
      ref_a2: ["vk_tables", "key"],
      ref_missing: ["vk_tables", "nofield"],
    },
  };
  appData.vanillaPacksDBFileNames = ["vk_tables", "src_tables"];
  appData.vanillaPacks = [makePack("vanilla.pack", [])];
});
afterAll(() => {
  appData.currentGame = saved.game as never;
  appData.vanillaPacks = saved.vp as never;
  appData.vanillaPacksDBFileNames = saved.vn as never;
  DBNameToDBVersions.wh3 = saved.dbv as never;
  gameToReferences.wh3 = saved.refs as never;
  gameToDBFieldsThatReference.wh3 = saved.thatRef as never;
  emptyAllCompatDataCollections();
});

const compare = (seed: number, chaos: Chaos, rows?: number) => {
  const expected = run(findPackTableReferencesOptimizedReference, buildPacks(seed, chaos, rows));
  const actual = run(findPackTableReferencesOptimized, buildPacks(seed, chaos, rows));
  expect(actual.json).toBe(expected.json);
  expect(actual.logs).toEqual(expected.logs);
  expect(actual.unique).toBe(expected.unique);
  expect(actual.errors).toBe(expected.errors);
  return expected;
};

describe("findPackTableReferencesOptimized DB reference loop vs frozen oracle", () => {
  it("matches with no failing cells (keys, refs, a column that is both, non-vanilla target, empty and tricky values)", () => {
    const missing: DBRefOrigin[] = [];
    for (const seed of [1, 2, 3, 4, 5]) {
      const expected = compare(seed, {});
      missing.push(...Object.values(expected.result).flat());
      expect(expected.logs.some((l) => String(l[0]).includes("couldn't find reference"))).toBe(true);
    }
    expect(missing.length).toBeGreaterThan(0);
    expect(missing.some((m) => m.originFieldName === "both")).toBe(true);
    expect(missing.some((m) => m.value === "")).toBe(false);
    // tricky values reach the output intact
    expect(missing.some((m) => /[\0|:"]/.test(m.value))).toBe(true);
  });

  it("matches when an own-key column throws (the rest of the table is aborted)", () => {
    for (const seed of [11, 12, 13]) {
      const expected = compare(seed, { throwOwn: 0.05 });
      expect(expected.logs.some((l) => String(l[0]).startsWith("TypeError"))).toBe(true);
    }
  });

  it("matches when a column that is both own key and reference throws (no ref-branch logging)", () => {
    for (const seed of [21, 22, 23]) {
      const expected = compare(seed, { throwBoth: 0.05 });
      expect(expected.logs.some((l) => String(l[0]).startsWith("TypeError"))).toBe(true);
    }
  });

  it("matches when a reference-only column throws (cell skipped and logged)", () => {
    for (const seed of [31, 32, 33]) {
      const expected = compare(seed, { throwRefOnly: 0.1, throwRefStr: 0.1 });
      expect(expected.logs.some((l) => l.length === 5)).toBe(true);
    }
  });

  it("matches with every failure kind at once", () => {
    for (const seed of [41, 42, 43, 44]) compare(seed, { throwOwn: 0.01, throwBoth: 0.01, throwRefOnly: 0.05, throwRefStr: 0.05 }, 80);
  });
});
