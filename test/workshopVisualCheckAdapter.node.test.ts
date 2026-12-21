import { describe, expect, it, vi } from "vitest";

import type { Commands } from "../src/backend/bindings";
import { runNativeVisualAssetCheck } from "../src/workshopModOptimizer/nativeOptimizer";

const mod = { name: "units.pack", path: "C:\\workshop\\units.pack" };

describe("Rust visual asset check adapter", () => {
  it("reports an unavailable backend and routes available checks through Rust", async () => {
    const options = {
      dataFolder: "C:\\game\\data",
      hostExecutablePath: "C:\\host\\WH3AssetHost.exe",
      reportsDirectory: "C:\\userData\\reports",
      tempDirectory: "C:\\userData\\tmp",
      hostCacheDirectory: "C:\\userData\\host-cache",
      nativeAvailable: false,
      vanillaFileIndexPath: "C:\\userData\\vanilla-index.json",
      userDataPath: "C:\\userData",
      game: "wh3",
      vanillaPackNames: ["data.pack"],
      wvfcGeneration: 7,
    };
    const unavailable = await runNativeVisualAssetCheck(mod, options);
    expect(unavailable).toMatchObject({ status: "failed", code: "HOST_MISSING" });

    let requestId = "";
    let emit: ((name: string, payload: string) => void) | undefined;
    const visualReport = {
      modName: mod.name,
      modPath: mod.path,
      generatedAt: null,
      elapsedSeconds: null,
      summary: { errors: 0, warnings: 0, infos: 0, byCode: {}, byCategory: {} },
      findings: [],
      reportPath: "C:\\userData\\reports\\units.check.txt",
      vmdCount: 0,
      wsModelCount: 0,
      rigidCount: 0,
      materialCount: 0,
    };
    const workshopVisualCheckRun = vi.fn(async (_args: unknown, id?: string) => {
      requestId = id ?? "";
      emit!("workshop_visual_check_progress", JSON.stringify({ requestId: "unrelated", stage: "ignored", fraction: 0.1 }));
      emit!("workshop_visual_check_progress", JSON.stringify({ requestId, stage: "Indexing", item: "unit", fraction: 0.4 }));
      return { status: "done" as const, report: visualReport };
    });
    const progress: Array<{ stage: string; item?: string; fraction: number }> = [];
    const done = await runNativeVisualAssetCheck(mod, {
      ...options,
      nativeAvailable: true,
      commands: { workshopVisualCheckRun } as unknown as Commands,
      subscribeProgress: (listener) => {
        emit = listener;
        return () => {
          emit = undefined;
        };
      },
      onProgress: (value) => progress.push(value),
    });
    expect(done).toEqual({ status: "done", report: visualReport });
    expect(workshopVisualCheckRun).toHaveBeenCalledOnce();
    expect(requestId).toMatch(/^workshop-visual-check-/);
    expect(progress).toEqual([{ stage: "Indexing", item: "unit", fraction: 0.4 }]);
    expect(emit).toBeUndefined();
  });
});
