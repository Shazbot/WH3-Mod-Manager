// S18-0 real-data dump harness (opt-in: WHMM_FIDELITY=1). Runs the REAL handlers and the REAL `registerAssetProtocol`
// over the vanilla game and the 14 profiling mods and writes JSON lines (one canonical-JSON sha256 per record) to
// WHMM_UVA_DUMP_DIR: the TS oracle of the Unit Viewer assets. S18-3 runs the same harness on the Rust path and compares
// with test/helpers/unitViewerAssetsCompare.ts.
//
//   WHMM_FIDELITY=1          enables the harness
//   WHMM_UVA_DUMP_DIR        output folder (required)
//   WHMM_UVA_ORACLE_DIR      optional: a finished dump to compare the new one with (`compare.json` is written, a difference fails)
//   WHMM_UVA_DETAILS_LIMIT   optional: details of the first N units only (default: every unit)
//   WHMM_UVA_MASK_ROOTS      painter roots sampled besides emp_ch_karl (default 40)
//   WHMM_PROFILE_USERDATA    the real userData the vanilla caches are copied from (default %APPDATA%/wh3mm); read only
//   WHMM_PROFILE_MODS        `;`-separated mod packs (default: the 14 profiling mods)
// Sections (files `<section>.jsonl`): prewarm (every roster group's card list), cards (every distinct unit card path
// through the protocol), details (every unit's `icons` map), icons (every distinct icon the details resolved, through the
// protocol), masks (the painter mask paths of a sample of roots, through the protocol), `summary.json`.
// Every asset record carries `model`: the winner recomputed from the pack list (first sorted mod, then vanilla packs
// last-of-manifest first) with its payload hash, and `modelMatch`, which is the D-PRIORITY check on real data.
// Read only: the game folder, the Workshop and the real userData. Per-run userData copies go to the temp folder.
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { describe, it, vi } from "vitest";

import { GAME_DIR, resolveCompatPackPaths } from "../helpers/compatPacks";
import {
  compareAssetDumps,
  makeFind,
  uvWinner,
  type DumpRecord,
  type ModelPack,
} from "../helpers/unitViewerAssetsCompare";
import {
  canonicalSha,
  decodePngRgba,
  loadFresh,
  makeMod,
  parseAnswer,
  sha256,
  type DriverState,
  type Loaded,
  type Mod,
} from "../helpers/visualsSessionDriver";
import { readPackIndex, readPayload, type CorePackEntry } from "../../src/packCore";
import { sortByNameAndLoadOrder } from "../../src/modSortingHelpers";
import { unitAssetUrl } from "../../src/assetUrls";
import { normalizePackFilePath, normalizePackFilePathKey } from "../../src/utility/packFilePathUtils";

const state = vi.hoisted(() => ({
  userData: "",
  handlers: new Map<string, (...args: unknown[]) => unknown>(),
  listeners: new Map<string, (...args: unknown[]) => unknown>(),
  protocolHandler: undefined as undefined | ((request: { url: string }) => Promise<Response> | Response),
  /** Every pack read of the asset path with the hash of each DDS read (the raw bytes TS never serves). */
  reads: [] as Array<{ pack: string; name: string; sha256?: string }>,
}));

vi.mock("electron", () => {
  const stub = (): unknown =>
    new Proxy(function () {}, {
      get: (_target, property) => (property === "then" ? undefined : stub()),
      apply: () => undefined,
      construct: () => ({}),
    });
  return {
    app: {
      getPath: (name: string) => (name === "userData" ? state.userData : path.join(state.userData, name)),
      getVersion: () => "0.0.0",
      getName: () => "wh3mm",
      getAppPath: () => process.cwd(),
      getLocale: () => "en-US",
      isPackaged: false,
      on: () => undefined,
      once: () => undefined,
      whenReady: () => Promise.resolve(),
      setAppUserModelId: () => undefined,
    },
    ipcMain: {
      removeHandler: (channel: string) => state.handlers.delete(channel),
      handle: (channel: string, fn: (...args: unknown[]) => unknown) => state.handlers.set(channel, fn),
      removeAllListeners: (channel: string) => state.listeners.delete(channel),
      on: (channel: string, fn: (...args: unknown[]) => unknown) => state.listeners.set(channel, fn),
      once: (channel: string, fn: (...args: unknown[]) => unknown) => state.listeners.set(channel, fn),
    },
    BrowserWindow: Object.assign(stub() as object, { getAllWindows: () => [], getFocusedWindow: () => null }),
    clipboard: stub(),
    dialog: stub(),
    shell: stub(),
    screen: stub(),
    Menu: stub(),
    net: stub(),
    session: stub(),
    protocol: {
      handle: (_scheme: string, fn: (request: { url: string }) => Promise<Response> | Response) => {
        state.protocolHandler = fn;
      },
      registerSchemesAsPrivileged: () => undefined,
    },
    nativeImage: stub(),
    powerMonitor: stub(),
    safeStorage: stub(),
    default: {},
  };
});

