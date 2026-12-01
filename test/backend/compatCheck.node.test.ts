// The pure helpers of the `getCompatData` handler (src/backend/compatCheck.ts) and the main-side backend event
// subscription it relies on (src/backend/main.ts), through the real addon.
import { mkdtempSync, existsSync, rmSync } from "node:fs";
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
  buildCompatCheckArgs,
  compatAnalysisCacheFileName,
  COMPAT_PROGRESS_THROTTLE_MS,
  createCompatProgressListener,
  emptyPackCollisions,
} from "../../src/backend/compatCheck";
import { createMainCommands, getMainBackend, subscribeBackendEvents } from "../../src/backend/main";
import { getNativeBinding, resetNativeBindingForTests } from "../../src/native/loader";
import { writeRawPack } from "../../src/packCore";

const env = process.env;
const binding = getNativeBinding();
const root = mkdtempSync(path.join(os.tmpdir(), "whmm-compat-check-"));
afterAll(() => rmSync(root, { recursive: true, force: true }));
afterEach(() => {
  delete env.WHMM_NATIVE;
  resetNativeBindingForTests();
});

const progress = (requestId: string | null, currentIndex: number, maxIndex: number, type: string) =>
  JSON.stringify({ requestId, currentIndex, maxIndex, firstPackName: "a.pack", secondPackName: "b.pack", type });

describe("buildCompatCheckArgs", () => {
  it("keeps the mod order and maps every option", () => {
    const args = buildCompatCheckArgs({
      mods: [{ path: "C:\\mods\\b.pack" }, { path: "C:\\mods\\a.pack" }],
      vanillaPackPaths: ["C:\\data\\data.pack"],
      game: "wh3",
      schemaPath: "C:\\app\\schema\\schema_wh3.json.zst",
      vanillaDbCachePath: "C:\\user\\vanilla-db-cache-wh3.bin",
      isCompatCheckingVanillaPacks: true,
      allVanillaPackNames: new Set(["data.pack", "boot.pack"]),
      analysisCachePath: "C:\\user\\compat-analysis-cache-wh3.bin",
      appVersion: "1.2.3",
    });
    expect(args).toEqual({
      modPackPaths: ["C:\\mods\\b.pack", "C:\\mods\\a.pack"],
      vanillaPackPaths: ["C:\\data\\data.pack"],
      game: "wh3",
      schemaPath: "C:\\app\\schema\\schema_wh3.json.zst",
      vanillaDbCachePath: "C:\\user\\vanilla-db-cache-wh3.bin",
      options: { isCompatCheckingVanillaPacks: true, allVanillaPackNames: ["data.pack", "boot.pack"] },
      analysisCachePath: "C:\\user\\compat-analysis-cache-wh3.bin",
      appVersion: "1.2.3",
    });
  });

  it("leaves the vanilla DB cache out when there is none", () => {
    const args = buildCompatCheckArgs({
      mods: [],
      vanillaPackPaths: [],
      game: "wh2",
      schemaPath: "s",
      isCompatCheckingVanillaPacks: false,
      allVanillaPackNames: [],
      analysisCachePath: "c",
      appVersion: "v",
    });
    expect("vanillaDbCachePath" in args).toBe(false);
    expect(compatAnalysisCacheFileName("wh2")).toBe("compat-analysis-cache-wh2.bin");
  });
});

describe("createCompatProgressListener", () => {
  it("ignores other events and other requests, and maps the payload", () => {
    const out: PackCollisionsCheckProgressData[] = [];
    const listener = createCompatProgressListener(
      "req",
      (p) => out.push(p),
      () => 1000,
    );
    listener("dev_ticker", progress("req", 0, 5, "MissingKeys"));
    listener("compat_progress", progress("other", 0, 5, "MissingKeys"));
    listener("compat_progress", progress(null, 0, 5, "MissingKeys"));
    listener("compat_progress", "not json");
    expect(out).toEqual([]);
    listener("compat_progress", progress("req", 2, 5, "MissingKeys"));
    expect(out).toEqual([
      { currentIndex: 2, maxIndex: 5, firstPackName: "a.pack", secondPackName: "b.pack", type: "MissingKeys" },
    ]);
  });

  it("throttles to 50 ms but always passes stage boundaries and the final update", () => {
    const out: PackCollisionsCheckProgressData[] = [];
    let now = 1000;
    const listener = createCompatProgressListener(
      "req",
      (p) => out.push(p),
      () => now,
    );
    listener("compat_progress", progress("req", 0, 9, "MissingKeys")); // first: a stage boundary
    now += 10;
    listener("compat_progress", progress("req", 1, 9, "MissingKeys")); // too soon
    now += 10;
    listener("compat_progress", progress("req", 2, 9, "MissingKeys")); // too soon
    now += COMPAT_PROGRESS_THROTTLE_MS;
    listener("compat_progress", progress("req", 3, 9, "MissingKeys")); // enough time has passed
    listener("compat_progress", progress("req", 0, 9, "Files")); // a new stage
    listener("compat_progress", progress("req", 1, 9, "Files")); // too soon
    listener("compat_progress", progress("req", 9, 9, "Files")); // final
    expect(out.map((p) => [p.type, p.currentIndex])).toEqual([
      ["MissingKeys", 0],
      ["MissingKeys", 3],
      ["Files", 0],
      ["Files", 9],
    ]);
  });
});

