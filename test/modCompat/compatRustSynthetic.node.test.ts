// The Rust `compat_check` command against the TypeScript getCompatData on small synthetic packs: deliberate file,
// table, unique id and listener collisions, XML and Lua errors and missing file references. Not gated; needs the addon.
// A second block pins the intentional differences (the exact Rust codec versus the legacy GUI parser quirks).
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { afterAll, afterEach, describe, expect, it } from "vitest";
import appData from "../../src/appData";
import { createNativeBackend } from "../../src/backend/native";
import { createHeadlessCommands } from "../../src/backend/headless";
import { getNativeBinding, resetNativeBindingForTests } from "../../src/native/loader";
import { compress } from "../../src/native/zstd";
import { makeRowFields } from "../../src/automation/tables";
import { computeXmlCheckJs } from "../../src/modCompat/fileSyntaxChecks";
import { emptyAllCompatDataCollections, getCompatData } from "../../src/modCompat/packFileCompatManager";
import { serializeDbTable, writeRawPack } from "../../src/packCore";
import { readPack } from "../../src/packFileSerializer";
import type { DBField, DBVersion, PackCollisions } from "../../src/packFileTypes";
import { DBNameToDBVersions, gameToDBFieldsThatReference, gameToReferences } from "../../src/schema";
import { parseLiveDBTablePath } from "../../src/utility/packFileHelpers";
import { compareCompat } from "../helpers/compatRustCompare";

const env = process.env;
const binding = getNativeBinding();
const root = mkdtempSync(path.join(os.tmpdir(), "whmm-compat-synthetic-"));
afterAll(() => rmSync(root, { recursive: true, force: true }));
afterEach(() => {
  delete env.WHMM_NATIVE;
  resetNativeBindingForTests();
});

const field = (name: string, type: DBField["field_type"] = "StringU8", key = false): DBField => ({
  name,
  field_type: type,
  is_key: key,
  default_value: "",
  is_filename: false,
  is_reference: [],
  description: "",
  ca_order: 0,
  is_bitwise: 0,
  enum_values: {},
});
/** `[table, field]` is how the schema file spells a reference: the table name has no `_tables` suffix. */
const refField = (name: string, type: DBField["field_type"], target: [string, string]): DBField => ({
  ...field(name, type),
  is_reference: target,
});
const version = (...fields: DBField[]): DBVersion => ({ version: 0, fields });
const definitions: Record<string, DBVersion[]> = {
  units_tables: [version(field("key", "StringU8", true), field("cost", "I32"))],
  names_tables: [version(field("id", "I32"), field("name"))],
  technologies_tables: [version(field("unique_index", "I32"))],
  multi_tables: [version(field("a", "StringU8", true), field("b", "StringU8", true))],
  big_tables: [version(field("key", "I64", true), field("note"))],
  optional_tables: [version(field("k", "OptionalStringU8", true), field("note"))],
  campaigns_tables: [version(field("campaign_name", "StringU8", true))],
  assembly_tables: [version(field("key", "StringU8", true))],
  // references: `units_tables.key`/`cost`, `campaigns_tables.campaign_name` (has additional field keys) and a table that
  // is not in the vanilla packs (`assembly_tables`)
  refs_tables: [
    version(
      refField("unit", "StringU8", ["units", "key"]),
      refField("camp", "StringU8", ["campaigns", "campaign_name"]),
      refField("asm", "StringU8", ["assembly", "key"]),
      refField("amount", "I32", ["units", "cost"]),
    ),
  ],
  // `precedence` is an optional non-text field of `ancillaries_tables` (a 0 is not a missing reference)
  ancillaries_tables: [version(refField("precedence", "I32", ["units", "cost"]), refField("other", "I32", ["units", "cost"]))],
  // a column named like an `Object.prototype` member aborts the rest of the table in the TypeScript loop
  proto_tables: [
    version(
      refField("unit", "StringU8", ["units", "key"]),
      field("constructor"),
      refField("late", "StringU8", ["units", "key"]),
    ),
  ],
};

