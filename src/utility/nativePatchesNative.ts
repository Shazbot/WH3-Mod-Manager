// Where native patch work runs: the Rust commands of `whmm-backend/src/native_patches.rs` when the addon is loaded. A
// native failure throws and never falls back (the TypeScript planner is frozen; the app switches in S8-3). Tests replace
// `commands`. Large bytes never cross this boundary: the diagnostic commands return sizes and SHA-256s.
import { randomUUID } from "node:crypto";
import { createMainCommands, subscribeBackendEvents } from "../backend/main";
import type {
  NativePatchesAttempt,
  NativePatchesLaunchArgs,
  NativePatchesPrepareArgs,
  NativePatchesSkipped,
} from "../backend/bindings";
import type { Commands } from "../backend/client";
import { getNativeBinding } from "../native/loader";

export type NativePatchesCommands = Pick<
  Commands,
  | "nativePatchesDecodeEntry"
  | "nativePatchesInspectPlan"
  | "nativePatchesProtocolRun"
  | "nativePatchesPrepare"
  | "nativePatchesLaunch"
  | "nativePatchesDiscard"
  | "nativePatchesListFlowTemplates"
>;

export const nativePatchesNative: {
  commands: () => NativePatchesCommands | undefined;
  subscribeEvents: typeof subscribeBackendEvents;
} = {
  subscribeEvents: subscribeBackendEvents,
  commands: () => (getNativeBinding() ? createMainCommands() : undefined),
};

/** The commands, or the clear error that the Rust native patch code needs the addon. */
export const requireNativePatchesCommands = (): NativePatchesCommands => {
  const commands = nativePatchesNative.commands();
  if (!commands) throw new Error("The Rust native patch code needs the WHMM native addon");
  return commands;
};

type PatchLaunchEvents = {
  onSkipped?: (notice: NativePatchesSkipped) => void;
  onAttempt?: (attempt: NativePatchesAttempt) => void;
};

async function withPatchLaunchEvents<T>(events: PatchLaunchEvents, run: (requestId: string) => Promise<T>) {
  const requestId = randomUUID();
  const unsubscribe = nativePatchesNative.subscribeEvents((name, payload) => {
    if (name !== "native_patches_skipped" && name !== "native_patches_attempt") return;
    const event = JSON.parse(payload);
    if (event.requestId !== requestId) return;
    if (name === "native_patches_skipped") events.onSkipped?.(event);
    else events.onAttempt?.(event);
  });
  try {
    return await run(requestId);
  } finally {
    unsubscribe();
  }
}

export function prepareNativePatches(request: NativePatchesPrepareArgs, events: PatchLaunchEvents = {}) {
  const commands = requireNativePatchesCommands();
  return withPatchLaunchEvents(events, (requestId) => commands.nativePatchesPrepare(request, requestId));
}

export function launchNativePatches(request: NativePatchesLaunchArgs, events: PatchLaunchEvents = {}) {
  const commands = requireNativePatchesCommands();
  return withPatchLaunchEvents(events, (requestId) => commands.nativePatchesLaunch(request, requestId));
}

export function discardNativePatchHandle(handle: string) {
  return requireNativePatchesCommands().nativePatchesDiscard({ handle });
}

export function listNativePatchFlowTemplatesNatively(packPath: string, game: string) {
  return nativePatchesNative.commands()?.nativePatchesListFlowTemplates({ packPath, game });
}
