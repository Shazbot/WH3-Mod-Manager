// Opt-in profiling harness for findPackTableReferencesOptimized. Skipped unless WHMM_PROFILE=1.
// Read-only against the game/workshop folders. Writes only to WHMM_PROFILE_OUT (or the OS temp dir).
//
//   WHMM_PROFILE=1 WHMM_PROFILE_OUT=<dir> [WHMM_PROFILE_MODS=<;-separated pack paths>] vitest run <this file>
import * as fs from "fs";
import * as os from "os";
import * as path from "path";
import { Session } from "node:inspector";
import { describe, it, vi } from "vitest";

const env = process.env;

const { phase, timed } = vi.hoisted(() => {
  const phase = {
    timing: false,
    ms: {} as Record<string, number>,
    calls: {} as Record<string, number>,
    resolveKeyValueCalls: 0,
    resolveKeyValueCallsInRegistry: 0,
  };
  const timed = <A extends unknown[], R>(name: string, fn: (...args: A) => R) =>
    ((...args: A): R => {
      if (!phase.timing) return fn(...args);
      const rkvBefore = phase.resolveKeyValueCalls;
      const start = performance.now();
      try {
        return fn(...args);
      } finally {
        phase.ms[name] = (phase.ms[name] ?? 0) + (performance.now() - start);
        phase.calls[name] = (phase.calls[name] ?? 0) + 1;
        if (name === "appendToUniqueIdKeysRegistry") {
          phase.resolveKeyValueCallsInRegistry += phase.resolveKeyValueCalls - rkvBefore;
        }
      }
    }) as (...args: A) => R;
  return { phase, timed };
});

vi.mock("../../src/packFileSerializer", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../src/packFileSerializer")>();
  return {
    ...actual,
    resolveKeyValue: (...args: Parameters<typeof actual.resolveKeyValue>) => {
      phase.resolveKeyValueCalls++;
      return actual.resolveKeyValue(...args);
    },
    chunkSchemaIntoRows: timed("chunkSchemaIntoRows", actual.chunkSchemaIntoRows),
    getDBVersionByTableName: timed("getDBVersionByTableName", actual.getDBVersionByTableName),
  };
});
vi.mock("../../src/modCompat/fileSyntaxChecks", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../src/modCompat/fileSyntaxChecks")>();
  return {
    ...actual,
    appendScriptToFileChecksRegistry: timed("appendScriptToFileChecksRegistry", actual.appendScriptToFileChecksRegistry),
    appendToFileChecksRegistry: timed("appendToFileChecksRegistry", (pack: never, packFile: { name: string; text?: string }) => {
      const ext = packFile.name.endsWith(".xml.material")
        ? ".xml.material"
        : packFile.name.endsWith(".variantmeshdefinition")
          ? ".variantmeshdefinition"
          : packFile.name.endsWith(".wsmodel")
            ? ".wsmodel"
            : ".xml";
      const start = performance.now();
      try {
        return (actual.appendToFileChecksRegistry as (a: unknown, b: unknown) => void)(pack, packFile);
      } finally {
        if (phase.timing) {
          const key = `  by ext ${ext}`;
          phase.ms[key] = (phase.ms[key] ?? 0) + (performance.now() - start);
          phase.calls[key] = (phase.calls[key] ?? 0) + 1;
          const chars = `  chars ${ext}`;
          phase.ms[chars] = (phase.ms[chars] ?? 0) + (packFile.text?.length ?? 0) / 1e6;
        }
      }
    }) as typeof actual.appendToFileChecksRegistry,
  };
});
vi.mock("../../src/modCompat/scriptFileListenerNames", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../src/modCompat/scriptFileListenerNames")>();
  return { ...actual, appendToAddListenerRegistry: timed("appendToAddListenerRegistry", actual.appendToAddListenerRegistry) };
});
vi.mock("../../src/modCompat/uniqueDBTableIndices", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../src/modCompat/uniqueDBTableIndices")>();
  return { ...actual, appendToUniqueIdKeysRegistry: timed("appendToUniqueIdKeysRegistry", actual.appendToUniqueIdKeysRegistry) };
});

import appData from "../../src/appData";
import { emptyAllCompatDataCollections } from "../../src/modCompat/packFileCompatManager";
import { findPackTableReferencesOptimized } from "../../src/modCompat/missingDBTableReferences";
import { readPack } from "../../src/packFileSerializer";
import { gameToDBFieldsThatReference, initializeAllSchemaForGame } from "../../src/schema";
import { parseLiveDBTablePath } from "../../src/utility/packFileHelpers";
import type { Pack } from "../../src/packFileTypes";

