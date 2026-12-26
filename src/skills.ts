// The skills data itself is built by the Rust backend. What stays here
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
