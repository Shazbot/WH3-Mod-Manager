import * as fs from "node:fs";
import * as nodePath from "node:path";

import appData from "../../../src/appData";
import { createModdingFolderPacks, replaceEnabledModsWithGeneratedPacks } from "../../../src/moddingFolderPacks";
import { readPack, writePack } from "../../../src/packFileSerializer";
import type { DBVersion } from "../../../src/packFileTypes";
import {
  makeTempRoot,
  materialize,
  normalizeRoot,
  normalizeRootPaths,
  removeTempRoot,
  sha256,
  writeTree,
  type ContentSpec,
} from "./common";
import { SCHEMA_SETS, toDbVersion } from "./rpfmTsv";

interface ModdingCase {
  id: string;
  note?: string;
  game?: string;
  /** Files under <root>/data/modding, forward-slash paths. */
  files: Array<{ path: string; content: ContentSpec }>;
  dirs?: string[];
  /** Do not create the modding folder at all. */
  noModdingFolder?: boolean;
  /** The modding path is a plain file. */
  moddingPathIsFile?: boolean;
  /** Enabled mods backed by a pack written from these raw files. */
  enabledMods?: Array<{ name: string; files: Array<{ name: string; content: ContentSpec }>; missingOnDisk?: boolean }>;
  /** Files pre-existing in the output folder. */
  outputFiles?: Array<{ path: string; content: ContentSpec }>;
  schemas?: keyof typeof SCHEMA_SETS;
  changes?: Array<{ field: string; decision: string }>;
}

const f = (path: string, content: ContentSpec = "x") => ({ path, content });
const TSV_ALL_HEADER = "key\tamount\tenabled\tratio\topt\tbig\tsmall\tcolour\tprecise\ttitle";
const tsvAll = (meta: string, ...rows: string[]) => [TSV_ALL_HEADER, meta, ...rows].join("\n");
const ALL_META = "#example_tables;3;db/example_tables/data__";

