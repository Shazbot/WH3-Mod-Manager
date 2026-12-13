import * as fs from "node:fs";
import * as nodePath from "node:path";
import { app } from "electron";
import { randomUUID } from "node:crypto";

import appData from "../appData";
import { createMainCommands, subscribeBackendEvents } from "../backend/main";
import type {
  BackgroundStatus,
  ContextArgs,
  SelectionMod,
  WorkshopOptimizerOpenArgs,
} from "../backend/bindings";
import { vanillaCacheGeneration } from "../vanillaCacheNative";
import { resolveWh3AssetHostExecutablePath } from "../wh3AssetHostSetup";
import { toUtf16Units } from "../utility/launchIoNative";
import { getVanillaPackPathsFor } from "../utility/vanillaPackPaths";
import {
  isWorkshopOptimizerNativeAvailable,
  removeLegacyOptimizerCacheOnce,
  getBundledSchemaPath,
} from "./runtime";
import {
  normalizeWorkshopOptimizerOptions,
  type WorkshopOptimizerOptions,
} from "./options";
import type { OptimizerRunReport } from "./runReport";

export interface BackgroundModsPayload {
  /** Enabled mods in load order, as sorted for a launch. */
  mods: SelectionMod[];
  gamePath: string;
  dataFolder: string;
  optimizerOptions?: WorkshopOptimizerOptions;
  compressRigidModels?: boolean;
}

export interface OptimizerBackgroundSettings {
  optimize: boolean;
  workshopModStagingMode: string;
  currentGame: string;
}

interface Hooks {
  sendStatus: (status: BackgroundStatus) => void;
  onRunReport?: (report: OptimizerRunReport) => void;
}

export interface OptimizerBackgroundAdapter {
  getStatus: () => BackgroundStatus | undefined;
  cancel: () => Promise<void>;
  stop: () => Promise<void>;
  runNow: (foreground?: boolean) => Promise<string>;
  markStale: () => Promise<void>;
  setLaunchActive: (active: boolean) => Promise<void>;
  setStagingActive: (active: boolean) => Promise<void>;
  stagingCompleted: (success: boolean) => Promise<void>;
  gameRunningChanged: (running: boolean) => Promise<void>;
}

let hooks: Hooks | undefined;
let currentPayload: BackgroundModsPayload | undefined;
let latestPayload: BackgroundModsPayload | undefined;
let lastStatus: BackgroundStatus | undefined;
let sessionReplyQueue: Promise<void> = Promise.resolve();
let contextQueue: Promise<void> = Promise.resolve();
let contextRevision = 0;
let hostResolutionWarningSent = false;
let unsubscribe: (() => void) | undefined;

const commands = () => createMainCommands();
const optionalCommand = async <T>(
  run: () => Promise<T>,
): Promise<T | undefined> => {
  if (!isWorkshopOptimizerNativeAvailable()) return undefined;
  return run();
};

const contextPayload = (): BackgroundModsPayload | undefined => {
  const folders = appData.gamesToGameFolderPaths[appData.currentGame];
  if (folders?.gamePath && folders.dataFolder) {
    return {
      mods: [],
      gamePath: folders.gamePath,
      dataFolder: folders.dataFolder,
      optimizerOptions: latestPayload?.optimizerOptions,
      compressRigidModels: latestPayload?.compressRigidModels,
    };
  }
  return latestPayload ?? { mods: [], gamePath: "", dataFolder: "" };
};

const pushContext = async (payload: BackgroundModsPayload) => {
  const context: ContextArgs = {
    openArgs: makeOpenArgs(payload),
    dataPackNames: appData.allMods
      .filter((mod) => mod.isInData)
      .map((mod) => mod.name.toLowerCase()),
  };
  await commands().workshopOptimizerBackgroundContext(context);
};

const makeOpenArgs = (
  payload: BackgroundModsPayload,
): WorkshopOptimizerOpenArgs => {
  let hostExe = "";
  try {
    hostExe = resolveWh3AssetHostExecutablePath();
  } catch {
    /* Context and timers remain useful when the host is not installed yet. */
  }
  const schemaPath = getBundledSchemaPath();
  const paths = getVanillaPackPathsFor(
    appData.currentGame,
    payload.dataFolder,
    appData.allVanillaPackNames,
  );
  return {
    handleId: `workshop-background-${randomUUID()}`,
    gameFolderUnits: toUtf16Units(payload.gamePath),
    cacheRootUnits: null,
    dataFolderUnits: toUtf16Units(payload.dataFolder),
    hostExeUnits: toUtf16Units(hostExe),
    schemaPathUnits: fs.existsSync(schemaPath)
      ? toUtf16Units(schemaPath)
      : null,
    userDataUnits: toUtf16Units(app.getPath("userData")),
    game: appData.currentGame,
    vanillaPackNames: paths.map((path) =>
      nodePath.relative(payload.dataFolder, path),
    ),
    wvfcGeneration: vanillaCacheGeneration.capture(),
    options: normalizeWorkshopOptimizerOptions(payload.optimizerOptions),
    compressRigidModels:
      payload.compressRigidModels ?? appData.isRigidModelV2CompressionEnabled,
    lowPriority: true,
    parentPid: process.pid,
    loadOrder: payload.mods.map((mod) => ({
      name: mod.name,
      pathUnits: toUtf16Units(mod.path),
      workshopId: mod.workshopId ?? null,
      reqModIdToName: mod.reqModIdToName ?? null,
      dependencyPacks: mod.dependencyPacks ?? null,
    })),
  };
};