/** `gameToReferences` and `gameToDBFieldsThatReference` for `definitions`, built like `src/schema.ts` does. */
const buildReferenceMaps = () => {
  const referenced: Record<string, string[]> = {};
  const referencing: Record<string, Record<string, string[]>> = {};
  for (const [tableName, versions] of Object.entries(definitions)) {
    for (const v of versions.toReversed()) {
      for (const f of v.fields) {
        if (!f.is_reference || f.is_reference.length === 0) continue;
        const target = `${f.is_reference[0]}_tables`;
        if (!definitions[target]) continue;
        referenced[target] = referenced[target] || [];
        if (!referenced[target].includes(f.is_reference[1])) referenced[target].push(f.is_reference[1]);
        referencing[tableName] = referencing[tableName] || {};
        referencing[tableName][f.name] = [target, f.is_reference[1]];
      }
    }
  }
  gameToReferences.wh3 = referenced;
  gameToDBFieldsThatReference.wh3 = referencing;
};

const metadata = {
  game: "wh3" as const,
  byteMask: 3,
  refFileCount: 0,
  headerBuffer: Buffer.from([255, 255, 255, 127]),
  dependencies: [] as string[],
};
const db = (table: string, rows: Record<string, string | number>[], file = "data") => {
  const schema = definitions[table][0];
  return {
    name: `db\\${table}\\${file}`,
    buffer: serializeDbTable(
      schema,
      rows.map((row) => makeRowFields(schema, row, true)),
      { version: 0 },
    ),
  };
};
const text = (name: string, content: string) => ({ name, buffer: Buffer.from(content, "utf8") });

let schemaPath: Promise<string> | undefined;
/** The bundled-schema stand-in the Rust command reads; written on first use so the addon-less run never needs zstd. */
const writeSchema = () =>
  (schemaPath ??= (async () => {
    const file = path.join(root, "schema_wh3.json.zst");
    writeFileSync(file, await compress(Buffer.from(JSON.stringify({ definitions }), "utf8")));
    return file;
  })());

const writePack = async (name: string, entries: { name: string; buffer: Buffer }[], folder = "") => {
  mkdirSync(path.join(root, folder), { recursive: true });
  const packPath = path.join(root, folder, name);
  await writeRawPack(packPath, entries, metadata);
  return packPath;
};

/** Runs both engines on the packs, with `data.pack` standing in for the vanilla pack set. */
const runBoth = async (mods: string[], vanilla: string[] = []) => {
  appData.currentGame = "wh3";
  appData.isCompatCheckingVanillaPacks = false;
  appData.allVanillaPackNames = new Set(vanilla.map((p) => path.basename(p)));
  DBNameToDBVersions.wh3 = definitions;
  buildReferenceMaps();
  const modPacks = [];
  for (const p of mods) modPacks.push(await readPack(p, { skipParsingTables: false, readScripts: true }));
  const vanillaPacks = [];
  for (const p of vanilla)
    vanillaPacks.push(await readPack(p, { skipParsingTables: false, skipVanillaIndexCache: true }));
  appData.vanillaPacks = vanillaPacks;
  appData.vanillaPacksDBFileNames = [
    ...new Set(
      vanillaPacks.flatMap((pack) =>
        pack.packedFiles.flatMap((f) => {
          const dbName = parseLiveDBTablePath(f.name)?.dbName;
          return dbName ? [dbName] : [];
        }),
      ),
    ),
  ];
  const tsResult = JSON.parse(JSON.stringify(getCompatData([...modPacks, ...vanillaPacks]))) as PackCollisions;
  emptyAllCompatDataCollections();
  const rustResult = await createHeadlessCommands().compatCheck({
    modPackPaths: mods,
    vanillaPackPaths: vanilla,
    game: "wh3",
    schemaPath: await writeSchema(),
  });
  return { tsResult, rustResult };
};

