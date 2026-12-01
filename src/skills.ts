import { resolveTextReplacements } from "./utility/localizationText";

export { resolveTextReplacements } from "./utility/localizationText";

// The skills data itself is built by the Rust backend (`src/backend/skills.ts`, `docs/NATIVE.md` S3b-1). What stays here
// is what the renderer and the other features (buildings, ancillaries, unit viewer) still import.

/**
 * The DB stores skill icons relative to `ui/campaign ui/skills`, while editor pickers expose the
 * full asset path. Keep the in-memory/editor representation relative so a save can be loaded again
 * without accumulating the folder prefix.
 */
export const normalizeSkillIconPath = (iconPath?: string) => {
  if (!iconPath) return "";
  return iconPath
    .replaceAll("/", "\\")
    .replace(/^ui\\campaign ui\\skills\\/i, "")
    .replace(/^ui\\battle ui\\ability_icons\\/i, "");
};

export const skillIconAssetPath = (iconPath?: string) => {
  if (!iconPath) return "";
  const normalized = iconPath.replaceAll("/", "\\");
  if (/^ui\\(?:campaign ui\\skills|battle ui\\ability_icons)\\/i.test(normalized)) return normalized;
  return `ui\\campaign ui\\skills\\${normalizeSkillIconPath(normalized)}`;
};

export function stripLocImgTags(localizedText: string | undefined) {
  if (!localizedText) return localizedText;
  return localizedText.replaceAll(/\[\[img:.*?\]\]\[\[\/img\]\]/gi, "");
}

/**
 * Gets the level a skill is automatically granted at a rank.
 * @param autoUnlocks The skill's auto unlocks, whose ranks are the raw DB `character_level` values.
 * @param currentRank The rank as the viewer shows it, which is the DB value plus one.
 * @param maxLevel The skill's highest level.
 * @returns The highest level granted by that rank, or 0 when none is.
 */
export const getAutoUnlockedLevel = (autoUnlocks: SkillAutoUnlock[], currentRank: number, maxLevel: number) =>
  Math.min(
    maxLevel,
    autoUnlocks.reduce(
      (level, unlock) => (unlock.rank + 1 <= currentRank ? Math.max(level, unlock.skillLevel) : level),
      0,
    ),
  );

export function getRawEffectLocalization(
  effectKey: string,
  getLoc: (locId: string) => string | undefined,
  keepImgTags = false,
): string {
  const locId = `effects_description_${effectKey}`;
  let localized = getLoc(locId);
  if (!localized) return effectKey;
  localized = resolveTextReplacements(localized, getLoc) || localized;
  if (!keepImgTags) localized = stripLocImgTags(localized) || localized;
  return localized;
}

export function formatEffectLocalization(
  effectKey: string,
  effectValue: string | number | undefined,
  getLoc: (locId: string) => string | undefined,
  keepImgTags = false,
): string {
  let localized = getRawEffectLocalization(effectKey, getLoc, keepImgTags);
  if (effectValue == null || `${effectValue}`.trim() === "") return localized;

  const value = Number(effectValue);
  if (Number.isNaN(value)) return localized;

  localized = localized.replace("%n%", `${value.toString()}%`);
  localized = localized.replace("%n", `${value.toString()}`);
  localized = localized.replace("%+n", `${(value > 0 && "+") || ""}${value.toString()}`);
  return localized;
}
