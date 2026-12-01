// The pure helpers of the `runGlobalSearch` handler (src/backend/globalSearch.ts), the main-side event subscription it
// relies on through the real addon (one end to end `global_search`), and the close-before-publish rule for the cache
// files the backend keeps open (src/backend/cacheHandles.ts, `publishCacheFiles`).
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { afterAll, afterEach, describe, expect, it, vi } from "vitest";

const sent: { channel: string; args: unknown[] }[] = [];
vi.mock("electron", () => ({
  BrowserWindow: {
    getAllWindows: () => [
      {
        isDestroyed: () => false,
        webContents: {
          isDestroyed: () => false,
          send: (channel: string, ...args: unknown[]) => sent.push({ channel, args }),
        },
      },
    ],
  },
  ipcMain: {},
}));

import {
  buildGlobalSearchArgs,
  canceledGlobalSearchResponse,
  createGlobalSearchEventListener,
  failedGlobalSearchResponse,
  toGlobalSearchResponse,
  vanillaSourcesNeeded,
} from "../../src/backend/globalSearch";
import { createMainCommands, getMainBackend, subscribeBackendEvents } from "../../src/backend/main";
import type { SearchResponse } from "../../src/backend/bindings";
import { resolveSearchTargets, type GlobalSearchTarget } from "../../src/globalSearch/plan";
import type { GlobalSearchProgress, GlobalSearchRequest, GlobalSearchResultBatch } from "../../src/globalSearch/types";
import { getNativeBinding, resetNativeBindingForTests } from "../../src/native/loader";
import { writeRawPack } from "../../src/packCore";
import { publishCacheFiles } from "../../src/vanillaCacheFiles";
import { buildVanillaLocCacheBytes } from "../helpers/tsVanillaCacheBuilders";
import { metadata } from "../helpers/vanillaCacheSynthetic";

const env = process.env;
const binding = getNativeBinding();
const root = mkdtempSync(path.join(os.tmpdir(), "whmm-global-search-main-"));
afterAll(() => rmSync(root, { recursive: true, force: true }));
afterEach(() => {
  delete env.WHMM_NATIVE;
  resetNativeBindingForTests();
});

const request = (overrides: Partial<GlobalSearchRequest> = {}): GlobalSearchRequest => ({
  searchId: "s-1",
  query: "needle",
  caseSensitive: false,
  regex: false,
  kinds: { db: true, loc: true, text: true, rigidModel: false },
  sources: [{ kind: "vanilla" }, { kind: "pack", path: "C:\\mods\\a.pack" }],
  ...overrides,
});

describe("vanillaSourcesNeeded", () => {
  const target = (kind: GlobalSearchTarget["kind"], kinds: GlobalSearchTarget["kinds"]): GlobalSearchTarget => ({
    kind,
    label: kind,
    kinds,
    ...(kind === "pack" ? { path: "a.pack" } : {}),
  });

  it("asks for a vanilla source only when a vanilla target wants its kind", () => {
    expect(vanillaSourcesNeeded([target("pack", ["db", "loc", "text"])])).toEqual({
      db: false,
      loc: false,
      files: false,
    });
    expect(vanillaSourcesNeeded([target("vanilla", ["db"])])).toEqual({ db: true, loc: false, files: false });
    expect(vanillaSourcesNeeded([target("vanilla", ["loc"])])).toEqual({ db: false, loc: true, files: false });
    expect(vanillaSourcesNeeded([target("vanilla", ["text"])])).toEqual({ db: false, loc: false, files: true });
    expect(vanillaSourcesNeeded([target("vanilla", ["rigidModel"])])).toEqual({ db: false, loc: false, files: true });
    expect(vanillaSourcesNeeded([target("vanilla", ["db", "loc", "text"]), target("pack", ["db"])])).toEqual({
      db: true,
      loc: true,
      files: true,
    });
    expect(vanillaSourcesNeeded([])).toEqual({ db: false, loc: false, files: false });
  });
});

