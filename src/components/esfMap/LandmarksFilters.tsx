import React, { memo } from "react";
import { useLocalizations } from "../../localizationContext";
import type { BuildingsCatalog, LandmarkCounts } from "../../buildingsData/types";
import CultureFilters from "../buildings/CultureFilters";
import type { LandmarkFilters } from "./useLandmarks";

export type LandmarksFiltersProps = {
  catalog: BuildingsCatalog | undefined;
  filters: LandmarkFilters;
  isLoading: boolean;
  error: string | undefined;
  isEmpty: boolean;
  onChange: (filters: LandmarkFilters) => void;
  onlySpecific: boolean;
  /** How many landmarks "only specific" shows, unknown while loading or without a faction or subculture. */
  specificCount: number | undefined;
  onOnlySpecificChange: (onlySpecific: boolean) => void;
  /** How many landmarks the other filters leave, whatever "only specific" is; unknown while loading. */
  totalCount: number | undefined;
  /** The landmarks of each culture, subculture and faction; unknown while loading. */
  counts: LandmarkCounts | undefined;
};

/** The filter bar of the map's Landmarks view, with what it is doing or why nothing is marked. */
const LandmarksFilters = memo((props: LandmarksFiltersProps) => {
  const { catalog, filters, isLoading, error, isEmpty, onChange } = props;
  const { onlySpecific, specificCount, onOnlySpecificChange, totalCount, counts } = props;
  const localized: Record<string, string> = useLocalizations();
  const canBeSpecific = !!(filters.faction || filters.subculture);
  const specificLabel =
    !filters.faction && filters.subculture
      ? localized.mapLandmarksOnlySubculture || "Only specific to this subculture"
      : localized.mapLandmarksOnlyFaction || "Only specific to this faction";
  return (
    // Above the map, which draws its layers with a z-index of their own.
    <div className="relative z-30 flex flex-wrap items-end gap-3 border-b border-gray-700 px-4 py-2">
      {catalog && (
        <CultureFilters
          cultures={catalog.cultures}
          subcultures={catalog.subcultures}
          factions={catalog.factions}
          culture={filters.culture}
          subculture={filters.subculture}
          faction={filters.faction}
          landmarkCounts={counts}
          onChange={(patch) => onChange({ ...filters, ...patch })}
        />
      )}
      <span className="mb-2 text-sm tabular-nums text-gray-300">
        {(localized.mapLandmarksCount || "Landmarks: {{count}}").replace("{{count}}", `${totalCount ?? "–"}`)}
      </span>
      <label className="mb-2 flex items-center gap-2 text-sm text-gray-300">
        <input
          type="checkbox"
          checked={filters.includeSettlementsAndPorts}
          onChange={(event) => onChange({ ...filters, includeSettlementsAndPorts: event.target.checked })}
        />
        {localized.mapLandmarksSettlementsAndPorts || "Settlements and ports"}
      </label>
      <label
        className={`mb-2 flex items-center gap-2 text-sm text-gray-300${canBeSpecific ? "" : " cursor-not-allowed opacity-50"}`}
      >
        <input
          type="checkbox"
          className="disabled:cursor-not-allowed"
          checked={onlySpecific}
          disabled={!canBeSpecific}
          onChange={(event) => onOnlySpecificChange(event.target.checked)}
        />
        {specificCount === undefined ? specificLabel : `${specificLabel} (${specificCount})`}
      </label>
      {error ? (
        <span className="mb-2 text-sm text-red-400" role="alert">
          {error}
        </span>
      ) : isLoading ? (
        <span className="mb-2 text-xs text-blue-300" role="status">
          {localized.mapLandmarksLoading || "Loading landmarks…"}
        </span>
      ) : (
        isEmpty && (
          <span className="mb-2 text-sm text-gray-400" role="status">
            {localized.mapLandmarksEmpty || "No region of this campaign has landmarks for these filters."}
          </span>
        )
      )}
    </div>
  );
});

export default LandmarksFilters;
