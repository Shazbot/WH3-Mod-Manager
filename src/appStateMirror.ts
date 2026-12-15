// Electron main only. The read-only mirror of the state Rust owns (`native/crates/whmm-backend/src/app`).
//
// Rust changes its `AppState` under one lock and emits a versioned delta (`app_state_delta`, main-only event) before it
// releases it, so event deltas arrive in version order. A command may also return `changes_since(version)`: every field
// changed after that version, stamped with the newest version. Applying a delta that is not newer than the mirror does
// nothing, which is safe because a newer delta carries every field an older one changed (the result of a command that
// overtook an event never loses that event's fields, and the late event is dropped as stale). This module is the ONLY
// writer of the mirrored `appData` fields (`MirroredAppData` in `appData.ts`, `Readonly` everywhere else);
// `test/appStateMirror.node.test.ts` greps the sources for any other write.
import appData, { type MirroredAppData } from "./appData";

export interface AppStateDelta {
  version: number;
  changes: Partial<MirroredAppData>;
}

export type MirrorChangeListener = (changes: Partial<MirroredAppData>, previous: Readonly<MirroredAppData>) => void;

/** Every field of `MirroredAppData` (`mirrored_field_names` in Rust is the same list: the addon test compares them). */
export const MIRRORED_KEYS = [
  "startArgs",
  "isAdmin",
  "canCreateSymbolicLinks",
  "isWH3Running",
  "currentGame",
  "gamesToGameFolderPaths",
  "gamesToSteamAppsFolderPaths",
  "gameToConfig",
  "currentLanguage",
  "isUsingEnglishLocalizations",
  "isFeaturesForModdersEnabled",
  "moddersPrefix",
  "isRigidModelV2CompressionEnabled",
  "compressModsOnUpload",
  "isShowingSkillNodeSetNames",
  "isShowingSkillsRankPanel",
  "isShowingSkillDbKeys",
  "hideRepeatedKeyPrefixes",
  "isGroupingSkillSetsByCulture",
  "isShowingHiddenSkills",
  "isShowingHiddenModifiersInsideSkills",
  "isCheckingSkillRequirements",
  "skillTreesDisplayMode",
  "technologyTreesDisplayMode",
  "isChangingGameProcessPriority",
  "isAppControlEnabled",
  "isCompatCheckingVanillaPacks",
  "recentPackPaths",
  "loadOrderRules",
  "disabledModLoadOrderRules",
  "loadOrderRuleDisabledPacks",
  "allMods",
  "enabledMods",
  "modLoadOrderRules",
  "subscribedModIds",
  "gameUpdates",
  "allVanillaPackNames",
  "scanRunId",
] as const satisfies readonly (keyof MirroredAppData)[];

let mirrorVersion = 0;
const listeners = new Set<MirrorChangeListener>();

const writable = () => appData as unknown as Record<string, unknown>;

const pick = (): MirroredAppData => {
  const values: Record<string, unknown> = {};
  for (const key of MIRRORED_KEYS) values[key] = (appData as unknown as Record<string, unknown>)[key];
  return values as unknown as MirroredAppData;
};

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
  const applied: Record<string, unknown> = {};
  for (const key of MIRRORED_KEYS) {
    if (!(key in delta.changes)) continue;
    // A Rust null is "no value": the optional fields of the type are undefined.
    let value = (delta.changes as Record<string, unknown>)[key] ?? undefined;
    // Rust sends the manifest's pack names as a list; main uses them as a set.
    if (key === "allVanillaPackNames") value = new Set(value as string[]);
    writable()[key] = value;
    applied[key] = value;
  }
  for (const key of Object.keys(delta.changes)) {
    if (!(MIRRORED_KEYS as readonly string[]).includes(key)) console.warn(`app state delta: unknown field ${key}`);
  }
  if (Object.keys(applied).length > 0) {
    for (const listener of [...listeners]) {
      try {
        listener(applied as Partial<MirroredAppData>, previous);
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
