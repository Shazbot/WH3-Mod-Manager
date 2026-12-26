/**
 * What is left of the board derivation after it moved to the backend (S3d-2): `boardModeOf` for the renderer, and the
 * chain set / culture variant helpers the campaign map still uses until S3e. The board itself
 * (`resolveRegionBuildings` and friends) is `native/crates/whmm-features/src/buildings/derive.rs`.
 */
import type { BuildingVariantRow, BuildingsBoardMode, BuildingsRegionQuery, BuiltBuildingsData } from "./types";

/**
 * Which slot family the query is browsing.
 *
 * `mode` is authoritative; a query written before it existed said "browse foreign slots" simply by
 * naming a type, so that still resolves to `undercity`.
 */
export const boardModeOf = (query: BuildingsRegionQuery): BuildingsBoardMode =>
  query.mode ?? (query.foreignSlotType ? "undercity" : "normal");

/**
 * Every chain a chain set resolves to, following `parent_set` upwards.
 *
 * A set inherits its parent's items and may override them: the child's `remove` rows win, so the
 * parent is expanded first and the child applied on top.
 */
export const expandChainSet = (data: BuiltBuildingsData, setKey: string, seen = new Set<string>()): Set<string> => {
  if (seen.has(setKey)) return new Set();
  seen.add(setKey);

  const parent = data.chainSetParents[setKey];
  const chains = parent ? expandChainSet(data, parent, seen) : new Set<string>();

  for (const item of data.chainSetItems[setKey] ?? []) {
    const itemChains = item.chain ? [item.chain] : item.superChain ? (data.superChains[item.superChain] ?? []) : [];
    for (const chain of itemChains) {
      if (item.remove) chains.delete(chain);
      else chains.add(chain);
    }
  }
  return chains;
};

/**
 * Picks the culture variant the game would draw, or reports the one that disables the building.
 *
 * Candidates are the rows whose non-empty columns are consistent with the query, and the displayed
 * one is the most specific of those that do not disable - a disabling row carries no icon or text to
 * show anyway.
 *
 * `disables` is deliberately stricter than candidacy: it only bites when every column the row pins
 * is one the query pinned to the same value. Vanilla relies on this. `wh_main_emp_worship_1` has a
 * plain Empire variant plus disabling rows for Middenland and Talabecland; treating any disabling
 * candidate as fatal would hide the building from every Empire faction, where the game hides it only
 * from those two. A row that could bite under a narrower filter is still reported, as
 * `conditionalDisabledBy`, so the UI can say so rather than silently ignoring it.
 */
export const pickCultureVariant = (
  data: BuiltBuildingsData,
  levelKey: string,
  query: BuildingsRegionQuery,
  cultureOfSubculture: (subculture: string) => string | undefined,
  cultureOfFaction: (faction: string) => string | undefined,
): {
  variant?: BuildingVariantRow;
  disabledBy?: BuildingVariantRow;
  conditionalDisabledBy?: BuildingVariantRow;
  candidateCount: number;
} => {
  const candidates: BuildingVariantRow[] = [];
  for (const variant of data.variantsByLevel[levelKey] ?? []) {
    if (variant.culture !== "" && query.culture && variant.culture !== query.culture) continue;
    if (variant.subculture !== "") {
      if (query.subculture) {
        if (variant.subculture !== query.subculture) continue;
      } else if (query.culture && cultureOfSubculture(variant.subculture) !== query.culture) {
        continue;
      }
    }
    if (variant.faction !== "") {
      if (query.faction) {
        if (variant.faction !== query.faction) continue;
      } else if (query.culture && cultureOfFaction(variant.faction) !== query.culture) {
        continue;
      }
    }
    candidates.push(variant);
  }

  /** Every column this row pins was pinned to the same value by the query. */
  const appliesExactly = (variant: BuildingVariantRow) =>
    (variant.culture === "" || variant.culture === query.culture) &&
    (variant.subculture === "" || variant.subculture === query.subculture) &&
    (variant.faction === "" || variant.faction === query.faction);

  const disablingCandidates = candidates.filter((variant) => variant.disables);
  const disabledBy = disablingCandidates.find(appliesExactly);
  if (disabledBy) return { disabledBy, candidateCount: candidates.length };

  let best: BuildingVariantRow | undefined;
  for (const candidate of candidates) {
    if (candidate.disables) continue;
    // Ties go to the later candidate: rows arrive vanilla-first, so that is the overriding pack.
    if (!best || candidate.specificity >= best.specificity) best = candidate;
  }
  return { variant: best, conditionalDisabledBy: disablingCandidates[0], candidateCount: candidates.length };
};
