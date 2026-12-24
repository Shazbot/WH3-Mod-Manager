// The Rust `global_search` command (the app's global search since S2b) on hand-made packs and vanilla caches. The
// expected results are frozen in test/fixtures/globalSearchNativeGolden.json: every case of the S2a differential
// against the TypeScript `runGlobalSearch` (since deleted) was run on both engines first and agreed, apart from the
// intentional differences (pinned in their own tests at the end), where the golden takes the Rust value. Small
// responses are stored whole, larger ones as their counts, warnings, skips and the sha256 of the results JSON; the
// seeded fuzz stores one digest per seed. Changing the packs, the generator or the requests invalidates the golden.
import { freezeRustWorld } from "../helpers/rustGoldenInputs";
import * as crypto from "node:crypto";
import { mkdirSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";

vi.mock("electron", () => ({
  app: { getPath: () => os.tmpdir(), getVersion: () => "0", isPackaged: false },
  BrowserWindow: { getAllWindows: () => [] },
  ipcMain: {},
  dialog: {},
  shell: {},
}));
vi.mock("electron-is-dev", () => ({ default: false }));

import { getNativeBinding } from "../../src/native/loader";
import { compress } from "../../src/native/zstd";
import { writeRawPack } from "../../src/packCore";
import type { GlobalSearchRequest, GlobalSearchResponse } from "../../src/globalSearch/types";
import { flatten, installSchema, runRust as runRustCommand, rustArgs, wire, writeWorldFile, type SearchWorld } from "../helpers/globalSearchNative";
import {
  bool,
  dbTable,
  f32,
  f64,
  i16,
  i32,
  i64,
  locTable,
  metadata,
  opt,
  s16,
  s8,
  schemaVersion,
  versionBlock,
} from "../helpers/vanillaCacheSynthetic";
import { buildTs, field, identity, table as cacheTable } from "../helpers/vanillaCacheReaderFixtures";
import { buildVanillaLocCacheBytes } from "../helpers/tsVanillaCacheBuilders";
import { buildIndexBytes, indexIdentity } from "../helpers/vanillaPackCacheFixtures";

const binding = getNativeBinding();
const root = mkdtempSync(path.join(os.tmpdir(), "whmm-search-parity-"));
afterAll(() => rmSync(root, { recursive: true, force: true }));
// the vanilla caches spelled with ROOT in place of this run's folder
let frozenDbCache: Uint8Array;
let frozenLocCache: Uint8Array;

export const definitions = {
  kinds_tables: [
    schemaVersion(0, [
      ["flag", "Boolean"],
      ["small", "I16"],
      ["num", "I32"],
      ["big", "I64"],
      ["ratio", "F32"],
      ["precise", "F64"],
      ["colour", "ColourRGB"],
      ["name", "StringU8", true],
      ["opt", "OptionalStringU8"],
      ["wide", "StringU16"],
    ]),
  ],
  names_tables: [
    schemaVersion(0, [
      ["id", "I32"],
      ["name", "StringU8", true],
    ]),
  ],
};

const kindsRow = (
  flag: boolean,
  small: number,
  num: number,
  big: bigint,
  ratio: number,
  precise: number,
  colour: number,
  name: string,
  optional: string | null,
  wide: string | number[],
) => [
  bool(flag),
  i16(small),
  i32(num),
  i64(big),
  f32(ratio),
  f64(precise),
  i32(colour),
  s8(name),
  opt(optional),
  s16(wide),
];

const kindsTable = (extra: Buffer[][] = []) =>
  dbTable({
    head: [versionBlock(0)],
    rows: [
      kindsRow(false, 7, -3, 123n, 0.1, 2.0005, 0, "Needle in a haystack", null, "Wide NEEDLE"),
      kindsRow(true, -1, 1234567, -42n, 2.5, -0.0004, 65535, "", "", ""),
      kindsRow(
        true,
        0,
        0,
        -1n,
        Number.NaN,
        Number.POSITIVE_INFINITY,
        -65536,
        "x",
        "needle optional",
        [0x61, 0xd800, 0x6e, 0x65, 0x65, 0x64, 0x6c, 0x65],
      ),
      kindsRow(false, 3, 4, 5n, 0.5, 1e21, 1, "needle NEEDLE needle", "y", "z"),
      ...extra,
    ],
  });

const namesTable = (rows: Array<[number, string]>, head = true) =>
  dbTable({ head: head ? [versionBlock(0)] : [], rows: rows.map(([id, name]) => [i32(id), s8(name)]) });

const manyNames = (prefix: string, count: number): Array<[number, string]> =>
  Array.from({ length: count }, (_, i) => [i, `${prefix} needle ${i}`] as [number, string]);

const text = (name: string, content: string | Buffer) => ({
  name,
  buffer: Buffer.isBuffer(content) ? content : Buffer.from(content, "utf8"),
});
const utf16 = (s: string) => Buffer.concat([Buffer.from([0xff, 0xfe]), Buffer.from(s, "utf16le")]);

const rigidSmall = () => {
  const parts: Buffer[] = [
    Buffer.alloc(3),
    Buffer.from("needle utf8 hit"),
    Buffer.alloc(2),
    Buffer.from("NEEDLE", "utf16le"),
    Buffer.from([7]),
    Buffer.from("needle", "utf16le"),
    Buffer.from("tail needle"),
  ];
  return Buffer.concat(parts);
};

/** A model larger than one 4 MiB window with hits straddling every window boundary and the overlap. */
const rigidBig = () => {
  const size = 9 * 1024 * 1024;
  const buffer = Buffer.alloc(size, 0x2e);
  const put = (at: number, value: Buffer) => value.copy(buffer, at);
  const window = 4 * 1024 * 1024;
  put(10, Buffer.from("needle"));
  put(window - 3, Buffer.from("needle")); // straddles the first boundary
  put(window - 65536 - 2, Buffer.from("needle")); // inside the overlap
  put(window + 100, Buffer.from("needle", "utf16le")); // even offset
  put(2 * window - 4, Buffer.from("needle", "utf16le"));
  put(2 * window + 1, Buffer.from("needle", "utf16le")); // odd offset
  put(size - 6, Buffer.from("needle"));
  put(window + 5000, Buffer.from("n\u00e9edle \u20ac needle"));
  return buffer;
};

let world: SearchWorld;
let alpha: string;
let beta: string;

beforeAll(async () => {
  if (!binding) return;
  const schemaPath = await installSchema(root, definitions);
  const dir = path.join(root, "mods");
  mkdirSync(dir, { recursive: true });
  const writePack = async (
    folder: string,
    name: string,
    entries: Array<{ name: string; buffer: Buffer; is_compressed?: boolean }>,
  ) => {
    mkdirSync(folder, { recursive: true });
    const file = path.join(folder, name);
    await writeRawPack(file, entries, metadata);
    return file;
  };

  const kinds = kindsTable();
  const cut = namesTable([
    [1, "needle whole"],
    [2, "needle cut off"],
  ]);
  alpha = await writePack(dir, "alpha.pack", [
    { name: "db\\kinds_tables\\data__", buffer: kinds },
    { name: "db\\names_tables\\data__", buffer: namesTable(manyNames("alpha", 30)) },
    { name: "db\\names_tables\\nested\\more", buffer: namesTable([[1, "Nested NEEDLE"]], false) },
    { name: "unusedtables\\names_tables\\spare", buffer: namesTable([[1, "spare needle"]]) },
    { name: "db\\names_tables\\truncated__", buffer: cut.subarray(0, cut.length - 5) },
    { name: "db\\names_tables\\zero__", buffer: namesTable([]) },
    { name: "db\\ghost_tables\\data__", buffer: namesTable([[1, "ghost needle"]]) },
    {
      name: "text\\db\\a.loc",
      buffer: locTable([
        ["alpha_needle_key", "plain value"],
        ["other_key", "value with Needle"],
        ["both_needle", "needle too"],
        ["", "needle empty key"],
        ["lone", [0x61, 0xd800, 0x6e, 0x65, 0x65, 0x64, 0x6c, 0x65]],
      ]),
    },
    { name: "text\\db\\b.LOC", buffer: locTable([["upper_suffix_needle", "needle"]]) },
    {
      name: "text\\localisation\\c.loc",
      buffer: locTable(Array.from({ length: 25 }, (_, i) => [`key_${i}`, `needle ${i}`] as [string, string])),
    },
    {
      name: "script\\x.lua",
      buffer: Buffer.concat([
        Buffer.from([0xef, 0xbb, 0xbf]),
        Buffer.from("first line\r\nsecond Needle line\r\nthird\rfourth needle needle\nlast needle", "utf8"),
      ]),
    },
    {
      name: "script\\long.txt",
      buffer: Buffer.from(
        `${"a".repeat(500)} needle ${"b".repeat(500)}\n${"c".repeat(300)}needle\nneedle${"d".repeat(400)}\n`,
      ),
    },
    { name: "script\\utf16.xml", buffer: utf16("<a>needle\r\nNEEDLE \u00e9</a>") },
    {
      name: "ui\\data.json",
      buffer: Buffer.from('{"k": "needle", "n": "K\u212a ss\u00df \u03a3\u03c3\u03c2 \u0130"}'),
    },
    { name: "whmmflows\\f.anything", buffer: Buffer.from("flow needle") },
    { name: "whmm\\load_order.whmm", buffer: Buffer.from("needle rule") },
    { name: "script\\huge.lua", buffer: Buffer.from(`${"-- needle\n".repeat(300)}`) },
    { name: "script\\corrupt.lua", buffer: Buffer.from("not a compressed payload"), is_compressed: true },
    { name: "data\\not_text.bin", buffer: Buffer.from("needle") },
    { name: "models\\m1.rigid_model_v2", buffer: rigidSmall() },
    { name: "models\\big.rigid_model_v2", buffer: rigidBig() },
    { name: "models\\empty.rigid_model_v2", buffer: Buffer.alloc(0) },
  ]);
  beta = await writePack(dir, "beta.pack", [
    { name: "db\\names_tables\\data__", buffer: namesTable(manyNames("beta", 15)) },
    { name: "text\\db\\z.loc", buffer: locTable([["beta_needle", "needle beta"]]) },
    { name: "script\\b.lua", buffer: Buffer.from("needle\nneedle\nneedle") },
    { name: "script\\empty.lua", buffer: Buffer.alloc(0) },
  ]);

  // The vanilla side: two packs, a DB cache, a loc cache and a file index.
  const data = path.join(root, "data");
  const vanillaA = await writePack(data, "vanilla_a.pack", [
    text("script\\a.lua", "vanilla needle a"),
    text("script\\shared.lua", "old shared needle"),
    text("ui\\readme.txt", "no match here\nneedle on line two"),
    { name: "models\\v.rigid_model_v2", buffer: rigidSmall() },
    text("data\\skipped.bin", "needle"),
  ]);
  const vanillaB = await writePack(data, "vanilla_b.pack", [
    text("script\\shared.lua", "new shared needle needle"),
    text("script\\b.lua", "vanilla needle b"),
    text("UI\\Mixed.TXT", "Needle in mixed case path"),
  ]);
  const tables = [
    cacheTable(
      "db\\units_tables\\data__",
      [
        field("key", "StringU8", true),
        field("title", "StringU16"),
        field("note", "OptionalStringU8"),
        field("cost", "I32"),
        field("on", "Boolean"),
      ],
      [
        ["needle_unit", "Needle Title", "a note", 10, 1],
        ["other", "plain", null, 20, 0],
        ["NEEDLE_UPPER", "needle", "needle", 30, 1],
        ["k4", "\u0130stanbul needle", "", 40, 0],
      ],
    ),
    cacheTable(
      "db\\zzz_tables\\data__",
      [field("name", "StringU8")],
      Array.from({ length: 40 }, (_, i) => [`zzz needle ${i}`]),
    ),
    cacheTable("unusedtables\\ignored_tables\\data__", [field("name", "StringU8")], [["needle in unusedtables"]]),
  ];
  const wdbcBytes = buildTs(tables, { ...identity, dbPackPath: path.join(data, "db.pack") });
  frozenDbCache = buildTs(tables, { ...identity, dbPackPath: "ROOT/data/db.pack" });
  const locEntries: Array<[string, string, string?, number?]> = [
    ["needle_key_vanilla", "plain", `${vanillaA}\0text\\db\\a.loc`, 0],
    ["other_vanilla", "has Needle value", `${vanillaB}\0text\\db\\b.loc`, 1],
    ["unicode_\u00dfkey", "needle \u1e9e", `${vanillaB}\0text\\db\\b.loc`, 2],
    ["no_label", "needle without a source", undefined, undefined],
    ["bare_label", "needle bare", "label_without_separator", 3],
    ["bom_value", "\ufeffneedle bom", `${vanillaA}\0text\\db\\a.loc`, 4],
    ...Array.from({ length: 30 }, (_, i): [string, string, string, number] => [
      `many_${String(i).padStart(3, "0")}`,
      `needle ${i}`,
      `${vanillaA}\0text\\db\\many.loc`,
      10 + i,
    ]),
  ];
  const wlccBytes = buildVanillaLocCacheBytes(locEntries);
  frozenLocCache = buildVanillaLocCacheBytes(
    locEntries.map(([key, value, source, row]): [string, string, string?, number?] => [
      key,
      value,
      source?.replace(vanillaA, "ROOT/data/vanilla_a.pack").replace(vanillaB, "ROOT/data/vanilla_b.pack"),
      row,
    ]),
  );
  const wvpiBytes = buildIndexBytes(
    [
      {
        packName: "vanilla_a.pack",
        fileNames: [
          "script\\a.lua",
          "script\\shared.lua",
          "ui\\readme.txt",
          "models\\v.rigid_model_v2",
          "data\\skipped.bin",
        ],
      },
      { packName: "vanilla_b.pack", fileNames: ["script\\shared.lua", "script\\b.lua", "UI\\Mixed.TXT"] },
    ],
    indexIdentity,
  );
  world = {
    root,
    schemaPath,
    vanillaPackPaths: [vanillaA, vanillaB],
    wdbc: { path: writeWorldFile(root, "vanilla-db-cache-wh3.bin", wdbcBytes), bytes: wdbcBytes },
    wlcc: { path: writeWorldFile(root, "vanilla-loc-cache-wh3.bin", wlccBytes), bytes: wlccBytes },
    // the file the store writes is zstd of the encoded index; the TypeScript reader is given the decoded bytes
    wvpi: {
      path: writeWorldFile(root, "vanilla-pack-index-wh3.bin", await compress(wvpiBytes)),
      bytes: wvpiBytes,
      identity: indexIdentity,
    },
    mods: [alpha, beta],
  };
});

const request = (overrides: Partial<GlobalSearchRequest> = {}): GlobalSearchRequest => ({
  searchId: "parity",
  query: "needle",
  caseSensitive: false,
  regex: false,
  kinds: { db: true, loc: true, text: true, rigidModel: true },
  sources: [{ kind: "vanilla" }, { kind: "pack", path: alpha }, { kind: "pack", path: beta }],
  ...overrides,
});

const GOLDEN_FILE = path.resolve(__dirname, "../fixtures/globalSearchNativeGolden.json");
/** Responses with at most this many results are stored whole. */
const WHOLE_RESPONSE_RESULTS = 8;
const golden: Record<string, unknown> = JSON.parse(readFileSync(GOLDEN_FILE, "utf8"));

const sha256 = (value: string) => crypto.createHash("sha256").update(value).digest("hex");
/** The temp folder of this run becomes `<root>`, so the golden does not depend on where the test ran. */
const normalise = <T>(value: T): T => {
  if (typeof value === "string") {
    const text = value.startsWith(root) ? `<root>${value.slice(root.length).replaceAll("/", "\\")}` : value;
    return text.replaceAll(root, "<root>") as T;
  }
  if (Array.isArray(value)) return value.map(normalise) as T;
  if (value && typeof value === "object") {
    return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, normalise(v)])) as T;
  }
  return value;
};