describe.skipIf(!binding)("Rust compat_check on synthetic packs", () => {
  it("matches getCompatData on collisions, analysis errors and missing file references", async () => {
    const vmd =
      '<VARIANT_MESH><SLOT model="Models/Own.rigid"/><SLOT model="models\\missing.rigid"/><SLOT model="models\\elsewhere.rigid"/></VARIANT_MESH>';
    const a = await writePack("a.pack", [
      db("units_tables", [
        { key: "k1", cost: 1 },
        { key: "k2", cost: 2 },
        { key: "", cost: 3 },
      ]),
      db("multi_tables", [{ a: "x", b: "y" }]),
      db("names_tables", [
        { id: 10, name: "x" },
        { id: 20, name: "y" },
        { id: 20, name: "dup" },
        { id: 7, name: "seven" },
      ]),
      db("technologies_tables", [{ unique_index: 5 }]),
      text("same.txt", "aa"),
      text("diff.txt", "a"),
      text("a.rpfm_reserved", ""),
      text("ui\\bad.xml", "<a><b></a>"),
      text("ui\\good.xml", "<a><b/></a>"),
      text("variantmeshes\\x.variantmeshdefinition", vmd),
      text("models\\own.rigid", "x"),
      text("script\\bad.lua", "local x = = 1"),
      text("script\\ok.lua", "local x = 1"),
      text(
        "script\\campaign\\mod\\a.lua",
        "core:add_listener('Own', 'ev', true, f, true)\ncore:add_listener('Own', 'ev', true, f, true)\ncore:add_listener(\"Same\", 'ev', true, f, true)\ncore:remove_listener('Same')",
      ),
    ]);
    const b = await writePack("b.pack", [
      db("units_tables", [
        { key: "k2", cost: 9 },
        { key: "k3", cost: 4 },
        { key: "0", cost: 5 },
      ]),
      db("multi_tables", [{ a: "x", b: "y" }]),
      db("names_tables", [
        { id: 20, name: "z" },
        { id: 30, name: "w" },
        { id: 7, name: "other seven" },
      ]),
      text("same.txt", "bb"),
      text("diff.txt", "bbb"),
      text("a.rpfm_reserved", ""),
      text("models\\elsewhere.rigid", "x"),
      text("script\\campaign\\mod\\a.lua", "x = 1\ncore:add_listener( \"Same\" , 'ev', true, f, true)"),
    ]);
    const vanilla = await writePack("data.pack", [text("same.txt", "v"), text("models\\vanilla.rigid", "v")]);
    const { tsResult, rustResult } = await runBoth([a, b], [vanilla]);
    const { summary, differences } = compareCompat(
      tsResult as unknown as Record<string, unknown>,
      rustResult as unknown as Record<string, unknown>,
    );
    expect(differences).toEqual([]);
    // Every section but the table references (their own test below) holds something, so equality is not vacuous.
    for (const line of summary.filter((l) => !l.startsWith("missingTableReferences")))
      expect(line).not.toMatch(/ts 0, rust 0/);
    expect(rustResult.missingTableReferences).toEqual({});
    expect("xmlFallbackFiles" in rustResult).toBe(false);
    expect(rustResult.loadWarnings).toEqual([]);
  });

  it("matches getCompatData on missing DB table references", async () => {
    const vanilla = await writePack(
      "data.pack",
      [
        db("units_tables", [{ key: "v_unit", cost: 1 }]),
        db("campaigns_tables", [{ campaign_name: "main_warhammer" }]),
        // `assembly_tables` is not in this vanilla pack, so references to it are ignored
        text("same.txt", "v"),
      ],
      "refs",
    );
    const a = await writePack(
      "a.pack",
      [
        db("units_tables", [{ key: "a_unit", cost: 50 }]),
        db(
          "refs_tables",
          [
            { unit: "v_unit", camp: "main_warhammer", asm: "anything", amount: 1 },
            { unit: "a_unit", camp: "cr_oldworld", asm: "", amount: 50 },
            { unit: "b_unit", camp: "nocamp", asm: "", amount: 60 },
            { unit: "ghost", camp: "", asm: "", amount: 2 },
            { unit: "ghost", camp: "", asm: "", amount: 2 },
          ],
          "first",
        ),
        db("refs_tables", [{ unit: "ghost", camp: "", asm: "", amount: 0 }], "second"),
        db("ancillaries_tables", [
          { precedence: 0, other: 0 },
          { precedence: 5, other: 1 },
        ]),
        // the abort: `unit` of the first row is collected, `constructor` stops the table, `late` is never read
        db("proto_tables", [
          { unit: "proto_a", constructor: "x", late: "late_a" },
          { unit: "proto_b", constructor: "y", late: "late_b" },
        ]),
      ],
      "refs",
    );
    const b = await writePack(
      "b.pack",
      [
        db("units_tables", [{ key: "b_unit", cost: 60 }]),
        db(
          "refs_tables",
          [
            { unit: "Ghost", camp: "", asm: "", amount: 3 },
            { unit: "ghost", camp: "", asm: "", amount: 3 },
            { unit: "a_unit", camp: "", asm: "", amount: 4 },
          ],
          "first",
        ),
      ],
      "refs",
    );
    const { tsResult, rustResult } = await runBoth([a, b], [vanilla]);
    const { differences } = compareCompat(
      tsResult as unknown as Record<string, unknown>,
      rustResult as unknown as Record<string, unknown>,
    );
    expect(differences).toEqual([]);
    const refs = rustResult.missingTableReferences as unknown as Record<string, { value: string }[]>;
    expect(Object.keys(refs)).toEqual(["a.pack", "b.pack"]);
    expect(refs["a.pack"].map((r) => r.value)).toEqual(expect.arrayContaining(["ghost", "nocamp", "5", "proto_a"]));
    expect(refs["a.pack"].map((r) => r.value)).not.toContain("cr_oldworld");
    expect(refs["a.pack"].map((r) => r.value)).not.toContain("late_a");
    expect(refs["b.pack"].map((r) => r.value)).toEqual(expect.arrayContaining(["Ghost", "ghost", "4"]));
    // TS is the oracle for the order as well, not only the content
    expect(JSON.stringify(rustResult.missingTableReferences)).toBe(JSON.stringify(tsResult.missingTableReferences));
  });
});

