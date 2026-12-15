// Main-process Steam discovery adapter. Shared/headless code keeps using steamPaths.ts directly.
import { createMainCommands } from "./backend/main";
import { getNativeBinding } from "./native/loader";
import { findSteamAppLocation, type SteamAppLocation } from "./steamPaths";

const toUtf16Units = (value: string): number[] => {
  const units: number[] = [];
  for (let index = 0; index < value.length; index += 1) units.push(value.charCodeAt(index));
  return units;
};

const fromUtf16Units = (units: number[]): string => {
  let value = "";
  for (let index = 0; index < units.length; index += 0x4000) {
    value += String.fromCharCode(...units.slice(index, index + 0x4000));
  }
  return value;
};

/** The Steam library of an app, found by the Rust discovery of the main backend. */
export const findSteamAppLocationForMain = (
  appId: string,
  steamInstallPath?: string,
  platform = process.platform,
  homeDirectory?: string,
): Promise<SteamAppLocation | undefined> =>
  findSteamAppLocation(appId, steamInstallPath, platform, homeDirectory, createMainCommands());

/** Returns null when native discovery ran but Steam was not in HKLM; undefined means addon unavailable. */
export const getSteamInstallPathFromMain = async (
  fallback?: () => Promise<string | undefined>,
): Promise<string | null | undefined> => {
  if (!getNativeBinding()) return fallback ? fallback() : undefined;
  const { pathUnits } = await createMainCommands().steamInstallPath({});
  return pathUnits ? fromUtf16Units(pathUnits) : null;
};

/** Returns undefined for a missing/malformed LastUpdated; preserves the parser's scalar value. */
export const getLastUpdatedFromMain = async (
  manifestPath: string,
  fallback?: () => Promise<unknown>,
): Promise<unknown> => {
  if (!getNativeBinding()) return fallback ? fallback() : undefined;
  const result = await createMainCommands().steamLastUpdated({ pathUnits: toUtf16Units(manifestPath) });
  const parsed = JSON.parse(result) as { found: boolean; value?: unknown; specialNumber?: string };
  if (parsed.specialNumber !== undefined) return Number(parsed.specialNumber);
  return parsed.found ? parsed.value : undefined;
};