const CASES: ModdingCase[] = [
  {
    id: "new-pack-from-folder-skips-backups",
    files: [
      f("LooseMod/script/main.lua", "return 7"),
      f("LooseMod/whmm_backups/ignored.lua", "ignored"),
      f("LooseMod/readme.txt", "hello"),
    ],
  },
  {
    id: "game-header-follows-current-game",
    game: "wh2",
    files: [f("G/a.txt", "a")],
  },
  {
    id: "folder-name-suffix-rules",
    files: [
      f("Plain/a.txt"),
      f("Has.pack/b.txt"),
      f("Upper.PACK/c.txt"),
      f("dotted.name/d.txt"),
      f("pack/e.txt"),
      f("x.packs/f.txt"),
    ],
  },
  {
    id: "folders-processed-in-sorted-order-with-mixed-case",
    files: [
      f("b_mod/a.txt"),
      f("A_mod/a.txt"),
      f("a2_mod/a.txt"),
      f("B2_mod/a.txt"),
      f("10_mod/a.txt"),
      f("9_mod/a.txt"),
      f("_u/a.txt"),
    ],
  },
  {
    id: "entries-are-sorted-in-a-new-pack",
    files: [
      f("Sorted/B.txt"),
      f("Sorted/a.txt"),
      f("Sorted/_x"),
      f("Sorted/10"),
      f("Sorted/9"),
      f("Sorted/é.txt"),
      f("Sorted/z/deep/er.txt"),
      f("Sorted/Z.txt"),
      f("Sorted/sub/B"),
      f("Sorted/sub.txt"),
    ],
    changes: [{ field: "expect.packs[].entries", decision: "D-COLLATION" }],
  },
  {
    id: "binary-and-empty-files",
    files: [
      f("Bin/all.bin", { base64: Buffer.from(Array.from({ length: 256 }, (_, i) => i)).toString("base64") }),
      f("Bin/empty.dat", ""),
      f("Bin/big.txt", { repeat: "0123456789abcdef", count: 20000 }),
    ],
  },
  {
    id: "unicode-and-spaces-in-names",
    files: [f("Ünï mod/dir with space/fïle é.txt", "ü"), f("Ünï mod/日本語.txt", "jp")],
  },
  {
    id: "empty-folders-and-backup-only-folders-produce-no-pack",
    files: [f("OnlyBackups/whmm_backups/x.txt"), f("Real/a.txt")],
    dirs: ["Empty", "NestedEmpty/a/b", "whmm_backups"],
  },
  {
    id: "top-level-backups-folder-and-loose-files-ignored",
    files: [f("loose.txt"), f("whmm_backups/y.txt"), f("Real/a.txt")],
  },
  {
    id: "all-folders-empty-still-creates-output-folder",
    files: [],
    dirs: ["Empty1", "Empty2"],
  },
  {
    id: "no-folders-does-not-create-the-output-folder",
    files: [f("loose.txt")],
  },
  { id: "modding-folder-missing-returns-nothing", files: [], noModdingFolder: true },
  {
    id: "modding-path-is-a-file-throws",
    files: [],
    moddingPathIsFile: true,
    changes: [{ field: "expect.error", decision: "D-LOG-TEXT" }],
  },
  {
    id: "duplicate-pack-names-case-insensitive-throws-after-earlier-folders-written",
    note: "Folders are processed in order; packs written before the duplicate stay on disk.",
    files: [f("Alpha/a.txt"), f("Foo.pack/a.txt"), f("foo/b.txt"), f("Zeta/a.txt")],
  },
  {
    id: "duplicate-pack-names-even-when-the-second-folder-is-empty",
    note: "The duplicate check records the name before the empty-folder skip, so an empty folder still collides with a pack name written earlier (here foo sorts first).",
    files: [f("foo/b.txt")],
    dirs: ["Foo.pack"],
  },
  {
    id: "output-folder-keeps-unrelated-and-stale-files",
    files: [f("Fresh/a.txt", "new")],
    outputFiles: [
      f("Stale.pack", "old pack"),
      f("Fresh.pack", "garbage that will be replaced"),
      f("notes.txt", "keep"),
    ],
  },
  {
    id: "rpfm-tsv-converted-to-db-table",
    files: [
      f(
        "Tables/db/example_tables/data.tsv",
        tsvAll(
          ALL_META,
          "alpha\t12\ttrue\t1.5\topt\t10\t-7\t65280\t3.25\tTitle é",
          "beta\t1\tfalse\t0\t\t0\t0\t0\t0\t",
        ),
      ),
      f("Tables/readme.txt", "r"),
    ],
  },
  {
    id: "rpfm-tsv-metadata-name-and-loc",
    files: [
      f("T2/anything/else.tsv", tsvAll("#example_tables;3;db/example_tables/renamed__", "row\t1")),
      f("T2/text/loc_in.TSV", ["key\ttext\ttooltip", "#Loc;1;text/db/mod.loc", "k\tv\ttrue"].join("\r\n") + "\r\n"),
      f("T2/db/other_tables/fallback.tsv", ["id", "#other_tables;1;", "one", "two"].join("\n")),
    ],
  },
  {
    id: "tsv-without-usable-metadata-stays-a-raw-file",
    files: [
      f("RawTsv/plain.tsv", "a\tb\n1\t2\n"),
      f("RawTsv/oneline.tsv", "header only"),
      f("RawTsv/twopart.tsv", "a\t b\n#example_tables;3\nrow\n"),
      f("RawTsv/hashonly.tsv", "a\n#\nrow\n"),
      f("RawTsv/notsv.txt", "a\n#example_tables;3;db/example_tables/x__\n"),
    ],
  },
  {
    id: "tsv-schema-lookup-is-lazy-and-shared",
    note: "getTableSchemas is called once, only when the first converting TSV is reached.",
    files: [
      f("Lazy/a/one.tsv", tsvAll(ALL_META.replace("data__", "one__"), "a\t1")),
      f("Lazy/b/two.tsv", tsvAll(ALL_META.replace("data__", "two__"), "b\t2")),
      f("Other/c.txt", "c"),
    ],
  },
  {
    id: "tsv-no-schema-for-table-throws-with-disk-path",
    files: [f("Bad/db/example_tables/data.tsv", tsvAll(ALL_META, "a\t1"))],
    schemas: "empty",
  },
  {
    id: "tsv-column-mismatch-throws-with-disk-path",
    files: [f("Bad2/x.tsv", ["key\tbogus", ALL_META, "a\t1"].join("\n"))],
  },
  {
    id: "tsv-invalid-metadata-throws",
    files: [f("Bad3/x.tsv", ["key", "#example_tables;abc;db/example_tables/x__", "a"].join("\n"))],
  },
  {
    id: "tsv-overflowing-cell-converts-but-the-pack-write-throws",
    changes: [{ field: "expect.error", decision: "TS-ODDITY-NODE-RANGE-ERROR-TEXT" }],
    files: [f("Bad4/x.tsv", tsvAll(ALL_META, "a\t2147483648\ttrue\t0\t\t0\t0\t0\t0\t"))],
  },
  {
    id: "tsv-and-raw-file-map-to-the-same-packed-name-throws",
    note: "A converted TSV and a raw file whose names differ only by case collide.",
    files: [
      f("Dup/db/example_tables/data__", "raw"),
      f("Dup/other/x.tsv", tsvAll("#example_tables;3;db/example_tables/DATA__", "a\t1")),
    ],
  },
  {
    id: "two-tsv-with-the-same-metadata-name-throw",
    files: [f("Dup2/a.tsv", tsvAll(ALL_META, "a\t1")), f("Dup2/b.tsv", tsvAll(ALL_META, "b\t2"))],
  },
  {
    id: "enabled-mod-with-the-same-name-is-appended-to-and-duplicates-replaced",
    note: "Append path: existing entries keep their order, replaced entries take the new content, new entries follow in folder order.",
    files: [
      f("base.pack/script/shared.lua", "folder version"),
      f("base.pack/script/new_b.lua", "nb"),
      f("base.pack/script/new_a.lua", "na"),
      f("base.pack/ui/Case.txt", "folder case"),
    ],
    enabledMods: [
      {
        name: "base.pack",
        files: [
          { name: "script\\shared.lua", content: "enabled version" },
          { name: "script\\keep.lua", content: "keep me" },
          { name: "ui\\case.txt", content: "enabled case" },
          { name: "zz\\last.txt", content: "last" },
        ],
      },
    ],
    changes: [{ field: "expect.packs[].entries", decision: "D-APPEND-ORDER" }],
  },
  {
    id: "enabled-mod-match-is-exact-on-the-pack-name",
    note: "Folder 'Base' makes Base.pack; the enabled mod is base.pack, so no merge happens.",
    files: [f("Base/script/shared.lua", "folder")],
    enabledMods: [{ name: "base.pack", files: [{ name: "script\\keep.lua", content: "keep me" }] }],
  },
  {
    id: "enabled-mod-matches-folder-without-pack-suffix",
    files: [f("merged/a.txt", "from folder")],
    enabledMods: [{ name: "merged.pack", files: [{ name: "b.txt", content: "from mod" }] }],
  },
  {
    id: "enabled-mod-first-match-wins",
    files: [f("twin.pack/a.txt", "folder")],
    enabledMods: [
      { name: "twin.pack", files: [{ name: "first.txt", content: "first" }] },
      { name: "twin.pack", files: [{ name: "second.txt", content: "second" }] },
    ],
  },
  {
    id: "enabled-mod-with-tsv-conversion-merge",
    files: [f("tabled.pack/db/example_tables/data__.tsv", tsvAll(ALL_META, "new\t1"))],
    enabledMods: [
      {
        name: "tabled.pack",
        files: [
          { name: "db\\example_tables\\data__", content: "old table bytes" },
          { name: "other.txt", content: "o" },
        ],
      },
    ],
  },
  {
    id: "enabled-mod-source-pack-missing-throws",
    files: [f("ghost.pack/a.txt")],
    enabledMods: [{ name: "ghost.pack", files: [], missingOnDisk: true }],
    changes: [{ field: "expect.error", decision: "D-LOG-TEXT" }],
  },
  {
    id: "enabled-mod-ignored-when-the-folder-is-empty",
    files: [],
    dirs: ["idle.pack"],
    enabledMods: [{ name: "idle.pack", files: [{ name: "a.txt", content: "a" }] }],
  },
];