/** What the golden stores for a response (without `elapsedMs`): all of it when small, else a digest of the results. */
const snapshot = (response: ReturnType<typeof wire>) => {
  const normalised = normalise(response);
  if (normalised.results.length <= WHOLE_RESPONSE_RESULTS) return normalised;
  const { results, ...rest } = normalised;
  return { ...rest, resultCount: results.length, resultsSha256: sha256(JSON.stringify(results)) };
};

// every request of a golden case or a pinned difference, for the Rust replay
const frozenCalls: { label?: string; args: unknown }[] = [];
const runRust: typeof runRustCommand = (searched, req, options = {}) => {
  frozenCalls.push({ args: rustArgs(searched, req, options.extra) });
  return runRustCommand(searched, req, options);
};

/** Compares the golden of one case. */
const checkGolden = (label: string, value: unknown) => {
  frozenCalls[frozenCalls.length - 1] = { ...frozenCalls[frozenCalls.length - 1], label };
  expect(golden[label], `no golden for ${label}`).toBeDefined();
  expect(JSON.parse(JSON.stringify(value)), label).toEqual(golden[label]);
  // key order is part of the wire form
  expect(JSON.stringify(value) === JSON.stringify(golden[label]), `${label} same key and list order`).toBe(true);
};

/** Runs the Rust command and checks the response against the golden of `label`. Returns the response. */
const expectGolden = async (req: GlobalSearchRequest, label: string): Promise<GlobalSearchResponse> => {
  const extraPacks = req.sources.flatMap((s) => (s.kind === "pack" && !world.mods.includes(s.path) ? [s.path] : []));
  const searched = extraPacks.length > 0 ? { ...world, mods: [...world.mods, ...extraPacks] } : world;
  const rust = await runRust(searched, req);
  const rustWire = wire(rust.response);
  checkGolden(label, snapshot(rustWire));
  expect(flatten(rust.batches), `${label} batches`).toEqual(rustWire.results);
  // a query that cannot run reports nothing; otherwise the last report is the final one
  if (rustWire.success) {
    expect(rust.progress.at(-1)?.stage, `${label} final stage`).toBe("done");
    expect(rust.progress[0].stage).toBe("planning");
  } else {
    expect(rust.progress).toEqual([]);
  }
  return rust.response;
};

