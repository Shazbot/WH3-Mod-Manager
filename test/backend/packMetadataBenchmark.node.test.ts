// Opt-in single-process benchmark; run separate TS and Rust invocations in alternating order.
// Every cache write goes under a new temp userData directory. Pack inputs are read only.
import { monitorEventLoopDelay } from "node:perf_hooks";
import { mkdir, mkdtemp, readdir, rm, stat, writeFile } from "node:fs/promises";
import * as fsSync from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { createBackendCommands } from "../../src/backend/client";
import { createNativeBackend } from "../../src/backend/native";
import { getNativeBinding } from "../../src/native/loader";
import { readPackHeader } from "../../src/packFileHandler";
import { readPackIndex } from "../../src/packCore/packFile";
import { isPackedFlowName } from "../../src/nodeGraph/flowPackOperations";
import { compress, decompress } from "../../src/native/zstd";

const mode = process.env.WHMM_PACK_METADATA_BENCH_MODE;
const dataFolder =
  process.env.WHMM_PACK_METADATA_BENCH_DATA ?? "K:\\SteamLibrary\\steamapps\\common\\Total War WARHAMMER III\\data";
const enabled =
  (mode === "ts" || mode === "rust") && fsSync.existsSync(dataFolder) && (mode !== "rust" || !!getNativeBinding());
const temporaryRoots: string[] = [];

afterEach(async () => {
  await Promise.all(temporaryRoots.splice(0).map((root) => rm(root, { recursive: true, force: true })));
});

const measure = async (run: () => Promise<number>) => {
  const delay = monitorEventLoopDelay({ resolution: 10 });
  delay.enable();
  let peakRss = process.memoryUsage().rss;
  const sampler = setInterval(() => {
    peakRss = Math.max(peakRss, process.memoryUsage().rss);
  }, 5);
  const start = performance.now();
  const count = await run();
  const wallMs = performance.now() - start;
  await new Promise<void>((resolve) => setTimeout(resolve, 20));
  clearInterval(sampler);
  delay.disable();
  return { count, wallMs, maxStallMs: delay.max / 1e6, peakRss };
};

describe.skipIf(!enabled)("pack metadata benchmark", () => {
  it("records cold and warm headers and customizable scans against the TS cache baseline", async () => {
    const root = await mkdtemp(path.join(os.tmpdir(), `whmm-pack-metadata-${mode}-`));
    temporaryRoots.push(root);
    const userDataPath = path.join(root, "userData");
    await mkdir(userDataPath, { recursive: true });
    const packs = (await readdir(dataFolder))
      .filter((name) => name.toLowerCase().endsWith(".pack"))
      .map((name) => path.join(dataFolder, name))
      .filter((packPath) => fsSync.statSync(packPath).isFile())
      // The TypeScript handler skips unreadable indexes independently; match that candidate set.
      .filter((packPath) => {
        try {
          readPackIndex(packPath, { game: "wh3" });
          return true;
        } catch {
          return false;
        }
      })
      .sort((first, second) => first.localeCompare(second));
    const headersPath = path.join(userDataPath, "pack-headers-cache.bin");
    const customPath = path.join(userDataPath, "customizable-mods-cache.json");
    let headerCache: Record<
      string,
      {
        size: number;
        lastChangedLocal: number;
        isMovie: boolean;
        hasStartpos: boolean;
        hasLoadOrderRules?: boolean;
        hasNativePatches?: boolean;
        hasFlows?: boolean;
        loadOrderRulesFileName?: string;
        dependencyPacks: string[];
      }
    > = {};
    let customCache: Record<string, { size: number; lastChangedLocal: number; customizableTables: string[] }> = {};
    const backend =
      mode === "rust"
        ? createNativeBackend(
            () => undefined,
            () => undefined,
          )
        : undefined;
    const commands = backend
      ? createBackendCommands((name, argsJson, requestId) => backend.command(name, argsJson, requestId ?? null))
      : undefined;
    const headerRun = async () => {
      if (commands) {
        const result = await commands.packHeadersScan({ game: "wh3", userDataPath, paths: packs });
        return result.headers.length;
      }
      for (const packPath of packs) {
        let current: { size: number; mtimeMs: number } | undefined;
        try {
          const currentStat = await stat(packPath);
          current = { size: currentStat.size, mtimeMs: currentStat.mtimeMs };
        } catch {
          continue;
        }
        const cached = headerCache[packPath];
        if (
          cached &&
          cached.size === current.size &&
          cached.lastChangedLocal === current.mtimeMs &&
          typeof cached.hasStartpos === "boolean" &&
          typeof cached.hasLoadOrderRules === "boolean" &&
          typeof cached.hasNativePatches === "boolean" &&
          typeof cached.hasFlows === "boolean"
        )
          continue;
        const header = await readPackHeader(packPath, true);
        headerCache[packPath] = {
          size: current.size,
          lastChangedLocal: current.mtimeMs,
          isMovie: header.isMovie,
          hasStartpos: header.hasStartpos,
          hasLoadOrderRules: header.hasLoadOrderRules,
          hasNativePatches: header.hasNativePatches,
          hasFlows: header.hasFlows,
          loadOrderRulesFileName: header.loadOrderRulesFileName,
          dependencyPacks: header.dependencyPacks,
        };
      }
      await writeFile(headersPath, await compress(Buffer.from(JSON.stringify(headerCache)), 1));
      return Object.keys(headerCache).length;
    };
    const customizableRun = async () => {
      const tables = [
        "units_to_groupings_military_permissions_tables",
        "building_culture_variants_tables",
        "faction_agent_permitted_subtypes_tables",
        "campaign_group_unique_agents_tables",
      ];
      if (commands) {
        const matches = await commands.customizableModsScan({
          game: "wh3",
          userDataPath,
          tables,
          packs: packs.map((packPath) => ({ path: packPath })),
        });
        return matches.length;
      }
      const tablesForMatching = tables.map((table) => `db\\${table}\\`).concat("whmmflows\\");
      for (const packPath of packs) {
        const currentStat = await stat(packPath);
        const cached = customCache[packPath];
        if (cached?.size === currentStat.size && cached.lastChangedLocal === currentStat.mtimeMs) continue;
        const pack = readPackIndex(packPath, { game: "wh3" });
        const found = tablesForMatching.filter((prefix) =>
          pack.entries.some((entry) =>
            prefix === "whmmflows\\" ? isPackedFlowName(entry.name) : entry.name.startsWith(prefix),
          ),
        );
        customCache[packPath] = {
          size: currentStat.size,
          lastChangedLocal: currentStat.mtimeMs,
          customizableTables: found,
        };
      }
      await writeFile(customPath, JSON.stringify(customCache));
      return Object.values(customCache).filter((entry) => entry.customizableTables.length > 0).length;
    };
    try {
      const headersCold = await measure(headerRun);
      const headersWarm = await measure(headerRun);
      const customizableCold = await measure(customizableRun);
      const customizableWarm = await measure(customizableRun);
      console.log(
        JSON.stringify({ mode, packCount: packs.length, headersCold, headersWarm, customizableCold, customizableWarm }),
      );
      expect(headersCold.count).toBe(packs.length);
      expect(headersWarm.count).toBe(packs.length);
    } finally {
      backend?.releaseMemory?.();
    }
  });
});
