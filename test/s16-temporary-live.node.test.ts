import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import * as fs from "node:fs/promises";
import * as os from "node:os";
import * as path from "node:path";
import { expect, it, vi } from "vitest";

const h = vi.hoisted(() => ({
  dir: "",
  gameData: "",
  packs: [] as string[],
  handlers: new Map<string, (...args: any[]) => any>(),
  quit: undefined as (() => void) | undefined,
  protocol: undefined as ((req: { url: string }) => Promise<Response>) | undefined,
  sends: [] as Array<{ channel: string; args: unknown[] }>,
  onSend: undefined as ((channel: string, args: unknown[]) => void) | undefined,
}));

vi.mock("electron", () => ({
  app: {
    isPackaged: false,
    getPath: () => h.dir,
    getAppPath: () => process.cwd(),
    once: (name: string, callback: () => void) => { if (name === "before-quit") h.quit = callback; },
  },
  BrowserWindow: { getAllWindows: () => [] },
  ipcMain: {
    removeHandler: (name: string) => h.handlers.delete(name),
    handle: (name: string, callback: (...args: any[]) => any) => h.handlers.set(name, callback),
  },
  protocol: {
    registerSchemesAsPrivileged: () => undefined,
    handle: (_scheme: string, callback: (req: { url: string }) => Promise<Response>) => { h.protocol = callback; },
  },
  dialog: {},
}));
vi.mock("../src/mainWindows", () => ({
  windows: { mainWindow: {
    isDestroyed: () => false,
    webContents: {
      isDestroyed: () => false,
      send: (channel: string, ...args: unknown[]) => {
        h.sends.push({ channel, args });
        h.onSend?.(channel, args);
      },
    },
  } },
}));
vi.mock("../src/appData", () => ({
  default: {
    currentGame: "wh3",
    allVanillaPackNames: [],
    get gamesToGameFolderPaths() { return { wh3: { dataFolder: h.gameData } }; },
  },
}));
vi.mock("../src/modFunctions", () => ({ getDataMod: vi.fn() }));
vi.mock("../src/openDialog", () => ({ showOpenDialog: () => { throw new Error("Unexpected smoke dialog"); } }));
vi.mock("../src/wh3AssetHostVanillaCache", () => ({ ensureWh3AssetHostVanillaCache: async () => {} }));
vi.mock("../src/wh3AssetHostPacks", async (importOriginal) => ({
  ...await importOriginal<typeof import("../src/wh3AssetHostPacks")>(),
  getWh3AssetHostPackPathsForMods: (mods: Array<{ path: string }>) => [...h.packs, ...mods.map((mod) => mod.path)],
}));
vi.mock("../src/vanillaPackFilesCache", async (importOriginal) => ({
  ...await importOriginal<typeof import("../src/vanillaPackFilesCache")>(),
  getVanillaPackFilesCachePath: () => path.join(h.dir, "vanilla-pack-files-cache.bin"),
}));

const env = process.env;
const asset = "variantmeshes\\variantmeshdefinitions\\emp_ch_karl.variantmeshdefinition";
const texture = "variantmeshes\\wh_variantmodels\\hu1\\emp\\emp_karl_franz\\tex\\emp_karl_franz_body_01_base_colour.dds";
const missingAsset = "variantmeshes\\wh_variantmodels\\hu1\\emp\\whmm_s15\\whmm_s15_missing.rigid_model_v2";
const hash = (bytes: Uint8Array) => createHash("sha256").update(bytes).digest("hex");
const timed = async <T>(run: () => Promise<T>) => {
  const started = performance.now();
  const result = await run();
  return { ms: performance.now() - started, result };
};
const invoke = async (name: string, ...args: any[]) => {
  const handler = h.handlers.get(name);
  if (!handler) throw new Error(`Missing IPC handler: ${name}`);
  return handler({}, ...args);
};
const pids = () => execFileSync("tasklist.exe", ["/FI", "IMAGENAME eq WH3AssetHost.exe", "/FO", "CSV", "/NH"], { encoding: "utf8" })
  .split(/\r?\n/).flatMap((line) => {
    const pid = /^"WH3AssetHost\.exe","(\d+)"/i.exec(line)?.[1];
    return pid ? [Number(pid)] : [];
  });
