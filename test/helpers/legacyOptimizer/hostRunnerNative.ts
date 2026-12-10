// Reference oracle for S20: verbatim copies of src/workshopModOptimizer/{optimizer,cache,cacheKey,packInspection,hostRunner,hostRunnerNative,visualCheck}.ts at 8c182c1a;
// only the relative imports of modules outside this folder were rewritten. S20-2 deletes the originals; these stay.
import { toBackendCommandError, type Commands } from "../../../src/backend/client";
import { createMainCommands, getMainBackend, subscribeBackendEvents } from "../../../src/backend/main";
import { getNativeBinding } from "../../../src/native/loader";
import type { HostRunCollector, HostRunOutcome, RunHostOptions } from "./hostRunner";

/**
 * `runHost` through the backend's `asset_host_run` (S14): Rust spawns and supervises the host, streams its JSON lines
 * and returns the exit; `HostRunCollector` classifies them exactly as the Node runner does. Imports the Electron main
 * backend, so `hostRunner.ts` loads it on demand and passes its `HostRunCollector` in (no import cycle).
 */

/** What the backend-run host needs; tests replace `assetHostNative.commands`. */
export type AssetHostNativeCommands = {
  assetHostRun: Commands["assetHostRun"];
  subscribe: typeof subscribeBackendEvents;
  cancel: (requestId: string) => void;
};

export const assetHostNative: {
  commands: () => AssetHostNativeCommands | undefined;
} = {
  commands: () => {
    if (!getNativeBinding()) return undefined;
    return {
      assetHostRun: createMainCommands().assetHostRun,
      subscribe: subscribeBackendEvents,
      cancel: (requestId) => getMainBackend().cancel(requestId),
    };
  },
};

let runSequence = 0;

const toUnits = (text: string) => Array.from({ length: text.length }, (_, index) => text.charCodeAt(index));

/**
 * Same outcomes as the Node runner: an abort resolves `canceled`, a host that cannot start resolves `failed` with
 * Node's `spawn <path> ENOENT` message. Any other backend error rejects; it never falls back to Node.
 */
export const runHostNative = async (
  options: RunHostOptions,
  collector: HostRunCollector,
  commands: AssetHostNativeCommands | undefined = assetHostNative.commands(),
): Promise<HostRunOutcome> => {
  if (!commands) throw new Error("The native backend is not available");
  if (options.signal?.aborted) return { kind: "canceled" };

  const requestId = `asset-host-${(runSequence += 1)}`;
  const unsubscribe = commands.subscribe((name, payloadJson) => {
    if (name !== "asset_host_started" && name !== "asset_host_line") return;
    const payload = JSON.parse(payloadJson) as {
      requestId: string;
      pid?: number | null;
      lineJson?: string;
    };
    if (payload.requestId !== requestId) return;
    if (name === "asset_host_started") {
      try {
        options.onStarted?.(payload.pid ?? undefined);
      } catch {
        // A start consumer must never stop the run.
      }
    } else {
      collector.handleLine(payload.lineJson ?? "");
    }
  });
  const onAbort = () => commands.cancel(requestId);
  options.signal?.addEventListener("abort", onAbort, { once: true });
  try {
    const exit = await commands.assetHostRun(
      {
        executableUnits: toUnits(options.executablePath),
        args: options.args,
        lowPriority: !!options.lowPriority,
      },
      requestId,
    );
    collector.setVersionText(exit.versionText);
    return collector.outcome(exit.code, !!options.signal?.aborted, exit.stderrTail);
  } catch (error) {
    const failure = toBackendCommandError(error);
    if (failure.code === "CANCELLED") return { kind: "canceled" };
    if (failure.code === "SPAWN_FAILED") return { kind: "failed", exitCode: null, message: failure.message };
    throw error;
  } finally {
    options.signal?.removeEventListener("abort", onAbort);
    unsubscribe();
  }
};
