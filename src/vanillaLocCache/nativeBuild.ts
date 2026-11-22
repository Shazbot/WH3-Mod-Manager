import { describeByteDifference } from "../vanillaDbCache/exactBuild";
import type { NativeBinding, NativeMode } from "../native/loader";
import { buildVanillaLocCacheBytes, type VanillaLocCacheEntry } from "./build";
import type { ExactVanillaLocPackSet } from "./exactSource";

const NATIVE_CANCEL_POLL_MS = 100;

/** Rust reads the loc entries TypeScript selected and ordered, and builds the whole `WLCC` file. */
export const buildVanillaLocCacheBytesNative = async (
  binding: Pick<NativeBinding, "buildVanillaLocCacheNative" | "CancelToken">,
  packSet: ExactVanillaLocPackSet,
  token?: InstanceType<NativeBinding["CancelToken"]>,
): Promise<Uint8Array> => {
  const result = await binding.buildVanillaLocCacheNative(
    packSet.game,
    packSet.packs.map(({ pack, locEntries }) => ({ path: pack.path, entries: locEntries.map((entry) => entry.name) })),
    undefined,
    token,
  );
  return result.bytes;
};

export interface ExactLocBuildRuntime {
  mode: NativeMode;
  binding: NativeBinding | undefined;
  /** The TypeScript source read (`readExactVanillaLocEntries`). */
  readEntries: () => Promise<Iterable<VanillaLocCacheEntry>> | Iterable<VanillaLocCacheEntry>;
  /** True when the build was cancelled or the pack identity changed. Polled while Rust runs. */
  isCancelled: () => boolean;
  pollMs?: number;
}

/**
 * Builds the loc cache bytes: Rust when a binding and a pack set are available and the mode is not `off`,
 * else (and on any native failure) TypeScript. `compare` builds both, warns on a difference and returns
 * the TypeScript bytes. Undefined means cancelled.
 */
export const buildVanillaLocCacheExact = async (
  packSet: ExactVanillaLocPackSet | undefined,
  runtime: ExactLocBuildRuntime,
): Promise<Uint8Array | undefined> => {
  const { binding, mode } = runtime;
  const useNative = !!binding && !!packSet && mode !== "off";

  type NativeOutcome = { bytes: Uint8Array } | { cancelled: true } | { error: unknown };
  const runNative = async (): Promise<NativeOutcome> => {
    const token = new binding!.CancelToken();
    const timer = setInterval(() => {
      if (runtime.isCancelled()) token.cancel();
    }, runtime.pollMs ?? NATIVE_CANCEL_POLL_MS);
    try {
      return { bytes: await buildVanillaLocCacheBytesNative(binding!, packSet!, token) };
    } catch (error) {
      return runtime.isCancelled() ? { cancelled: true } : { error };
    } finally {
      clearInterval(timer);
    }
  };

  if (useNative && mode === "on") {
    const outcome = await runNative();
    if ("bytes" in outcome) return runtime.isCancelled() ? undefined : outcome.bytes;
    if ("cancelled" in outcome) return undefined;
    console.warn("vanilla loc cache: native build failed, using the TypeScript build", outcome.error);
  }

  const entries = await runtime.readEntries();
  if (runtime.isCancelled()) return undefined;
  const bytes = buildVanillaLocCacheBytes(entries);

  if (useNative && mode === "compare") {
    const outcome = await runNative();
    if ("bytes" in outcome) {
      const difference = describeByteDifference(bytes, outcome.bytes);
      if (difference) {
        console.warn(
          `vanilla loc cache: native build differs from TypeScript at byte ${difference.offset}` +
            ` (TypeScript ${difference.expectedLength} bytes, native ${difference.actualLength} bytes)`,
        );
      }
    } else if ("error" in outcome) {
      console.warn("vanilla loc cache: native build failed in compare mode", outcome.error);
    }
  }
  return bytes;
};