// Logs the pack reads of the asset path; a DDS read also logs the hash of its bytes (the served PNG hides them).
vi.mock("../../src/packFileSerializer", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../src/packFileSerializer")>();
  return {
    ...actual,
    readFromExistingPack: async (
      pack: { path: string; packedFiles: Array<{ name: string; buffer?: Buffer }> },
      options?: { filesToRead?: string[] },
    ) => {
      const result = await (actual.readFromExistingPack as (...args: unknown[]) => Promise<unknown>)(pack, options);
      const wanted = new Set((options?.filesToRead ?? []).filter((name) => /\.dds$/i.test(name)));
      const hashes = new Map<string, string>();
      if (wanted.size > 0)
        for (const file of pack.packedFiles)
          if (wanted.has(file.name) && file.buffer && !hashes.has(file.name))
            hashes.set(file.name, sha256(file.buffer));
      for (const name of options?.filesToRead ?? [])
        state.reads.push({ pack: pack.path, name, sha256: hashes.get(name) });
      return result;
    },
  };
});

vi.unmock("../../src/packsDataLoader");
vi.mock("electron-is-dev", () => ({ default: false }));
vi.mock("electron-log/main", () => {
  const log = Object.assign(() => undefined, {
    initialize: () => undefined,
    transports: { file: {}, console: {} },
    errorHandler: { startCatching: () => undefined },
    functions: {},
    scope: () => log,
    info: () => undefined,
    warn: () => undefined,
    error: () => undefined,
    debug: () => undefined,
    log: () => undefined,
  });
  return { default: log };
});

const env = process.env;
const enabled = env.WHMM_FIDELITY === "1";
const describeDump = enabled ? describe : describe.skip;
const driverState = state as DriverState;
const REAL_USER_DATA = env.WHMM_PROFILE_USERDATA ?? path.join(env.APPDATA ?? "", "wh3mm");
const WORK_ROOT = path.join(os.tmpdir(), "s18-0", `real-${process.pid}`);
const EXPIRED = /session expired/i;

/** The vanilla caches that exist for every user once the app has run (feature caches are never copied). */
const VANILLA_CACHE_FILES = [
  /^vanilla-db-cache-wh3\.bin$/,
  /^vanilla-loc-cache-wh3-.*\.bin(\.id)?$/,
  /^vanilla-pack-index-wh3\.bin$/,
  /^vanilla-pack-files-cache\.bin$/,
  /^default-table-versions-cache\.bin$/,
];

// ---- the dump files ---------------------------------------------------------------------------------------------------
class Dump {
  readonly timings: Record<string, number> = {};
  readonly counts: Record<string, number> = {};
  readonly records: DumpRecord[] = [];
  constructor(readonly dir: string) {
    fs.mkdirSync(dir, { recursive: true });
  }
  write(file: string, record: { id: string; kind: string } & Record<string, unknown>) {
    const full: DumpRecord = { ...record, sha256: canonicalSha(record) };
    fs.appendFileSync(path.join(this.dir, `${file}.jsonl`), `${JSON.stringify(full)}\n`);
    this.counts[file] = (this.counts[file] ?? 0) + 1;
    this.records.push(full);
  }
  async time<T>(label: string, action: () => Promise<T>): Promise<T> {
    const start = performance.now();
    try {
      return await action();
    } finally {
      this.timings[label] = Math.round(performance.now() - start);
      console.warn(`[s18-0] ${label}: ${this.timings[label]} ms`);
    }
  }
}