const mulberry32 = (seed: number) => () => {
  seed = (seed + 0x6d2b79f5) | 0;
  let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
};

describe.skipIf(!binding)("Rust compat_check on seeded random packs", () => {
  // Pack names that exercise the collator (punctuation, case, digits) and values that exercise its ordering.
  const packNames = [
    "!a.pack",
    "_b.pack",
    "A.pack",
    "a.pack",
    "B-2.pack",
    "b_1.pack",
    "10.pack",
    "9.pack",
    "Zed.pack",
    "zed.pack",
  ];
  const ids = [-5, 0, 1, 7, 9, 10, 11, 100, 20, 3];
  const keys = ["", "0", "a", "A", "b", "B1", "b_1", "x y", "!k"];
  const refKeys = [...keys, "cr_oldworld", "v_a"];
  const listenerNames = ["Own", "own", "OWN", "a b", "a_b", "A_b", "z", "Z", "1", "10", "9"];

  // A vanilla pack that defines some of the keys the packs reference; without one no reference is ever checked.
  let vanillaPack: Promise<string> | undefined;
  const writeVanilla = () =>
    (vanillaPack ??= writePack(
      "data.pack",
      [
        db("units_tables", [
          { key: "a", cost: 1 },
          { key: "B1", cost: 7 },
          { key: "v_a", cost: 100 },
        ]),
        db("campaigns_tables", [{ campaign_name: "a" }, { campaign_name: "b" }]),
      ],
      "random_vanilla",
    ));

  const seedCount = Number(env.WHMM_SYNTHETIC_SEEDS ?? 20);
  for (let seed = 1; seed <= seedCount; seed++) {
    it(`agrees with getCompatData (seed ${seed})`, async () => {
      const random = mulberry32(seed * 7919);
      const pick = <T>(list: readonly T[]) => list[Math.floor(random() * list.length)];
      const count = 2 + Math.floor(random() * 4);
      const chosen = [...packNames].sort(() => random() - 0.5).slice(0, count);
      const paths: string[] = [];
      for (const name of chosen) {
        const entries: { name: string; buffer: Buffer }[] = [];
        const rows = <T>(make: () => T) => Array.from({ length: 1 + Math.floor(random() * 6) }, make);
        if (random() < 0.8)
          entries.push(
            db(
              "names_tables",
              rows(() => ({ id: pick(ids), name: pick(keys) })),
            ),
          );
        if (random() < 0.5)
          entries.push(
            db(
              "names_tables",
              rows(() => ({ id: pick(ids), name: "second" })),
              "more",
            ),
          );
        if (random() < 0.8)
          entries.push(
            db(
              "units_tables",
              rows(() => ({ key: pick(keys), cost: pick(ids) })),
            ),
          );
        if (random() < 0.4)
          entries.push(
            db(
              "optional_tables",
              rows(() => ({ k: random() < 0.3 ? "" : pick(keys), note: "n" })),
            ),
          );
        if (random() < 0.4)
          entries.push(
            db(
              "technologies_tables",
              rows(() => ({ unique_index: pick(ids) })),
            ),
          );
        if (random() < 0.7) {
          const calls = rows(() => `core:add_listener('${pick(listenerNames)}', 'ev', true, f, true)`);
          if (random() < 0.4) calls.push(`core:remove_listener("${pick(listenerNames)}")`);
          entries.push(text("script\\campaign\\mod\\x.lua", calls.join("\n")));
        }
        if (random() < 0.6)
          entries.push(text(pick(["shared\\a.txt", "shared\\b.txt"]), "x".repeat(1 + Math.floor(random() * 3))));
        if (random() < 0.7)
          entries.push(
            db(
              "refs_tables",
              rows(() => ({ unit: pick(refKeys), camp: pick(refKeys), asm: pick(refKeys), amount: pick(ids) })),
            ),
          );
        if (random() < 0.3)
          entries.push(
            db(
              "ancillaries_tables",
              rows(() => ({ precedence: pick(ids), other: pick(ids) })),
            ),
          );
        if (random() < 0.5) {
          const refs = ["models\\a.rigid", "Models/B.rigid", "models\\c.rigid"].filter(() => random() < 0.7);
          entries.push(
            text(
              "variantmeshes\\v.variantmeshdefinition",
              `<VARIANT_MESH>${refs.map((r) => `<SLOT model="${r}"/>`).join("")}</VARIANT_MESH>`,
            ),
          );
        }
        if (random() < 0.5) entries.push(text(pick(["models\\a.rigid", "models\\b.rigid"]), "r"));
        if (random() < 0.3) entries.push(text("ui\\bad.xml", "<a><b></a>"));
        paths.push(await writePack(name, entries, `seed${seed}`));
      }
      const { tsResult, rustResult } = await runBoth(paths, [await writeVanilla()]);
      const { summary, differences } = compareCompat(
        tsResult as unknown as Record<string, unknown>,
        rustResult as unknown as Record<string, unknown>,
      );
      if (env.WHMM_SYNTHETIC_VERBOSE) process.stdout.write(`seed ${seed}: ${summary.join(" | ")}\n`);
      expect(differences).toEqual([]);
    });
  }
});