describe.skipIf(!binding)("Rust global_search against the golden", () => {
  it("finds the frozen results over every source and kind", async () => {
    const response = await expectGolden(request(), "all sources and kinds");
    expect(response.success).toBe(true);
    expect(response.counts.db).toBeGreaterThan(5);
    expect(response.counts.loc).toBeGreaterThan(3);
    expect(response.counts.text).toBeGreaterThan(5);
    expect(response.counts.rigidModel).toBeGreaterThan(3);
    expect(response.warnings.length).toBeGreaterThan(2);
    expect(response.skippedFiles.map((s) => s.reason).sort()).toEqual(["unreadable"]);
  });

  it(
    "matches the golden for literal and regex queries, with and without the case flag",
    { timeout: 120_000 },
    async () => {
      const queries: Array<[string, boolean]> = [
        ["needle", false],
        ["NEEDLE", false],
        ["Needle", true],
        ["needle in", false],
        ["ne+dle", true],
        ["^needle", true],
        ["needle$", true],
        ["\\bneedle\\b", true],
        ["n.e", true],
        ["[A-C]+\\d*", true],
        ["(Wide|NEEDLE) \\w+", true],
        ["needle|haystack", true],
        ["^$", true],
        ["x*", true],
        ["\\s+", true],
        ["n\u00e9edle", false],
        ["\u20ac", false],
        ["\u212a", false], // Kelvin
        ["k", false],
        ["ss", false],
        ["\u00df", false],
        ["\u03c3", false],
        ["\u03a3", false],
        ["\u0130", false],
        ["i", false],
        ["0.100", false],
        ["NaN", false],
        ["Infinity", false],
        ["-65536", false],
        ["1e+21", false],
        ["-0.000", false],
      ];
      for (const [query, regex] of queries) {
        for (const caseSensitive of [false, true]) {
          await expectGolden(request({ query, regex, caseSensitive }), `${query} regex=${regex} cs=${caseSensitive}`);
        }
      }
    },
  );

  it("matches the golden for each kind on its own and for each loc search side", async () => {
    for (const kind of ["db", "loc", "text", "rigidModel"] as const) {
      const kinds = { db: false, loc: false, text: false, rigidModel: false, [kind]: true };
      await expectGolden(request({ kinds }), `only ${kind}`);
    }
    for (const locSearchIn of ["keys", "values", "both"] as const) {
      await expectGolden(request({ locSearchIn }), `loc ${locSearchIn}`);
      await expectGolden(
        request({ locSearchIn, kinds: { db: false, loc: true, text: false, rigidModel: false } }),
        `loc only ${locSearchIn}`,
      );
    }
  });

  it("matches the golden for single sources and their order", async () => {
    const sets: GlobalSearchRequest["sources"][] = [
      [{ kind: "vanilla" }],
      [{ kind: "pack", path: alpha }],
      [
        { kind: "pack", path: beta },
        { kind: "pack", path: alpha },
      ],
      [{ kind: "openPacks" }, { kind: "vanilla" }],
      [{ kind: "allMods" }, { kind: "allMods" }],
    ];
    for (const [index, sources] of sets.entries()) await expectGolden(request({ sources }), `sources #${index}`);
  });

  it("matches the golden on every limit", async () => {
    const limits: Array<Partial<GlobalSearchRequest>> = [
      { maxResults: 1 },
      { maxResults: 7 },
      { maxResults: 25 },
      { maxResultsPerTarget: 1 },
      { maxResultsPerTarget: 6 },
      { maxResultsPerTarget: 40 },
      { maxResultsPerFile: 1 },
      { maxResultsPerFile: 2 },
      { maxResultsPerFile: 3 },
      { maxResultsPerFile: 0 },
      { maxResultsPerFile: 100 },
      { maxResults: 12, maxResultsPerTarget: 5, maxResultsPerFile: 2 },
      { maxFileBytes: 100 },
      { maxFileBytes: 0 },
      { maxFileBytes: 20 * 1024 * 1024 },
    ];
    for (const limit of limits) {
      for (const query of ["needle", "n"]) {
        await expectGolden(request({ query, ...limit }), `${JSON.stringify(limit)} ${query}`);
      }
    }
  });

  it("reports queries that cannot run", async () => {
    for (const [query, regex] of [
      ["", false],
      ["", true],
      ["(", true],
      ["a".repeat(513), false],
      ["a".repeat(513), true],
      ["a".repeat(512), false],
      ["[", true],
      ["a{2,1}", true],
    ] as const) {
      await expectGolden(request({ query, regex }), `unrunnable ${query.length}:${query.slice(0, 20)} regex=${regex}`);
    }
  });

  it("a missing pack and a file that is not a pack only warn", async () => {
    const missing = path.join(root, "mods", "missing.pack");
    const notAPack = writeWorldFile(root, "mods/garbage.pack", Buffer.from("this is not a pack file"));
    const response = await expectGolden(
      request({
        sources: [
          { kind: "pack", path: missing },
          { kind: "pack", path: notAPack },
          { kind: "pack", path: beta },
        ],
      }),
      "missing and garbage packs",
    );
    // the message of a missing file is Node's wording (ENOENT: ...) on the Rust side too
    expect(
      response.warnings.some((w) =>
        /missing\.pack: could not read pack \(ENOENT: no such file or directory, open '.*missing\.pack'\)\./.test(w),
      ),
    ).toBe(true);
  });

  it("reports missing vanilla sources with the usual warnings", async () => {
    const bare: SearchWorld = { ...world, wdbc: undefined, wlcc: undefined, wvpi: undefined };
    const req = request({ sources: [{ kind: "vanilla" }, { kind: "pack", path: beta }] });
    checkGolden("vanilla sources missing", snapshot(wire((await runRust(bare, req)).response)));
    const nothing: SearchWorld = { ...bare, vanillaPackPaths: [] };
    checkGolden("vanilla sources and packs missing", snapshot(wire((await runRust(nothing, req)).response)));
  });

  it("splits long result lists into batches of at most 200 that concatenate to the results", async () => {
    const rust = await runRust(
      world,
      request({ query: "e", maxResults: 100000, maxResultsPerTarget: 100000, maxResultsPerFile: 100000 }),
    );
    expect(rust.response.results.length).toBeGreaterThan(200);
    expect(rust.batches.every((b) => b.length <= 200)).toBe(true);
    expect(rust.batches.length).toBeGreaterThan(1);
    expect(flatten(rust.batches)).toEqual(wire(rust.response).results);
  });

  it("rigid model windows: small windows and overlaps match the golden", async () => {
    const buffers = [
      rigidSmall(),
      Buffer.concat([
        Buffer.alloc(37, 0x2e),
        Buffer.from("needle"),
        Buffer.alloc(9, 0xc3),
        Buffer.from("NEEDLE", "utf16le"),
        Buffer.from("\u00e9\u00e9needle"),
      ]),
    ];
    const dir = path.join(root, "windows");
    mkdirSync(dir, { recursive: true });
    for (const [index, buffer] of buffers.entries()) {
      const file = path.join(dir, `w${index}.pack`);
      await writeRawPack(file, [{ name: "models\\w.rigid_model_v2", buffer }], metadata);
      for (const [chunkBytes, overlapBytes] of [
        [8, 0],
        [8, 3],
        [16, 8],
        [20, 6],
        [33, 12],
        [64, 64],
        [1, 0],
      ]) {
        for (const [query, regex, caseSensitive] of [
          ["needle", false, false],
          ["needle", false, true],
          ["^.", true, false],
          ["e$", true, false],
          ["n.?e", true, true],
        ] as const) {
          const rust = await runRust(
            { ...world, mods: [file] },
            request({
              query,
              regex,
              caseSensitive,
              kinds: { db: false, loc: false, text: false, rigidModel: true },
              sources: [{ kind: "pack", path: file }],
              maxResultsPerFile: 50,
              maxResultsPerTarget: 1000,
            }),
            { extra: { byteScanChunkBytes: chunkBytes, byteScanOverlapBytes: overlapBytes } },
          );
          checkGolden(
            `window ${query} regex=${regex} cs=${caseSensitive} chunk=${chunkBytes} overlap=${overlapBytes} buffer=${index}`,
            snapshot(wire(rust.response)),
          );
        }
      }
    }
  });

  describe("the rigid model scanner", () => {
    let counter = 0;
    const scan = async (
      buffer: Buffer,
      query: string,
      options: { regex?: boolean; chunkBytes?: number; overlapBytes?: number; max?: number } = {},
    ) => {
      const file = path.join(root, "scan", `s${counter++}.pack`);
      mkdirSync(path.dirname(file), { recursive: true });
      await writeRawPack(file, [{ name: "models\\s.rigid_model_v2", buffer }], metadata);
      const rust = await runRust(
        { ...world, mods: [file] },
        request({
          query,
          regex: options.regex ?? false,
          caseSensitive: true,
          kinds: { db: false, loc: false, text: false, rigidModel: true },
          sources: [{ kind: "pack", path: file }],
          maxResultsPerFile: options.max ?? 50,
        }),
        {
          extra: { byteScanChunkBytes: options.chunkBytes ?? null, byteScanOverlapBytes: options.overlapBytes ?? null },
        },
      );
      const hits = rust.response.results as unknown as Array<{ encoding: string; offset: number }>;
      return { hits, truncated: rust.response.truncated };
    };

    it("finds UTF-16LE text at both byte alignments", async () => {
      const even = await scan(Buffer.concat([Buffer.from("xx"), Buffer.from("needle", "utf16le")]), "needle");
      const odd = await scan(Buffer.concat([Buffer.from("x"), Buffer.from("needle", "utf16le")]), "needle");
      expect(even.hits.some((hit) => hit.encoding === "utf16le" && hit.offset === 2)).toBe(true);
      expect(odd.hits.some((hit) => hit.encoding === "utf16le" && hit.offset === 1)).toBe(true);
    });

    it("keeps a match that straddles a small window boundary", async () => {
      const { hits } = await scan(Buffer.from("xxxxneedlexxxx"), "needle", { chunkBytes: 8, overlapBytes: 8 });
      expect(hits.some((hit) => hit.encoding === "utf8" && hit.offset === 4)).toBe(true);
    });

    it("reports truncation only when a further match exists", async () => {
      const exact = await scan(Buffer.from("needle needle"), "needle", { max: 2 });
      expect(exact.hits).toHaveLength(2);
      expect(exact.truncated).toBe(false);
      const capped = await scan(Buffer.from("needle needle needle"), "needle", { max: 2 });
      expect(capped.hits).toHaveLength(2);
      expect(capped.truncated).toBe(true);
    });

    it("reports the real byte offset when a window starts inside a UTF-8 sequence", async () => {
      // "abcd" is bytes 0-3, the euro sign is bytes 4-6, "needle" starts at byte 7; the second window begins at byte 5
      const buffer = Buffer.concat([Buffer.from("abcd"), Buffer.from("\u20ac"), Buffer.from("needle")]);
      const { hits } = await scan(buffer, "needle", { chunkBytes: 8, overlapBytes: 3 });
      expect(hits.filter((hit) => hit.encoding === "utf8").map((hit) => hit.offset)).toEqual([7]);
    });

    it("does not treat an internal window boundary as a whole-file anchor", async () => {
      const buffer = Buffer.from("xxxxneedlexxxx");
      expect((await scan(buffer, "^needle", { regex: true, chunkBytes: 8, overlapBytes: 4 })).hits).toEqual([]);
      expect((await scan(buffer, "needle$", { regex: true, chunkBytes: 8, overlapBytes: 4 })).hits).toEqual([]);
    });
  });

  it("cancels with the results found so far", async () => {
    const req = request({ query: "e", maxResults: 100000, maxResultsPerTarget: 100000, maxResultsPerFile: 100000 });
    const full = await runRust(world, req);
    let reports = 0;
    const rust = await runRust(world, req, {
      onProgress: (_event, cancel) => {
        if (++reports === 3) cancel();
      },
    });
    expect(rust.response.success).toBe(true);
    expect(rust.response.canceled).toBe(true);
    expect(rust.response.results.length).toBeLessThan(full.response.results.length);
    expect(rust.response.results).toEqual(full.response.results.slice(0, rust.response.results.length));
    expect(rust.progress.at(-1)?.currentLabel).toBe("Search stopped early");
  });

  it("is deterministic in order whatever the thread timing", async () => {
    const req = request({ query: "e", maxResultsPerFile: 50, maxResultsPerTarget: 100000, maxResults: 100000 });
    const first = await runRust(world, req);
    for (let i = 0; i < 3; i++) expect(wire((await runRust(world, req)).response)).toEqual(wire(first.response));
  });
});

