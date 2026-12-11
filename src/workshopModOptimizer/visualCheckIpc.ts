import * as fs from "node:fs";
import * as nodePath from "node:path";
import { createHash } from "node:crypto";
import { app, BrowserWindow, dialog, ipcMain } from "electron";
import { openPathNative, showItemInFolderNative } from "../backend/shellOpen";

import appData from "../appData";
import { getVanillaPackFilesCachePath } from "../vanillaPackFilesCache";
import { resolveWh3AssetHostExecutablePath } from "../wh3AssetHostSetup";
import { dependencyRelatedMods } from "./dependencyPacks";
import { sortByNameAndLoadOrder } from "../modSortingHelpers";
import { getNativeUnavailableReason, isWorkshopOptimizerNativeAvailable } from "./runtime";
import { runNativeVisualAssetCheck } from "./nativeOptimizer";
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
let controller: AbortController | undefined;

export const registerVisualAssetCheckIpc = (mainWindow: BrowserWindow) => {
  const publish = (next: VisualAssetCheckState) => {
    current = next;
    if (!mainWindow.isDestroyed()) mainWindow.webContents.send("visualAssetCheckState", next);
  };

  ipcMain.handle("getVisualAssetCheckState", () => current);

  ipcMain.handle(
    "startVisualAssetCheck",
    async (_event, requested: VisualCheckMod, enabledMods?: VisualCheckEnabledMod[]) => {
      if (controller) return { success: false, code: "BUSY" as const };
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

      const run = new AbortController();
      controller = run;
      publish({ state: "running", modName: mod.name, modPath: mod.path, fraction: 0 });
      let lastPublished = 0;
      // Runs in the background of this handler: the renderer follows it through the pushed state.
      void runNativeVisualAssetCheck(mod, {
        dataFolder,
        hostExecutablePath,
        reportsDirectory: directories.reports,
        tempDirectory: directories.temp,
        hostCacheDirectory: directories.hostCache,
        signal: run.signal,
        dependencyPackPaths: dependencyPacksOf(mod, enabledMods),
        onProgress: (progress) => {
          const now = Date.now();
          if (now - lastPublished < 100) return;
          lastPublished = now;
          publish({
            state: "running",
            modName: mod.name,
            modPath: mod.path,
            stage: progress.stage,
            item: progress.item,
            fraction: progress.fraction,
          });
        },
      })
        .then((outcome) => {
          if (outcome.status === "done") publish({ state: "done", report: outcome.report as VisualCheckReport });
          else if (outcome.status === "failed") {
            publish({
              state: "failed",
              modName: mod.name,
              modPath: mod.path,
              code: outcome.code as VisualCheckFailureCode,
              message: outcome.message,
            });
          } else publish({ state: "idle" });
        })
        .finally(() => {
          if (controller === run) controller = undefined;
        });
      return { success: true };
    },
  );

  // Cancels a running check; for a finished one it just returns the dialog to idle.
  ipcMain.on("cancelVisualAssetCheck", () => {
    if (controller) controller.abort();
    else publish({ state: "idle" });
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
};
