import * as nodePath from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { StageReply } from "../src/backend/bindings";

const fake = vi.hoisted(() => ({
  run: undefined as ((args: unknown, requestId?: string) => Promise<unknown>) | undefined,
  cancel: vi.fn(),
  listeners: new Set<(name: string, payload: string) => void>(),
}));

vi.mock("../src/backend/main", () => ({
  createMainCommands: () => ({ workshopStagingStage: fake.run }),
  getMainBackend: () => ({ cancel: fake.cancel }),
  subscribeBackendEvents: (listener: (name: string, payload: string) => void) => {
    fake.listeners.add(listener);
    return () => fake.listeners.delete(listener);
  },
}));

import {
  effectiveWorkshopModStagingMode,
  stageWorkshopMods,
  WORKSHOP_STAGING_PROGRESS_EVENT,
  type StageWorkshopModsOptions,
} from "../src/utility/workshopModStaging";

afterEach(() => {
  fake.run = undefined;
  fake.cancel.mockClear();
  fake.listeners.clear();
});

const options = (overrides: Partial<StageWorkshopModsOptions> = {}): StageWorkshopModsOptions => ({
  gameFolder: "C:\\game",
  dataFolder: "C:\\game\\data",
  mode: "copy",
  workshopMods: [{ name: "one.pack", path: "C:\\workshop\\one.pack", isEnabled: false }],
  realDataPackNames: ["data.pack"],
  canCreateSymbolicLinks: true,
  ...overrides,
});

const result = {
  destinationPath: "C:\\game\\whmm_copied_mods",
  manifestPath: "C:\\game\\whmm_copied_mods\\.whmm-staging-manifest.json",
  entries: [{ name: "one.pack", action: "copy" }],
  stagedModNames: ["one.pack"],
  requiredBytes: 10,
  availableBytes: 100,
  reclaimableBytes: 0,
  staleOutputPaths: [],
  recreateDestination: false,
  mode: "copy",
  compressMods: false,
  includeRigidModelV2: false,
  compressionWarnings: [],
  changedEntries: [{ name: "one.pack", action: "copy" }],
  compressionResults: [],
  optimizerResults: [],
} as unknown as StageReply;

describe("native Workshop staging adapter", () => {
  it("routes stage through the backend, correlates progress and preserves the request snapshot", async () => {
    const progress: unknown[] = [];
    fake.run = vi.fn(async (args, requestId) => {
      for (const listener of fake.listeners) {
        listener(WORKSHOP_STAGING_PROGRESS_EVENT, JSON.stringify({ requestId: "other", phase: "completed", current: 1, total: 1 }));
        listener(WORKSHOP_STAGING_PROGRESS_EVENT, JSON.stringify({ requestId, phase: "copying", current: 0, total: 1, modName: "one.pack" }));
        listener(WORKSHOP_STAGING_PROGRESS_EVENT, JSON.stringify({ requestId, phase: "completed", current: 1, total: 1 }));
      }
      expect(args).toMatchObject({
        gameFolder: "C:\\game",
        dataFolder: "C:\\game\\data",
        mode: "copy",
        mods: [{ name: "one.pack", path: "C:\\workshop\\one.pack", isEnabled: false }],
        realDataPackNames: ["data.pack"],
        canCreateSymbolicLinks: true,
      });
      return result;
    });

    await expect(stageWorkshopMods(options({ onProgress: (item) => progress.push(item) }))).resolves.toBe(result);
    expect(fake.run).toHaveBeenCalledOnce();
    expect(vi.mocked(fake.run).mock.calls[0][1]).toEqual(expect.any(String));
    expect(progress).toEqual([
      { phase: "copying", current: 0, total: 1, modName: "one.pack" },
      { phase: "completed", current: 1, total: 1 },
    ]);
    expect(fake.listeners.size).toBe(0);
  });

  it("maps typed native stage errors and reports the destination on pre-cancel", async () => {
    fake.run = vi.fn(async () => ({
      code: "INSUFFICIENT_SPACE",
      message: "Not enough free space.",
      requiredBytes: 500,
      availableBytes: 20,
      destinationPath: "C:\\game\\whmm_copied_mods",
    } as StageReply));
    await expect(stageWorkshopMods(options())).rejects.toMatchObject({
      name: "WorkshopModStagingError",
      code: "INSUFFICIENT_SPACE",
      requiredBytes: 500,
      availableBytes: 20,
    });

    const canceled = new AbortController();
    canceled.abort();
    await expect(stageWorkshopMods(options({ signal: canceled.signal }))).rejects.toMatchObject({
      code: "CANCELED",
      // Built as the adapter builds it: the separator is the platform's.
      destinationPath: nodePath.join("C:\\game", "whmm_copied_mods"),
    });
    expect(fake.run).toHaveBeenCalledOnce();
  });

  it("keeps copy/symlink staging disabled without the native backend", () => {
    expect(effectiveWorkshopModStagingMode("copy", false)).toBe("disabled");
    expect(effectiveWorkshopModStagingMode("symlink", false)).toBe("disabled");
    expect(effectiveWorkshopModStagingMode("copy", true)).toBe("copy");
  });
});
