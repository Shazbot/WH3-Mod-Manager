/**
 * What is left of the board derivation after it moved to the backend (S3d-2): `boardModeOf` for the renderer, and the
 * chain set / culture variant / slot count helpers the campaign map still uses until S3e. The board itself
 * (`resolveRegionBuildings` and friends) is `native/crates/whmm-features/src/buildings/derive.rs`.
 */
import type {
  BuildingVariantRow,
  BuildingsBoardMode,
  BuildingsRegionQuery,
  BuiltBuildingsData,
  RegionSlot,
} from "./types";
import { HIDDEN_BUILDING_CHAIN_PREFIX } from "./data";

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

interface SlotTemplateChains {
  candidateChains: Set<string>;
  sourcesByChain: Map<string, string[]>;
  /** Which slot types offered each chain, which is what marks its level 0 as a ruin. */
  slotTypesByChain: Map<string, Set<string>>;
  foreignSlotChains: Set<string>;
  /** Chains a slot template names by key, rather than reaching them through a chain set or superchain. */
  directChains: Set<string>;
}

/**
 * Every chain a set of slot templates permits, before availability is considered.
 *
 * Shared by the region board and by the foreign slot type summary, so both read the same
 * `slot_template_permitted_building_chains` rules - chain, chain set, super chain and the superchain
 * junction table - rather than one of them growing its own approximation.
 */
const collectChainsForSlotTemplates = (
  data: BuiltBuildingsData,
  slotTemplates: RegionSlot[],
  /**
   * Lifts the legacy `wh_main_horde_*` ban, which exists only because those chains leak into broad
   * vanilla chain sets a *region* reaches. The horde chain sets name them deliberately, so on a
   * horde board they are the content.
   */
  allowHordeChains = false,
): SlotTemplateChains => {
  const candidateChains = new Set<string>();
  const sourcesByChain = new Map<string, string[]>();
  const slotTypesByChain = new Map<string, Set<string>>();
  const foreignSlotChains = new Set<string>();
  const directChains = new Set<string>();
  const addChain = (chain: string, source: string, slotType: string, isForeignSlot: boolean) => {
    // Legacy pre-rework horde chains remain in broad vanilla chain sets but are not region buildings.
    if (!allowHordeChains && chain.startsWith(HIDDEN_BUILDING_CHAIN_PREFIX)) return;
    if (!data.chains[chain]) return;
    candidateChains.add(chain);
    const sources = sourcesByChain.get(chain) ?? [];
    if (!sources.includes(source)) sources.push(source);
    sourcesByChain.set(chain, sources);
    const slotTypes = slotTypesByChain.get(chain) ?? new Set<string>();
    slotTypes.add(slotType);
    slotTypesByChain.set(chain, slotTypes);
    if (isForeignSlot) foreignSlotChains.add(chain);
  };
  const removeChain = (chain: string) => {
    candidateChains.delete(chain);
    sourcesByChain.delete(chain);
    slotTypesByChain.delete(chain);
    foreignSlotChains.delete(chain);
    directChains.delete(chain);
  };

  const removals: Array<{ chains: string[] }> = [];
  for (const slot of slotTemplates) {
    const template = slot.slotTemplate;
    for (const row of data.permittedByTemplate[template] ?? []) {
      const chains = row.chain
        ? [row.chain]
        : row.superChain
          ? (data.superChains[row.superChain] ?? [])
          : row.chainSet
            ? [...expandChainSet(data, row.chainSet)]
            : [];
      if (row.remove) {
        removals.push({ chains });
        continue;
      }
      const via = row.chainSet
        ? `slot_template:${template} via chain_set:${row.chainSet}`
        : row.superChain
          ? `slot_template:${template} via super_chain:${row.superChain}`
          : `slot_template:${template}`;
      for (const chain of chains) {
        addChain(chain, via, slot.slotType, !!slot.isForeignSlot);
        if (row.chain && candidateChains.has(chain)) directChains.add(chain);
      }
    }
    for (const superChain of data.superChainsByTemplate[template] ?? []) {
      for (const chain of data.superChains[superChain] ?? []) {
        addChain(
          chain,
          `slot_template:${template} via superchain junction:${superChain}`,
          slot.slotType,
          !!slot.isForeignSlot,
        );
      }
    }
  }
  // Adds first, then removes, so a remove row is not undone by a later add. See the plan's note:
  // the game may instead evaluate strictly in table order.
  for (const removal of removals) for (const chain of removal.chains) removeChain(chain);

  return { candidateChains, sourcesByChain, slotTypesByChain, foreignSlotChains, directChains };
};

/**
 * Returns the total active settlement slots for the imported primary building. The table is keyed
 * by the primary chain and its numeric level, so a secondary building must never influence this
 * value even if it happens to be the one currently selected in the editor.
 */
export const resolveMaxBuildingSlotCount = (data: BuiltBuildingsData, primaryBuilding?: string): number | undefined => {
  if (!primaryBuilding) return undefined;
  const level = data.levelsByKey[primaryBuilding];
  if (!level) return undefined;
  return data.campaignBuildingChainSlotUnlocksByChain?.[level.chain]?.find((row) => row.level === level.level)
    ?.activeSlotCount;
};

/**
 * A chain bound to more settlement types than this is not a site's own settlement chain but a
 * special building kept through conversion: `wh2_dlc11_special_settlement_galleons_graveyard_other`
 * names ten types and `wh2_main_wef_oak_of_ages_occupied` fourteen. A conversion's own settlement
 * chains name one type, or two for `wh3_dlc23_chd_settlement_outpost` (outpost and devastated).
 */
const MAX_SITE_CHAIN_SETTLEMENT_TYPES = 2;

/**
 * The settlement types a region's site can take: those bound to a settlement chain its primary slot
 * can hold. This is how the game marks dark fortress sites - 66 combi regions, Zanbaijin and
 * Altdorf among them, permit `wh3_dlc20_settlement_woc_dark_fortress` - while conversion types such
 * as the daemon or Norsca ones bind a chain every generic primary set holds, so they fit everywhere.
 */
export const resolveRegionSettlementSiteTypes = (data: BuiltBuildingsData, campaign: string, region: string) => {
  const primarySlots = (data.regionSlotTemplates[`${campaign}|${region}`] ?? []).filter(
    (slot) => slot.slotType === "primary",
  );
  const { candidateChains } = collectChainsForSlotTemplates(data, primarySlots);
  const types = new Set<string>();
  for (const chain of candidateChains) {
    const bound = (data.settlementTypeBindings[chain] ?? []).filter((binding) => !binding.exclude);
    if (bound.length > MAX_SITE_CHAIN_SETTLEMENT_TYPES) continue;
    for (const binding of bound) types.add(binding.settlementType);
  }
  return [...types].sort((first, second) => first.localeCompare(second));
};