describe.skipIf(!binding)("Rust compat_check, intentional differences from the legacy parser", () => {
  it("keeps non-ASCII StringU8 keys and exact I64 values", async () => {
    const a = await writePack("lex_a.pack", [
      db("units_tables", [{ key: "café", cost: 1 }]),
      db("big_tables", [{ key: "9007199254740993", note: "n" }]),
    ]);
    const b = await writePack("lex_b.pack", [
      db("units_tables", [{ key: "café", cost: 2 }]),
      db("big_tables", [{ key: "9007199254740993", note: "m" }]),
    ]);
    const { tsResult, rustResult } = await runBoth([a, b]);
    const byTable = (r: PackCollisions, table: string) =>
      r.packTableCollisions.filter((c) => c.fileName.includes(table) && c.firstPackName === "lex_a.pack");
    // Legacy decodes StringU8 as ascii (high bit dropped: C3 A9 -> "C)"); the exact codec keeps the text.
    expect(byTable(tsResult, "units_tables")[0].value).toBe(
      "cafÃ©".replace(/./g, (c) => String.fromCharCode(c.charCodeAt(0) & 0x7f)),
    );
    expect(byTable(rustResult as unknown as PackCollisions, "units_tables")[0].value).toBe("café");
    // Legacy goes through Number (2^53 + 1 -> 2^53); the exact codec keeps the decimal string.
    expect(byTable(tsResult, "big_tables")[0].value).toBe("9007199254740992");
    expect(byTable(rustResult as unknown as PackCollisions, "big_tables")[0].value).toBe("9007199254740993");
  });
});

