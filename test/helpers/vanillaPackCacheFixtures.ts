import {
  buildVanillaPackIndex,
  encodeVanillaPackIndex,
  normalizeVanillaPackPath,
  type VanillaPackFileNames,
  type VanillaPackIndexIdentity,
} from "../../src/vanillaPackIndex/format";
import {
  encodeVanillaPackFilesCache,
  type VanillaCachedPackedFile,
  type VanillaPackFilesCache,
  type VanillaPackFilesCacheEntry,
} from "../../src/vanillaPackFilesCacheFormat";
import type { IndexProbes } from "./vanillaPackCacheParity";

export const indexIdentity: VanillaPackIndexIdentity = {
  game: "wh3",
  dataFolder: "C:\\games\\wh3\\data",
  manifestSize: 12345,
  manifestMtimeMs: 1700000000000.25,
  packCount: 5,
};

/** mulberry32: a seeded PRNG so a failing case can be replayed. */
export const prng = (seed: number) => {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
};

const ASTRAL = "\u{1f600}";
const BMP_HIGH = "\uff61";

/** Hand picked edge cases: case, slashes, non-ASCII, duplicates across packs, a file named like a folder. */
const edgePacks = (): VanillaPackFileNames[] => [
  {
    packName: "data.pack",
    fileNames: [
      "db\\units_tables\\data__",
      "DB/Units_Tables/Other",
      "db\\units_tables\\other",
      "ui\\icons\\Ünïcode.png",
      "ui\\icons\\ÇA.png",
      "ui\\icons\\x.png",
      "ui\\icons",
      "ui\\icons.txt",
      "ui\\İstanbul\\x.png",
      "ui\\ΑΣ\\x.png",
      "ui\\ΑΣ ΑΣ\\y.png",
      "ui\\Σ\\z.png",
      `ui\\${ASTRAL}\\a.png`,
      `ui\\${BMP_HIGH}\\z.png`,
      "script\\campaign\\main.lua",
      "script\\campaign\\Mod\\Shared.LUA",
      "text\\db\\test.loc",
      "audio\\Voice_ÀÉ.WEM",
      "audio\\voice_aé.wem",
      "weird\\\\double.txt",
      "dir\\",
      "\\lead.txt",
      " spaced name \\f.txt",
      "ends.with.dots...",
      "readme.txt",
    ],
  },
  {
    packName: "data_2.pack",
    fileNames: [
      "ui\\icons\\X.PNG",
      "script\\campaign\\main.lua",
      "db\\units_tables\\extra",
      "audio\\new.wem",
      "ß\\straße.txt",
    ],
  },
  { packName: "empty.pack", fileNames: [] },
  {
    packName: "local_en.pack",
    fileNames: [
      ...Array.from({ length: 700 }, (_, i) => `text\\localisation\\en\\file_${i}.loc`),
      ...Array.from({ length: 300 }, (_, i) => `db\\big_tables\\t${String(i).padStart(4, "0")}`),
    ],
  },
  {
    packName: "variants.pack",
    fileNames: [
      "variantmeshes\\variantmeshdefinitions\\a.variantmeshdefinition",
      "variantmeshes\\variantmeshdefinitions\\b.variantmeshdefinition",
      "variantmeshes\\wh_variantmodels\\hu1\\emp\\a.rigid_model_v2",
      "variantmeshes\\wh_variantmodels\\hu1\\emp\\b.rigid_model_v2",
      "db\\units_tables\\data__",
      "ui\\icons\\y.png",
    ],
  },
];

/** A few thousand generated paths in a directory tree, to span many checkpoint chunks and deep folders. */
const generatedPack = (seed: number, files: number): VanillaPackFileNames => {
  const random = prng(seed);
  const pick = <T>(list: T[]) => list[Math.floor(random() * list.length)];
  const roots = ["db", "ui", "script", "text", "variantmeshes", "audio", "animations", "campaign_maps", "Terrain"];
  const words = ["alpha", "Beta", "gamma", "δelta", "épsilon", "zeta", "eta", "Θ", "iota", "kappa", "λ", "mu"];
  const extensions = [".lua", ".png", ".wem", ".txt", ".rigid_model_v2", ".loc", ".DDS", ""];
  const names: string[] = [];
  for (let i = 0; i < files; i++) {
    const depth = 1 + Math.floor(random() * 5);
    const segments = [pick(roots)];
    for (let d = 0; d < depth; d++) segments.push(`${pick(words)}${Math.floor(random() * 12)}`);
    names.push(segments.join(random() < 0.1 ? "/" : "\\") + pick(extensions));
  }
  return { packName: `generated_${seed}.pack`, fileNames: names };
};

export const syntheticPacks = (): VanillaPackFileNames[] => [...edgePacks(), generatedPack(7, 3000)];

export const buildIndexBytes = (
  packs: readonly VanillaPackFileNames[],
  identity: VanillaPackIndexIdentity = indexIdentity,
): Buffer => encodeVanillaPackIndex(buildVanillaPackIndex(identity, packs));