const parseEvent = <T>(json: string): T | undefined => {
  try {
    return JSON.parse(json) as T;
  } catch {
    return undefined;
  }
};

const cancelAfterSessionFailure = async () => {
  try {
    await commands().workshopOptimizerBackgroundCancel(null);
  } catch {
    /* The addon may already have stopped the pass. */
  }
};

const handleSessionInput = (requestId: string) => {
  let input: {
    wvfcGeneration: number | null;
    game: string;
    userDataUnits: number[];
  };
  try {
    input = {
      wvfcGeneration: vanillaCacheGeneration.capture(),
      game: appData.currentGame,
      userDataUnits: toUtf16Units(app.getPath("userData")),
    };
  } catch (error) {
    console.warn("Could not provide live optimizer session inputs:", error);
    void cancelAfterSessionFailure();
    return;
  }
  sessionReplyQueue = sessionReplyQueue.then(async () => {
    try {
      await commands().workshopOptimizerBackgroundSessionInput({
        requestId,
        input,
      });
    } catch (error) {
      console.warn("Could not provide live optimizer session inputs:", error);
      await cancelAfterSessionFailure();
    }
  });
};

const installEventListener = () => {
  if (unsubscribe) return;
  unsubscribe = subscribeBackendEvents((name, json) => {
    if (name === "workshop_optimizer_background_status") {
      const event = parseEvent<BackgroundStatus>(json);
      if (event) {
        lastStatus = event;
        hooks?.sendStatus(event);
      }
      return;
    }
    if (name === "workshop_optimizer_background_session_input_requested") {
      const event = parseEvent<{ requestId: string }>(json);
      if (event && typeof event.requestId === "string")
        handleSessionInput(event.requestId);
      else void cancelAfterSessionFailure();
      return;
    }
    if (name === "workshop_optimizer_log") {
      const event = parseEvent<{
        level: string;
        message: string;
        detail?: string | null;
      }>(json);
      if (!event || typeof event.message !== "string") return;
      if (event.level === "warning" || event.level === "warn")
        console.warn(event.message, event.detail ?? undefined);
      else if (event.level === "error")
        console.error(event.message, event.detail ?? undefined);
      else console.log(event.message);
      return;
    }
    if (name === "workshop_optimizer_run_report") {
      const event = parseEvent<{ reportJson: string }>(json);
      if (!event || typeof event.reportJson !== "string") return;
      const report = parseEvent<OptimizerRunReport>(event.reportJson);
      if (report) hooks?.onRunReport?.(report);
    }
  });
};

export const initOptimizerBackground = (
  newHooks: Hooks,
): OptimizerBackgroundAdapter | undefined => {
  hooks = newHooks;
  installEventListener();
  void removeLegacyOptimizerCacheOnce();
  if (!isWorkshopOptimizerNativeAvailable()) return undefined;
  const initialContext = contextPayload();
  contextQueue = contextQueue
    .then(async () => {
      if (initialContext) await pushContext(initialContext);
      await commands().workshopOptimizerBackgroundUpdate({ mods: null });
      await commands().workshopOptimizerBackgroundGameRunning({
        active: appData.isWH3Running,
      });
    })
    .catch((error) =>
      console.warn(
        "Could not initialize workshop optimizer background context:",
        error,
      ),
    );
  void commands()
    .workshopOptimizerBackgroundStatus(null)
    .then(({ status }) => {
      lastStatus = status;
    })
    .catch(() => undefined);
  return adapter;
};