const listOutput = (outputPath: string, root: string) => {
  if (!fs.existsSync(outputPath)) return null;
  return fs
    .readdirSync(outputPath)
    .sort()
    .map((name) => {
      const full = nodePath.join(outputPath, name);
      const data = fs.readFileSync(full);
      return { name, size: data.length, sha256: sha256(data), path: normalizeRoot(full, root) };
    });
};

const entriesOf = async (packPath: string, root: string) => {
  try {
    const pack = await readPack(packPath, { skipParsingTables: true });
    return pack.packedFiles.map((file) => ({ name: file.name, size: file.file_size }));
  } catch (error) {
    return { notAPack: normalizeRootPaths(error instanceof Error ? error.message : String(error), root) };
  }
};

const runCase = async (c: ModdingCase) => {
  const root = makeTempRoot("whmm-s24-modding");
  const previousGame = appData.currentGame;
  appData.currentGame = (c.game ?? "wh3") as never;
  try {
    const moddingPath = nodePath.join(root, "data", "modding");
    const outputPath = nodePath.join(root, "whmm_modding");
    if (c.moddingPathIsFile) {
      fs.mkdirSync(nodePath.dirname(moddingPath), { recursive: true });
      fs.writeFileSync(moddingPath, "not a folder");
    } else if (!c.noModdingFolder) {
      fs.mkdirSync(moddingPath, { recursive: true });
      writeTree(moddingPath, {
        files: c.files.map((file) => ({ path: file.path, content: file.content })),
        dirs: c.dirs,
      });
    }
    if (c.outputFiles)
      writeTree(outputPath, { files: c.outputFiles.map((file) => ({ path: file.path, content: file.content })) });

    const enabledMods = [] as Mod[];
    for (const spec of c.enabledMods ?? []) {
      const packPath = nodePath.join(root, "sources", `${enabledMods.length}_${spec.name}`);
      fs.mkdirSync(nodePath.dirname(packPath), { recursive: true });
      if (!spec.missingOnDisk) {
        await writePack(
          spec.files.map((file) => {
            const buffer = materialize(file.content);
            return { name: file.name, buffer, file_size: buffer.length };
          }),
          packPath,
        );
      }
      enabledMods.push({ name: spec.name, path: packPath, humanName: spec.name } as Mod);
    }

    let schemaReads = 0;
    const schemas = Object.fromEntries(
      Object.entries(SCHEMA_SETS[c.schemas ?? "main"]).map(([table, versions]) => [table, versions.map(toDbVersion)]),
    ) as Record<string, DBVersion[]>;
    const outcome: { results?: unknown; error?: string } = {};
    try {
      const results = await createModdingFolderPacks(
        moddingPath,
        outputPath,
        enabledMods,
        readPack,
        writePack,
        async () => {
          schemaReads++;
          return schemas;
        },
      );
      outcome.results = results.map((result) => ({
        folderName: nodePath.basename(result.folderPath),
        packName: result.packName,
        packPath: normalizeRoot(result.packPath, root),
        sourceModName: result.sourceMod ? result.sourceMod.name : null,
        sourceModIndex: result.sourceMod ? enabledMods.indexOf(result.sourceMod) : null,
      }));
    } catch (error) {
      outcome.error = normalizeRootPaths(error instanceof Error ? error.message : String(error), root);
    }
    const outputs = listOutput(outputPath, root);
    const packs = [];
    for (const out of outputs ?? []) {
      if (!out.name.toLowerCase().endsWith(".pack")) continue;
      packs.push({ ...out, entries: await entriesOf(nodePath.join(outputPath, out.name), root) });
    }
    return { ...outcome, schemaReads, outputFolderExists: outputs !== null, outputs, packs };
  } finally {
    appData.currentGame = previousGame;
    removeTempRoot(root);
  }
};

