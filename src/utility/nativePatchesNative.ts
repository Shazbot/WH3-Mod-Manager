// Where native patch work runs: the Rust commands of `whmm-backend/src/native_patches.rs` when the addon is loaded. A
// native failure throws and never falls back (the TypeScript planner is frozen; the app switches in S8-3). Tests replace
// `commands`. Large bytes never cross this boundary: the diagnostic commands return sizes and SHA-256s.
import { createMainCommands } from "../backend/main";
import type { Commands } from "../backend/client";
import { getNativeBinding } from "../native/loader";

export type NativePatchesCommands = Pick<
  Commands,
  "nativePatchesDecodeEntry" | "nativePatchesInspectPlan" | "nativePatchesProtocolRun"
>;

export const nativePatchesNative: { commands: () => NativePatchesCommands | undefined } = {
  commands: () => (getNativeBinding() ? createMainCommands() : undefined),
};

/** The commands, or the clear error that the Rust native patch code needs the addon. */
export const requireNativePatchesCommands = (): NativePatchesCommands => {
  const commands = nativePatchesNative.commands();
  if (!commands) throw new Error("The Rust native patch code needs the WHMM native addon");
  return commands;
};