// ---- the pack model ---------------------------------------------------------------------------------------------------
const IMAGE_NAME = /\.(png|webp|jpe?g|dds|gif|bmp|svg|tga)$/i;
interface Idx extends ModelPack {
  entries: Map<string, CorePackEntry>;
}
const indexes = new Map<string, Idx>();
const loadIdx = (packPath: string, isMod: boolean): Idx => {
  const cached = indexes.get(packPath);
  if (cached) return cached;
  const entries = new Map<string, CorePackEntry>();
  const names: string[] = [];
  if (fs.existsSync(packPath)) {
    for (const entry of readPackIndex(packPath, { game: "wh3" }).entries) {
      if (!IMAGE_NAME.test(entry.name)) continue;
      names.push(entry.name);
      if (!entries.has(entry.name)) entries.set(entry.name, entry);
    }
  }
  const idx: Idx = { packPath, isMod, find: makeFind(names), entries };
  indexes.set(packPath, idx);
  return idx;
};

/** The session's order, highest priority first: the first sorted mod ... then the vanilla packs last-of-manifest first. */
const uvPackOrder = (dataFolder: string, allVanillaPackNames: string[], mods: Mod[]): Idx[] => {
  const vanilla = allVanillaPackNames
    .filter((name) => !/^(audio_|movies|terrain|tile)/.test(name))
    .map((name) => path.join(dataFolder, name));
  const sorted = sortByNameAndLoadOrder(mods).map((mod) => mod.path);
  return [
    ...sorted.map((packPath) => loadIdx(packPath, true)),
    ...vanilla.toReversed().map((packPath) => loadIdx(packPath, false)),
  ];
};

const payloadHashes = new Map<string, string>();
const payloadSha = async (idx: Idx, name: string): Promise<string | undefined> => {
  const key = `${idx.packPath}|${name}`;
  const known = payloadHashes.get(key);
  if (known) return known;
  const entry = idx.entries.get(name);
  if (!entry) return undefined;
  const hash = sha256(await readPayload({ path: idx.packPath, game: "wh3" }, entry));
  payloadHashes.set(key, hash);
  return hash;
};

const pick = <T>(items: T[], count: number): T[] => {
  if (items.length <= count) return items;
  return Array.from({ length: count }, (_, index) => items[Math.floor((index * items.length) / count)]);
};

