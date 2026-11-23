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
import { emptyAllCompatDataCollections, getCompatData } from "../../src/modCompat/packFileCompatManager";
import { serializeDbTable, writeRawPack } from "../../src/packCore";
import { readPack } from "../../src/packFileSerializer";
import type { DBField, DBVersion, PackCollisions } from "../../src/packFileTypes";
import { DBNameToDBVersions } from "../../src/schema";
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
const version = (...fields: DBField[]): DBVersion => ({ version: 0, fields });
const definitions: Record<string, DBVersion[]> = {
  units_tables: [version(field("key", "StringU8", true), field("cost", "I32"))],
  names_tables: [version(field("id", "I32"), field("name"))],
  technologies_tables: [version(field("unique_index", "I32"))],
  multi_tables: [version(field("a", "StringU8", true), field("b", "StringU8", true))],
  big_tables: [version(field("key", "I64", true), field("note"))],
  optional_tables: [version(field("k", "OptionalStringU8", true), field("note"))],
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
  appData.vanillaPacksDBFileNames = [];
  DBNameToDBVersions.wh3 = definitions;
  const modPacks = [];
  for (const p of mods) modPacks.push(await readPack(p, { skipParsingTables: false, readScripts: true }));
  const vanillaPacks = [];
  for (const p of vanilla)
    vanillaPacks.push(await readPack(p, { skipParsingTables: true, skipVanillaIndexCache: true }));
  appData.vanillaPacks = vanillaPacks;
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
    // Every section holds something, so equality is not vacuous.
    for (const line of summary) expect(line).not.toMatch(/ts 0, rust 0/);
    expect(rustResult.missingTableReferences).toEqual({});
    expect(rustResult.xmlFallbackFiles).toEqual([]);
    expect(rustResult.loadWarnings).toEqual([]);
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
  const listenerNames = ["Own", "own", "OWN", "a b", "a_b", "A_b", "z", "Z", "1", "10", "9"];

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
      const { tsResult, rustResult } = await runBoth(paths);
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