/** Probes derived from the index's own paths: every top-level folder, nested folders, sampled files and searches. */
export const probesFor = (packs: readonly VanillaPackFileNames[], seed = 1, sampleSize = 80): IndexProbes => {
  const random = prng(seed);
  const all = [...new Set(packs.flatMap((p) => p.fileNames.map(normalizeVanillaPackPath)))].sort();
  const folders = new Set<string>();
  for (const path of all) {
    const parts = path.split("\\");
    for (let i = 1; i < parts.length; i++) folders.add(parts.slice(0, i).join("\\"));
  }
  const top = [...folders].filter((f) => !f.includes("\\"));
  const nested = [...folders].filter((f) => f.includes("\\"));
  const sample = <T>(list: T[], n: number) =>
    Array.from({ length: Math.min(n, list.length) }, () => list[Math.floor(random() * list.length)]);

  const sampledFiles = sample(all, sampleSize);
  const files = [
    ...sampledFiles,
    ...sampledFiles.slice(0, 20).map((f) => f.toUpperCase().replaceAll("\\", "/")),
    ...sampledFiles.slice(20, 30).map((f) => `${f}x`),
    "",
    "nothing\\here",
    "ui\\icons",
    "UI/ICONS/X.PNG",
    "ß\\straße.txt",
    "SS\\STRASSE.TXT",
  ];
  const prefixes = [
    "",
    "\\",
    "db",
    "DB/",
    "ui\\ic",
    "ui\\icons\\",
    "ui\\icons",
    ...top,
    ...top.map((f) => `${f}\\`),
    ...sample(nested, 25),
    "nothing",
    "ΑΣ",
    "ui\\ΑΣ",
    "ui\\σ",
    "ui\\İ",
    `ui\\${ASTRAL}`,
    BMP_HIGH,
  ];
  const trees = [
    { prefix: "", offset: 0, limit: 5 },
    { prefix: "", offset: 3, limit: 4 },
    { prefix: "", offset: 0, limit: 1000 },
    { prefix: "", offset: 0, limit: 0 },
    { prefix: "", offset: 50, limit: 10 },
    { prefix: "", offset: -2, limit: 3 },
    { prefix: "", offset: 1.9, limit: 2.9 },
    { prefix: "\\", offset: 0, limit: 10 },
    { prefix: "UI/", offset: 0, limit: 3 },
    { prefix: "ui\\", offset: 1, limit: 2 },
    { prefix: "ui\\icons", offset: 0, limit: 20 },
    { prefix: "ui\\icons\\\\", offset: 0, limit: 20 },
    { prefix: "db", offset: 0, limit: 8, filter: { excludeFilePrefixes: ["db\\"], excludeBranches: ["db"] } },
    {
      prefix: "",
      offset: 0,
      limit: 100,
      filter: { excludeFilePrefixes: ["db\\"], excludeBranches: ["unusedtables", "DB"] },
    },
    { prefix: "", offset: 0, limit: 100, filter: { excludeFilePrefixes: ["", "UI/"] } },
    { prefix: "text", offset: 0, limit: 100, filter: { excludeFilePrefixes: ["text\\db\\"] } },
    ...top.map((prefix) => ({ prefix, offset: 0, limit: 7 })),
    ...top.map((prefix) => ({ prefix, offset: 2, limit: 1000 })),
    ...sample(nested, 20).map((prefix) => ({ prefix, offset: 0, limit: 6 })),
    ...sample(nested, 10).map((prefix) => ({
      prefix: prefix.split("\\").slice(0, 2).join("\\"),
      offset: 1,
      limit: 5,
      filter: { excludeFilePrefixes: [prefix] },
    })),
  ];
  const searches = [
    { query: "tables" },
    { query: "ICONS" },
    { query: "  icons  " },
    { query: "\u00a0a\u00a0" },
    { query: "\ufeffa" },
    { query: "\u0085a" },
    { query: "a" },
    { query: "a", maxResults: 1 },
    { query: "a", maxResults: 7 },
    { query: "a", maxResults: 0 },
    { query: "a", maxResults: -5 },
    { query: "a", maxResults: 3.9 },
    { query: "é" },
    { query: "É" },
    { query: "σ" },
    { query: "ς" },
    { query: "İ" },
    { query: "i̇" },
    { query: ASTRAL },
    { query: ".png" },
    { query: "x.png", filter: { excludeFilePrefixes: ["ui\\icons"] } },
    { query: "\\" },
    { query: "lua" },
    { query: "" },
    { query: "   " },
    { query: "nothing at all" },
    ...sample(all, 8).map((p) => ({ query: p.split("\\").at(-1) as string })),
    ...sample(top, 4).map((query) => ({ query, maxResults: 25 })),
  ];
  const matchings = [
    {},
    { suffixes: [".png"] },
    { suffixes: [".RIGID_MODEL_V2", ".wem"] },
    { prefixes: ["ui\\icons"] },
    { prefixes: ["UI/"], fileNames: ["x.png", "main.lua", "READMEE.txt"] },
    { fileNames: ["readme.txt"] },
    { contains: ["icons", "voice"] },
    { suffixes: [""], prefixes: [""], contains: [""] },
    { contains: ["ΑΣ"] },
  ];
  const packPaths = packs
    .map((p) => `C:\\game\\data\\${p.packName}`)
    .concat(["C:\\mods\\my_mod.pack", "C:/game/data/Data.pack"]);
  return {
    files,
    prefixes,
    trees,
    searches,
    matchings,
    select: {
      files: [...sampledFiles.slice(0, 12), "nothing\\here", "ui\\icons\\y.png"],
      prefixes: ["db\\units_tables\\", "ui", "nothing"],
      packPaths,
      vanillaPackNames: packs.map((p) => p.packName.toLowerCase()).filter((_, i) => i % 5 !== 2),
    },
  };
};