const adapter: OptimizerBackgroundAdapter = {
  getStatus: () => lastStatus,
  cancel: async () => {
    await optionalCommand(() =>
      commands().workshopOptimizerBackgroundCancel(null),
    );
  },
  stop: async () => {
    await optionalCommand(() =>
      commands().workshopOptimizerBackgroundStop(null),
    );
  },
  runNow: async (foreground = false) => {
    if (!isWorkshopOptimizerNativeAvailable()) return "unavailable";
    try {
      resolveWh3AssetHostExecutablePath();
    } catch (error) {
      if (!hostResolutionWarningSent) {
        hostResolutionWarningSent = true;
        console.warn("Mod optimizer unavailable:", error);
      }
      return "unavailable";
    }
    const operation = contextQueue.then(async () => {
      while (true) {
        const revision = contextRevision;
        const current = contextPayload();
        if (current) await pushContext(current);
        if (revision !== contextRevision) continue;
        if (revision === contextRevision)
          return {
            run: commands().workshopOptimizerBackgroundRunNow({ foreground }),
          };
      }
    });
    contextQueue = operation.then(
      () => undefined,
      () => undefined,
    );
    const { run } = await operation;
    const result = await run;
    return result?.result ?? "unavailable";
  },
  markStale: async () => {
    await optionalCommand(() =>
      commands().workshopOptimizerBackgroundMarkStale(null),
    );
  },
  setLaunchActive: async (active) => {
    await optionalCommand(() =>
      commands().workshopOptimizerBackgroundLaunchActive({ active }),
    );
  },
  setStagingActive: async (active) => {
    await optionalCommand(() =>
      commands().workshopOptimizerBackgroundStagingActive({ active }),
    );
  },
  stagingCompleted: async (success) => {
    await optionalCommand(() =>
      commands().workshopOptimizerBackgroundStagingCompleted({ success }),
    );
  },
  gameRunningChanged: async (running) => {
    await optionalCommand(() =>
      commands().workshopOptimizerBackgroundGameRunning({ active: running }),
    );
  },
};

export const getOptimizerBackground = ():
  OptimizerBackgroundAdapter | undefined =>
  isWorkshopOptimizerNativeAvailable() ? adapter : undefined;

/** Push current settings and enabled mods; Rust owns scheduling and revalidation. */
export const updateOptimizerBackground = (
  payload: BackgroundModsPayload | undefined,
  settings: OptimizerBackgroundSettings,
) => {
  latestPayload = payload;
  currentPayload =
    payload &&
    settings.optimize &&
    settings.currentGame === "wh3" &&
    settings.workshopModStagingMode === "copy"
      ? payload
      : undefined;
  if (!isWorkshopOptimizerNativeAvailable()) return;
  const revision = ++contextRevision;
  contextQueue = contextQueue.then(async () => {
    if (revision !== contextRevision) return;
    try {
      const current = contextPayload();
      if (current) await pushContext(current);
      if (revision !== contextRevision) return;
      await commands().workshopOptimizerBackgroundUpdate({
        mods: currentPayload?.mods ?? null,
      });
    } catch (error) {
      console.warn(
        "Could not update workshop optimizer background context:",
        error,
      );
    }
  });
};

/** An enabled pack changed on disk (a Workshop update or a local edit). */
export const optimizerPackChanged = (packPath: string) => {
  if (!currentPayload || !isWorkshopOptimizerNativeAvailable()) return;
  const key = packPath.replace(/\//g, "\\").toLowerCase();
  if (
    currentPayload.mods.some(
      (mod) => mod.path.replace(/\//g, "\\").toLowerCase() === key,
    )
  ) {
    const revision = contextRevision;
    contextQueue = contextQueue
      .then(async () => {
        if (revision === contextRevision && currentPayload) {
          await commands().workshopOptimizerBackgroundUpdate({
            mods: currentPayload.mods,
          });
        }
      })
      .catch((error) =>
        console.warn("Could not invalidate changed optimizer pack:", error),
      );
  }
};

/** A game patch changes the vanilla identity used by all cached optimizer results. */
export const optimizerGameChanged = () => {
  if (!isWorkshopOptimizerNativeAvailable()) return;
  currentPayload = undefined;
  latestPayload = undefined;
  const revision = ++contextRevision;
  contextQueue = contextQueue
    .then(async () => {
      if (revision !== contextRevision) return;
      const current = contextPayload();
      if (current) await pushContext(current);
      if (revision !== contextRevision) return;
      await commands().workshopOptimizerBackgroundUpdate({ mods: null });
      await commands().workshopOptimizerBackgroundMarkStale(null);
    })
    .catch((error) =>
      console.warn("Could not refresh workshop optimizer game context:", error),
    );
};

export const optimizerGameRunningChanged = (isRunning: boolean) => {
  if (isWorkshopOptimizerNativeAvailable()) {
    void commands()
      .workshopOptimizerBackgroundGameRunning({ active: isRunning })
      .catch((error) => {
        console.warn(
          "Could not update workshop optimizer game-running state:",
          error,
        );
      });
  }
};
