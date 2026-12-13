import { beforeEach, describe, expect, it, vi } from "vitest";

const state = vi.hoisted(() => ({
  available: true,
  generation: 1,
  userData: "C:\\isolated-user-data",
  event: undefined as ((name: string, json: string) => void) | undefined,
  appData: {
    currentGame: "wh3",
    gamesToGameFolderPaths: {
      wh3: {
        gamePath: "C:\\isolated-game",
        dataFolder: "C:\\isolated-game\\data",
      },
    },
    allMods: [
      { name: "Present.PACK", isInData: true },
      { name: "workshop.pack", isInData: false },
    ],
    allVanillaPackNames: new Set<string>(),
    isRigidModelV2CompressionEnabled: false,
    isWH3Running: false,
  },
  commands: {
    workshopOptimizerBackgroundStatus: vi.fn(async () => ({
      status: { state: "idle", total: 0, done: 0 },
    })),
    workshopOptimizerBackgroundContext: vi.fn(async (_args: unknown) => null),
    workshopOptimizerBackgroundUpdate: vi.fn(async (_args: unknown) => null),
    workshopOptimizerBackgroundGameRunning: vi.fn(
      async (_args: unknown) => null,
    ),
    workshopOptimizerBackgroundRunNow: vi.fn(async (_args: unknown) => ({
      result: "ran",
    })),
    workshopOptimizerBackgroundSessionInput: vi.fn(
      async (_args: unknown) => true,
    ),
    workshopOptimizerBackgroundCancel: vi.fn(async (_args: unknown) => null),
  },
}));

vi.mock("electron", () => ({ app: { getPath: () => state.userData } }));
vi.mock("../src/appData", () => ({ default: state.appData }));
vi.mock("../src/backend/main", () => ({
  createMainCommands: () => state.commands,
  subscribeBackendEvents: (handler: typeof state.event) => {
    state.event = handler;
    return () => {
      state.event = undefined;
    };
  },
}));
vi.mock("../src/vanillaCacheNative", () => ({
  vanillaCacheGeneration: { capture: () => state.generation },
}));
vi.mock("../src/wh3AssetHostSetup", () => ({
  resolveWh3AssetHostExecutablePath: () =>
    "C:\\isolated-host\\WH3AssetHost.exe",
}));
vi.mock("../src/workshopModOptimizer/runtime", () => ({
  isWorkshopOptimizerNativeAvailable: () => state.available,
  removeLegacyOptimizerCacheOnce: async () => undefined,
  getBundledSchemaPath: () => "C:\\isolated-schema.zst",
}));

const emit = (name: string, payload: unknown) =>
  state.event?.(name, JSON.stringify(payload));
const units = (text: string) =>
  text.split("").map((character) => character.charCodeAt(0));
const settings = {
  currentGame: "wh3",
  workshopModStagingMode: "copy",
  optimize: true,
};
const selectionMod = {
  name: "new.pack",
  path: "C:\\isolated-mods\\new.pack",
  modDirectory: "C:\\isolated-mods",
  sourceKind: "workshop",
  humanName: null,
  isInData: false,
  isInModding: false,
  workshopId: null,
  reqModIdToName: null,
  dependencyPacks: null,
};
const payload = {
  ...state.appData.gamesToGameFolderPaths.wh3,
  mods: [selectionMod],
};

beforeEach(() => {
  vi.resetModules();
  vi.clearAllMocks();
  state.available = true;
  state.generation = 1;
  state.event = undefined;
});

describe("Rust optimizer Electron adapter", () => {
  it("uses live session inputs and forwards status, report, and warning events", async () => {
    const {
      getOptimizerBackground,
      initOptimizerBackground,
      updateOptimizerBackground,
    } = await import("../src/workshopModOptimizer/backgroundRuntime");
    const sendStatus = vi.fn();
    const onRunReport = vi.fn();
    initOptimizerBackground({ sendStatus, onRunReport });
    updateOptimizerBackground(payload, settings);
    const background = getOptimizerBackground();
    expect(background).toBeDefined();
    expect(await background!.runNow(true)).toBe("ran");

    expect(
      state.commands.workshopOptimizerBackgroundUpdate,
    ).toHaveBeenLastCalledWith({ mods: [selectionMod] });
    expect(
      state.commands.workshopOptimizerBackgroundContext,
    ).toHaveBeenLastCalledWith(
      expect.objectContaining({ dataPackNames: ["present.pack"] }),
    );
    expect(
      state.commands.workshopOptimizerBackgroundRunNow,
    ).toHaveBeenCalledWith({ foreground: true });

    state.generation = 19;
    emit("workshop_optimizer_background_session_input_requested", {
      requestId: "session-19",
    });
    await vi.waitFor(() => {
      expect(
        state.commands.workshopOptimizerBackgroundSessionInput,
      ).toHaveBeenCalledWith({
        requestId: "session-19",
        input: {
          wvfcGeneration: 19,
          game: "wh3",
          userDataUnits: units(state.userData),
        },
      });
    });

    const status = {
      state: "running",
      total: 2,
      done: 1,
      currentMod: "new.pack",
      fraction: 0.5,
    };
    emit("workshop_optimizer_background_status", status);
    expect(sendStatus).toHaveBeenLastCalledWith(status);
    expect(background!.getStatus()).toEqual(status);

    const report = { version: 1, mods: [], extra: "\ud800" };
    emit("workshop_optimizer_run_report", {
      reportJson: JSON.stringify(report),
    });
    expect(onRunReport).toHaveBeenCalledOnce();
    expect(onRunReport).toHaveBeenLastCalledWith(report);

    const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
    try {
      emit("workshop_optimizer_log", {
        level: "warn",
        message: "Optimizer cache housekeeping failed:",
        detail: "access denied",
      });
      expect(warn).toHaveBeenCalledExactlyOnceWith(
        "Optimizer cache housekeeping failed:",
        "access denied",
      );
    } finally {
      warn.mockRestore();
    }
  });

  it("sends a mod update while a run request is still in flight", async () => {
    const {
      getOptimizerBackground,
      initOptimizerBackground,
      updateOptimizerBackground,
    } = await import("../src/workshopModOptimizer/backgroundRuntime");
    initOptimizerBackground({ sendStatus: vi.fn() });
    updateOptimizerBackground(payload, settings);

    let finish!: (result: { result: string }) => void;
    state.commands.workshopOptimizerBackgroundRunNow.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finish = resolve;
        }),
    );
    const run = getOptimizerBackground()!.runNow(true);
    try {
      await vi.waitFor(() => {
        expect(
          state.commands.workshopOptimizerBackgroundRunNow,
        ).toHaveBeenCalledOnce();
      });
      updateOptimizerBackground({ ...payload, mods: [] }, settings);
      await vi.waitFor(() => {
        expect(
          state.commands.workshopOptimizerBackgroundUpdate,
        ).toHaveBeenLastCalledWith({ mods: [] });
      });
    } finally {
      finish?.({ result: "ran" });
    }
    await expect(run).resolves.toBe("ran");
  });

  it("starts no scheduler commands without the addon", async () => {
    state.available = false;
    const {
      getOptimizerBackground,
      initOptimizerBackground,
      updateOptimizerBackground,
    } = await import("../src/workshopModOptimizer/backgroundRuntime");
    const hooks = { sendStatus: vi.fn(), onRunReport: vi.fn() };
    initOptimizerBackground(hooks);
    updateOptimizerBackground(payload, settings);
    expect(getOptimizerBackground()).toBeUndefined();
    for (const command of Object.values(state.commands))
      expect(command).not.toHaveBeenCalled();
  });
});
