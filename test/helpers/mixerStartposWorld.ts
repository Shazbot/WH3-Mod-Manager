// S22-0: synthetic Mixer startpos worlds. A scenario names mods (with their `factions_tables` keys), the vanilla keys,
// a pre-seeded cache dir and the expected removal set; `buildMixerWorld` writes real packs (real bundled schema, the mini
// startpos as Mixer's entry) so the TypeScript path today and the Rust command in S22-1 read the same bytes.
import * as fs from "node:fs";
import * as path from "node:path";
import { writeRawPack } from "../../src/packCore";
import type { Pack } from "../../src/packFileTypes";
import { DBNameToDBVersions, initializeAllSchemaForGame } from "../../src/schema";
import { buildMiniStartpos } from "./esfFixture";
import { metadata, table } from "./visualsUnitsWorld";
import { asWritable } from "./writableAppData";

export const STARTPOS_ENTRY = "campaigns\\wh3_main_combi\\startpos.esf";
const MTIME_SEC = 1700000000.1234567;

export interface MixerModSpec {
  name: string;
  /** `factions_tables` key column; omitted: no table. */
  keys?: string[];
  /** `Mod.hasStartpos` (the header flag the scan sets). */
  hasStartpos?: boolean;
  /** Adds a startpos entry (Mixer always has one unless `noStartposEntry`). */
  startposFile?: boolean;
  /** Entry name as stored in the pack (default `STARTPOS_ENTRY`). */
  startposEntryName?: string;
  noStartposEntry?: boolean;
  /** `Mod.lastChangedLocal`: a number, null (IPC `?? null`) or absent. */
  lastChangedLocal?: number | null;
  /** Writes garbage instead of a pack. */
  garbage?: boolean;
}

export interface MixerScenario {
  id: string;
  mods: MixerModSpec[];
  vanillaKeys?: string[];
  /** Cache dir files before the run; `.esf` files get these mtimes (seconds). */
  seed?: Array<{ name: string; mtimeSec: number }>;
  /** The removal set the scenario must end up with (sorted by UTF-16 code units), when it gets that far. */
  expectedRemoval?: string[];
  /** 1 (default), 2 sequential calls (build then hit) or "concurrent" (two at once). */
  runs?: 1 | 2 | "concurrent";
}

const FAC = (...n: number[]) => n.map((i) => `faction_${String(i).padStart(2, "0")}`);
const MIXER = "!b_mixer.pack";
const mixer = (spec: Partial<MixerModSpec> = {}): MixerModSpec => ({
  name: MIXER,
  startposFile: true,
  keys: FAC(4, 5, 6, 7),
  ...spec,
});
const T = 1690000000;
const seed = (...entries: Array<[string, number]>) => entries.map(([name, offset]) => ({ name, mtimeSec: T + offset }));

