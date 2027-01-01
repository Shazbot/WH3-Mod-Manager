import type { UnitViewerCatalogUnit } from "./types";

export const ALL_UNIT_MODS = "all";
export const VANILLA_UNIT_MODS = "vanilla";

/** Which units By mod mode lists, by what the mods did to them. */
export const UNIT_CHANGE_FILTERS = ["modifiedAndNew", "modified", "new", "all"] as const;
export type UnitChangeFilter = (typeof UNIT_CHANGE_FILTERS)[number];

/** Whether the mod changes the unit or adds it, even only through rows such as its weapons. */
export const modTouchesUnit = (unit: UnitViewerCatalogUnit, mod: string) =>
  unit.addedBy === mod || !!unit.modifiedBy?.includes(mod);

/** `modFilter` is a mod path or one of the two values above; `change` is absent outside By mod mode. */
export const matchesUnitFilters = (unit: UnitViewerCatalogUnit, modFilter: string, change?: UnitChangeFilter) => {
  if (modFilter === VANILLA_UNIT_MODS) return !unit.originPackPath;
  const anyMod = modFilter === ALL_UNIT_MODS;
  if (!change || change === "all") {
    return anyMod || unit.originPackPath === modFilter || (!!change && modTouchesUnit(unit, modFilter));
  }
  const isNew = anyMod ? !!unit.addedBy : unit.addedBy === modFilter;
  const isModified = anyMod ? !unit.addedBy && !!unit.modifiedBy?.length : !!unit.modifiedBy?.includes(modFilter);
  return change === "new" ? isNew : change === "modified" ? isModified : isNew || isModified;
};