describe("buildGlobalSearchArgs", () => {
  const targets = resolveSearchTargets(request(), {
    allMods: [{ path: "C:\\mods\\a.pack", name: "a.pack", humanName: "Mod A", hasUnsavedChanges: true }],
  });

  it("maps the request, the resolved targets and the vanilla sources", () => {
    const index = {
      identity: { game: "wh3", dataFolder: "data", manifestSize: 1, manifestMtimeMs: 2, packCount: 3 },
      path: "C:\\user\\vanilla-pack-index-wh3.bin",
    };
    const args = buildGlobalSearchArgs({
      request: request({
        locSearchIn: "keys",
        maxResults: 10,
        maxResultsPerTarget: 5,
        maxResultsPerFile: 2,
        maxFileBytes: 99,
      }),
      targets,
      game: "wh3",
      schemaPath: "C:\\app\\schema_wh3.json.zst",
      vanillaDbCachePath: "C:\\user\\vanilla-db-cache-wh3.bin",
      vanillaLocCachePath: "C:\\user\\vanilla-loc-cache-wh3-1.bin",
      vanillaPackIndex: index,
      vanillaPackPathsInLoadOrder: ["C:\\data\\a.pack", "C:\\data\\b.pack"],
    });
    expect(args).toEqual({
      searchId: "s-1",
      query: "needle",
      caseSensitive: false,
      regex: false,
      locSearchIn: "keys",
      maxResults: 10,
      maxResultsPerTarget: 5,
      maxResultsPerFile: 2,
      maxFileBytes: 99,
      targets: [
        { kind: "vanilla", label: "Vanilla", kinds: ["db", "loc", "text"] },
        {
          kind: "pack",
          path: "C:\\mods\\a.pack",
          label: "Mod A",
          kinds: ["db", "loc", "text"],
          hasUnsavedChanges: true,
        },
      ],
      game: "wh3",
      schemaPath: "C:\\app\\schema_wh3.json.zst",
      vanillaDbCachePath: "C:\\user\\vanilla-db-cache-wh3.bin",
      vanillaLocCachePath: "C:\\user\\vanilla-loc-cache-wh3-1.bin",
      vanillaPackIndex: index,
      vanillaPackPathsInLoadOrder: ["C:\\data\\a.pack", "C:\\data\\b.pack"],
    });
  });

  it("leaves out what is absent, so Rust reports the missing source itself", () => {
    const args = buildGlobalSearchArgs({
      request: request(),
      targets,
      game: "wh3",
      schemaPath: "s",
      vanillaPackIndex: null,
      vanillaPackPathsInLoadOrder: [],
    });
    expect(Object.keys(args).sort()).toEqual(
      [
        "caseSensitive",
        "game",
        "query",
        "regex",
        "schemaPath",
        "searchId",
        "targets",
        "vanillaPackIndex",
        "vanillaPackPathsInLoadOrder",
      ].sort(),
    );
  });
});

describe("createGlobalSearchEventListener", () => {
  const progressJson = (requestId: string | null, extra: object = {}) =>
    JSON.stringify({
      requestId,
      searchId: "s-1",
      stage: "pack",
      targetsDone: 1,
      targetsTotal: 3,
      filesScanned: 7,
      currentLabel: "Mod A",
      resultCount: 4,
      elapsedMs: 12.5,
      ...extra,
    });

  it("forwards the progress and the result batches of its request only", () => {
    const progress: GlobalSearchProgress[] = [];
    const batches: GlobalSearchResultBatch[] = [];
    const listener = createGlobalSearchEventListener("req-1", {
      onProgress: (p) => progress.push(p),
      onResults: (b) => batches.push(b),
    });
    listener("global_search_progress", progressJson("req-1"));
    listener("global_search_progress", progressJson("req-2"));
    listener("global_search_progress", progressJson(null));
    listener(
      "global_search_results",
      JSON.stringify({ requestId: "req-1", searchId: "s-1", results: [{ kind: "text" }] }),
    );
    listener(
      "global_search_results",
      JSON.stringify({ requestId: "req-2", searchId: "s-1", results: [{ kind: "db" }] }),
    );
    listener("compat_progress", progressJson("req-1"));
    listener("global_search_progress", "not json");
    expect(progress).toEqual([
      {
        searchId: "s-1",
        stage: "pack",
        targetsDone: 1,
        targetsTotal: 3,
        filesScanned: 7,
        currentLabel: "Mod A",
        resultCount: 4,
        elapsedMs: 12.5,
      },
    ]);
    expect(batches).toEqual([{ searchId: "s-1", results: [{ kind: "text" }] }]);
  });

  it("maps a missing label and a null elapsed time the way the panel expects", () => {
    const progress: GlobalSearchProgress[] = [];
    const listener = createGlobalSearchEventListener("req-1", {
      onProgress: (p) => progress.push(p),
      onResults: () => undefined,
    });
    listener("global_search_progress", progressJson("req-1", { currentLabel: null, elapsedMs: null }));
    expect(progress[0]).toEqual({
      searchId: "s-1",
      stage: "pack",
      targetsDone: 1,
      targetsTotal: 3,
      filesScanned: 7,
      resultCount: 4,
      elapsedMs: 0,
    });
    expect("currentLabel" in progress[0]).toBe(false);
  });
});