export const MIXER_SCENARIOS: MixerScenario[] = [
  { id: "no-mixer", mods: [{ name: "a.pack", keys: FAC(4) }] },
  {
    id: "override-before",
    mods: [{ name: "ovr.pack", hasStartpos: true, startposFile: true }, mixer()],
  },
  {
    id: "override-before-forward-slash-case",
    mods: [
      { name: "ovr.pack", hasStartpos: true, startposFile: true, startposEntryName: "Campaigns/WH3_Main_Combi/StartPos.esf" },
      mixer(),
    ],
  },
  {
    id: "override-first-of-two",
    mods: [
      { name: "ovr1.pack", hasStartpos: true, startposFile: true },
      { name: "ovr2.pack", hasStartpos: true, startposFile: true },
      mixer(),
    ],
  },
  {
    id: "override-after-mixer",
    mods: [mixer(), { name: "ovr.pack", hasStartpos: true, startposFile: true }],
    expectedRemoval: FAC(4, 5, 6, 7),
  },
  {
    id: "override-flag-false-file-present",
    mods: [{ name: "ovr.pack", hasStartpos: false, startposFile: true }, mixer()],
    expectedRemoval: FAC(4, 5, 6, 7),
  },
  {
    id: "override-flag-true-no-file",
    mods: [{ name: "ovr.pack", hasStartpos: true, startposFile: false, keys: ["other_a"] }, mixer()],
    expectedRemoval: FAC(4, 5, 6, 7),
  },
  {
    id: "override-pack-unreadable",
    mods: [{ name: "ovr.pack", hasStartpos: true, garbage: true }, mixer()],
  },
  { id: "zero-mixer-keys", mods: [{ name: "m.pack", keys: FAC(4) }, mixer({ keys: undefined })] },
  {
    id: "no-keys-left",
    mods: [{ name: "m.pack", keys: FAC(4) }, mixer({ keys: FAC(4, 5) })],
    vanillaKeys: FAC(5),
  },
  {
    id: "used-by-mods-before-and-after-and-vanilla",
    mods: [
      { name: "before.pack", keys: FAC(4) },
      mixer({ keys: FAC(4, 5, 6, 7, 8) }),
      { name: "after.pack", keys: FAC(5) },
    ],
    vanillaKeys: FAC(6),
    expectedRemoval: FAC(7, 8),
  },
  {
    id: "mixer-name-case-and-duplicate-keys",
    mods: [mixer({ name: "!B_MIXER.pack", keys: [...FAC(8, 9), ...FAC(9, 8)] })],
    expectedRemoval: FAC(8, 9),
  },
  {
    // UTF-16 order: "Ab" < "Zed" < "_x" < "faction_*" < "zed" < "É" < "ß" < "é" < U+1D49C (surrogate D835) < U+FF5E; code point order differs
    id: "removal-non-ascii-utf16-order",
    mods: [
      mixer({
        keys: ["zed", "\uFF5Ez", "\u{1D49C}x", "\u00e9", "\u00c9", "Zed", "_x", "Ab", "\u00df", "faction_04", "faction_05", "faction_05"],
      }),
    ],
    expectedRemoval: ["Ab", "Zed", "_x", "faction_04", "faction_05", "zed", "\u00c9", "\u00df", "\u00e9", "\u{1D49C}x", "\uFF5Ez"],
  },
  {
    id: "last-changed-local-fractional",
    mods: [mixer({ lastChangedLocal: 1794248028522.7976 })],
    expectedRemoval: FAC(4, 5, 6, 7),
  },
  {
    id: "last-changed-local-integer",
    mods: [mixer({ lastChangedLocal: 1700000000000 })],
    expectedRemoval: FAC(4, 5, 6, 7),
  },
  {
    id: "last-changed-local-null-uses-stat-mtime",
    mods: [mixer({ lastChangedLocal: null })],
    expectedRemoval: FAC(4, 5, 6, 7),
  },
  {
    id: "last-changed-local-unset-uses-stat-mtime",
    mods: [mixer()],
    expectedRemoval: FAC(4, 5, 6, 7),
  },
  {
    id: "mixer-entry-forward-slash-case",
    mods: [mixer({ startposEntryName: "Campaigns/WH3_Main_Combi/StartPos.esf" })],
    expectedRemoval: FAC(4, 5, 6, 7),
  },
  {
    id: "mixer-without-startpos-entry",
    mods: [mixer({ noStartposEntry: true })],
    expectedRemoval: FAC(4, 5, 6, 7),
  },
  {
    // Every Mixer key owns a region (faction_00..03 in the mini startpos): the native call fails, nothing is cached.
    id: "all-keys-own-regions",
    mods: [mixer({ keys: FAC(0, 1, 2, 3) })],
    expectedRemoval: FAC(0, 1, 2, 3),
    seed: seed(["keep.esf", 5]),
  },
  {
    id: "build-then-hit",
    mods: [mixer()],
    expectedRemoval: FAC(4, 5, 6, 7),
    runs: 2,
  },
  {
    id: "concurrent-callers-share-one-build",
    mods: [mixer()],
    expectedRemoval: FAC(4, 5, 6, 7),
    runs: "concurrent",
  },
  {
    id: "prune-keeps-two-newest-others",
    mods: [mixer()],
    expectedRemoval: FAC(4, 5, 6, 7),
    seed: seed(["e1.esf", 1], ["e2.esf", 2], ["e3.esf", 3], ["e4.esf", 4], ["e5.esf", 5], ["x.tmp", 9], ["y.input", 9], ["note.txt", 9]),
  },
  {
    id: "prune-ties-keep-name-order",
    mods: [mixer()],
    expectedRemoval: FAC(4, 5, 6, 7),
    seed: seed(["o.esf", 1], ["t1.esf", 5], ["t2.esf", 5], ["t3.esf", 5], ["n.esf", 6]),
  },
  {
    id: "prune-none-needed",
    mods: [mixer()],
    expectedRemoval: FAC(4, 5, 6, 7),
    seed: seed(["e1.esf", 1]),
  },
];

export interface MixerWorld {
  root: string;
  userData: string;
  cacheDir: string;
  mixerPath: string;
  /** The `sortedMods` / `vanillaMods` of the TypeScript options. */
  sortedMods: Mod[];
  vanillaMods: Mod[];
  /** Parsed-table view of the same packs (what `appData.packsData` holds in the app). */
  packsData: Pack[];
  mixerName: string;
}

const factionsRows = (keys: string[]) => keys.map((key) => ({ key }));

