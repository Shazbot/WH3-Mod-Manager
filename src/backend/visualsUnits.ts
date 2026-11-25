// Main process only (see `renderer-no-main-backend` in .dependency-cruiser.renderer.cjs). Pure helpers for the
// `getVisualsUnitsData` handler: building the `visuals_units` arguments and the wire response. Kept free of Electron
// so they can be unit tested.
import * as nodePath from "path";
import type { VisualsUnitsArgs } from "./bindings";

/** The unit list's contribution cache of one game, in the app's visuals cache folder. */
export const visualsUnitsCacheFileName = (game: string) => `units-cache-${game}.bin`;

/** The label a mod's units show as their origin: the trimmed human name, else the file name without `.pack`. */
export const getVisualsModLabel = (mod: { path: string; humanName?: string | null }): string => {
  const trimmedHumanName = mod.humanName?.trim();
  if (trimmedHumanName) return trimmedHumanName;
  const baseName = nodePath.basename(mod.path);
  return baseName.toLowerCase().endsWith(".pack") ? baseName.slice(0, -5) : baseName;
};

export interface VisualsUnitsInputs {
  game: string;
  schemaPath: string;
  dbPackPath: string;
  /** Left out when the vanilla DB cache is unavailable; Rust then parses `db.pack`. */
  vanillaDbCachePath?: string;
  vanillaLocCachePath: string;
  /** In `sortByNameAndLoadOrder` order. */
  sortedMods: ReadonlyArray<{ path: string; humanName?: string | null }>;
  cachePath: string;
  appVersion: string;
}

export const buildVisualsUnitsArgs = (inputs: VisualsUnitsInputs): VisualsUnitsArgs => ({
  game: inputs.game,
  schemaPath: inputs.schemaPath,
  dbPackPath: inputs.dbPackPath,
  ...(inputs.vanillaDbCachePath ? { vanillaDbCachePath: inputs.vanillaDbCachePath } : {}),
  vanillaLocCachePath: inputs.vanillaLocCachePath,
  mods: inputs.sortedMods.map((mod) => ({ path: mod.path, label: getVisualsModLabel(mod) })),
  cachePath: inputs.cachePath,
  appVersion: inputs.appVersion,
});

/**
 * The `{ success, sessionId, units }` response as a JSON string. `unitsResultJson` is the command's raw result
 * (`{"units":[...]}`); it is spliced in unchanged, so the unit list is never parsed in the main process. The preload
 * wrapper of `getVisualsUnitsData` parses it.
 */
export const buildVisualsUnitsResponse = (sessionId: string, unitsResultJson: string): string => {
  const trimmed = unitsResultJson.trim();
  if (!trimmed.startsWith("{") || !trimmed.endsWith("}") || trimmed.length < 3) {
    throw new Error("visuals_units returned an unexpected result");
  }
  return `{"success":true,"sessionId":${JSON.stringify(sessionId)},${trimmed.slice(1)}`;
};
