export type ModFilterSummary = {
  /** The mods the filter left on screen, each once. */
  shownMods: Mod[];
  total: number;
  enabledHidden: number;
};

const getUniqueMods = (lists: Mod[][]) => [...new Map(lists.flat().map((mod) => [mod.name, mod])).values()];

/** Counts mods across the lists on screen, so one shown in two lists or under two categories counts once. */
export const getModFilterSummary = (
  unfilteredLists: Mod[][],
  shownLists: Mod[][],
  isEnabled: (mod: Mod) => boolean,
): ModFilterSummary => {
  const allMods = getUniqueMods(unfilteredLists);
  const shownMods = getUniqueMods(shownLists);
  const shownNames = new Set(shownMods.map((mod) => mod.name));

  return {
    shownMods,
    total: allMods.length,
    enabledHidden: allMods.filter((mod) => !shownNames.has(mod.name) && isEnabled(mod)).length,
  };
};

/**
 * What the bulk toggle does to the mods a filter left on screen: switch them off if any of them is on,
 * otherwise switch them all on. Locked mods neither decide the direction nor get switched off.
 */
export const getShownModsToggle = (shownMods: Mod[], isLocked: (mod: Mod) => boolean) => {
  const modsToDisable = shownMods.filter((mod) => !isLocked(mod));
  if (modsToDisable.some((mod) => mod.isEnabled)) return modsToDisable.map((mod) => ({ mod, isEnabled: false }));
  return shownMods.filter((mod) => !mod.isEnabled).map((mod) => ({ mod, isEnabled: true }));
};
