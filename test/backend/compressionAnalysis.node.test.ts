import { describe, expect, it, vi } from "vitest";
vi.mock("electron", () => ({ BrowserWindow: { getAllWindows: () => [] }, ipcMain: {} }));
import {
  createCompressionAnalysisEventListener,
  PACK_COMPRESSION_PROGRESS_EVENT,
} from "../../src/backend/compressionAnalysis";
import { MAIN_ONLY_EVENTS } from "../../src/backend/main";

describe("Rust compression progress adapter", () => {
  it("filters by event and request id and maps nullable wire fields", () => {
    const onProgress = vi.fn();
    const adapter = createCompressionAnalysisEventListener("req-1", onProgress);
    adapter.listener("other", JSON.stringify({ requestId: "req-1", phase: "complete" }));
    adapter.listener(PACK_COMPRESSION_PROGRESS_EVENT, "not-json");
    adapter.listener(PACK_COMPRESSION_PROGRESS_EVENT, JSON.stringify({ requestId: "req-2", phase: "complete" }));
    adapter.listener(
      PACK_COMPRESSION_PROGRESS_EVENT,
      JSON.stringify({
        requestId: "req-1",
        phase: "file",
        packIndex: 0,
        packCount: 1,
        fileIndex: 2,
        fileCount: null,
        packPath: null,
        fileName: "unit.pack",
      }),
    );

    expect(onProgress).toHaveBeenCalledTimes(1);
    expect(onProgress).toHaveBeenLastCalledWith({
      phase: "file",
      packIndex: 0,
      packCount: 1,
      fileIndex: 2,
      fileName: "unit.pack",
    });
  });

  it("forwards a real terminal once and synthesizes one when the promise wins the event race", () => {
    const realProgress = vi.fn();
    const real = createCompressionAnalysisEventListener("real", realProgress);
    real.listener(
      PACK_COMPRESSION_PROGRESS_EVENT,
      JSON.stringify({ requestId: "real", phase: "complete", packIndex: 1, packCount: 1 }),
    );
    real.ensureTerminal({ phase: "complete", packIndex: 1, packCount: 1 });
    expect(realProgress).toHaveBeenCalledTimes(1);

    const synthesizedProgress = vi.fn();
    const synthesized = createCompressionAnalysisEventListener("synth", synthesizedProgress);
    synthesized.ensureTerminal({ phase: "canceled", packIndex: 0, packCount: 1 });
    synthesized.listener(
      PACK_COMPRESSION_PROGRESS_EVENT,
      JSON.stringify({ requestId: "synth", phase: "canceled", packIndex: 0, packCount: 1 }),
    );
    expect(synthesizedProgress).toHaveBeenCalledTimes(1);
    expect(synthesizedProgress).toHaveBeenCalledWith({ phase: "canceled", packIndex: 0, packCount: 1 });
  });

  it("keeps per-pack error reports nonterminal until analysis completes", () => {
    const onProgress = vi.fn();
    const adapter = createCompressionAnalysisEventListener("req", onProgress);
    adapter.listener(
      PACK_COMPRESSION_PROGRESS_EVENT,
      JSON.stringify({ requestId: "req", phase: "error", packIndex: 0, packCount: 2, message: "bad pack" }),
    );
    adapter.listener(
      PACK_COMPRESSION_PROGRESS_EVENT,
      JSON.stringify({ requestId: "req", phase: "complete", packIndex: 2, packCount: 2 }),
    );
    expect(onProgress.mock.calls.map(([progress]) => progress.phase)).toEqual(["error", "complete"]);
  });

  it("keeps backend progress main-process only", () => {
    expect(MAIN_ONLY_EVENTS.has(PACK_COMPRESSION_PROGRESS_EVENT)).toBe(true);
  });
});
