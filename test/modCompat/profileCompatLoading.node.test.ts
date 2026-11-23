// Opt-in profiling harness for the work getCompatData (src/ipcMainListeners.ts) does BEFORE the checks, plus the checks
// themselves. Skipped unless WHMM_PROFILE=1. Read-only against the game, workshop and %APPDATA%\wh3mm.
//
//   WHMM_PROFILE=1 WHMM_PROFILE_OUT=<dir> [WHMM_PROFILE_MODS=<;-separated pack paths>] vitest run <this file>
//
// The app's userData is replaced by a temp dir holding COPIES of the pack index caches from %APPDATA%\wh3mm. The vanilla
// DB cache did not exist there, so it is built by the app's own builder into the temp dir (timed as a one-time cost).
import * as fs from "fs";
import * as os from "os";
import * as path from "path";
import { Session } from "node:inspector";
import { createHash } from "crypto";
import { describe, expect, it, vi } from "vitest";

const env = process.env;

const { phase, timed, state } = vi.hoisted(() => {
  const state = { userData: "" };
  const phase = { timing: false, ms: {} as Record<string, number>, calls: {} as Record<string, number> };
  const timed = <A extends unknown[], R>(name: string, fn: (...args: A) => R) =>
    ((...args: A): R => {
      if (!phase.timing) return fn(...args);
      const start = performance.now();
      try {
        return fn(...args);
      } finally {
        phase.ms[name] = (phase.ms[name] ?? 0) + (performance.now() - start);
        phase.calls[name] = (phase.calls[name] ?? 0) + 1;
      }
    }) as (...args: A) => R;
  return { phase, timed, state };
});

vi.mock("electron", () => ({
  app: { getPath: () => state.userData, getVersion: () => "0.0.0", isPackaged: false, getAppPath: () => "" },
  shell: {},
  ipcMain: { on: () => undefined, handle: () => undefined },
  BrowserWindow: class {},
  dialog: {},
  clipboard: {},
}));
vi.mock("../../src/modCompat/fileSyntaxChecks", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../src/modCompat/fileSyntaxChecks")>();
  return {
    ...actual,
    appendScriptToFileChecksRegistry: timed("lua: appendScriptToFileChecksRegistry", actual.appendScriptToFileChecksRegistry),
    appendToFileChecksRegistry: timed("xml: appendToFileChecksRegistry", actual.appendToFileChecksRegistry),
  };
});
vi.mock("../../src/modCompat/scriptFileListenerNames", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../src/modCompat/scriptFileListenerNames")>();
  return { ...actual, appendToAddListenerRegistry: timed("lua: appendToAddListenerRegistry", actual.appendToAddListenerRegistry) };
});
vi.mock("../../src/modCompat/uniqueDBTableIndices", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../src/modCompat/uniqueDBTableIndices")>();
  return { ...actual, appendToUniqueIdKeysRegistry: timed("db: appendToUniqueIdKeysRegistry", actual.appendToUniqueIdKeysRegistry) };
});

import appData from "../../src/appData";
import {
  emptyAllCompatDataCollections,
  findPackTableMissingReferencesAndRunAnalysis,
  getCompatData,
} from "../../src/modCompat/packFileCompatManager";
import { findPackTableReferencesOptimized, refSorting } from "../../src/modCompat/missingDBTableReferences";
import { processPackToTablesWithUniqueIds } from "../../src/modCompat/uniqueDBTableIndices";
import { processPackToScriptFilesWithListeners } from "../../src/modCompat/scriptFileListenerNames";
import { findPackFileCollisions } from "../../src/modCompat/packFileCollisions";
import { findPackTableCollisions } from "../../src/modCompat/packTableCollisions";
import { findMissingFileReferences } from "../../src/modCompat/fileToFileReferences";
import { selectPacksToCheck } from "../../src/modCompat/compatScope";
import {
  canReusePackIndexForCompat,
  canReuseParsedPackForCompat,
  mergeCompatTextIntoPack,
  packNeedsCompatTextRefresh,
} from "../../src/modCompat/compatPackReuse";
import { readPack, getDBVersion, getDBVersionByTableName } from "../../src/packFileSerializer";
import { gameToDBFieldsThatReference, initializeAllSchemaForGame } from "../../src/schema";
import { getDBName, parseLiveDBTablePath } from "../../src/utility/packFileHelpers";
import { collator } from "../../src/utility/packFileSorting";
import { fillVanillaTablesFromCache, getVanillaDbCacheReader } from "../../src/vanillaDbCache/store";
import { readModsByPath } from "../../src/packsDataLoader";
import type { Pack, PackedFile } from "../../src/packFileTypes";

