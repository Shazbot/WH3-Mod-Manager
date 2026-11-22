// Loads the same pack set as test/modCompat/profileMissingRefs.node.test.ts (a real compat run).
// Read-only against the game and workshop folders.
import * as fs from "node:fs";
import * as path from "node:path";
import appData from "../../src/appData";
import { readPack, getDBVersion } from "../../src/packFileSerializer";
import { gameToDBFieldsThatReference, initializeAllSchemaForGame } from "../../src/schema";
import { parseLiveDBTablePath } from "../../src/utility/packFileHelpers";
import type { Pack } from "../../src/packFileTypes";

const env = process.env;
export const GAME_DIR = env.WHMM_GAME_DIR ?? "K:\\SteamLibrary\\steamapps\\common\\Total War WARHAMMER III";
const WORKSHOP = "K:\\SteamLibrary\\steamapps\\workshop\\content\\1142710";
export const DEFAULT_MODS = [
  `${GAME_DIR}\\data\\!b_mixer.pack`,
  `${GAME_DIR}\\data\\pj_console.pack`,
  `${GAME_DIR}\\data\\pj_loadfile.pack`,
  `${WORKSHOP}\\2825728189\\ab_unwashed_masses.pack`,
  `${WORKSHOP}\\2873961274\\ovn_albion.pack`,
  `${WORKSHOP}\\2878423760\\!ak_kraka3.pack`,
  `${WORKSHOP}\\2899955636\\ovn_fimir.pack`,
  `${WORKSHOP}\\2927296206\\!ak_teb3.pack`,
  `${WORKSHOP}\\2927955021\\groovy_mct.pack`,
  `${WORKSHOP}\\3016830682\\ovn_dread_king.pack`,
  `${WORKSHOP}\\3030996759\\!scm_marienburg.pack`,
  `${WORKSHOP}\\3134922105\\ovn_araby.pack`,
  `${WORKSHOP}\\3149445431\\!audio_mixer.pack`,
  `${WORKSHOP}\\3236566964\\!scm_totn.pack`,
];

export interface LoadedCompatPacks {
  packsData: Pack[];
  modPacks: Pack[];
  vanillaPacks: Pack[];
  /** Puts back the transient `text` that findPackTableReferencesOptimized drops. */
  restoreText: () => void;
  modPaths: string[];
}

export async function loadCompatPacks(say: (line: string) => void = () => undefined): Promise<LoadedCompatPacks> {
  const dataFolder = path.join(GAME_DIR, "data");
  appData.currentGame = "wh3";
  appData.gamesToGameFolderPaths = {
    ...appData.gamesToGameFolderPaths,
    wh3: { gamePath: GAME_DIR, dataFolder, contentFolder: WORKSHOP },
  } as never;
  await initializeAllSchemaForGame("wh3");

  const manifest = fs.readFileSync(path.join(dataFolder, "manifest.txt"), "utf8");
  const allVanillaPackNames = new Set(
    manifest
      .split("\n")
      .map((line) => line.match(/([^\s]+)/)?.[1])
      .filter((name): name is string => !!name && name.endsWith(".pack")),
  );
  appData.allVanillaPackNames = allVanillaPackNames;
  const vanillaPackPaths = [...allVanillaPackNames]
    .filter((n) => n.startsWith("local_en") || (!n.startsWith("audio_") && !n.startsWith("local_")))
    .map((n) => path.join(dataFolder, n))
    .toSorted((a, b) => a.localeCompare(b))
    .filter((p) => fs.existsSync(p));

  const modPaths = (env.WHMM_PROFILE_MODS ? env.WHMM_PROFILE_MODS.split(";") : DEFAULT_MODS).filter((p) => {
    const ok = fs.existsSync(p);
    if (!ok) say(`MISSING MOD (skipped): ${p}`);
    return ok;
  });

  const modPacks: Pack[] = [];
  for (const p of modPaths) modPacks.push(await readPack(p, { skipParsingTables: false, readScripts: true }));
  const vanillaPacks: Pack[] = [];
  for (const p of vanillaPackPaths) {
    vanillaPacks.push(await readPack(p, { skipParsingTables: true, skipVanillaIndexCache: true }));
  }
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
  ].sort();

  const refs = gameToDBFieldsThatReference.wh3;
  const vanillaDbNames = new Set(appData.vanillaPacksDBFileNames);
  const referencedTables = new Set<string>();
  for (const pack of modPacks) {
    for (const f of pack.packedFiles) {
      if (!f.schemaFields) continue;
      const tableName = parseLiveDBTablePath(f.name)?.dbName;
      const dbVersion = tableName ? getDBVersion(f) : undefined;
      const tableRefs = tableName ? refs[tableName] : undefined;
      if (!dbVersion || !tableRefs) continue;
      for (const field of dbVersion.fields) {
        const target = tableRefs[field.name]?.[0];
        if (target && vanillaDbNames.has(target)) referencedTables.add(target);
      }
    }
  }
  const tablePathsByPack = new Map<string, string[]>();
  for (const pack of vanillaPacks) {
    for (const f of pack.packedFiles) {
      const tableName = parseLiveDBTablePath(f.name)?.dbName;
      if (tableName && referencedTables.has(tableName)) {
        const prefixes = tablePathsByPack.get(pack.path) ?? [];
        const prefix = `db\\${tableName}\\`;
        if (!prefixes.includes(prefix)) prefixes.push(prefix);
        tablePathsByPack.set(pack.path, prefixes);
      }
    }
  }
  for (const [packPath, tablesToRead] of tablePathsByPack) {
    const parsed = await readPack(packPath, { skipParsingTables: false, tablesToRead, skipVanillaIndexCache: true });
    vanillaPacks[vanillaPacks.findIndex((p) => p.path === packPath)] = parsed;
  }
  appData.vanillaPacks = vanillaPacks;

  const dummy = {
    name: "__profile_sentinel.pack",
    path: "__profile_sentinel.pack",
    packedFiles: [],
    packHeader: undefined as never,
    lastChangedLocal: 0,
    size: 0,
    readTables: [],
    dependencyPacks: [],
  } as unknown as Pack;
  const packsData: Pack[] = [...modPacks, ...vanillaPacks, dummy];

  const originalText = new Map<{ text?: string }, string>();
  for (const pack of packsData) for (const f of pack.packedFiles) if (f.text) originalText.set(f, f.text);
  const restoreText = () => {
    for (const [f, text] of originalText) f.text = text;
  };
  return { packsData, modPacks, vanillaPacks, restoreText, modPaths };
}