describe("responses", () => {
  const wire = (overrides: Partial<SearchResponse> = {}): SearchResponse => ({
    success: true,
    searchId: "s-1",
    canceled: false,
    truncated: false,
    results: [],
    counts: { db: 0, loc: 0, text: 0, rigidModel: 0 },
    targetsSearched: 2,
    filesScanned: 3,
    skippedFiles: [],
    warnings: ["w"],
    elapsedMs: 5,
    error: null,
    ...overrides,
  });

  it("turns the wire response into a GlobalSearchResponse", () => {
    const ok = toGlobalSearchResponse(wire({ elapsedMs: null }));
    expect(ok.elapsedMs).toBe(0);
    expect("error" in ok).toBe(false);
    expect(ok.warnings).toEqual(["w"]);
    const failed = toGlobalSearchResponse(wire({ success: false, error: "Search query is empty." }));
    expect(failed.success).toBe(false);
    expect(failed.error).toBe("Search query is empty.");
    expect(toGlobalSearchResponse(wire({ canceled: true })).canceled).toBe(true);
  });

  it("builds the canceled and failed responses of the handler", () => {
    expect(canceledGlobalSearchResponse("s-1")).toMatchObject({
      success: true,
      canceled: true,
      searchId: "s-1",
      results: [],
    });
    expect(failedGlobalSearchResponse("s-1", false, "boom")).toMatchObject({
      success: false,
      canceled: false,
      error: "boom",
    });
    expect(failedGlobalSearchResponse("s-1", true, "boom").canceled).toBe(true);
  });
});

