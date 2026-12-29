import { useEffect, useMemo, useState } from "react";
import type { BuildingsCatalog, BuildingsLandmarksQuery, BuildingsLandmarksResponse } from "../../buildingsData/types";

export type LandmarkFilters = Omit<BuildingsLandmarksQuery, "campaign">;

/** A building chain counts once, whatever its levels. */
const countLandmarks = (regions: NonNullable<BuildingsLandmarksResponse["regions"]>) =>
  regions.reduce((count, entry) => count + new Set(entry.tiles.map((tile) => tile.chainKey)).size, 0);

/**
 * The data of the map's Landmarks view. Nothing is asked for until the view is first open; the catalog (the filter
 * options) is fetched again when the enabled mods change, the regions also when the campaign or a filter does. An answer
 * to an earlier request is ignored. "Only specific" narrows the answer here, so turning it on asks for nothing.
 * @param isOpen Whether the view is on screen.
 * @param modsSignature Changes when the enabled mods do.
 * @param enabledModsRef The enabled mods at the time of a request.
 * @param campaign The loaded map's campaign.
 * @returns The filters and "only specific" with their setters, the catalog, the answer for the current request, the
 * regions to show and whether it is loading.
 */
export const useLandmarks = (
  isOpen: boolean,
  modsSignature: string,
  enabledModsRef: React.RefObject<Mod[]>,
  campaign: string | undefined,
) => {
  const [filters, setFilters] = useState<LandmarkFilters>({ includeSettlementsAndPorts: true });
  const [onlySpecific, setOnlySpecific] = useState(false);
  const [catalog, setCatalog] = useState<{ signature: string; catalog?: BuildingsCatalog; error?: string }>();
  const [answer, setAnswer] = useState<{ key: string; response: BuildingsLandmarksResponse }>();
  const query = campaign ? { ...filters, campaign } : undefined;
  const requestKey = query ? JSON.stringify([modsSignature, query]) : undefined;
  const hasCatalog = catalog?.signature === modsSignature && !!catalog.catalog;
  const hasAnswer = !!requestKey && answer?.key === requestKey && answer.response.success;

  useEffect(() => {
    if (!isOpen || hasCatalog || !window.api) return;
    let isCurrent = true;
    const failed = (error: unknown) => {
      if (isCurrent) setCatalog({ signature: modsSignature, error: String(error) });
    };
    window.api.getBuildingsCatalog(enabledModsRef.current).then((response) => {
      if (!isCurrent) return;
      setCatalog({ signature: modsSignature, catalog: response.catalog, error: response.error });
    }, failed);
    return () => {
      isCurrent = false;
    };
  }, [enabledModsRef, hasCatalog, isOpen, modsSignature]);

  useEffect(() => {
    if (!isOpen || !requestKey || hasAnswer || !window.api) return;
    let isCurrent = true;
    const [, request] = JSON.parse(requestKey) as [string, BuildingsLandmarksQuery];
    window.api.getBuildingsLandmarks(enabledModsRef.current, request).then(
      (response) => {
        if (isCurrent) setAnswer({ key: requestKey, response });
      },
      (error: unknown) => {
        if (isCurrent) setAnswer({ key: requestKey, response: { success: false, error: String(error) } });
      },
    );
    return () => {
      isCurrent = false;
    };
  }, [enabledModsRef, hasAnswer, isOpen, requestKey]);

  const response = answer && answer.key === requestKey ? answer.response : undefined;
  // Without a faction or subculture there is nothing to be specific to.
  const canBeSpecific = !!(filters.faction || filters.subculture);
  const isOnlySpecific = onlySpecific && canBeSpecific;
  const specificRegions = useMemo(() => {
    if (!canBeSpecific || !response?.success) return undefined;
    return (response.regions ?? []).flatMap((entry) => {
      const tiles = entry.tiles.filter((tile) => entry.levels[tile.levelKey]?.isSpecific);
      return tiles.length > 0 ? [{ ...entry, tiles }] : [];
    });
  }, [canBeSpecific, response]);
  const specificCount = useMemo(() => specificRegions && countLandmarks(specificRegions), [specificRegions]);
  /** Leaves "only specific" out, whose own label says how many it shows. */
  const totalCount = useMemo(
    () => (response?.success ? countLandmarks(response.regions ?? []) : undefined),
    [response],
  );

  return {
    filters,
    setFilters,
    onlySpecific,
    setOnlySpecific,
    specificCount,
    totalCount,
    regions: isOnlySpecific ? specificRegions : response?.regions,
    catalog: catalog?.catalog,
    catalogError: catalog?.signature === modsSignature ? catalog.error : undefined,
    response,
    isLoading: isOpen && !!requestKey && !response,
    /** Changes with everything that changes what the view shows. */
    viewKey: isOnlySpecific ? `specific:${requestKey}` : requestKey,
  };
};
