// Main process only (see `renderer-no-main-backend` in .dependency-cruiser.renderer.cjs). Pure helpers for the
// `getCompatData` handler: building the `compat_check` arguments and turning `compat_progress` events into the
// renderer's `setPackCollisionsCheckProgress` payloads. Kept free of Electron so they can be unit tested.
import type { PackCollisions } from "../packFileTypes";
import type { CompatCheckArgs, CompatProgress } from "./bindings";

export const COMPAT_PROGRESS_EVENT = "compat_progress";
/** Progress is sent at most this often, except stage boundaries and the final update. */
export const COMPAT_PROGRESS_THROTTLE_MS = 50;

export interface CompatCheckInputs {
  /** The mods to check, in the order the renderer sent them. */
  mods: ReadonlyArray<{ path: string }>;
  vanillaPackPaths: readonly string[];
  game: string;
  schemaPath: string;
  /** The app's vanilla DB cache of the game, when it exists. */
  vanillaDbCachePath?: string;
  isCompatCheckingVanillaPacks: boolean;
  allVanillaPackNames: Iterable<string>;
  analysisCachePath: string;
  appVersion: string;
}

export const buildCompatCheckArgs = (inputs: CompatCheckInputs): CompatCheckArgs => ({
  modPackPaths: inputs.mods.map((mod) => mod.path),
  vanillaPackPaths: [...inputs.vanillaPackPaths],
  game: inputs.game,
  schemaPath: inputs.schemaPath,
  ...(inputs.vanillaDbCachePath ? { vanillaDbCachePath: inputs.vanillaDbCachePath } : {}),
  options: {
    isCompatCheckingVanillaPacks: inputs.isCompatCheckingVanillaPacks,
    allVanillaPackNames: [...inputs.allVanillaPackNames],
  },
  analysisCachePath: inputs.analysisCachePath,
  appVersion: inputs.appVersion,
});

/** The analysis cache of one game, next to the app's other caches. */
export const compatAnalysisCacheFileName = (game: string) => `compat-analysis-cache-${game}.bin`;

/**
 * A backend event listener for one `compat_check` request. Events of other requests and other event names are
 * ignored; the rest become `PackCollisionsCheckProgressData` with the app's throttle (50 ms, but a change of stage
 * and the final update always go through).
 */
export const createCompatProgressListener = (
  requestId: string,
  send: (progress: PackCollisionsCheckProgressData) => void,
  now: () => number = Date.now,
) => {
  let lastSentAt = 0;
  let lastType: PackCollisionCheckType | undefined;
  return (eventName: string, payloadJson: string) => {
    if (eventName !== COMPAT_PROGRESS_EVENT) return;
    let event: CompatProgress;
    try {
      event = JSON.parse(payloadJson) as CompatProgress;
    } catch {
      return;
    }
    if (event.requestId !== requestId) return;
    const at = now();
    const isStageBoundary = event.type !== lastType;
    const isFinalUpdate = event.currentIndex >= event.maxIndex;
    if (!isStageBoundary && !isFinalUpdate && at - lastSentAt < COMPAT_PROGRESS_THROTTLE_MS) return;
    lastSentAt = at;
    lastType = event.type;
    send({
      currentIndex: event.currentIndex,
      maxIndex: event.maxIndex,
      firstPackName: event.firstPackName,
      secondPackName: event.secondPackName,
      type: event.type,
    });
  };
};

/** What the renderer shows when no result exists (also how a failed check ends its "checking" state). */
export const emptyPackCollisions = (): PackCollisions => ({
  packFileCollisions: [],
  packTableCollisions: [],
  missingTableReferences: {},
  uniqueIdsCollisions: {},
  scriptListenerCollisions: {},
  packFileAnalysisErrors: {},
  missingFileRefs: {},
});