describe("emptyPackCollisions", () => {
  it("is a new object with every section empty", () => {
    const first = emptyPackCollisions();
    expect(first).toEqual({
      packFileCollisions: [],
      packTableCollisions: [],
      missingTableReferences: {},
      uniqueIdsCollisions: {},
      scriptListenerCollisions: {},
      packFileAnalysisErrors: {},
      missingFileRefs: {},
    });
    expect(emptyPackCollisions()).not.toBe(first);
  });
});

const metadata = {
  game: "wh3" as const,
  byteMask: 3,
  refFileCount: 0,
  headerBuffer: Buffer.from([255, 255, 255, 127]),
  dependencies: [] as string[],
};

describe.skipIf(!binding)("main-side backend events through the real addon", () => {
  it("delivers compat_progress to subscribers only, and a repeat run writes then reuses the analysis cache", async () => {
    const packs: string[] = [];
    for (const name of ["a.pack", "b.pack", "c.pack"]) {
      const file = path.join(root, name);
      await writeRawPack(
        file,
        [
          { name: "ui\\broken.xml", buffer: Buffer.from("<a><b></a>") },
          { name: `x\\${name}.txt`, buffer: Buffer.from(name) },
        ],
        metadata,
      );
      packs.push(file);
    }
    const analysisCachePath = path.join(root, compatAnalysisCacheFileName("wh3"));
    const received: { name: string; requestId: string | null }[] = [];
    const unsubscribe = subscribeBackendEvents((name, json) =>
      received.push({ name, requestId: (JSON.parse(json) as { requestId: string | null }).requestId }),
    );
    sent.length = 0;
    const args = buildCompatCheckArgs({
      mods: packs.map((p) => ({ path: p })),
      vanillaPackPaths: [],
      game: "wh3",
      schemaPath: path.resolve("schema", "schema_wh3.json.zst"),
      isCompatCheckingVanillaPacks: false,
      allVanillaPackNames: [],
      analysisCachePath,
      appVersion: "test",
    });
    const commands = createMainCommands();
    const cold = await commands.compatCheck(args, "main-sub-1");
    expect(existsSync(analysisCachePath)).toBe(true);
    const warm = await commands.compatCheck(args, "main-sub-2");
    expect(JSON.stringify(warm)).toBe(JSON.stringify(cold));
    expect(Object.keys(cold.packFileAnalysisErrors)).toEqual(["a.pack", "b.pack", "c.pack"]);
    expect(cold.loadWarnings).toEqual([]);
    // events can trail the promise
    for (let i = 0; i < 100 && received.filter((e) => e.requestId === "main-sub-2").length === 0; i++)
      await new Promise((resolve) => setTimeout(resolve, 10));
    expect(received.length).toBeGreaterThan(0);
    expect(new Set(received.map((e) => e.name))).toEqual(new Set(["compat_progress"]));
    expect(new Set(received.map((e) => e.requestId))).toEqual(new Set(["main-sub-1", "main-sub-2"]));
    // the renderer never hears about compat progress
    expect(sent.filter((s) => s.channel === "backendEvent" && s.args[0] === "compat_progress")).toEqual([]);

    // other events still reach the windows, and unsubscribing stops delivery
    sent.length = 0;
    await createMainCommands().devTicker({ count: 2, intervalMs: 1 }, "main-sub-ticker");
    for (let i = 0; i < 100 && sent.length < 2; i++) await new Promise((resolve) => setTimeout(resolve, 10));
    expect(sent.some((s) => s.channel === "backendEvent" && s.args[0] === "dev_tick")).toBe(true);
    unsubscribe();
    const before = received.length;
    await createMainCommands().devTicker({ count: 1, intervalMs: 1 }, "main-sub-ticker-2");
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(received.length).toBe(before);
    getMainBackend().cancel("nothing-running");
  });
});