const MOD_CASES: Array<{
  id: string;
  enabled: Array<{ name: string; loadOrder?: number }>;
  generated: Array<{ name: string; loadOrder?: number }>;
}> = [
  { id: "no-overlap", enabled: [{ name: "b.pack" }, { name: "a.pack" }], generated: [{ name: "gen.pack" }] },
  {
    id: "generated-replaces-same-name",
    enabled: [{ name: "a.pack" }, { name: "gen.pack", loadOrder: 0 }],
    generated: [{ name: "gen.pack" }],
  },
  {
    id: "load-order-of-the-generated-mod-wins",
    enabled: [{ name: "a.pack" }, { name: "c.pack" }],
    generated: [{ name: "gen.pack", loadOrder: 0 }],
  },
  {
    id: "manual-load-orders-interleave",
    enabled: [{ name: "a.pack", loadOrder: 2 }, { name: "b.pack" }, { name: "c.pack", loadOrder: 0 }],
    generated: [{ name: "d.pack" }, { name: "e.pack", loadOrder: 1 }],
  },
  { id: "case-is-exact-for-replacement", enabled: [{ name: "Gen.pack" }], generated: [{ name: "gen.pack" }] },
  {
    id: "name-sort-is-collator-order",
    enabled: [{ name: "B.pack" }, { name: "a.pack" }, { name: "10.pack" }, { name: "9.pack" }, { name: "_x.pack" }],
    generated: [{ name: "A.pack" }],
  },
  { id: "empty-inputs", enabled: [], generated: [] },
  { id: "generated-only", enabled: [], generated: [{ name: "z.pack" }, { name: "y.pack" }] },
];