// -------------------------------------------------------------------------------------------------- WVFC

export const packedFiles = (
  names: readonly string[],
  firstStart: number,
  sizeOf: (index: number) => number = (i) => (i * 37) % 1000,
): VanillaCachedPackedFile[] => {
  let start = firstStart;
  return names.map((name, index) => {
    const file_size = sizeOf(index);
    const file = { name, file_size, start_pos: start, is_compressed: index % 3 === 0 };
    start += file_size;
    return file;
  });
};

export const expandedEntry = (
  files: VanillaCachedPackedFile[],
  extra: Partial<VanillaPackFilesCacheEntry> = {},
  header: Partial<NonNullable<VanillaPackFilesCacheEntry["packHeader"]>> = {},
): VanillaPackFilesCacheEntry => ({
  size: 123456789,
  lastChangedLocal: 1720000000123.5,
  packedFiles: files,
  packHeader: {
    header: Buffer.from("PFH5"),
    byteMask: 0x41,
    refFileCount: 2,
    pack_file_index_size: 17,
    pack_file_count: files.length,
    header_buffer: Buffer.from([1, 2, 3, 4, 255, 0]),
    ...header,
  },
  dependencyPacks: ["data.pack", "models.pack"],
  ...extra,
});

/** Records with every shape the encoder writes. Pack paths are unique object keys, as the TypeScript store has them. */
export const syntheticFilesCache = (): VanillaPackFilesCache => {
  const random = prng(11);
  const generated = Array.from(
    { length: 4000 },
    (_, i) => `models\\${Math.floor(random() * 50)}\\part_${i}.rigid_model_v2`,
  ).sort();
  const names = [
    "audio\\a.wem",
    "audio\\B.WEM",
    "db\\table\\x",
    "ui\\Ünï.png",
    "ui\\Ünï2.png",
    `ui\\${ASTRAL}x`,
    `ui\\${ASTRAL}y`,
    `ui\\${BMP_HIGH}`,
    "z",
  ];
  return {
    version: 4,
    entries: {
      "C:\\game\\data\\data.pack": expandedEntry(packedFiles(names, 100)),
      "C:\\game\\data\\big.pack": expandedEntry(packedFiles(generated, 0), {
        size: 4_000_000_000,
        lastChangedLocal: 0,
      }),
      "C:\\game\\data\\empty.pack": expandedEntry(
        [],
        { size: 0, lastChangedLocal: -0 },
        { header: Buffer.alloc(0), header_buffer: Buffer.alloc(0) },
      ),
      "C:\\game\\data\\huge_offsets.pack": expandedEntry(
        packedFiles(["a", "b", "c"], 5_000_000_000, (i) => [0xffffffff, 0, 1][i]),
        { size: Number.MAX_SAFE_INTEGER, lastChangedLocal: 5e-324 },
      ),
      "C:\\game\\data\\wem_only.pack": expandedEntry(packedFiles(["a.wem", "b.WEM", "c.wEm"], 7), {
        dependencyPacks: [],
      }),
      "C:\\game\\data\\neg_mask.pack": expandedEntry(
        packedFiles(["q"], 1),
        { lastChangedLocal: 1e308 },
        { byteMask: -1, header: Buffer.from("x".repeat(1024)) },
      ),
      "C:\\mods\\legacy.pack": {
        size: 42,
        lastChangedLocal: 1720000000999,
        packedFileNames: ["db\\a", "db\\alphabet", `db\\${ASTRAL}`, "script\\x.lua"],
      },
      "C:\\mods\\legacy_empty.pack": { size: 1, lastChangedLocal: 2, packedFileNames: [] },
      "12": { size: 9, lastChangedLocal: 9, packedFileNames: ["numeric key"] },
      "C:\\Üñïcode\\pack.pack": expandedEntry(packedFiles(["é"], 3), { dependencyPacks: ["ü.pack", ""] }),
    },
  };
};

export const buildFilesCacheBytes = (cache: VanillaPackFilesCache = syntheticFilesCache()): Buffer =>
  encodeVanillaPackFilesCache(cache);
