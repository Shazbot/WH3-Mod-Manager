import { app, ipcMain } from "electron";
import * as nodePath from "node:path";
import appData from "./appData";
import { createMainCommands, getMainBackend, subscribeBackendEvents } from "./backend/main";
import { createBufferCommands } from "./backend/bindings";
import { setNativeModelPreviewReader } from "./assetProtocol";
import { windows } from "./mainWindows";
import { ensureWh3AssetHostVanillaCache } from "./wh3AssetHostVanillaCache";
import { getVanillaPackFilesCachePath } from "./vanillaPackFilesCache";
import { getWh3AssetHostPackPathsForMods } from "./wh3AssetHostPacks";
import { normalizeVisualsModelAssetPath, resolveWh3AssetHostExecutablePath, sanitizeEnabledMods } from "./wh3AssetHostSetup";
import type { AssetHostSnapshot } from "./backend/bindings";
import { encodeAssetHostValue } from "./assetHostJsValue";
import { createBackendOrdinal } from "./assetHostOrdinal";

const outputRoot = () => nodePath.join(app.getPath("userData"), "model-previews");
const utf16 = (value: string) => Array.from({ length: value.length }, (_, index) => value.charCodeAt(index));
const nativeHandlers = new Map<string, (event: Electron.IpcMainInvokeEvent, ...args: any[]) => unknown>();
const registerHandler = (channel: string, handler: (event: Electron.IpcMainInvokeEvent, ...args: any[]) => unknown) => {
  nativeHandlers.set(channel, handler);
  ipcMain.removeHandler(channel);
  ipcMain.handle(channel, handler);
};

/** Used by the startup barrier while this lazily imported adapter is being initialized. */
export const invokeNativeWh3AssetHostIpc = (channel: string, event: Electron.IpcMainInvokeEvent, ...args: any[]) => {
  const handler = nativeHandlers.get(channel);
  if (!handler) throw new Error(`Native WH3AssetHost handler is not ready: ${channel}`);
  return handler(event, ...args);
};

