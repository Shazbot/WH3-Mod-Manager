import * as fs from "node:fs";
import * as nodePath from "node:path";
import { createHash } from "node:crypto";
import { app, BrowserWindow, dialog, ipcMain } from "electron";
import { openPathNative, showItemInFolderNative } from "../backend/shellOpen";
import { createMainCommands, subscribeBackendEvents } from "../backend/main";

import appData from "../appData";
import { getVanillaPackFilesCachePath } from "../vanillaPackFilesCache";
import { resolveWh3AssetHostExecutablePath } from "../wh3AssetHostSetup";
import { dependencyRelatedMods } from "./dependencyPacks";
import { sortByNameAndLoadOrder } from "../modSortingHelpers";
import { getNativeUnavailableReason, isWorkshopOptimizerNativeAvailable } from "./runtime";
import { startNativeVisualAssetCheck } from "./nativeOptimizer";
import type { VisualAssetCheckState, VisualCheckEnabledMod, VisualCheckFailureCode, VisualCheckMod, VisualCheckReport } from "./visualCheckTypes";

export type { VisualAssetCheckState, VisualCheckEnabledMod, VisualCheckFailureCode, VisualCheckFinding, VisualCheckMod, VisualCheckReport } from "./visualCheckTypes";

export const VISUAL_CHECK_FOLDER = "visual-asset-checks";

/** Reports and scratch files live in the app data folder (%APPDATA%\wh3mm\visual-asset-checks), not in the game folder. */
export const getVisualCheckDirectories = (userDataFolder: string) => {
  const root = nodePath.join(userDataFolder, VISUAL_CHECK_FOLDER);
  return {
    root,
    reports: nodePath.join(root, "reports"),
    temp: nodePath.join(root, "tmp"),
    hostCache: nodePath.join(root, "host-cache"),
  };
};

const isPackPath = (path: unknown): path is string => typeof path === "string" && /\.pack$/i.test(path);