describe.skipIf(!binding)(
  "intentional differences from the retired TypeScript engine (the TypeScript values are in the comments)",
  () => {
    const onePack = async (name: string, entries: Array<{ name: string; buffer: Buffer }>) => {
      const file = path.join(root, "diff", name);
      mkdirSync(path.dirname(file), { recursive: true });
      await writeRawPack(file, entries, metadata);
      return file;
    };
    const only = (
      file: string,
      query: string,
      kinds: Partial<GlobalSearchRequest["kinds"]> = { db: true },
    ): GlobalSearchRequest =>
      request({
        query,
        caseSensitive: true,
        kinds: { db: false, loc: false, text: false, rigidModel: false, ...kinds },
        sources: [{ kind: "pack", path: file }],
      });

    it("Rust searches the DB tables of a pack (the TypeScript pack read never set tableSchema and skipped them all)", async () => {
      const file = await onePack("schema.pack", [
        { name: "db\\names_tables\\data__", buffer: namesTable([[1, "needle"]]) },
      ]);
      const req = only(file, "needle");
      // TypeScript: 0 DB results and the warning "schema.pack: 1 DB table(s) skipped (no schema)."
      const rust = await runRust({ ...world, mods: [file] }, req);
      expect(rust.response.counts.db).toBe(1);
    });

    it("StringU8 is strict UTF-8 in Rust where the legacy parser decoded ascii", async () => {
      const file = await onePack("utf8.pack", [
        { name: "db\\names_tables\\data__", buffer: namesTable([[1, "caf\u00e9 needle"]]) },
      ]);
      const req = only(file, "needle");
      const rust = await runRust({ ...world, mods: [file] }, req);
      const rustDb = rust.response.results[0] as { value: string; matchStart: number };
      // TypeScript (Node's ascii decoding clears the high bit of the two UTF-8 bytes of \u00e9, C3 A9 becomes "C)"):
      // value "cafC) needle" and a matchStart one higher
      expect(rustDb.value).toBe("caf\u00e9 needle");
      expect(rustDb.matchStart).toBe(5);
    });

    it("I64 keeps its exact value in Rust", async () => {
      const file = await onePack("i64.pack", [
        {
          name: "db\\kinds_tables\\data__",
          buffer: dbTable({
            head: [versionBlock(0)],
            rows: [kindsRow(true, 1, 1, 9007199254740993n, 1, 1, 1, "a", null, "b")],
          }),
        },
      ]);
      const req = only(file, "90071992547409", false as never);
      const rust = await runRust(
        { ...world, mods: [file] },
        { ...req, caseSensitive: true, kinds: { db: true, loc: false, text: false, rigidModel: false } },
      );
      // TypeScript went through Number: "9007199254740992"
      expect((rust.response.results[0] as { value: string }).value).toBe("9007199254740993");
    });

    it("an invalid Boolean flag or optional string flag stops that table's cells in Rust", async () => {
      // TypeScript keeps reading with the odd flag; the exact codec rejects it and the cells before it are kept
      const rows = dbTable({
        head: [versionBlock(0)],
        rows: [
          kindsRow(true, 1, 1, 1n, 1, 1, 1, "needle first", null, "w"),
          [Buffer.from([2]), ...kindsRow(true, 1, 1, 1n, 1, 1, 1, "needle second", null, "w").slice(1)],
        ],
      });
      const file = await onePack("flag.pack", [{ name: "db\\kinds_tables\\data__", buffer: rows }]);
      const req = { ...only(file, "needle"), kinds: { db: true, loc: false, text: false, rigidModel: false } };
      const rust = await runRust({ ...world, mods: [file] }, req);
      // TypeScript counted 2
      expect(rust.response.counts.db).toBe(1);
    });

    it("regress folds the long s and the dotless i in a case-insensitive regex, V8 does not", async () => {
      const file = await onePack("fold.pack", [{ name: "script\\a.txt", buffer: Buffer.from("\u017f \u0131") }]);
      for (const [query, expected] of [
        ["s", 1],
        ["i", 1],
      ] as const) {
        const req = request({
          query,
          regex: true,
          caseSensitive: false,
          kinds: { db: false, loc: false, text: true, rigidModel: false },
          sources: [{ kind: "pack", path: file }],
        });
        const rust = await runRust({ ...world, mods: [file] }, req);
        // V8 (the TypeScript engine) found 0 in both cases
        expect(rust.response.counts.text, `rust ${query}`).toBe(expected);
      }
      // literal queries are exact, as they were in TypeScript
      for (const query of ["s", "i"]) {
        await expectGolden(
          request({
            query,
            kinds: { db: false, loc: false, text: true, rigidModel: false },
            sources: [{ kind: "pack", path: file }],
          }),
          `literal ${query}`,
        );
      }
    });
  },
);

