import { getNativeBinding, getNativeMode, getNativePath, getNativeUnavailableReason, type NativeMode } from "./loader";

export * from "./loader";

export interface NativeStatus {
  available: boolean;
  mode: NativeMode;
  version?: string;
  path?: string;
  reason?: string;
  echoOk?: boolean;
}

export const getNativeStatus = (): NativeStatus => {
  const mode = getNativeMode();
  const binding = getNativeBinding();
  if (!binding) return { available: false, mode, reason: getNativeUnavailableReason() };
  const probe = Buffer.from([1, 2, 3, 0, 255]);
  const echoed = binding.echoBuffer(probe);
  return {
    available: true,
    mode,
    version: binding.nativeVersion(),
    path: getNativePath(),
    echoOk: echoed !== probe && probe.equals(echoed),
  };
};

export const formatNativeStatus = (status: NativeStatus): string =>
  status.available
    ? `native: ${status.version} mode=${status.mode} echo=${status.echoOk ? "ok" : "MISMATCH"}`
    : `native: unavailable (${status.reason}), using TypeScript fallback`;

export const nativeVersion = (): string | undefined => getNativeBinding()?.nativeVersion();
export const echoBuffer = (buf: Buffer): Buffer | undefined => getNativeBinding()?.echoBuffer(buf);