/** Writes the scenario's packs and cache seed under `root` (a fresh temp dir). */
export const buildMixerWorld = async (root: string, scenario: MixerScenario): Promise<MixerWorld> => {
  await initializeAllSchemaForGame("wh3");
  const schemaFor = (name: string) => {
    const versions = DBNameToDBVersions.wh3[name];
    if (!versions?.length) throw new Error(`no schema for ${name}`);
    return versions[0];
  };
  const dataFolder = path.join(root, "game", "data");
  const modFolder = path.join(root, "mods");
  const userData = path.join(root, "userData");
  fs.mkdirSync(dataFolder, { recursive: true });
  fs.mkdirSync(modFolder, { recursive: true });
  const startpos = buildMiniStartpos().inner;

  const writePack = async (filePath: string, mod: MixerModSpec | { keys: string[] }) => {
    const entries: Array<{ name: string; buffer: Buffer }> = [];
    if (mod.keys) entries.push(table(schemaFor, "factions_tables", factionsRows(mod.keys), "data__"));
    const spec = mod as MixerModSpec;
    const wantsStartpos = !spec.noStartposEntry && (spec.startposFile || spec.name?.toLowerCase() === MIXER);
    if (wantsStartpos)
      entries.push({ name: spec.startposEntryName ?? STARTPOS_ENTRY, buffer: startpos });
    if (!entries.length) entries.push({ name: "text\\placeholder.txt", buffer: Buffer.from("x") });
    await writeRawPack(filePath, entries, metadata);
  };

  const mods: Mod[] = [];
  const packsData: Pack[] = [];
  let mixerPath = "";
  let mixerName = MIXER;
  for (const spec of scenario.mods) {
    const filePath = path.join(modFolder, spec.name);
    if (spec.garbage) fs.writeFileSync(filePath, Buffer.from("not a pack at all"));
    else await writePack(filePath, spec);
    fs.utimesSync(filePath, MTIME_SEC, MTIME_SEC);
    if (spec.name.toLowerCase() === MIXER) {
      mixerPath = filePath;
      mixerName = spec.name;
    }
    mods.push({
      name: spec.name,
      humanName: spec.name,
      path: filePath,
      ...(spec.hasStartpos !== undefined ? { hasStartpos: spec.hasStartpos } : {}),
      ...(spec.lastChangedLocal !== undefined ? { lastChangedLocal: spec.lastChangedLocal } : {}),
    } as unknown as Mod);
    packsData.push(fakePack(filePath, spec.name, spec.keys));
  }
  const vanillaPath = path.join(dataFolder, "db.pack");
  await writePack(vanillaPath, { keys: scenario.vanillaKeys ?? [] });
  packsData.push(fakePack(vanillaPath, "db.pack", scenario.vanillaKeys ?? []));

  const cacheDir = path.join(userData, "mixer-startpos");
  if (scenario.seed?.length) {
    fs.mkdirSync(cacheDir, { recursive: true });
    for (const file of scenario.seed) {
      const target = path.join(cacheDir, file.name);
      fs.writeFileSync(target, `seed ${file.name}`);
      fs.utimesSync(target, file.mtimeSec, file.mtimeSec);
    }
  }
  return {
    root,
    userData,
    cacheDir,
    mixerPath,
    sortedMods: mods,
    vanillaMods: [{ name: "db.pack", humanName: "db.pack", path: vanillaPath } as unknown as Mod],
    packsData,
    mixerName,
  };
};

/** `appData.packsData` entry with the `key` rows already parsed (fabricated schema, see `withFabricatedFactionsSchema`). */
const fakePack = (filePath: string, name: string, keys: string[] | undefined): Pack => {
  const row = (key: string) => [
    {
      type: "StringU8",
      fields: [
        { type: "Int16", val: key.length },
        { type: "String", val: key },
      ],
    },
    { type: "Boolean", fields: [{ type: "UInt8", val: 0 }] },
  ];
  return {
    name,
    path: filePath,
    packedFiles: keys
      ? [{ name: `db\\factions_tables\\${name}`, version: 7, schemaFields: keys.flatMap(row) }]
      : [],
    packHeader: {},
    lastChangedLocal: 0,
    size: 0,
    readTables: "all",
  } as unknown as Pack;
};

/** Runs `fn` with a two-column `factions_tables` schema (key, is_rebel) as `fakePack` rows expect. */
export const withFabricatedFactionsSchema = async <T>(fn: () => Promise<T>): Promise<T> => {
  const { default: appData } = await import("../../src/appData");
  const original = DBNameToDBVersions.wh3.factions_tables;
  const previousGame = appData.currentGame;
  asWritable(appData).currentGame = "wh3";
  DBNameToDBVersions.wh3.factions_tables = [
    {
      version: 7,
      fields: [
        { name: "key", field_type: "StringU8" },
        { name: "is_rebel", field_type: "Boolean" },
      ],
    },
  ] as never;
  try {
    return await fn();
  } finally {
    asWritable(appData).currentGame = previousGame;
    if (original) DBNameToDBVersions.wh3.factions_tables = original;
    else delete DBNameToDBVersions.wh3.factions_tables;
  }
};

/** What the scenario's Mixer mod looks like on disk, for the expected cache key. */
export const mixerStat = (world: MixerWorld) => fs.statSync(world.mixerPath);