describe.skipIf(!binding)("seeded fuzz: random packs and requests", () => {
  const FROZEN_SEEDS = 150;
  const iterations = Number(process.env.WHMM_FUZZ_ITERATIONS ?? FROZEN_SEEDS);
  const allTokens = [
    "needle",
    "Needle",
    "NEEDLE",
    "ne",
    "dle",
    "K",
    "\u212a",
    "\u00df",
    "ss",
    "\u03a3",
    "\u03c3",
    "\u03c2",
    "\u0130",
    "i",
    "x",
    "y",
    "  ",
    "\n",
    "\r\n",
    "\r",
    "\u00e9",
    "\u{1f600}",
    "e\u0301",
    "-",
    "9",
    "/",
  ];
  // regress folds U+212A (and U+017F, U+0131, U+2126, U+212B ...) in case-insensitive classes and V8 does not; keep those out
  // of the content of case-insensitive regex runs (pinned in the intentional differences below)
  const asciiTokens = ["needle", "Needle", "NEEDLE", "ne", "dle", "K", "ss", "i", "x", "y", " ", "-", "9", "/"];
  const regexes = [
    "ne+dle",
    "^needle",
    "needle$",
    "\\bneedle\\b",
    "n.e",
    "[A-C]+",
    "(x|y)+",
    "x*",
    "\\s+",
    "\\d",
    "needle|NEEDLE",
    "^$",
    "^.",
    ".$",
    "[^a-z]",
    "(?:ne)+dle",
    "n(?=e)",
    "(?<!x)e",
    "e{2}",
    "\\w+ \\w+",
  ];

  it(
    "matches the golden digest of every seed (the TypeScript engine agreed on all of them)",
    { timeout: 600_000 },
    async () => {
      const { prng } = await import("../helpers/vanillaPackCacheFixtures");
      const random = prng(20261124);
      const int = (n: number) => Math.floor(random() * n);
      const pick = <T>(list: T[]) => list[int(list.length)];
      const words = (list: string[], count: number) => Array.from({ length: count }, () => pick(list)).join("");
      const dir = path.join(root, "fuzz");
      mkdirSync(dir, { recursive: true });
      for (let iteration = 0; iteration < iterations; iteration++) {
        const regex = random() < 0.4;
        const caseSensitive = random() < 0.5;
        const tokens = regex && !caseSensitive ? allTokens.filter((t) => t !== "\u212a") : allTokens;
        const entries: Array<{ name: string; buffer: Buffer; is_compressed?: boolean }> = [];
        const fileCount = 1 + int(5);
        for (let f = 0; f < fileCount; f++) {
          const kind = int(6);
          if (kind === 0) {
            entries.push({
              name: `db\\names_tables\\t${f}`,
              buffer: namesTable(
                Array.from({ length: int(12) }, (_, i) => [i, words(asciiTokens, 1 + int(5))] as [number, string]),
                random() < 0.5,
              ),
            });
          } else if (kind === 1) {
            entries.push({
              name: `db\\kinds_tables\\t${f}`,
              buffer: dbTable({
                head: random() < 0.5 ? [versionBlock(0)] : [],
                rows: Array.from({ length: int(5) }, () =>
                  kindsRow(
                    random() < 0.5,
                    int(100) - 50,
                    int(1000) - 500,
                    BigInt(int(1000) - 500),
                    int(100) / 8,
                    int(1000) / 16,
                    int(5) - 2,
                    words(asciiTokens, int(4)),
                    random() < 0.3 ? null : words(asciiTokens, int(3)),
                    words(tokens, int(4)),
                  ),
                ),
              }),
            });
          } else if (kind === 2) {
            entries.push({
              name: `text\\db\\l${f}.loc`,
              buffer: locTable(
                Array.from(
                  { length: int(12) },
                  (_, i) =>
                    [random() < 0.1 ? "" : words(tokens, 1 + int(3)), words(tokens, int(6))] as [string, string],
                ),
              ),
            });
          } else if (kind === 3) {
            const content = words(tokens, int(60));
            const buffer =
              random() < 0.25
                ? Buffer.concat([Buffer.from([0xff, 0xfe]), Buffer.from(content, "utf16le")])
                : random() < 0.25
                  ? Buffer.concat([Buffer.from([0xef, 0xbb, 0xbf]), Buffer.from(content)])
                  : Buffer.from(content);
            entries.push({
              name: `${pick(["script", "ui", "text"])}\\f${f}.${pick(["lua", "txt", "xml", "json", "md", "wsmodel"])}`,
              buffer,
            });
          } else if (kind === 4) {
            const parts: Buffer[] = [];
            for (let p = int(8); p >= 0; p--) {
              const piece = words(asciiTokens, 1 + int(3));
              parts.push(
                Buffer.alloc(int(6), 0x2e),
                random() < 0.5 ? Buffer.from(piece) : Buffer.from(piece, "utf16le"),
              );
            }
            entries.push({ name: `models\\r${f}.rigid_model_v2`, buffer: Buffer.concat(parts) });
          } else {
            entries.push({ name: `other\\f${f}.bin`, buffer: Buffer.from(words(tokens, 5)) });
          }
        }
        // duplicate names are legal in a pack and exercise the file keys
        if (random() < 0.15 && entries.length > 0) entries.push({ ...entries[0] });
        const file = path.join(dir, `p${iteration}.pack`);
        await writeRawPack(file, entries, metadata);

        const query = regex
          ? pick(regexes)
          : random() < 0.5
            ? pick(tokens.filter((t) => t.trim() !== ""))
            : words(tokens, 1 + int(2));
        const kinds = { db: random() < 0.7, loc: random() < 0.7, text: random() < 0.7, rigidModel: random() < 0.6 };
        const limit = <T>(values: T[]) => (random() < 0.5 ? {} : values[int(values.length)]);
        const req: GlobalSearchRequest = {
          searchId: `fuzz-${iteration}`,
          query,
          regex,
          caseSensitive,
          kinds,
          sources:
            random() < 0.3 ? [{ kind: "vanilla" }, { kind: "pack", path: file }] : [{ kind: "pack", path: file }],
          locSearchIn: pick(["keys", "values", "both"] as const),
          ...(limit([
            { maxResultsPerFile: 1 },
            { maxResultsPerFile: 3 },
            { maxResultsPerTarget: 4 },
            { maxResults: 5 },
            { maxResultsPerFile: 0 },
          ]) as Partial<GlobalSearchRequest>),
          ...(random() < 0.1 ? { maxFileBytes: 20 } : {}),
        };
        const rust = await runRust({ ...world, mods: [...world.mods, file] }, req);
        const rustWire = wire(rust.response);
        expect(flatten(rust.batches), `fuzz #${iteration} batches`).toEqual(rustWire.results);
        expect(rustWire.success, `fuzz #${iteration}`).toBe(true);
        // seeds beyond the frozen ones (WHMM_FUZZ_ITERATIONS) only have to run
        if (iteration >= FROZEN_SEEDS) continue;
        const normalised = normalise(rustWire);
        try {
          checkGolden(`fuzz ${iteration}`, {
            count: normalised.results.length,
            counts: normalised.counts,
            truncated: normalised.truncated,
            sha256: sha256(JSON.stringify(normalised)),
          });
        } catch (error) {
          (error as Error).message += `\nrequest ${JSON.stringify(req)}`;
          throw error;
        }
      }
    },
  );
});

describe.skipIf(!binding)("the inputs of the Rust replay", () => {
  it("are frozen as built here", async () => {
    // the DB cache names this run's folder, and one pack is large
    const alphaName = path.relative(root, alpha).replace(/\\/g, "/");
    freezeRustWorld("globalSearch", root, [""], { calls: frozenCalls }, {
      "vanilla-db-cache-wh3.bin": frozenDbCache,
      "vanilla-loc-cache-wh3.bin": frozenLocCache,
      [alphaName]: undefined,
      [`${alphaName}.zst`]: await compress(readFileSync(alpha)),
    });
  });
});
