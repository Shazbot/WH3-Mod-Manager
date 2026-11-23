import { requireNativeBinding, type NativeBinding } from "../native/loader";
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
  /** True when the build was cancelled or the pack identity changed. Polled while Rust runs. */
  isCancelled: () => boolean;
  pollMs?: number;
}

/**
 * Builds the loc cache bytes in Rust; throws the `requireNativeBinding` error when the addon is
 * unavailable (or `WHMM_NATIVE=off`) and rethrows native failures. Undefined means cancelled.
 */
export const buildVanillaLocCacheExact = async (
  packSet: ExactVanillaLocPackSet,
  runtime: ExactLocBuildRuntime,
): Promise<Uint8Array | undefined> => {
  const binding = requireNativeBinding("The vanilla localisation cache build");
  const token = new binding.CancelToken();
  const timer = setInterval(() => {
    if (runtime.isCancelled()) token.cancel();
  }, runtime.pollMs ?? NATIVE_CANCEL_POLL_MS);
  try {
    const bytes = await buildVanillaLocCacheBytesNative(binding, packSet, token);
    return runtime.isCancelled() ? undefined : bytes;
  } catch (error) {
    if (runtime.isCancelled()) return undefined;
    throw error;
  } finally {
    clearInterval(timer);
  }
};
