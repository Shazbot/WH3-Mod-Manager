import type { UnitViewerCharacterExperienceData } from "./types";

/** The part of a loc trie a lookup needs. */
export interface UnitViewerLocTrie {
  get(key: string): string | undefined;
}

/**
 * Resolves loc keys across pack tries without flattening them into one map: the game ships ~240k
 * loc entries and a build reads a few thousand, so copying them all is pure waste.
 *
 * Takes tries in pack order and consults them in reverse, so a later pack still shadows an earlier
 * one exactly as it did when it overwrote the earlier entry.
 * Requested values, including misses, are cached for this lookup's build. The sources stay fixed
 * during derivation, and repeated keys would otherwise search and read the vanilla disk cache again.
 *
 * Note this returns "" for a key a pack maps to an empty string, where the flattened map dropped
 * those keys outright. Callers fall back with `||`, which treats the two the same; a caller using
 * `??` would not.
 */
export const createLocLookup = (triesInPackOrder: Array<UnitViewerLocTrie | undefined>) => {
  const tries = triesInPackOrder.filter((trie): trie is UnitViewerLocTrie => !!trie).toReversed();
  const values = new Map<string, string | undefined>();
  return (key: string) => {
    if (values.has(key)) return values.get(key);
    for (const trie of tries) {
      const value = trie.get(key);
      if (value != undefined) {
        values.set(key, value);
        return value;
      }
    }
    values.set(key, undefined);
    return undefined;
  };
};

export interface UnitViewerCharacterExperienceQuery {
  faction?: string;
  subtype?: string;
  agentKey?: string;
  campaign?: string;
  rank: number;
  forArmy: boolean;
  forNavy?: boolean;
}

/**
 * Resolves the absolute XP threshold for a campaign character rank.  Campaign- and agent-specific
 * rows win over neutral rows; army/navy-specific rows win over the neutral row when both exist.
 * Returning `undefined` is deliberate: an importer must not guess a threshold for a modded agent.
 */
export const resolveCharacterExperienceThreshold = (
  data: UnitViewerCharacterExperienceData,
  query: UnitViewerCharacterExperienceQuery,
): number | undefined => {
  if (!Number.isSafeInteger(query.rank)) return undefined;
  const campaign = query.campaign?.trim().toLowerCase() || "";
  const faction = query.faction?.trim().toLowerCase() || "";
  const subtype = query.subtype?.trim().toLowerCase() || "";
  const requestedAgent =
    query.agentKey?.trim().toLowerCase() ||
    data.permittedSubtypes
      .find((row) => row.faction.toLowerCase() === faction && row.subtype.toLowerCase() === subtype)
      ?.agentKey.toLowerCase() ||
    "";
  const forArmy = !!query.forArmy;
  const forNavy = !!query.forNavy;
  let best: { score: number; order: number; threshold: number } | undefined;
  data.tiers.forEach((tier, order) => {
    if (tier.rank !== query.rank) return;
    const tierCampaign = tier.campaignKey?.trim().toLowerCase() || "";
    const tierAgent = tier.agentKey.trim().toLowerCase();
    const contextExact = tier.forArmy === forArmy && tier.forNavy === forNavy;
    const contextNeutral = !tier.forArmy && !tier.forNavy;
    if (!contextExact && !contextNeutral) return;
    if (tierAgent && tierAgent !== requestedAgent) return;
    if (tierCampaign && tierCampaign !== campaign) return;
    const score = (tierCampaign ? 4 : 0) + (tierAgent ? 2 : 0) + (contextExact ? 1 : 0);
    if (!best || score > best.score || (score === best.score && order > best.order))
      best = { score, order, threshold: tier.experienceThreshold };
  });
  return best?.threshold;
};
