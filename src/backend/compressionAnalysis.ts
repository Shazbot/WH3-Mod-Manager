// Main-process adapter for Rust pack-compression progress. Kept free of Electron so event ordering can be tested.
import type { AnalysisProgress, PackCompressionProgress } from "./bindings";
import type { CompressionAnalysisProgress } from "../compressionAnalysis/types";

export const PACK_COMPRESSION_PROGRESS_EVENT = "pack_compression_progress";

const nullable = <T>(value: T | null | undefined): T | undefined => (value == null ? undefined : value);

export const toCompressionAnalysisProgress = (progress: AnalysisProgress): CompressionAnalysisProgress => ({
  phase: progress.phase as CompressionAnalysisProgress["phase"],
  packIndex: progress.packIndex ?? 0,
  packCount: progress.packCount ?? 0,
  ...(nullable(progress.fileIndex) !== undefined ? { fileIndex: progress.fileIndex! } : {}),
  ...(nullable(progress.fileCount) !== undefined ? { fileCount: progress.fileCount! } : {}),
  ...(nullable(progress.packPath) !== undefined ? { packPath: progress.packPath! } : {}),
  ...(nullable(progress.packName) !== undefined ? { packName: progress.packName! } : {}),
  ...(nullable(progress.fileName) !== undefined ? { fileName: progress.fileName! } : {}),
  ...(nullable(progress.testedCount) !== undefined ? { testedCount: progress.testedCount! } : {}),
  ...(nullable(progress.skippedCount) !== undefined ? { skippedCount: progress.skippedCount! } : {}),
  ...(nullable(progress.errorCount) !== undefined ? { errorCount: progress.errorCount! } : {}),
  ...(nullable(progress.acceptedCount) !== undefined ? { acceptedCount: progress.acceptedCount! } : {}),
  ...(nullable(progress.message) !== undefined ? { message: progress.message! } : {}),
});

/** Filters backend progress to one request and suppresses a late terminal event after a synthesized terminal. */
export const createCompressionAnalysisEventListener = (
  requestId: string,
  onProgress: (progress: CompressionAnalysisProgress) => void,
) => {
  let terminalForwarded = false;
  let resolveTerminal: (() => void) | undefined;
  const terminalSeen = new Promise<void>((resolve) => {
    resolveTerminal = resolve;
  });
  return {
    listener: (eventName: string, payloadJson: string) => {
      if (eventName !== PACK_COMPRESSION_PROGRESS_EVENT) return;
      let payload: PackCompressionProgress;
      try {
        payload = JSON.parse(payloadJson) as PackCompressionProgress;
      } catch {
        return;
      }
      if (payload.requestId !== requestId || terminalForwarded) return;
      const progress = toCompressionAnalysisProgress(payload);
      onProgress(progress);
      if (progress.phase === "complete" || progress.phase === "canceled") {
        terminalForwarded = true;
        resolveTerminal?.();
      }
    },
    ensureTerminal: (progress: CompressionAnalysisProgress) => {
      if (terminalForwarded) return;
      terminalForwarded = true;
      onProgress(progress);
      resolveTerminal?.();
    },
    waitForTerminal: async (timeoutMs: number) => {
      if (terminalForwarded) return true;
      let timeout: ReturnType<typeof setTimeout> | undefined;
      const timedOut = new Promise<false>((resolve) => {
        timeout = setTimeout(() => resolve(false), timeoutMs);
      });
      const seen = terminalSeen.then(() => true as const);
      const result = await Promise.race([seen, timedOut]);
      if (timeout) clearTimeout(timeout);
      return result;
    },
    get terminalForwarded() {
      return terminalForwarded;
    },
  };
};
