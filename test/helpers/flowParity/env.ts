import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";

import appData from "../../../src/appData";
import {
  DBNameToDBVersions,
  gameToDBFieldsReferencedBy,
  gameToDBFieldsThatReference,
  gameToReferences,
} from "../../../src/schema";

import type { DBVersion } from "../../../src/packFileTypes";
import type { FlowParityEnvironment } from "./types";
import { writableAppData } from "../writableAppData";

import { asWritable } from "../writableAppData";
/** The reference graphs schema.ts builds lazily and keeps per process: a fixture must see the ones of its own schemas. */
const resetReferenceGraphs = () => {
  for (const graph of [gameToReferences, gameToDBFieldsThatReference, gameToDBFieldsReferencedBy]) {
    for (const key of Object.keys(graph.wh3)) delete (graph.wh3 as Record<string, unknown>)[key];
  }
};

export interface FlowParityRoots {
  /** The temp root: `<TMP>` in goldens. */
  root: string;
  /** `<GAME>`: outputs only, plus vanilla stand-ins in `data\`. */
  gamePath: string;
  dataFolder: string;
  /** Copied mod packs. Inside `<TMP>`, outside `<GAME>`, so a snapshot of `<GAME>` shows only what a flow wrote. */
  modsFolder: string;
  modPath: (name: string) => string;
  dispose: () => Promise<void>;
}

type Snapshot = {
  currentGame: typeof appData.currentGame;
  gamePath: string | undefined;
  dataFolder: string | undefined;
  enabledMods: typeof appData.enabledMods;
  allMods: typeof appData.allMods;
  allVanillaPackNames: Set<string>;
  moddersPrefix: string;
  schemas: Map<string, DBVersion[] | undefined>;
};

/**
 * Creates the temp game folder and points `appData` and the schema table at it. `files` holds the binary inputs by
 * path relative to the fixture folder (`packs/<name>`, `data/<name>`). `dispose` restores everything.
 */
export const createFlowRoots = async (
  environment: FlowParityEnvironment,
  files: Record<string, Buffer>,
): Promise<FlowParityRoots> => {
  const root = await mkdtemp(path.join(tmpdir(), "whmm-flowparity-"));
  const gamePath = path.join(root, "game");
  const dataFolder = path.join(gamePath, "data");
  const modsFolder = path.join(root, "mods");
  await mkdir(dataFolder, { recursive: true });
  await mkdir(modsFolder, { recursive: true });

  const copy = async (fixturePath: string, target: string) => {
    const buffer = files[fixturePath];
    if (!buffer) throw new Error(`Fixture file ${fixturePath} is missing`);
    await writeFile(target, buffer);
  };
  for (const name of environment.modPacks) await copy(`packs/${name}`, path.join(modsFolder, name));
  for (const name of [...(environment.dataPacks ?? []), ...(environment.dataModPacks ?? [])]) {
    await copy(`data/${name}`, path.join(dataFolder, name));
  }
  for (const [relative, fixturePath] of Object.entries(environment.seedFiles ?? {})) {
    const target = path.join(gamePath, ...relative.split("/"));
    await mkdir(path.dirname(target), { recursive: true });
    await copy(fixturePath, target);
  }
  for (const [relative, text] of Object.entries(environment.gameFiles ?? {})) {
    const target = path.join(gamePath, ...relative.split("/"));
    await mkdir(path.dirname(target), { recursive: true });
    await writeFile(target, text, "utf8");
  }

  const dataMods = new Set(environment.dataModPacks ?? []);
  const modPath = (name: string) => path.join(dataMods.has(name) ? dataFolder : modsFolder, name);
  const toMods = (names: string[]) => names.map((name) => ({ name, path: modPath(name) }));
  const folders = appData.gamesToGameFolderPaths.wh3;
  const previous: Snapshot = {
    currentGame: appData.currentGame,
    gamePath: folders.gamePath,
    dataFolder: folders.dataFolder,
    enabledMods: appData.enabledMods,
    allMods: appData.allMods,
    allVanillaPackNames: appData.allVanillaPackNames,
    moddersPrefix: appData.moddersPrefix,
    schemas: new Map(),
  };
  writableAppData().currentGame = "wh3";
  folders.gamePath = gamePath;
  folders.dataFolder = dataFolder;
  asWritable(appData).enabledMods = toMods(
    environment.enabledMods ?? [...environment.modPacks, ...(environment.dataModPacks ?? [])],
  ) as any;
  asWritable(appData).allMods = toMods(
    environment.allMods ?? [...environment.modPacks, ...(environment.dataModPacks ?? [])],
  ) as any;
  asWritable(appData).allVanillaPackNames = new Set(environment.vanillaPackNames ?? []);
  writableAppData().moddersPrefix = environment.moddersPrefix ?? "";
  for (const [table, versions] of Object.entries(environment.schemas)) {
    previous.schemas.set(table, DBNameToDBVersions.wh3[table]);
    DBNameToDBVersions.wh3[table] = versions;
  }
  resetReferenceGraphs();

  return {
    root,
    gamePath,
    dataFolder,
    modsFolder,
    modPath,
    dispose: async () => {
      writableAppData().currentGame = previous.currentGame;
      folders.gamePath = previous.gamePath;
      folders.dataFolder = previous.dataFolder;
      asWritable(appData).enabledMods = previous.enabledMods;
      asWritable(appData).allMods = previous.allMods;
      asWritable(appData).allVanillaPackNames = previous.allVanillaPackNames;
      writableAppData().moddersPrefix = previous.moddersPrefix;
      for (const [table, versions] of previous.schemas) {
        if (versions) DBNameToDBVersions.wh3[table] = versions;
        else delete DBNameToDBVersions.wh3[table];
      }
      resetReferenceGraphs();
      await rm(root, { recursive: true, force: true });
    },
  };
};
