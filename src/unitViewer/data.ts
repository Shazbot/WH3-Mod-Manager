import type { UnitViewerCharacterExperienceData } from "./types";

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