describe.skipIf(!binding)("Rust compat_check, XML with Object.prototype names (S1b-3a: no fallback)", () => {
  // The pure fast-xml-parser reference (`computeXmlCheckJs`) throws a TypeError once an attribute is named
  // `hasOwnProperty` (or a tag sibling follows a `hasOwnProperty` tag) and never reports a repeated `__proto__`
  // attribute. Rust validates and extracts those files like any other. Decided by the user on 2026-11-24: an
  // intentional difference from fast-xml-parser. The TypeScript compat path already goes through the same native
  // XML check, so it agrees with Rust here; the JS reference is what differs, and each answer is pinned.
  it("validates and extracts them like any other file", async () => {
    const files = {
      "ui\\own.xml": '<a hasOwnProperty="1" b="2"/>',
      "ui\\dup.xml": '<a hasOwnProperty="1" hasOwnProperty="2"/>',
      "ui\\proto_dup.xml": '<a __proto__="1" __proto__="2"/>',
      "ui\\plain_dup.xml": '<a b="1" b="2"/>',
      "models\\sibling.wsmodel": "<m><hasOwnProperty/><material>missing\\sibling.xml.material</material><toString/></m>",
      "models\\plain.wsmodel": "<m><material>missing\\plain.xml.material</material></m>",
    };
    const a = await writePack(
      "proto_a.pack",
      Object.entries(files).map(([name, content]) => text(name, content)),
    );
    const { tsResult, rustResult } = await runBoth([a]);
    const rust = rustResult as unknown as PackCollisions;
    expect(compareCompat(tsResult as never, rust as never).differences).toEqual([]);
    const errorsOf = (r: PackCollisions) =>
      Object.fromEntries(
        Object.entries(r.packFileAnalysisErrors["proto_a.pack"] ?? {}).map(([file, list]) => [
          file,
          list.map((e) => e.msg),
        ]),
      );
    const refsOf = (r: PackCollisions) =>
      Object.fromEntries(
        Object.entries(r.missingFileRefs["proto_a.pack"] ?? {}).map(([file, list]) => [
          file,
          list.map((e) => e.reference),
        ]),
      );
    // Rust: `hasOwnProperty` and `__proto__` are ordinary names, so duplicates are found and the sibling file's
    // references are extracted.
    expect(errorsOf(rust)).toEqual({
      "ui\\dup.xml": ["Attribute 'hasOwnProperty' is repeated."],
      "ui\\proto_dup.xml": ["Attribute '__proto__' is repeated."],
      "ui\\plain_dup.xml": ["Attribute 'b' is repeated."],
    });
    expect(refsOf(rust)).toEqual({
      "models\\sibling.wsmodel": ["missing\\sibling.xml.material"],
      "models\\plain.wsmodel": ["missing\\plain.xml.material"],
    });
    expect("xmlFallbackFiles" in rustResult).toBe(false);
    // fast-xml-parser itself: TypeError (`fallback`) for the first two and the wsmodel sibling case, no duplicate
    // for `__proto__`; only the ordinary files give a verdict.
    const js = (name: keyof typeof files) =>
      computeXmlCheckJs(name.endsWith(".wsmodel") ? "wsmodel" : "xml", files[name]);
    expect(js("ui\\own.xml").fallback).toBe(true);
    expect(js("ui\\dup.xml").fallback).toBe(true);
    expect(js("ui\\proto_dup.xml")).toEqual({});
    expect(js("ui\\plain_dup.xml").error?.msg).toBe("Attribute 'b' is repeated.");
    expect(js("models\\sibling.wsmodel").values).toBeUndefined();
    expect(js("models\\plain.wsmodel").values).toEqual(["missing\\plain.xml.material"]);
  });
});

describe("Rust compat_check without the addon", () => {
  it("fails with the clear addon error under WHMM_NATIVE=off", () => {
    env.WHMM_NATIVE = "off";
    resetNativeBindingForTests();
    expect(() =>
      createNativeBackend(
        () => {},
        () => {},
      ),
    ).toThrow(/The Rust backend needs the WHMM native addon.*WHMM_NATIVE=off/);
  });
});
