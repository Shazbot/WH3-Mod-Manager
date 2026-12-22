import { app, dialog, ipcMain, type OpenDialogOptions, type SaveDialogOptions } from "electron";
import * as nodePath from "node:path";
import { createMainCommands, getMainBackend, subscribeBackendEvents } from "./backend/main";
import { createBufferCommands } from "./backend/bindings";
import { toBackendCommandError } from "./backend/client";
import { windows } from "./mainWindows";
import { decodeAssetHostValue, encodeAssetHostValue } from "./assetHostJsValue";
import { showOpenDialog } from "./openDialog";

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
  // Call order is taken synchronously at the top of each handler; Rust admits the calls in that order.
  const nextOrdinal = () => getMainBackend().appAssetHostOrdinal();
  const closeManager = async (method: "assetHostManagerStop" | "assetHostManagerAppExit") => {
    const id = nextOrdinal();
    try { await commands[method]({ ordinal: id }); } catch { /* shutdown may race backend disposal */ }
  };
  const unsubscribe = subscribeBackendEvents((name, payloadJson) => {
    let payload: any;
    try { payload = JSON.parse(payloadJson); } catch { return; }
    if (name === "asset_host_pid") {
      lastPid = Number.isInteger(payload?.pid) ? payload.pid : null;
    } else if (name === "asset_host_painter_save_path_request") {
      const requestId = payload?.requestId;
      const ownerWindow = windows.mainWindow && !windows.mainWindow.isDestroyed() ? windows.mainWindow : undefined;
      const options: SaveDialogOptions = {
        title: "Save painted WH3 mod",
        buttonLabel: "Save Mod",
        defaultPath: typeof payload?.defaultPath === "string" ? payload.defaultPath : undefined,
        filters: [{ name: "Total War pack", extensions: ["pack"] }],
      };
      void (async () => {
        let filePath: string | null = null;
        try {
          const selection = await (ownerWindow ? dialog.showSaveDialog(ownerWindow, options) : dialog.showSaveDialog(options));
          if (!selection.canceled && selection.filePath) filePath = selection.filePath;
          await commands.assetHostPainterSavePathRespond({ requestId, filePath });
        } catch (error) {
          try {
            await commands.assetHostPainterSavePathRespond({
              requestId,
              error: error instanceof Error ? error.message : String(error),
            });
          } catch { /* The manager may already have stopped. */ }
        }
      })();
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
    try {
      return await commands.assetHostManagerStart({ ordinal: nextOrdinal() });
    } catch (error) {
      return { success: false, error: error instanceof Error ? error.message : "Failed to start WH3AssetHost." };
    }
  });
  registerHandler("stopWh3AssetHost", async () => { await closeManager("assetHostManagerStop"); return { success: true }; });

  // The renderer's values go to Rust as they came: it checks them, reads the game and folders and builds the pack list.
  const encode = <T extends Record<string, unknown>>(values: T, attachments?: Uint8Array[]) =>
    encodeAssetHostValue(values, attachments) as { [K in keyof T]: unknown };

  registerHandler("exportVisualsModel", (_event, assetPath: unknown, mods: unknown, animationPaths: unknown, variantSelections: unknown, ddsTextures: unknown) =>
    commands.assetHostExportModel({ ordinal: nextOrdinal(), ...encode({ assetPath, mods, animationPaths, variantSelections, ddsTextures: ddsTextures === true }) }));
  registerHandler("exportVisualsModelAnimations", (_event, assetPath: unknown, mods: unknown, animationSelections: unknown, variantSelections: unknown) =>
    commands.assetHostExportAnimations({ ordinal: nextOrdinal(), ...encode({ assetPath, mods, animationSelections, variantSelections }) }));
  registerHandler("exportVisualsModelBatch", (_event, assetPath: unknown, mods: unknown, animationPaths: unknown, items: unknown, ddsTextures: unknown) =>
    commands.assetHostExportBatch({ ordinal: nextOrdinal(), ...encode({ assetPath, mods, animationPaths, items, ddsTextures: ddsTextures === true }) }));
  registerHandler("getVisualsModelAnimationCatalog", (_event, assetPath: unknown, mods: unknown) =>
    commands.assetHostAnimationCatalog({ ordinal: nextOrdinal(), ...encode({ assetPath, mods }) }));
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

  registerHandler("exportUnitPainterTextures", async (_event, assetPath: unknown, mods: unknown, variantSelections: unknown, textures: unknown, projectState: unknown, targetPackPath: unknown) => {
    const attachments: Uint8Array[] = [];
    const encoded = encode({ assetPath, mods, variantSelections, textures, projectState, targetPackPath }, attachments);
    try {
      const { result } = await buffers.assetHostPainterExport({ ordinal: nextOrdinal(), ...encoded }, attachments);
      return result;
    } catch (error) {
      // A failed save dialog rejects the call; any other command error is a failed export.
      const commandError = toBackendCommandError(error);
      if (commandError.code === "DialogError") throw commandError;
      return { success: false, error: commandError.message };
    }
  });

  registerHandler("openUnitPainterProject", async (_event, packPathValue: unknown) => {
    const ownerWindow = windows.mainWindow && !windows.mainWindow.isDestroyed() ? windows.mainWindow : undefined;
    let packPath = typeof packPathValue === "string" ? packPathValue.trim() : "";
    if (!packPath) {
      const options: OpenDialogOptions = {
        title: "Open painted WH3 mod",
        buttonLabel: "Edit Mod",
        properties: ["openFile"],
        filters: [{ name: "Total War pack", extensions: ["pack"] }],
      };
      const selection = await showOpenDialog(ownerWindow, options);
      if (selection.canceled || selection.filePaths.length === 0) return { success: false, canceled: true };
      packPath = selection.filePaths[0];
    }
    try {
      const { result, buffers: outputBuffers } = await buffers.assetHostPainterOpen({ packPath: nodePath.resolve(packPath) }, []);
      const decoded = decodeAssetHostValue(result, outputBuffers) as any;
      if (decoded && typeof decoded === "object" && !Array.isArray(decoded)) {
        const project = decoded.project;
        if (project && typeof project === "object") {
          for (const key of ["usedColorHistory", "selectedColor", "factionScope"]) if (!Object.hasOwn(project, key)) project[key] = undefined;
          if (Array.isArray(project.layers)) {
            for (const layer of project.layers) {
              if (!layer || typeof layer !== "object") continue;
              for (const key of ["kind", "decal"]) if (!Object.hasOwn(layer, key)) layer[key] = undefined;
            }
          }
        }
      }
      return decoded;
    } catch (error) {
      return { success: false, error: toBackendCommandError(error).message || "Failed to open the unit painter project." };
    }
  });

  app.once("before-quit", () => { void closeManager("assetHostManagerAppExit"); });
  process.once("exit", () => {
    unsubscribe();
    if (lastPid && lastPid > 0) { try { process.kill(lastPid); } catch { /* already stopped */ } }
  });
};