const checkReportFileNameFor = (packPath: string) => {
  const hash = createHash("sha1").update(nodePath.win32.normalize(packPath).toLowerCase()).digest("hex").slice(0, 8);
  const name = nodePath.win32.basename(packPath).replace(/\.pack$/i, "").replace(/[<>:"/\\|?*]/g, "_").replace(/\p{Cc}/gu, "_");
  return `${name}.${hash}.check.txt`;
};

const dependencyPacksOf = (mod: VisualCheckMod, enabledMods: VisualCheckEnabledMod[] | undefined): string[] => {
  const ordered = sortByNameAndLoadOrder((enabledMods ?? []).filter((item) => isPackPath(item?.path)));
  return dependencyRelatedMods(mod, ordered).filter((other) => fs.existsSync(other.path)).map((other) => other.path);
};

let current: VisualAssetCheckState = { state: "idle" };

export const registerVisualAssetCheckIpc = (mainWindow: BrowserWindow) => {
  const publish = (next: VisualAssetCheckState) => {
    current = next;
    if (!mainWindow.isDestroyed()) mainWindow.webContents.send("visualAssetCheckState", next);
    if (next.state === "failed") {
      void createMainCommands().workshopVisualCheckSetFailure({
        modName: next.modName,
        modPath: next.modPath,
        code: next.code,
        message: next.message,
      }).catch(() => undefined);
    }
  };

  const unsubscribe = subscribeBackendEvents((name, payload) => {
    if (name !== "visual_asset_check_state") return;
    try {
      const event = JSON.parse(payload) as { state: VisualAssetCheckState };
      current = event.state;
      if (!mainWindow.isDestroyed()) mainWindow.webContents.send("visualAssetCheckState", current);
    } catch { /* ignore malformed backend state */ }
  });

  ipcMain.handle("getVisualAssetCheckState", async () => {
    try {
      const state = (await createMainCommands().workshopVisualCheckState(null)).state as VisualAssetCheckState;
      if (!(current.state === "failed" && state.state === "idle")) current = state;
    }
    catch { /* keep the last local failure if the backend is unavailable */ }
    return current;
  });

  ipcMain.handle(
    "startVisualAssetCheck",
    async (_event, requested: VisualCheckMod, enabledMods?: VisualCheckEnabledMod[]) => {
      try {
        const state = (await createMainCommands().workshopVisualCheckState(null)).state as VisualAssetCheckState;
        if (state.state === "running") return { success: false, code: "BUSY" as const };
      } catch { /* start reports the backend error below */ }
      if (!requested || typeof requested.name !== "string" || !isPackPath(requested.path)) {
        return { success: false, code: "NOT_A_PACK" as const };
      }

      const mod: VisualCheckMod = {
        name: requested.name,
        path: requested.path,
        workshopId: requested.workshopId,
        reqModIdToName: requested.reqModIdToName,
        dependencyPacks: requested.dependencyPacks,
      };
      const dataFolder = appData.gamesToGameFolderPaths[appData.currentGame]?.dataFolder;
      const vanillaFileIndexPath = getVanillaPackFilesCachePath();
      if (!dataFolder || !vanillaFileIndexPath) {
        publish({
          state: "failed",
          modName: mod.name,
          modPath: mod.path,
          code: "NO_GAME",
          message: "The game's data folder or the vanilla pack index is not available.",
        });
        return { success: false, code: "NO_GAME" as const };
      }
      if (!isWorkshopOptimizerNativeAvailable()) {
        const message = `The native backend is unavailable (${getNativeUnavailableReason() ?? "unknown reason"}); the visual asset check needs it.`;
        publish({ state: "failed", modName: mod.name, modPath: mod.path, code: "HOST_MISSING", message });
        return { success: false, code: "HOST_MISSING" as const };
      }
      let hostExecutablePath: string;
      try { hostExecutablePath = resolveWh3AssetHostExecutablePath(); }
      catch (error) {
        const message = error instanceof Error ? error.message : String(error);
        publish({ state: "failed", modName: mod.name, modPath: mod.path, code: "HOST_MISSING", message });
        return { success: false, code: "HOST_MISSING" as const };
      }
      const directories = getVisualCheckDirectories(app.getPath("userData"));

      let result: Awaited<ReturnType<typeof startNativeVisualAssetCheck>>;
      try {
        result = await startNativeVisualAssetCheck(mod, {
          dataFolder,
          hostExecutablePath,
          reportsDirectory: directories.reports,
          tempDirectory: directories.temp,
          hostCacheDirectory: directories.hostCache,
          dependencyPackPaths: dependencyPacksOf(mod, enabledMods),
        });
      } catch (error) {
        const message = error instanceof Error ? error.message : String(error);
        publish({ state: "failed", modName: mod.name, modPath: mod.path, code: "HOST_FAILED", message });
        return { success: false, code: "HOST_FAILED" as const };
      }
      if (result.success) {
        current = { state: "running", modName: mod.name, modPath: mod.path, fraction: 0 };
        return { success: true };
      }
      if (result.code === "BUSY") return { success: false, code: "BUSY" as const };
      const message = result.code === "INDEX_FAILED"
        ? "The vanilla pack index could not be prepared."
        : "The native backend or WH3AssetHost.exe is not available.";
      const code: VisualCheckFailureCode = result.code === "INDEX_FAILED" ? "INDEX_FAILED" : "HOST_MISSING";
      publish({ state: "failed", modName: mod.name, modPath: mod.path, code, message });
      return { success: false, code };
    },
  );

  // Cancels a running check; for a finished one it just returns the dialog to idle.
  ipcMain.on("cancelVisualAssetCheck", () => {
    void createMainCommands().workshopVisualCheckCancel(null).catch(() => publish({ state: "idle" }));
  });

  const reportPathOf = (): string | undefined => {
    if (current.state !== "done") return undefined;
    const path =
      current.report.reportPath ||
      nodePath.join(
        getVisualCheckDirectories(app.getPath("userData")).reports,
        checkReportFileNameFor(current.report.modPath),
      );
    return fs.existsSync(path) ? path : undefined;
  };

  ipcMain.handle("openVisualAssetCheckReport", async () => {
    const path = reportPathOf();
    if (!path) return { success: false, error: "The report file no longer exists." };
    const failure = await openPathNative(path);
    return failure ? { success: false, error: failure } : { success: true };
  });

  ipcMain.handle("showVisualAssetCheckReportInFolder", () => {
    const path = reportPathOf();
    if (!path) return { success: false, error: "The report file no longer exists." };
    showItemInFolderNative(path);
    return { success: true };
  });

  ipcMain.handle("saveVisualAssetCheckReport", async (event) => {
    const path = reportPathOf();
    if (!path) return { success: false, error: "The report file no longer exists." };
    const requestingWindow = BrowserWindow.fromWebContents(event.sender);
    try {
      const result = await dialog.showSaveDialog(requestingWindow || mainWindow, {
        defaultPath: nodePath.join(app.getPath("documents"), nodePath.basename(path)),
        filters: [{ name: "Text", extensions: ["txt"] }],
      });
      if (result.canceled || !result.filePath) return { success: false, canceled: true };
      await fs.promises.copyFile(path, result.filePath);
      return { success: true, savedPath: result.filePath };
    } catch (error) {
      return { success: false, error: error instanceof Error ? error.message : String(error) };
    } finally {
      if (requestingWindow && !requestingWindow.isDestroyed()) requestingWindow.focus();
    }
  });

  return () => unsubscribe();
};