describeDump("Unit Viewer asset real-data dump (TypeScript oracle)", () => {
  it(
    "dumps the unit-asset protocol, details icons and prewarm over the game and the profiling mods",
    async () => {
      const dumpDir = env.WHMM_UVA_DUMP_DIR;
      if (!dumpDir) throw new Error("WHMM_UVA_DUMP_DIR is required");
      const dump = new Dump(dumpDir);
      for (const name of ["prewarm", "cards", "details", "icons", "masks"])
        fs.rmSync(path.join(dumpDir, `${name}.jsonl`), { force: true });
      const log = (line: string) => console.warn(`[s18-0] ${line}`);
      const { modPaths, allVanillaPackNames } = resolveCompatPackPaths(log);
      const dataFolder = path.join(GAME_DIR, "data");
      const allMods = modPaths.map((modPath) => makeMod(modPath));
      fs.rmSync(WORK_ROOT, { recursive: true, force: true });
      fs.mkdirSync(WORK_ROOT, { recursive: true });

      const userData = path.join(WORK_ROOT, "userdata");
      fs.mkdirSync(userData);
      if (fs.existsSync(REAL_USER_DATA))
        for (const name of fs.readdirSync(REAL_USER_DATA))
          if (VANILLA_CACHE_FILES.some((pattern) => pattern.test(name)))
            fs.copyFileSync(path.join(REAL_USER_DATA, name), path.join(userData, name));
      const loaded: Loaded = await loadFresh(driverState, { userData, allVanillaPackNames, dataFolder });
      if (!fs.existsSync(path.join(userData, "vanilla-db-cache-wh3.bin"))) {
        const { getVanillaDbCacheReader } = await import("../../src/vanillaDbCache/store");
        await getVanillaDbCacheReader();
        log("primed the vanilla DB cache (untimed)");
      }
      loaded.appData.enabledMods = allMods;

      const catalog = await dump.time("catalog", async () => {
        const answer = parseAnswer(await loaded.call("getUnitViewerCatalog", allMods));
        if (!answer.success) throw new Error(`catalog failed: ${answer.error}`);
        return answer as {
          sessionId: string;
          groups: Array<{
            key: string;
            units: Array<{ key: string; unitCardPath?: string; variantMeshPath?: string }>;
          }>;
        };
      });
      const sessionId = catalog.sessionId;
      const sessionLabel = (value: unknown) =>
        JSON.parse(JSON.stringify(value).split(encodeURIComponent(sessionId)).join("<session>"));
      const units = catalog.groups.flatMap((group) => group.units);
      const unique = <T>(items: T[]) => [...new Set(items)];
      const cardPaths = unique(
        units.map((unit) => unit.unitCardPath).filter((value): value is string => !!value),
      ).toSorted();
      log(`${units.length} units, ${catalog.groups.length} groups, ${cardPaths.length} distinct card paths`);

      const order = await dump.time("pack-model", async () => uvPackOrder(dataFolder, allVanillaPackNames, allMods));

      // One asset through the protocol, with the model's winner and the D-PRIORITY check.
      let mismatches = 0;
      const asset = async (file: string, section: string, requested: string) => {
        const first = state.reads.length;
        const response = await loaded.fetchProtocol(unitAssetUrl(sessionId, requested));
        const body = Buffer.from(await response.arrayBuffer());
        const winner = uvWinner(order, requested);
        const owner = winner ? order.find((pack) => pack.packPath === winner.packPath) : undefined;
        const modelSha = winner && owner ? await payloadSha(owner, winner.fileName) : undefined;
        const record: Record<string, unknown> = {
          id: `${section}/${normalizePackFilePathKey(requested)}`,
          kind: "asset",
          section,
          path: requested,
          status: response.status,
          mime: response.headers.get("content-type"),
          cacheControl: response.headers.get("cache-control"),
          model: winner ? { pack: path.basename(winner.packPath), file: winner.fileName, sha256: modelSha } : null,
        };
        let served: string | undefined;
        if (response.status === 200 && /\.dds$/i.test(winner?.fileName ?? requested)) {
          const png = decodePngRgba(body);
          Object.assign(record, {
            rgbaSha256: png.rgbaSha256,
            width: png.width,
            height: png.height,
            pngSha256: png.pngSha256,
            pngBytes: png.pngBytes,
          });
          // the DDS the read logged for this request (the cache may hold it from an earlier read)
          const read = state.reads
            .slice(first)
            .find((item) => item.sha256 && item.name.toLowerCase() === winner?.fileName.toLowerCase());
          served = read?.sha256;
          if (served) record.rawSha256 = served;
        } else if (response.status === 200) {
          record.bytes = body.length;
          record.rawSha256 = served = sha256(body);
        }
        // expected: a hit serves the winner's bytes, a miss has no winner (a 500 is a failed decode, not a priority matter)
        record.modelMatch =
          response.status === 500
            ? null
            : response.status === 200
              ? served === undefined
                ? null
                : served === modelSha
              : winner === undefined;
        if (record.modelMatch === false) mismatches += 1;
        dump.write(file, record as { id: string; kind: string });
        return record;
      };

      // ---- 1. the roster prewarm lists: unique card paths of each group, on a cold session
      await dump.time("prewarm", async () => {
        for (const group of catalog.groups) {
          const requested = unique(
            group.units.map((unit) => unit.unitCardPath).filter((value): value is string => !!value),
          );
          const answer = await loaded.call("prewarmUnitViewerAssets", sessionId, requested);
          const resolved: string[] = answer.resolved ?? [];
          dump.write("prewarm", {
            id: `prewarm/${group.key}`,
            kind: "prewarm",
            group: group.key,
            success: answer.success,
            error: answer.error,
            requested: requested.length,
            requestedSha: canonicalSha(requested),
            resolvedCount: resolved.length,
            resolved,
            resolvedOrderSha: canonicalSha(resolved),
            resolvedSorted: resolved.toSorted(),
          });
        }
      });

      // ---- 2. every distinct card path through the protocol
      await dump.time("cards", async () => {
        for (const requested of cardPaths) await asset("cards", "card", requested);
      });

      // ---- 3. the details icons maps, then every distinct icon through the protocol
      const iconPaths = new Set<string>();
      const limit = env.WHMM_UVA_DETAILS_LIMIT ? Number(env.WHMM_UVA_DETAILS_LIMIT) : units.length;
      const detailUnits = units.slice(0, limit);
      await dump.time("details", async () => {
        for (const unit of detailUnits) {
          const answer = await loaded.call("getUnitViewerDetails", sessionId, unit.key);
          const icons = Object.entries((answer.icons ?? {}) as Record<string, string>).toSorted(([a], [b]) =>
            a < b ? -1 : 1,
          );
          for (const [iconPath] of icons) iconPaths.add(iconPath);
          dump.write("details", {
            id: `details/${unit.key}`,
            kind: "details",
            unit: unit.key,
            success: answer.success,
            error: answer.error,
            iconCount: icons.length,
            icons: sessionLabel(Object.fromEntries(icons)),
          });
        }
      });
      await dump.time("icons", async () => {
        for (const requested of [...iconPaths].toSorted()) await asset("icons", "icon", requested);
      });

      // ---- 4. the painter mask paths of a sample of roots (sequential: each cold DDS read logs its raw hash)
      await dump.time("masks", async () => {
        const roots = unique(
          units.map((unit) => unit.variantMeshPath).filter((value): value is string => !!value),
        ).toSorted();
        const karl = roots.find((root) => root.toLowerCase().endsWith("emp_ch_karl.variantmeshdefinition"));
        const sample = unique([...(karl ? [karl] : []), ...pick(roots, Number(env.WHMM_UVA_MASK_ROOTS ?? 40))]);
        const maskPaths = new Set<string>(["mask_path", "commontextures\\default_black.dds"]);
        for (const root of sample) {
          const answer = await loaded.call("getUnitPainterFactionMaskBindings", sessionId, root);
          const bindings = (answer.bindings ?? []) as Array<{ maskUrl: string }>;
          dump.write("masks", {
            id: `bindings/${normalizePackFilePathKey(root)}`,
            kind: "bindings",
            root,
            success: answer.success,
            error: answer.error,
            maskPaths: bindings.map((binding) => decodeURIComponent(binding.maskUrl.split("/").pop() ?? "")),
          });
          for (const binding of bindings) maskPaths.add(decodeURIComponent(binding.maskUrl.split("/").pop() ?? ""));
        }
        for (const requested of [...maskPaths].toSorted()) await asset("masks", "mask", requested);
        log(`${sample.length} roots sampled, ${maskPaths.size} distinct mask paths`);
      });

      // ---- the summary
      const statusCounts: Record<string, number> = {};
      for (const record of dump.records)
        if (record.kind === "asset")
          statusCounts[`${record.section}:${record.status}`] =
            (statusCounts[`${record.section}:${record.status}`] ?? 0) + 1;
      const failedDetails = dump.records.filter((record) => record.kind === "details" && record.success === false);
      const summary = {
        commit: "0ae0f26d",
        mods: modPaths.map((modPath) => path.basename(modPath)),
        units: units.length,
        groups: catalog.groups.length,
        detailsDumped: detailUnits.length,
        detailsTotal: units.length,
        cardPaths: cardPaths.length,
        iconPaths: iconPaths.size,
        counts: dump.counts,
        statusCounts,
        detailsFailed: failedDetails.length,
        expiredAnswers: dump.records.filter((record) => EXPIRED.test(String(record.error ?? ""))).length,
        modelMismatches: mismatches,
        timingsMs: dump.timings,
        node: process.version,
      };
      fs.writeFileSync(path.join(dumpDir, "summary.json"), JSON.stringify(summary, null, 1));
      log(JSON.stringify(summary));

      if (env.WHMM_UVA_ORACLE_DIR) {
        const oracle: DumpRecord[] = [];
        for (const file of fs.readdirSync(env.WHMM_UVA_ORACLE_DIR).filter((name) => name.endsWith(".jsonl")))
          for (const line of fs.readFileSync(path.join(env.WHMM_UVA_ORACLE_DIR, file), "utf8").split("\n"))
            if (line.trim()) oracle.push(JSON.parse(line));
        const result = compareAssetDumps(oracle, dump.records, { packs: order });
        fs.writeFileSync(path.join(dumpDir, "compare.json"), JSON.stringify(result, null, 1));
        log(
          `compare: ${result.compared} compared, ${result.identical} identical, ${result.unexpected.length} unexpected, ${result.missing.length} missing, ${result.extra.length} extra`,
        );
        if (!result.ok) throw new Error(`the dump differs from ${env.WHMM_UVA_ORACLE_DIR}: see compare.json`);
      }
      fs.rmSync(WORK_ROOT, { recursive: true, force: true });
      if (mismatches > 0)
        throw new Error(`${mismatches} record(s) where TS served other bytes than the first sorted mod's file`);
    },
    30 * 60 * 1000,
  );
});