export const registerNativeWh3AssetHostIpc = () => {
  const commands = createMainCommands();
  const buffers = createBufferCommands(async (name, argsJson, inputBuffers, requestId) => {
    const reply = await getMainBackend().commandWithBuffers(name, argsJson, inputBuffers, requestId ?? null);
    return { json: reply.json, buffers: reply.buffers };
  });
  let lastPid: number | null = null;
  const nextOrdinal = createBackendOrdinal(getMainBackend);
  const snapshot = (mods: unknown): AssetHostSnapshot => {
    const result: AssetHostSnapshot = { game: appData.currentGame, outputRoot: outputRoot() };
    try {
      result.packPaths = getWh3AssetHostPackPathsForMods(sanitizeEnabledMods(mods));
    } catch (error) {
      const candidate = error as Error & { code?: string };
      result.packPathsError = { code: candidate.code ?? "MissingPackPaths", message: candidate.message };
    }
    try {
      result.vanillaPackFilesCachePath = getVanillaPackFilesCachePath() ?? null;
    } catch {
      result.vanillaPackFilesCachePath = null;
    }
    return result;
  };
  const send = (channel: string, value?: unknown) => {
    const mainWindow = windows.mainWindow;
    if (!mainWindow || mainWindow.isDestroyed() || mainWindow.webContents.isDestroyed()) return false;
    try {
      mainWindow.webContents.send(channel, value);
      return true;
    } catch {
      return false;
    }
  };
  const closeManager = async (method: "assetHostManagerStop" | "assetHostManagerAppExit") => {
    const id = nextOrdinal();
    try { await commands[method]({ ordinal: id }); } catch { /* shutdown may race backend disposal */ }
  };
  const unsubscribe = subscribeBackendEvents((name, payloadJson) => {
    let payload: any;
    try { payload = JSON.parse(payloadJson); } catch { return; }
    if (name === "asset_host_pid") {
      lastPid = Number.isInteger(payload?.pid) ? payload.pid : null;
    } else if (name === "asset_host_reset") {
      send("wh3AssetHostReset");
    } else if (name === "asset_host_decision_cancelled") {
      send("wh3AssetHostDecisionCancelled", { requestId: payload?.requestId });
    } else if (name === "asset_host_decision_request") {
      const decision = payload?.decision;
      if (!decision || !send("wh3AssetHostDecisionRequest", decision)) {
        void commands.assetHostDecisionRespond({ requestId: payload?.requestId, action: "cancelExport" }).catch(() => undefined);
      }
    } else if (name === "asset_host_vanilla_cache_request") {
      void ensureWh3AssetHostVanillaCache().then(
        () => commands.assetHostVanillaCacheRespond({ requestId: payload?.requestId }),
        (error) => commands.assetHostVanillaCacheRespond({
          requestId: payload?.requestId,
          error: error instanceof Error ? error.message : String(error),
        }),
      ).catch(() => undefined);
    }
  });

  registerHandler("respondWh3AssetHostDecision", async (_event, requestId: unknown, action: unknown) => {
    if (typeof requestId !== "string" || !requestId) return { success: false, error: "A decision request id is required." };
    if (action !== "continueWithoutSkeleton" && action !== "cancelExport") return { success: false, error: "Unsupported asset-host decision." };
    try {
      return await commands.assetHostDecisionRespond({ requestId, action });
    } catch {
      return { success: false, error: "The asset-host decision is no longer pending." };
    }
  });

  registerHandler("startWh3AssetHost", async () => {
    let executable: { pathUnits?: number[]; error?: string };
    try { executable = { pathUnits: utf16(resolveWh3AssetHostExecutablePath()) }; }
    catch (error) { executable = { error: error instanceof Error ? error.message : String(error) }; }
    try {
      return await commands.assetHostManagerStart({ ordinal: nextOrdinal(), executable, parentPid: process.pid, outputRoot: outputRoot() });
    } catch (error) {
      return { success: false, error: error instanceof Error ? error.message : "Failed to start WH3AssetHost." };
    }
  });
  registerHandler("stopWh3AssetHost", async () => { await closeManager("assetHostManagerStop"); return { success: true }; });

  registerHandler("exportVisualsModel", (_event, assetPath: unknown, mods: unknown, animationPaths: unknown, variantSelections: unknown, ddsTextures: unknown) => {
    const normalized = normalizeVisualsModelAssetPath(assetPath as string);
    if (!normalized.success) return normalized;
    const captured = snapshot(mods);
    const encoded = { assetPath: encodeAssetHostValue(normalized.assetPath), animationPaths: encodeAssetHostValue(animationPaths), variantSelections: encodeAssetHostValue(variantSelections), ddsTextures: encodeAssetHostValue(ddsTextures === true) };
    return commands.assetHostExportModel({ ordinal: nextOrdinal(), ...encoded, snapshot: captured });
  });
  registerHandler("exportVisualsModelAnimations", (_event, assetPath: unknown, mods: unknown, animationSelections: unknown, variantSelections: unknown) => {
    const normalized = normalizeVisualsModelAssetPath(assetPath as string);
    if (!normalized.success) return normalized;
    const captured = snapshot(mods);
    const encoded = { assetPath: encodeAssetHostValue(normalized.assetPath), animationSelections: encodeAssetHostValue(animationSelections), variantSelections: encodeAssetHostValue(variantSelections) };
    return commands.assetHostExportAnimations({ ordinal: nextOrdinal(), ...encoded, snapshot: captured });
  });
  registerHandler("exportVisualsModelBatch", (_event, assetPath: unknown, mods: unknown, animationPaths: unknown, items: unknown, ddsTextures: unknown) => {
    const normalized = normalizeVisualsModelAssetPath(assetPath as string);
    if (!normalized.success) return normalized;
    const captured = snapshot(mods);
    const encoded = { assetPath: encodeAssetHostValue(normalized.assetPath), animationPaths: encodeAssetHostValue(animationPaths), items: encodeAssetHostValue(items), ddsTextures: encodeAssetHostValue(ddsTextures === true) };
    return commands.assetHostExportBatch({ ordinal: nextOrdinal(), ...encoded, snapshot: captured });
  });
  registerHandler("getVisualsModelAnimationCatalog", (_event, assetPath: unknown, mods: unknown) => {
    const normalized = normalizeVisualsModelAssetPath(assetPath as string);
    if (!normalized.success) return normalized;
    const captured = snapshot(mods);
    const encodedAssetPath = encodeAssetHostValue(normalized.assetPath);
    return commands.assetHostAnimationCatalog({ ordinal: nextOrdinal(), assetPath: encodedAssetPath, snapshot: captured });
  });
  registerHandler("reportVisualsModelPreviewTiming", async (_event, report: unknown) => {
    const encodedReport = encodeAssetHostValue(report);
    const result = await commands.assetHostPreviewTimingReport({ ordinal: nextOrdinal(), report: encodedReport });
    if (result.logLine) console.log(result.logLine);
    return { success: result.success };
  });
  registerHandler("releaseVisualsModelPreview", async (_event, previewId: unknown) => {
    const encodedPreviewId = encodeAssetHostValue(previewId);
    await commands.assetHostPreviewRelease({ ordinal: nextOrdinal(), previewId: encodedPreviewId });
    return { success: true };
  });

  setNativeModelPreviewReader(async (previewId, segments) => {
    const { result, buffers: readBuffers } = await buffers.assetHostPreviewRead({ previewId, segments });
    if (result.status !== 200 || !readBuffers[0]) return new Response(undefined, { status: result.status });
    const data = readBuffers[0];
    const body = new Uint8Array(data.buffer as ArrayBuffer, data.byteOffset, data.byteLength);
    return new Response(body, { status: 200, headers: {
      "content-type": result.mimeType || "application/octet-stream",
      "cache-control": result.cacheControl || "public, max-age=31536000, immutable",
    } });
  });

  app.once("before-quit", () => { void closeManager("assetHostManagerAppExit"); });
  process.once("exit", () => {
    unsubscribe();
    if (lastPid && lastPid > 0) { try { process.kill(lastPid); } catch { /* already stopped */ } }
  });
};
