// Electron main only. The read-only mirror of the state Rust owns (`native/crates/whmm-backend/src/app`).
//
// Rust changes its `AppState` under one lock and emits a versioned delta (`app_state_delta`, main-only event) before it
// releases it, so deltas arrive in version order. A command that changes state may also return its delta; applying one
// that was already applied (or an older one) is a no-op. This module is the ONLY writer of the mirrored `appData`
// fields (`MirroredAppData` in `appData.ts`, `Readonly` everywhere else); `test/appStateMirror.node.test.ts` greps
// the sources for any other write.
import appData, { type MirroredAppData } from "./appData";

export interface AppStateDelta {
  version: number;
  changes: Partial<MirroredAppData>;
}

export type MirrorChangeListener = (changes: Partial<MirroredAppData>, previous: Readonly<MirroredAppData>) => void;

const MIRRORED_KEYS = ["startArgs", "isAdmin", "canCreateSymbolicLinks", "isWH3Running"] as const;

let mirrorVersion = 0;
const listeners = new Set<MirrorChangeListener>();

const writable = () => appData as unknown as MirroredAppData;

const pick = (): MirroredAppData => ({
  startArgs: appData.startArgs,
  isAdmin: appData.isAdmin,
  canCreateSymbolicLinks: appData.canCreateSymbolicLinks,
  isWH3Running: appData.isWH3Running,
});

/** The version of the newest delta applied (0 before the first snapshot). */
export const getAppStateMirrorVersion = () => mirrorVersion;

/** Called after a delta changed fields, with the changed fields and the values before. Returns the unsubscribe function. */
export const subscribeAppStateMirror = (listener: MirrorChangeListener): (() => void) => {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
};

/** Applies a delta (or the init snapshot). Returns false when it is not newer than the mirror. */
export const applyAppStateDelta = (delta: AppStateDelta): boolean => {
  if (!(delta.version > mirrorVersion)) return false;
  mirrorVersion = delta.version;
  const previous = pick();
  const applied: Partial<MirroredAppData> = {};
  for (const key of MIRRORED_KEYS) {
    if (!(key in delta.changes)) continue;
    // One typed assignment per key; the value comes from Rust with the type of `MirroredAppData`.
    (writable() as unknown as Record<string, unknown>)[key] = delta.changes[key];
    (applied as Record<string, unknown>)[key] = delta.changes[key];
  }
  for (const key of Object.keys(delta.changes)) {
    if (!(MIRRORED_KEYS as readonly string[]).includes(key)) console.warn(`app state delta: unknown field ${key}`);
  }
  if (Object.keys(applied).length > 0) {
    for (const listener of [...listeners]) {
      try {
        listener(applied, previous);
      } catch (error) {
        console.error("app state mirror listener failed:", error);
      }
    }
  }
  return true;
};

/** Parses the JSON of a delta event/snapshot and applies it. */
export const applyAppStateDeltaJson = (json: string): boolean => applyAppStateDelta(JSON.parse(json) as AppStateDelta);

/** Tests only: sets mirrored fields directly, without a version, and tells nobody. */
export const setAppStateMirrorForTest = (changes: Partial<MirroredAppData>) => {
  Object.assign(writable(), changes);
};

/** Tests only: forgets the version so the next delta applies. */
export const resetAppStateMirrorVersionForTest = () => {
  mirrorVersion = 0;
};