export const buildModdingPacksFixture = async () => {
  const cases = [];
  for (const spec of CASES) {
    const first = await runCase(spec);
    const second = await runCase(spec);
    if (JSON.stringify(first) !== JSON.stringify(second))
      throw new Error(`modding case ${spec.id} is not deterministic`);
    cases.push({ ...spec, schemas: spec.schemas ?? "main", expect: first });
  }
  const replaceCases = MOD_CASES.map((spec) => {
    const asMods = (list: typeof spec.enabled) => list.map((entry) => ({ ...entry }) as Mod);
    const result = replaceEnabledModsWithGeneratedPacks(asMods(spec.enabled), asMods(spec.generated));
    return { ...spec, expect: result.map((mod) => mod.name) };
  });
  return {
    schema: "s24-modding-packs/1",
    notes: [
      "files/dirs: tree under <root>/data/modding; output goes to <root>/whmm_modding. enabledMods are packs written from raw files before the run (name = the Mod name).",
      "expect.results: what createModdingFolderPacks resolved (folderName, packName, normalized packPath, matched enabled mod). expect.error replaces it when the call threw.",
      "expect.outputs: every file in the output folder (sha256 of its bytes). expect.packs: the .pack files with their entry names/sizes via readPack(skipParsingTables).",
      "schemas names a schema set from the RPFM TSV fixture (schemaSets). game is appData.currentGame, which sets the pack header game.",
      "Pack bytes come from the real addon-backed writer with no compression (is_compressed false). Each case runs twice and must be byte-identical.",
      "replaceEnabled: replaceEnabledModsWithGeneratedPacks over Mod-like {name, loadOrder} objects; expect is the resulting name order. This stays TS glue (S24 audit).",
    ],
    cases,
    replaceEnabled: replaceCases,
  };
};