const alive = (pid: number) => {
  try { process.kill(pid, 0); return true; } catch { return false; }
};
const awaitExit = async (pid: number) => {
  const end = Date.now() + 5000;
  while (alive(pid) && Date.now() < end) await new Promise((resolve) => setTimeout(resolve, 5));
  return !alive(pid);
};
const awaitNoHosts = async () => {
  const end = Date.now() + 5000;
  let observed = pids();
  while (observed.length && Date.now() < end) {
    await new Promise((resolve) => setTimeout(resolve, 25));
    observed = pids();
  }
  expect(observed).toEqual([]);
};
const fileList = async (directory: string, prefix = ""): Promise<string[]> => {
  const entries = await fs.readdir(path.join(directory, prefix), { withFileTypes: true });
  const result: string[] = [];
  for (const entry of entries) {
    const relative = path.posix.join(prefix, entry.name);
    if (entry.isDirectory()) result.push(...await fileList(directory, relative));
    else result.push(relative);
  }
  return result.sort();
};
const paintBytes = (size: number, seed: number) => {
  const bytes = new Uint8Array(size);
  for (let index = 0; index < size; index++) bytes[index] = (index * 31 + seed) & 255;
  return bytes;
};
const canonicalPayload = (value: any): any => {
  if (ArrayBuffer.isView(value)) {
    const bytes = new Uint8Array(value.buffer, value.byteOffset, value.byteLength);
    return { size: bytes.length, sha256: hash(bytes) };
  }
  if (Array.isArray(value)) return value.map(canonicalPayload);
  if (value && typeof value === "object") {
    return Object.fromEntries(Object.entries(value).filter(([, item]) => item !== undefined)
      .sort(([a], [b]) => a.localeCompare(b)).map(([key, item]) => [key, canonicalPayload(item)]));
  }
  return value;
};