const GAME_DIR = env.WHMM_GAME_DIR ?? "K:\\SteamLibrary\\steamapps\\common\\Total War WARHAMMER III";
const WORKSHOP = "K:\\SteamLibrary\\steamapps\\workshop\\content\\1142710";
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
  const keyOf = (node: ProfileNode) => `${node.callFrame.functionName || "(anonymous)"}|${node.callFrame.url}|${node.callFrame.lineNumber}`;
  const self = new Map<string, number>();
  const total = new Map<string, number>();
  const frameByKey = new Map<string, ProfileNode["callFrame"]>();
  let sum = 0;
  for (let i = 0; i < profile.samples.length; i++) {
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
        return `${ms.toFixed(1).padStart(9)} ms  ${(frame.functionName || "(anonymous)").padEnd(34)} ${locate(frame)}`;
      });
  return { sumMs: sum, selfTop: fmt(self), totalTop: fmt(total) };
};

const enabled = env.WHMM_PROFILE === "1";

describe.skipIf(!enabled)("profile compat loading", () => {
  it(
    "times getCompatData loading and checks",
    async () => {
      const out = env.WHMM_PROFILE_OUT ?? path.join(os.tmpdir(), "whmm-profile-compat");
      fs.mkdirSync(out, { recursive: true });
      const report: string[] = [];
      const say = (line = "") => {
        report.push(line);
        process.stdout.write(`${line}\n`);
      };
      const ms = async <T>(label: string, fn: () => Promise<T> | T) => {
        const start = performance.now();
        const value = await fn();
        const elapsed = performance.now() - start;
        say(`${label.padEnd(62)} ${elapsed.toFixed(0).padStart(7)} ms`);
        return { value, elapsed };
      };
      vi.spyOn(console, "log").mockImplementation(() => undefined);
      vi.spyOn(console, "time").mockImplementation(() => undefined);
      vi.spyOn(console, "timeEnd").mockImplementation(() => undefined);

      // userData: copies (read-only access to the originals) of the pack index caches.
      const realUserData = path.join(env.APPDATA ?? "", "wh3mm");
      state.userData = fs.mkdtempSync(path.join(os.tmpdir(), "whmm-compat-userdata-"));
      for (const f of ["vanilla-pack-index-wh3.bin", "vanilla-pack-files-cache.bin", "pack-headers-cache.bin"]) {
        if (fs.existsSync(path.join(realUserData, f))) fs.copyFileSync(path.join(realUserData, f), path.join(state.userData, f));
      }
      say(`userData copy: ${fs.readdirSync(state.userData).join(", ")}; real vanilla-db-cache present: ${fs.existsSync(path.join(realUserData, "vanilla-db-cache-wh3.bin"))}`);

      const dataFolder = path.join(GAME_DIR, "data");
      appData.currentGame = "wh3";
      appData.gamesToGameFolderPaths = {
        ...appData.gamesToGameFolderPaths,
        wh3: { gamePath: GAME_DIR, dataFolder, contentFolder: WORKSHOP },
      } as never;
      await ms("startup: initializeAllSchemaForGame(wh3)", () => initializeAllSchemaForGame("wh3"));

      const manifest = fs.readFileSync(path.join(dataFolder, "manifest.txt"), "utf8");
      appData.allVanillaPackNames = new Set(
        manifest.split("\n").map((l) => l.match(/([^\s]+)/)?.[1]).filter((n): n is string => !!n && n.endsWith(".pack")),
      );
      const vanillaPackPaths = [...appData.allVanillaPackNames]
        .filter((n) => n.startsWith("local_en") || (!n.startsWith("audio_") && !n.startsWith("local_")))
        .map((n) => path.join(dataFolder, n))
        .toSorted((a, b) => a.localeCompare(b))
        .filter((p) => fs.existsSync(p));
      const modPaths = (env.WHMM_PROFILE_MODS ? env.WHMM_PROFILE_MODS.split(";") : DEFAULT_MODS).filter((p) => fs.existsSync(p));
      const mods = modPaths.map((p, i) => ({ path: p, name: path.basename(p), loadOrder: i }));
      say(`vanilla packs: ${vanillaPackPaths.length}; mods: ${modPaths.length}`);

      const pathsMatch = (a: string, b: string) => path.resolve(a) === path.resolve(b);
      const startupVanilla = async (useIndexCache: boolean, retainAll = false) => {
        appData.packsData = [];
        appData.vanillaPacks = [];
        const allIndexes: Pack[] = [];
        for (const p of vanillaPackPaths) {
          const pack = await readPack(p, { skipParsingTables: true, skipVanillaIndexCache: !useIndexCache });
          if (retainAll || path.basename(p) === "db.pack") {
            appData.packsData.push(pack);
            appData.vanillaPacks.push(pack);
          }
          allIndexes.push(pack);
        }
        appData.vanillaPacksDBFileNames = [
          ...new Set(allIndexes.flatMap((pack) => pack.packedFiles.flatMap((f) => {
            const dbName = parseLiveDBTablePath(f.name)?.dbName;
            return dbName ? [dbName] : [];
          }))),
        ].sort();
      };
      say("");
      say("== startup (not part of a compat run in the app) ==");
      await ms("vanilla index read, no index cache (skipVanillaIndexCache)", () => startupVanilla(false));
      await ms("vanilla index read, first call with copied cache", () => startupVanilla(true));
      await ms("vanilla index read, warm cache", () => startupVanilla(true));
      const t0 = performance.now();
      const reader = await getVanillaDbCacheReader();
      say(`vanilla DB cache reader first open (built in temp userData if absent)  ${(performance.now() - t0).toFixed(0).padStart(7)} ms  reader=${!!reader}`);
      say(`vanilla-db-cache file in temp userData: ${fs.existsSync(path.join(state.userData, "vanilla-db-cache-wh3.bin")) ? (fs.statSync(path.join(state.userData, "vanilla-db-cache-wh3.bin")).size / 1e6).toFixed(1) + " MB" : "none"}`);

      // ---- per-mod read split (warm OS cache after the first pass) ----
      say("");
      say("== mod readPack variants, ms per mod (second pass; first pass warms the OS cache) ==");
      const variants: Array<[string, Parameters<typeof readPack>[1]]> = [
        ["index only", { skipParsingTables: true }],
        ["tables", { skipParsingTables: false }],
        ["tables+scripts", { skipParsingTables: false, readScripts: true }],
        ["scripts only", { skipParsingTables: true, readScripts: true }],
      ];
      for (const p of modPaths) await readPack(p, { skipParsingTables: false, readScripts: true });
      const split: Record<string, number> = {};
      const rowsOut: string[] = [];
      for (const p of modPaths) {
        const cols: string[] = [];
        for (const [name, opts] of variants) {
          const s = performance.now();
          await readPack(p, opts);
          const e = performance.now() - s;
          split[name] = (split[name] ?? 0) + e;
          cols.push(`${name}=${e.toFixed(0)}`);
        }
        rowsOut.push(`${path.basename(p).padEnd(28)} ${(fs.statSync(p).size / 1e6).toFixed(1).padStart(7)} MB  ${cols.join("  ")}`);
      }
      rowsOut.forEach(say);
      say(`TOTAL ${Object.entries(split).map(([k, v]) => `${k}=${v.toFixed(0)}`).join("  ")}`);

      // ---- the compat run, phase by phase, as getCompatData handler does it ----
      const loading = async (label: string) => {
        const phases: Record<string, number> = {};
        const phase_ = async <T>(name: string, fn: () => Promise<T> | T) => {
          const s = performance.now();
          const v = await fn();
          phases[name] = (phases[name] ?? 0) + (performance.now() - s);
          return v;
        };
        // buildCompatCheckSignature approximation: stat of every mod and vanilla pack (+ header cache read, hash).
        await phase_("signature (stat all + hash)", async () => {
          for (const p of [...modPaths, ...vanillaPackPaths]) await fs.promises.stat(p);
        });
        // prepareModsForCompat
        let reused = 0;
        let parsed = 0;
        let textRefreshed = 0;
        await phase_("prepareModsForCompat", async () => {
          for (const mod of mods) {
            const stat = await fs.promises.stat(mod.path);
            const retained = appData.packsData.find((p) => pathsMatch(p.path, mod.path));
            if (env.WHMM_DEBUG_REUSE && mod === mods[0])
              process.stdout.write(`reuse? retained=${!!retained} readTables=${String(retained?.readTables).slice(0, 20)} size=${retained?.size}/${stat.size} mtime=${retained?.lastChangedLocal}/${stat.mtimeMs}\n`);
            if (retained && canReuseParsedPackForCompat(retained, stat)) {
              if (packNeedsCompatTextRefresh(retained)) {
                const textPack = await readPack(retained.path, { skipParsingTables: true, readScripts: true });
                mergeCompatTextIntoPack(retained, textPack);
                textRefreshed++;
              }
              reused++;
              continue;
            }
            const pack = await readPack(mod.path, { skipParsingTables: false, readScripts: true });
            const at = appData.packsData.findIndex((p) => pathsMatch(p.path, pack.path));
            if (at !== -1) appData.packsData.splice(at, 1);
            appData.packsData.push(pack);
            parsed++;
          }
        });
        // prepareVanillaPacksForCompat (startup retained the indexes)
        let vanillaReused = 0;
        let vanillaRead = 0;
        await phase_("prepareVanillaPacksForCompat", async () => {
          for (const p of vanillaPackPaths) {
            const stat = await fs.promises.stat(p);
            const retained = appData.packsData.find((pack) => pathsMatch(pack.path, p));
            if (retained && canReusePackIndexForCompat(retained, stat)) {
              if (!appData.vanillaPacks.some((pack) => pathsMatch(pack.path, retained.path))) appData.vanillaPacks.push(retained);
              vanillaReused++;
              continue;
            }
            const pack = await readPack(p, { skipParsingTables: true, readScripts: appData.isCompatCheckingVanillaPacks });
            const at = appData.packsData.findIndex((x) => pathsMatch(x.path, pack.path));
            if (at !== -1) appData.packsData.splice(at, 1);
            appData.packsData.push(pack);
            const vAt = appData.vanillaPacks.findIndex((x) => pathsMatch(x.path, pack.path));
            if (vAt === -1) appData.vanillaPacks.push(pack);
            else appData.vanillaPacks.splice(vAt, 1, pack);
            vanillaRead++;
          }
        });
        // getLazyCompatVanillaReadPlan
        const plan = await phase_("getLazyCompatVanillaReadPlan", () => {
          const vanillaSet = new Set(vanillaPackPaths);
          const tableToPackPaths: Record<string, string[]> = {};
          for (const pack of appData.vanillaPacks) {
            if (!vanillaSet.has(pack.path)) continue;
            for (const f of pack.packedFiles) {
              const t = parseLiveDBTablePath(f.name)?.dbName;
              if (!t) continue;
              (tableToPackPaths[t] ||= []);
              if (!tableToPackPaths[t].includes(pack.path)) tableToPackPaths[t].push(pack.path);
            }
          }
          const refs = gameToDBFieldsThatReference[appData.currentGame];
          const modSet = new Set(mods.map((m) => m.path));
          const referenced = new Set<string>();
          for (const pack of appData.packsData) {
            if (!modSet.has(pack.path)) continue;
            for (const f of pack.packedFiles) {
              if (!f.schemaFields) continue;
              const t = parseLiveDBTablePath(f.name)?.dbName;
              if (!t) continue;
              const v = getDBVersion(f);
              if (!v) continue;
              const fr = refs[t];
              if (!fr) continue;
              for (const field of v.fields) {
                const tr = fr[field.name];
                if (tr && appData.vanillaPacksDBFileNames.includes(tr[0])) referenced.add(tr[0]);
              }
            }
          }
          const packPaths = new Set<string>();
          const tablesToRead: string[] = [];
          for (const t of [...referenced].toSorted((a, b) => collator.compare(a, b))) {
            const pp = tableToPackPaths[t];
            if (!pp?.length) continue;
            tablesToRead.push(`db\\${t}\\`);
            pp.forEach((x) => packPaths.add(x));
          }
          return { packPaths: [...packPaths].toSorted((a, b) => a.localeCompare(b)), tablesToRead };
        });
        let tablesStillToRead = plan.tablesToRead;
        let served = 0;
        const cachedVanillaPack = appData.packsData.find((pack) => plan.packPaths.some((pp) => pathsMatch(pp, pack.path)));
        if (cachedVanillaPack && tablesStillToRead.length > 0) {
          await phase_("fillVanillaTablesFromCache", async () => {
            const r = await fillVanillaTablesFromCache(cachedVanillaPack, tablesStillToRead, (pf: PackedFile) => {
              const n = getDBName(pf);
              return n ? getDBVersionByTableName(pf, n) : undefined;
            });
            served = r.servedTablePaths.length;
            tablesStillToRead = r.unservedPrefixes;
          });
        }
        if (plan.packPaths.length > 0 && tablesStillToRead.length > 0) {
          await phase_("readModsByPath for unserved vanilla tables", () =>
            readModsByPath(plan.packPaths, { skipParsingTables: false, tablesToRead: tablesStillToRead }, true, false),
          );
        }
        const packsToCheck = await phase_("selectPacksToCheck", () =>
          selectPacksToCheck(appData.packsData, [...mods.map((m) => m.path), ...vanillaPackPaths]),
        );
        say(`-- ${label}: mods reused ${reused}, parsed ${parsed}, text refreshed ${textRefreshed}; vanilla packs reused ${vanillaReused} read ${vanillaRead}; vanilla tables referenced ${plan.tablesToRead.length}, served from cache ${served}, unserved ${tablesStillToRead.length}; packs to check ${packsToCheck.length}`);
        for (const [k, v] of Object.entries(phases)) say(`   ${k.padEnd(58)} ${v.toFixed(0).padStart(7)} ms`);
        say(`   ${"LOADING TOTAL".padEnd(58)} ${Object.values(phases).reduce((a, b) => a + b, 0).toFixed(0).padStart(7)} ms`);
        return { packsToCheck, phases, reused, parsed };
      };

      const runChecks = (label: string, packs: Pack[]) => {
        const t: Record<string, number> = {};
        const time = <T>(n: string, fn: () => T) => {
          const s = performance.now();
          const v = fn();
          t[n] = performance.now() - s;
          return v;
        };
        phase.timing = true;
        phase.ms = {};
        phase.calls = {};
        emptyAllCompatDataCollections();
        const missingRefs = time("findPackTableReferencesOptimized", () => findPackTableReferencesOptimized(packs));
        const results: Record<string, unknown> = {};
        time("sort missing refs", () => Object.values(missingRefs).forEach((r) => r.sort(refSorting)));
        time("processPackToTablesWithUniqueIds", () => processPackToTablesWithUniqueIds());
        time("processPackToScriptFilesWithListeners", () => processPackToScriptFilesWithListeners());
        results.missingFileReferences = time("findMissingFileReferences", () => findMissingFileReferences(packs));
        results.packFileCollisions = time("findPackFileCollisions", () => findPackFileCollisions(packs));
        results.packTableCollisions = time("findPackTableCollisions", () => findPackTableCollisions(packs));
        results.missingRefs = missingRefs;
        phase.timing = false;
        say(`-- ${label}: checks`);
        for (const [k, v] of Object.entries(t)) say(`   ${k.padEnd(58)} ${v.toFixed(0).padStart(7)} ms`);
        say(`   ${"CHECKS TOTAL".padEnd(58)} ${Object.values(t).reduce((a, b) => a + b, 0).toFixed(0).padStart(7)} ms`);
        say(`   inside findPackTableReferencesOptimized (timed wrappers, summed): ${Object.entries(phase.ms).map(([k, v]) => `${k}=${v.toFixed(0)}ms/${phase.calls[k]}`).join("  ")}`);
        emptyAllCompatDataCollections();
        // Order-insensitive-by-construction digest of everything the checks returned, to compare runs.
        return createHash("sha256").update(JSON.stringify(results ?? null, (_k, v) => (v instanceof Map ? [...v] : v instanceof Set ? [...v] : v))).digest("hex");
      };

      say("");
      say("== compat run #1 (first run after startup: mods not retained) ==");
      await startupVanilla(true);
      const run1 = await loading("run1");
      const digest1 = runChecks("run1", run1.packsToCheck);

      say("");
      say("== compat run #2 (same mods, signature changed so the result cache misses; packs retained, text dropped by run 1) ==");
      const run2 = await loading("run2");
      const digest2 = runChecks("run2", run2.packsToCheck);
      say(`run2 reuse: ${run2.reused}/${mods.length} mods reused; check digests ${digest1.slice(0, 12)} vs ${digest2.slice(0, 12)}`);
      expect(run2.reused).toBe(mods.length);
      expect(run2.parsed).toBe(0);
      expect(digest2).toBe(digest1);

      say("");
      say("== whole getCompatData call, for reference (text restored by run 2's refresh) ==");
      const loadedAgain = await loading("run3");
      {
        phase.timing = false;
        const s = performance.now();
        getCompatData(loadedAgain.packsToCheck);
        say(`getCompatData(packsToCheck) total ${(performance.now() - s).toFixed(0)} ms`);
        emptyAllCompatDataCollections();
      }
      void findPackTableMissingReferencesAndRunAnalysis;

      // ---- CPU profile of a cold loading phase (retained mods dropped, vanilla tables unparsed again) ----
      say("");
      say("== CPU profile of run-1-style loading ==");
      await startupVanilla(true);
      const session = new Session();
      session.connect();
      await post(session, "Profiler.enable");
      await post(session, "Profiler.setSamplingInterval", { interval: 500 });
      await post(session, "Profiler.start");
      const profStart = performance.now();
      await loading("profiled");
      const profMs = performance.now() - profStart;
      const { profile } = await post<{ profile: CpuProfile }>(session, "Profiler.stop");
      session.disconnect();
      fs.writeFileSync(path.join(out, "compat-loading.cpuprofile"), JSON.stringify(profile));
      const summary = summarizeProfile(profile, 20);
      say(`profiled wall ${profMs.toFixed(0)} ms, sampled ${summary.sumMs.toFixed(0)} ms`);
      say("-- top 20 self time");
      summary.selfTop.forEach(say);
      say("-- top 20 inclusive");
      summary.totalTop.forEach(say);

      fs.writeFileSync(path.join(out, "compatLoadingProfile.txt"), report.join("\n"));
      fs.rmSync(state.userData, { recursive: true, force: true });
    },
    3_600_000,
  );
});