describe.skipIf(!binding)("global_search through the main backend", () => {
  const schemaPath = path.resolve("schema", "schema_wh3.json.zst");
  const writePack = async (name: string, files: Array<[string, string]>) => {
    const file = path.join(root, name);
    await writeRawPack(
      file,
      files.map(([entry, text]) => ({ name: entry, buffer: Buffer.from(text) })),
      metadata,
    );
    return file;
  };

  it("delivers progress and result batches to subscribers only, and unavailable vanilla sources only warn", async () => {
    const packA = await writePack("a.pack", [["script\\a.lua", "a needle here\nand needle again"]]);
    const packB = await writePack("b.pack", [
      ["script\\b.lua", "no match"],
      ["ui\\b.txt", "NEEDLE"],
    ]);
    const req = request({
      sources: [{ kind: "vanilla" }, { kind: "pack", path: packA }, { kind: "pack", path: packB }],
    });
    const targets = resolveSearchTargets(req, {});
    const requestId = "main-gs-1";
    const progress: GlobalSearchProgress[] = [];
    const batches: GlobalSearchResultBatch[] = [];
    const unsubscribe = subscribeBackendEvents(
      createGlobalSearchEventListener(requestId, {
        onProgress: (p) => progress.push(p),
        onResults: (b) => batches.push(b),
      }),
    );
    sent.length = 0;
    try {
      const response = toGlobalSearchResponse(
        await createMainCommands().globalSearch(
          buildGlobalSearchArgs({
            request: req,
            targets,
            game: "wh3",
            schemaPath,
            vanillaPackIndex: null,
            vanillaPackPathsInLoadOrder: [],
          }),
          requestId,
        ),
      );
      // events can trail the promise
      for (let i = 0; i < 100 && progress.at(-1)?.stage !== "done"; i++)
        await new Promise((resolve) => setTimeout(resolve, 10));
      expect(response.success).toBe(true);
      expect(response.canceled).toBe(false);
      expect(response.counts.text).toBe(3);
      expect(response.targetsSearched).toBe(3);
      expect(response.warnings).toEqual(
        expect.arrayContaining([
          "Base game DB cache unavailable.",
          "Base game localisation cache unavailable.",
          "Base game pack file index unavailable.",
        ]),
      );
      expect(progress[0].stage).toBe("planning");
      expect(progress.at(-1)?.stage).toBe("done");
      expect(progress.every((p) => p.searchId === "s-1")).toBe(true);
      expect(batches.flatMap((b) => b.results)).toEqual(response.results);
      // the panel is fed by the handler, never by the raw events
      expect(sent.filter((s) => s.channel === "backendEvent" && String(s.args[0]).startsWith("global_search"))).toEqual(
        [],
      );
    } finally {
      unsubscribe();
    }
  });

  it("reports an unrunnable query as success false with the message", async () => {
    const req = request({ query: "", sources: [{ kind: "pack", path: "x.pack" }] });
    const response = toGlobalSearchResponse(
      await createMainCommands().globalSearch(
        buildGlobalSearchArgs({
          request: req,
          targets: resolveSearchTargets(req, {}),
          game: "wh3",
          schemaPath,
          vanillaPackIndex: null,
          vanillaPackPathsInLoadOrder: [],
        }),
        "main-gs-2",
      ),
    );
    expect(response).toMatchObject({ success: false, error: "Search query is empty.", canceled: false });
  });

  it("a cancelled run resolves with canceled true and the results so far, not with an error", async () => {
    const packs: string[] = [];
    for (let i = 0; i < 40; i++)
      packs.push(await writePack(`many-${i}.pack`, [["script\\x.lua", "needle needle needle"]]));
    const req = request({ sources: packs.map((p) => ({ kind: "pack" as const, path: p })) });
    const requestId = "main-gs-3";
    let reports = 0;
    const unsubscribe = subscribeBackendEvents(
      createGlobalSearchEventListener(requestId, {
        onProgress: () => {
          if (++reports === 3) getMainBackend().cancel(requestId);
        },
        onResults: () => undefined,
      }),
    );
    try {
      const response = toGlobalSearchResponse(
        await createMainCommands().globalSearch(
          buildGlobalSearchArgs({
            request: req,
            targets: resolveSearchTargets(req, {}),
            game: "wh3",
            schemaPath,
            vanillaPackIndex: null,
            vanillaPackPathsInLoadOrder: [],
          }),
          requestId,
        ),
      );
      expect(response.success).toBe(true);
      expect(response.canceled).toBe(true);
      expect(response.results.length).toBeLessThan(40 * 3);
    } finally {
      unsubscribe();
    }
  });
});

describe.skipIf(!binding)("close before publish", () => {
  it("publishCacheFiles makes the backend drop its handle on the file it replaces", async () => {
    const dir = path.join(root, "publish");
    mkdirSync(dir, { recursive: true });
    const cachePath = path.join(dir, "vanilla-loc-cache-wh3-test.bin");
    writeFileSync(cachePath, buildVanillaLocCacheBytes([["key_one", "needle one"]]));
    const commands = createMainCommands();
    // the backend now holds the file open (Windows would refuse to rename over it)
    expect(await commands.vanillaLocCacheOpen({ path: cachePath })).toMatchObject({ status: "ready", count: 1 });

    const replacement = buildVanillaLocCacheBytes([
      ["key_one", "needle one"],
      ["key_two", "needle two"],
    ]);
    expect(await publishCacheFiles({ cachePath, cacheBytes: replacement })).toBe(true);
    expect(existsSync(cachePath)).toBe(true);
    // already released by the publish, so there is nothing left to close
    expect(await commands.vanillaCacheClose({ path: cachePath })).toEqual({ closed: false });
    // and the next read opens the new file
    expect(await commands.vanillaLocCacheOpen({ path: cachePath })).toMatchObject({ status: "ready", count: 2 });
    await commands.vanillaCacheClose({ path: cachePath });
  });
});
