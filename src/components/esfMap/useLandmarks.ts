import { useEffect, useState } from "react";
import type { BuildingsCatalog, BuildingsLandmarksQuery, BuildingsLandmarksResponse } from "../../buildingsData/types";

export type LandmarkFilters = Omit<BuildingsLandmarksQuery, "campaign">;

/**
 * The data of the map's Landmarks view. Nothing is asked for until the view is first open; the catalog (the filter
 * options) is fetched again when the enabled mods change, the regions also when the campaign or a filter does. An answer
 * to an earlier request is ignored.
 * @param isOpen Whether the view is on screen.
 * @param modsSignature Changes when the enabled mods do.
 * @param enabledModsRef The enabled mods at the time of a request.
 * @param campaign The loaded map's campaign.
 * @returns The filters and their setter, the catalog, the answer for the current request and whether it is loading.
 */
export const useLandmarks = (
  isOpen: boolean,
  modsSignature: string,
  enabledModsRef: React.RefObject<Mod[]>,
  campaign: string | undefined,
) => {
  const [filters, setFilters] = useState<LandmarkFilters>({ includeSettlementsAndPorts: true });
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
  return {
    filters,
    setFilters,
    catalog: catalog?.catalog,
    catalogError: catalog?.signature === modsSignature ? catalog.error : undefined,
    response,
    isLoading: isOpen && !!requestKey && !response,
    /** Changes with everything that changes what the view shows. */
    requestKey,
  };
};