const GAME_DIR = env.WHMM_GAME_DIR ?? "K:\\SteamLibrary\\steamapps\\common\\Total War WARHAMMER III";
const WORKSHOP = "K:\\SteamLibrary\\steamapps\\workshop\\content\\1142710";
// The 14 packs the user's real compat run parsed (main.log "compat pack preparation: parsed 14").
const DEFAULT_MODS = [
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

interface ProfileNode {
  id: number;
  callFrame: { functionName: string; url: string; lineNumber: number; columnNumber: number };
  children?: number[];
}
interface CpuProfile {
  nodes: ProfileNode[];
  samples: number[];
  timeDeltas: number[];
}

const post = <T = unknown>(session: Session, method: string, params?: object) =>
  new Promise<T>((resolve, reject) =>
    session.post(method, params ?? {}, (err, result) => (err ? reject(err) : resolve(result as T))),
  );

const toSourcePath = (url: string) => {
  if (!url.startsWith("file:///")) return undefined;
  return decodeURIComponent(url.slice("file:///".length)).replace(/\//g, path.sep);
};
const sourceLineCache = new Map<string, string[] | null>();
// Profile lines refer to vitest-transformed code, so find the declaration in the original source instead.
const locate = (frame: ProfileNode["callFrame"]) => {
  const rel = (p: string) => path.relative(process.cwd(), p) || p;
  const file = toSourcePath(frame.url);
  const raw = `${frame.url.split("/").slice(-2).join("/") || "(native)"}:${frame.lineNumber + 1}`;
  if (!file || !frame.functionName) return raw;
  let lines = sourceLineCache.get(file);
  if (lines === undefined) {
    try {
      lines = fs.readFileSync(file, "utf8").split("\n");
    } catch {
      lines = null;
    }
    sourceLineCache.set(file, lines);
  }
  if (!lines) return raw;
  const name = frame.functionName.replace(/[$]/g, "\\$&");
  const declaration = new RegExp(`(function\\s+${name}\\b|(const|let|var)\\s+${name}\\s*=|^\\s*(async\\s+)?${name}\\s*\\()`);
  const index = lines.findIndex((line) => declaration.test(line));
  return index >= 0 ? `${rel(file)}:${index + 1}` : `${rel(file)} (transformed ${frame.lineNumber + 1})`;
};

const summarizeProfile = (profile: CpuProfile, top: number) => {
  const byId = new Map(profile.nodes.map((node) => [node.id, node]));
  const parent = new Map<number, number>();
  for (const node of profile.nodes) for (const child of node.children ?? []) parent.set(child, node.id);
  const keyOf = (node: ProfileNode) =>
    `${node.callFrame.functionName || "(anonymous)"}|${node.callFrame.url}|${node.callFrame.lineNumber}`;
  const self = new Map<string, number>();
  const total = new Map<string, number>();
  const frameByKey = new Map<string, ProfileNode["callFrame"]>();
  let sum = 0;
  for (let i = 0; i < profile.samples.length; i++) {
    // timeDeltas[i + 1] is the time the sampled stack stayed current.
    const delta = (profile.timeDeltas[i + 1] ?? profile.timeDeltas[i] ?? 0) / 1000;
    sum += delta;
    let nodeId: number | undefined = profile.samples[i];
    const seen = new Set<string>();
    let first = true;
    while (nodeId !== undefined) {
      const node = byId.get(nodeId)!;
      const key = keyOf(node);
      frameByKey.set(key, node.callFrame);
      if (first) self.set(key, (self.get(key) ?? 0) + delta);
      first = false;
      if (!seen.has(key)) {
        seen.add(key);
        total.set(key, (total.get(key) ?? 0) + delta);
      }
      nodeId = parent.get(nodeId);
    }
  }
  const fmt = (map: Map<string, number>) =>
    [...map.entries()]
      .sort((a, b) => b[1] - a[1])
      .slice(0, top)
      .map(([key, ms]) => {
        const frame = frameByKey.get(key)!;
        return `${ms.toFixed(1).padStart(9)} ms  ${(frame.functionName || "(anonymous)").padEnd(38)} ${locate(frame)}`;
      });
  return { sumMs: sum, selfTop: fmt(self), totalTop: fmt(total) };
};

const enabled = env.WHMM_PROFILE === "1";

describe.skipIf(!enabled)("profile findPackTableReferencesOptimized", () => {
  it(
    "profiles a real compat run",
    async () => {
      const out = env.WHMM_PROFILE_OUT ?? path.join(os.tmpdir(), "whmm-profile");
      fs.mkdirSync(out, { recursive: true });
      const report: string[] = [];
      const say = (line = "") => {
        report.push(line);
        process.stdout.write(`${line}\n`);
      };

      // ---- appData + schema, as the app has them when getCompatData runs ----
      const dataFolder = path.join(GAME_DIR, "data");
      appData.currentGame = "wh3";
      appData.gamesToGameFolderPaths = {
        ...appData.gamesToGameFolderPaths,
        wh3: { gamePath: GAME_DIR, dataFolder, contentFolder: WORKSHOP },
      } as never;
      const tSchema = performance.now();
      await initializeAllSchemaForGame("wh3");
      say(`schema load: ${(performance.now() - tSchema).toFixed(0)} ms`);

      // modFunctions.getDataMods: first whitespace-delimited token per manifest line, *.pack only.
      const manifest = fs.readFileSync(path.join(dataFolder, "manifest.txt"), "utf8");
      const allVanillaPackNames = new Set(
        manifest
          .split("\n")
          .map((line) => line.match(/([^\s]+)/)?.[1])
          .filter((name): name is string => !!name && name.endsWith(".pack")),
      );
      appData.allVanillaPackNames = allVanillaPackNames;
      // ipcMainListeners getCompatVanillaPackPaths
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

      // ---- pack loading (excluded from the profiled call) ----
      const tLoad = performance.now();
      // prepareModsForCompat: full parse + scripts/xml text
      const tMods = performance.now();
      const modPacks: Pack[] = [];
      for (const p of modPaths) modPacks.push(await readPack(p, { skipParsingTables: false, readScripts: true }));
      const modLoadMs = performance.now() - tMods;
      // prepareVanillaPacksForCompat: index only (no tables, no scripts since isCompatCheckingVanillaPacks=false)
      const tVanIndex = performance.now();
      const vanillaPacks: Pack[] = [];
      for (const p of vanillaPackPaths) {
        vanillaPacks.push(await readPack(p, { skipParsingTables: true, skipVanillaIndexCache: true }));
      }
      const vanIndexMs = performance.now() - tVanIndex;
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

      // getLazyCompatVanillaReadPlan: only the vanilla tables the mods reference are parsed.
      const refs = gameToDBFieldsThatReference.wh3;
      const vanillaDbNames = new Set(appData.vanillaPacksDBFileNames);
      const referencedTables = new Set<string>();
      const { getDBVersion } = await import("../../src/packFileSerializer");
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
      const tVanTables = performance.now();
      for (const [packPath, tablesToRead] of tablePathsByPack) {
        const parsed = await readPack(packPath, { skipParsingTables: false, tablesToRead, skipVanillaIndexCache: true });
        const index = vanillaPacks.findIndex((p) => p.path === packPath);
        vanillaPacks[index] = parsed;
      }
      appData.vanillaPacks = vanillaPacks;
      const vanTablesMs = performance.now() - tVanTables;
      const loadMs = performance.now() - tLoad;

      // Same order the app has: appData.packsData is append order; selectPacksToCheck keeps that order.
      // Mods are appended before vanilla in the app (prepareModsForCompat runs first).
      const dummy: Pack = {
        name: "__profile_sentinel.pack",
        path: "__profile_sentinel.pack",
        packedFiles: [],
        packHeader: undefined as never,
        lastChangedLocal: 0,
        size: 0,
        readTables: [],
        dependencyPacks: [],
      } as Pack;
      const packsData: Pack[] = [...modPacks, ...vanillaPacks, dummy];

      // ---- workload stats ----
      let packedFiles = 0;
      let tableFiles = 0;
      let rows = 0;
      let cells = 0;
      let textFiles = 0;
      let textBytes = 0;
      const perSide = { mod: { tables: 0, rows: 0, cells: 0 }, vanilla: { tables: 0, rows: 0, cells: 0 } };
      const vanillaNames = new Set(vanillaPacks.map((p) => p.name));
      const { getDBVersionByTableName } = await import("../../src/packFileSerializer");
      const tableNames = new Set<string>();
      const originalText = new Map<unknown, string>();
      for (const pack of packsData) {
        const side = vanillaNames.has(pack.name) ? perSide.vanilla : perSide.mod;
        packedFiles += pack.packedFiles.length;
        for (const f of pack.packedFiles) {
          if (f.text) {
            textFiles++;
            textBytes += f.text.length;
            originalText.set(f, f.text);
          }
          if (!f.schemaFields) continue;
          const dbName = parseLiveDBTablePath(f.name)?.dbName;
          const dbversion = dbName ? getDBVersionByTableName(f, dbName) : undefined;
          if (!dbName || !dbversion || dbversion.fields.length < 1) continue;
          tableNames.add(dbName);
          const r = Math.floor(f.schemaFields.length / dbversion.fields.length);
          tableFiles++;
          side.tables++;
          side.rows += r;
          side.cells += f.schemaFields.length;
          rows += r;
          cells += f.schemaFields.length;
        }
      }
      say("");
      say("== workload ==");
      say(`packs: ${packsData.length - 1} (${modPacks.length} mods, ${vanillaPacks.length} vanilla)`);
      say(`packed files: ${packedFiles}; parsed table files: ${tableFiles}; distinct DB tables: ${tableNames.size}`);
      say(`rows: ${rows} (mods ${perSide.mod.rows}, vanilla ${perSide.vanilla.rows}); cells: ${cells}`);
      say(`mod tables ${perSide.mod.tables}, vanilla tables ${perSide.vanilla.tables}; vanilla tables referenced ${referencedTables.size}`);
      say(`text files held: ${textFiles} (${(textBytes / 1e6).toFixed(2)} M chars)`);
      say(`mods: ${modPaths.length}`);
      say("");
      say("== pack loading (excluded from profile) ==");
      say(`mods full parse+scripts: ${modLoadMs.toFixed(0)} ms; vanilla index x${vanillaPacks.length}: ${vanIndexMs.toFixed(0)} ms;`);
      say(`vanilla referenced tables (${tablePathsByPack.size} packs, readPack not cache): ${vanTablesMs.toFixed(0)} ms; total ${loadMs.toFixed(0)} ms`);

      // ---- run helper: restores the transient text the function drops, empties registries ----
      let logCalls = 0;
      const restoreText = () => {
        for (const [f, text] of originalText) (f as { text?: string }).text = text;
      };
      const logSpy = vi.spyOn(console, "log").mockImplementation(() => void logCalls++);
      vi.spyOn(console, "time").mockImplementation(() => undefined);
      vi.spyOn(console, "timeEnd").mockImplementation(() => undefined);
      const run = (stamps?: Map<number, number>) => {
        restoreText();
        emptyAllCompatDataCollections();
        const start = performance.now();
        findPackTableReferencesOptimized(packsData, (i: number) => stamps?.set(i, performance.now()));
        return performance.now() - start;
      };

      // 1. cold run (no warm-up, no profiler): closest to the 4.4-5.0 s in the app
      const coldMs = run();
      // 2. warm-up
      const warm1Ms = run();
      const warm2Ms = run();

      // 3. phase run: per-pack stamps + wrapped registries
      phase.timing = true;
      phase.ms = {};
      phase.calls = {};
      phase.resolveKeyValueCalls = 0;
      phase.resolveKeyValueCallsInRegistry = 0;
      logCalls = 0;
      const stamps = new Map<number, number>();
      restoreText();
      emptyAllCompatDataCollections();
      const phaseStart = performance.now();
      findPackTableReferencesOptimized(packsData, (i: number) => stamps.set(i, performance.now()));
      const phaseEnd = performance.now();
      phase.timing = false;
      const phaseLogCalls = logCalls;
      const sentinelIndex = packsData.length - 1;
      const loopEnd = stamps.get(sentinelIndex) ?? phaseEnd;
      const perPack = packsData.slice(0, -1).map((pack, i) => ({
        name: pack.name,
        vanilla: vanillaNames.has(pack.name),
        ms: (stamps.get(i + 1) ?? loopEnd) - (stamps.get(i) ?? phaseStart),
      }));
      const modLoopMs = perPack.filter((p) => !p.vanilla).reduce((s, p) => s + p.ms, 0);
      const vanLoopMs = perPack.filter((p) => p.vanilla).reduce((s, p) => s + p.ms, 0);

      // 3b. same call with every mod text dropped: what the table work costs on its own
      for (const f of originalText.keys()) (f as { text?: string }).text = undefined;
      const noTextMs = [0, 1].map(() => {
        emptyAllCompatDataCollections();
        const start = performance.now();
        findPackTableReferencesOptimized(packsData);
        return performance.now() - start;
      });
      restoreText();

      // 4. profiled run
      const session = new Session();
      session.connect();
      await post(session, "Profiler.enable");
      await post(session, "Profiler.setSamplingInterval", { interval: 100 });
      await post(session, "Profiler.start");
      const profiledMs = run();
      const { profile } = await post<{ profile: CpuProfile }>(session, "Profiler.stop");
      session.disconnect();
      const profilePath = path.join(out, "findPackTableReferencesOptimized.cpuprofile");
      fs.writeFileSync(profilePath, JSON.stringify(profile));
      logSpy.mockRestore();

      say("");
      say("== timings of findPackTableReferencesOptimized (excl. loading) ==");
      say(`cold (first call, no profiler): ${coldMs.toFixed(0)} ms`);
      say(`warm #1: ${warm1Ms.toFixed(0)} ms; warm #2: ${warm2Ms.toFixed(0)} ms`);
      say(`without lua/xml text (table work only): ${noTextMs.map((m) => m.toFixed(0)).join(", ")} ms`);
      say(`profiled (sampling 100us): ${profiledMs.toFixed(0)} ms`);
      say(`phase run total: ${(phaseEnd - phaseStart).toFixed(0)} ms (wrapped, adds overhead); console.log calls inside: ${phaseLogCalls}`);
      say("");
      say("== phase breakdown (phase run) ==");
      say(`pack loop, mods (${modPacks.length}): ${modLoopMs.toFixed(0)} ms; pack loop, vanilla (${vanillaPacks.length}): ${vanLoopMs.toFixed(0)} ms`);
      say(`missing-ref resolution after loop: ${(phaseEnd - loopEnd).toFixed(0)} ms`);
      for (const [name, ms] of Object.entries(phase.ms).sort((a, b) => b[1] - a[1])) {
        say(`  ${name}: ${ms.toFixed(0)} ms over ${phase.calls[name]} calls (wrapper timing is inclusive)`);
      }
      say(
        `resolveKeyValue calls: ${phase.resolveKeyValueCalls} (${phase.resolveKeyValueCallsInRegistry} from appendToUniqueIdKeysRegistry)`,
      );
      const slowest = [...perPack].sort((a, b) => b.ms - a.ms).slice(0, 10);
      say("slowest packs: " + slowest.map((p) => `${p.name}${p.vanilla ? "(v)" : ""}=${p.ms.toFixed(0)}ms`).join(", "));

      const summary = summarizeProfile(profile, 25);
      say("");
      say(`== cpu profile: ${profilePath} (sampled ${summary.sumMs.toFixed(0)} ms) ==`);
      say("-- top 25 by SELF time --");
      for (const line of summary.selfTop) say(line);
      say("-- top 25 by TOTAL time --");
      for (const line of summary.totalTop) say(line);
      // 5. profile of the table work alone (texts dropped), to attribute the non-XML part
      for (const f of originalText.keys()) (f as { text?: string }).text = undefined;
      const session2 = new Session();
      session2.connect();
      await post(session2, "Profiler.enable");
      await post(session2, "Profiler.setSamplingInterval", { interval: 100 });
      await post(session2, "Profiler.start");
      emptyAllCompatDataCollections();
      findPackTableReferencesOptimized(packsData);
      const { profile: tableProfile } = await post<{ profile: CpuProfile }>(session2, "Profiler.stop");
      session2.disconnect();
      fs.writeFileSync(path.join(out, "tableWorkOnly.cpuprofile"), JSON.stringify(tableProfile));
      const tableSummary = summarizeProfile(tableProfile, 25);
      say("");
      say(`== cpu profile, table work only (no lua/xml text), sampled ${tableSummary.sumMs.toFixed(0)} ms ==`);
      say("-- top 25 by SELF time --");
      for (const line of tableSummary.selfTop) say(line);
      say("-- top 25 by TOTAL time --");
      for (const line of tableSummary.totalTop) say(line);
      restoreText();
      fs.writeFileSync(path.join(out, "summary.txt"), report.join("\n"));
    },
    30 * 60 * 1000,
  );
});