it("checks actual WH3AssetHost IPC and records a single live sample", { timeout: 240_000 }, async () => {
  const mode = env.WHMM_S16_LIVE_MODE;
  const output = env.WHMM_S16_LIVE_REPORT;
  const missingPack = env.WHMM_S16_MISSING_PACK;
  const gameData = env.WHMM_S16_GAME_DATA;
  if (process.platform !== "win32" || (mode !== "native" && mode !== "node") || !output || !gameData) {
    throw new Error("Set explicit live mode, output and game data on Windows");
  }
  const tasklistBefore = pids();
  expect(tasklistBefore).toEqual([]);
  h.dir = await fs.mkdtemp(path.join(os.tmpdir(), "whmm-s16-live-"));
  h.gameData = gameData;
  const manifest = await fs.readFile(path.join(gameData, "manifest.txt"), "utf8");
  h.packs = manifest.split(/\r?\n/).map((line) => line.split("\t")[0])
    .filter((name) => /^[^/\\]+\.pack$/i.test(name)).map((name) => path.join(gameData, name));
  expect(h.packs.length).toBeGreaterThan(200);
  const started = new Set<number>();
  const result: Record<string, any> = {};
  try {
    await fs.copyFile(path.join(env.APPDATA!, "wh3mm", "vanilla-pack-files-cache.bin"),
      path.join(h.dir, "vanilla-pack-files-cache.bin"));
    env.WHMM_ASSET_HOST_RUNNER = mode === "node" ? "node" : "native";
    Object.defineProperty(process, "resourcesPath", { configurable: true, value: process.cwd() });
    env.WH3_ASSET_HOST_PATH = path.join(process.cwd(), "tools", "WH3AssetHost", "WH3AssetHost.exe");
    await import("../src/wh3AssetHostIpc");
    const { registerAssetProtocol } = await import("../src/assetProtocol");
    registerAssetProtocol({} as never);
    if (env.WHMM_S16_DRY_HARNESS === "1") {
      expect(h.handlers.has("startWh3AssetHost")).toBe(true);
      expect(h.handlers.has("exportUnitPainterTextures")).toBe(true);
      expect(h.protocol).toBeTypeOf("function");
      return;
    }
    const start = await timed(() => invoke("startWh3AssetHost"));
    expect(start.result).toEqual({ success: true });
    const afterStart = pids();
    expect(afterStart.length).toBe(1);
    started.add(afterStart[0]);
    Object.assign(result, { start: start.ms, startResult: start.result, pid: afterStart[0] });

    const first = await timed(() => invoke("exportVisualsModel", asset, [], [], [], false));
    const warm = await timed(() => invoke("exportVisualsModel", asset, [], [], [], false));
    const dds = await timed(() => invoke("exportVisualsModel", asset, [], [], [], true));
    expect(first.result.success, JSON.stringify(first.result)).toBe(true);
    expect(warm.result.success, JSON.stringify(warm.result)).toBe(true);
    expect(dds.result.success, JSON.stringify(dds.result)).toBe(true);
    expect(dds.result.timings.ddsTextures).toBe(true);
    Object.assign(result, { firstExport: first.ms, firstExportTimings: first.result.timings,
      warmExport: warm.ms, warmExportTimings: warm.result.timings });

    const catalog = await timed(() => invoke("getVisualsModelAnimationCatalog", asset, []));
    expect(catalog.result.success).toBe(true);
    const clips = catalog.result.animations.filter((clip: any) => /humanoid01[\\/]unarmed/i.test(clip.path)).slice(0, 20);
    expect(clips.length).toBeGreaterThan(0);
    const animation = await timed(() => invoke("exportVisualsModelAnimations", asset, [], clips, []));
    expect(animation.result.success, JSON.stringify(animation.result)).toBe(true);
    const batch = await timed(() => invoke("exportVisualsModelBatch", asset, [], [], [{}, {}, {}, {}], false));
    expect(batch.result.success, JSON.stringify(batch.result)).toBe(true);
    Object.assign(result, { catalog: catalog.ms, catalogCount: catalog.result.animations.length,
      catalogSha256: hash(Buffer.from(JSON.stringify(canonicalPayload(catalog.result)))),
      animations: animation.ms, batch4: batch.ms, batchTimings: batch.result.timings });
    const previewsRoot = path.join(h.dir, "model-previews");
    const rootDirectories = await fs.readdir(previewsRoot);
    result.batchGlbHashes = [];
    for (const item of batch.result.items) {
      let found: string | undefined;
      for (const dir of rootDirectories) {
        const candidate = path.join(previewsRoot, dir, item.previewId, "model.glb");
        if (await fs.stat(candidate).then((info) => info.isFile(), () => false)) { found = candidate; break; }
      }
      expect(found).toBeTypeOf("string");
      const response = await h.protocol!({ url: item.url });
      expect(response.status).toBe(200);
      const glb = new Uint8Array(await response.arrayBuffer());
      const digest = hash(glb);
      expect(digest).toBe(hash(await fs.readFile(found!)));
      result.batchGlbHashes.push(digest);
    }


    const readPreview = async (preview: { previewId: string; url: string }) => {
      const root = path.join(h.dir, "model-previews", preview.previewId);
      const files = await fileList(root);
      const per: Array<{ path: string; ms: number; bytes: number; sha256: string }> = [];
      for (const relative of files) {
        const url = `whmm://model-preview/${preview.previewId}/${relative.split("/").map(encodeURIComponent).join("/")}`;
        const one = await timed(async () => {
          const response = await h.protocol!({ url });
          expect(response.status).toBe(200);
          expect(response.headers.get("cache-control")).toBe("public, max-age=31536000, immutable");
          return new Uint8Array(await response.arrayBuffer());
        });
        expect(hash(one.result)).toBe(hash(await fs.readFile(path.join(root, relative))));
        per.push({ path: relative, ms: one.ms, bytes: one.result.length, sha256: hash(one.result) });
      }
      return { per, totalMs: per.reduce((sum, file) => sum + file.ms, 0), count: per.length, bytes: per.reduce((sum, file) => sum + file.bytes, 0) };
    };
    result.previewReads = await readPreview(first.result);
    result.ddsReads = await readPreview(dds.result);
    result.animationReads = await readPreview(animation.result);
    const report = await invoke("reportVisualsModelPreviewTiming", { previewId: first.result.previewId, assetPath: asset });
    expect(report).toEqual({ success: true });
    const release = await timed(() => invoke("releaseVisualsModelPreview", first.result.previewId));
    expect(release.result).toEqual({ success: true });
    expect((await h.protocol!({ url: first.result.url })).status).toBe(404);
    result.release = release.ms;

    const { UNIT_PAINTER_PROJECT_TILE_BYTES } = await import("../src/visuals/unitPainterPack");
    const packPath = path.join(h.dir, "painted.pack");
    const project = { activeLayerId: "paint", layers: [{
      id: "paint", name: "Paint", visible: true, opacity: 1,
      textures: [{ sourceVirtualPath: texture, width: 4096, height: 2048,
        tiles: Array.from({ length: 64 }, (_, key) => ({ key, rgbaBytes: paintBytes(UNIT_PAINTER_PROJECT_TILE_BYTES, key) })) }],
    }] };
    const painter = await timed(() => invoke("exportUnitPainterTextures", asset, [], [], [{
      fileName: "body.rgba", sourceVirtualPath: texture, width: 4096, height: 2048,
      rgbaBytes: paintBytes(4096 * 2048 * 4, 17),
    }], project, packPath));
    expect(painter.result.success, JSON.stringify(painter.result)).toBe(true);
    const reopened = await timed(() => invoke("openUnitPainterProject", packPath));
    expect(reopened.result.success, JSON.stringify(reopened.result)).toBe(true);
    const pack = await fs.readFile(packPath);
    Object.assign(result, { painterExport: painter.ms, painterOpen: reopened.ms,
      painterPackBytes: pack.length, painterPackSha256: hash(pack), painterFiles: painter.result.files,
      painterProject: canonicalPayload(reopened.result.project) });

    const stopStarted = performance.now();
    const stop = await timed(() => invoke("stopWh3AssetHost"));
    expect(stop.result).toEqual({ success: true });
    expect(await awaitExit(afterStart[0])).toBe(true);
    Object.assign(result, { stopCall: stop.ms, stopUntilExit: performance.now() - stopStarted });

    if (env.WHMM_S16_LIVE_FAULTS === "1") {
      const startAdditionalHost = async () => {
        await awaitNoHosts();
        expect(await invoke("startWh3AssetHost")).toEqual({ success: true });
        const current = pids();
        expect(current).toHaveLength(1);
        started.add(current[0]);
        return current[0];
      };
      const killedPid = await startAdditionalHost();
      const initial = await invoke("exportVisualsModel", asset, [], [], [], false);
      expect(initial.success).toBe(true);
      const beforeKill = h.sends.length;
      const interrupted = invoke("exportVisualsModel", asset, [], [], [], false);
      await new Promise((resolve) => setTimeout(resolve, 30));
      process.kill(killedPid);
      const killed = await interrupted;
      expect(killed.success).toBe(false);
      expect(await awaitExit(killedPid)).toBe(true);
      const killedEvents = h.sends.slice(beforeKill).map((item) => item.channel);
      expect(killedEvents).toContain("wh3AssetHostReset");
      result.killedHost = { error: killed.error, events: killedEvents };
      await invoke("stopWh3AssetHost");
      if (missingPack) await startAdditionalHost();
    }
    if (missingPack && env.WHMM_S16_LIVE_FAULTS === "1") {
      result.decisions = [];
      for (const action of ["continueWithoutSkeleton", "cancelExport", "stop"] as const) {
        let notified = false;
        let reply: Promise<unknown> | undefined;
        const before = h.sends.length;
        h.onSend = (channel, args) => {
          if (channel !== "wh3AssetHostDecisionRequest") return;
          const request = args[0] as { requestId: string };
          notified = true;
          reply = action === "stop" ? invoke("stopWh3AssetHost")
            : invoke("respondWh3AssetHostDecision", request.requestId, action);
        };
        try {
          const decision = await invoke("exportVisualsModel", missingAsset,
            [{ name: path.basename(missingPack), path: missingPack }], clips.slice(0, 1), [], false);
          expect(notified).toBe(true);
          await reply;
          if (action === "continueWithoutSkeleton") expect(decision.success).toBe(true);
          else expect(decision.success).toBe(false);
          const expectedEvent = action === "stop" && mode === "native";
          if (expectedEvent) {
            for (let wait = 0; wait < 20 && !h.sends.slice(before).some((item) => item.channel === "wh3AssetHostDecisionCancelled"); wait++) {
              await new Promise((resolve) => setTimeout(resolve, 5));
            }
          }
          const events = h.sends.slice(before).map((item) => item.channel);
          expect(events.includes("wh3AssetHostDecisionCancelled")).toBe(expectedEvent);
          result.decisions.push({ action, success: decision.success, error: decision.error, events });
        } finally {
          h.onSend = undefined;
        }
      }
    }

    await invoke("stopWh3AssetHost");
    await awaitNoHosts();
    await fs.writeFile(output, JSON.stringify({ mode, runs: [result], tasklistBefore, tasklistAfter: pids() }, null, 2));
  } finally {
    h.onSend = undefined;
    if (h.handlers.has("stopWh3AssetHost")) await invoke("stopWh3AssetHost").catch(() => undefined);
    for (const pid of started) {
      if (!await awaitExit(pid)) {
        try { process.kill(pid); } catch { /* exited */ }
        await awaitExit(pid);
      }
    }
    await fs.rm(h.dir, { recursive: true, force: true });
  }
});
