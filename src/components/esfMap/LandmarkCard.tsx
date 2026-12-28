import React, { useEffect, useRef } from "react";
import { autoUpdate, flip, FloatingPortal, hide, offset, shift, useFloating } from "@floating-ui/react";
import { FaTimes } from "react-icons/fa";
import type { BuildingsTile, LandmarkAudience, LandmarkLevel, LandmarkVersion } from "../../buildingsData/types";
import { useLocalizations } from "../../localizationContext";
import BuildingTooltip from "../buildings/BuildingTooltip";
import TooltipLockBar, { tooltipAppearDelayMs, tooltipLockBarInset } from "../TooltipLockBar";

/** `BuildingTooltip`'s width. */
const CARD_WIDTH = 330;
/** How many of an audience's names are written out; the rest are in the title. */
const MAX_AUDIENCE_NAMES = 4;

/** The highest level of the first chain: tiles come chain by chain, each chain's levels ascending. */
export const initialLandmarkTile = (tiles: BuildingsTile[]) =>
  tiles.findLast((tile) => tile.chainKey === tiles[0]?.chainKey);

const groupByChain = (tiles: BuildingsTile[]) => {
  const chains = new Map<string, BuildingsTile[]>();
  for (const tile of tiles) chains.set(tile.chainKey, [...(chains.get(tile.chainKey) ?? []), tile]);
  return [...chains.values()];
};

/** What is chosen in a card. The version is kept from level to level where they have it. */
export type LandmarkSelection = { levelKey?: string; versionKey?: string };

const versionKeyOf = ({ variant }: LandmarkVersion) =>
  variant ? `${variant.culture}|${variant.subculture}|${variant.faction}` : "";

const chosenVersion = (level: LandmarkLevel | undefined, versionKey: string | undefined) =>
  level?.versions.find((version) => versionKeyOf(version) === versionKey) ?? level?.versions[0];

/** The tile as a version makes it. */
const tileOfVersion = (tile: BuildingsTile, version: LandmarkVersion | undefined): BuildingsTile =>
  version
    ? {
        ...tile,
        title: version.title,
        shortDescription: version.shortDescription,
        longDescription: version.longDescription,
        iconPath: version.iconPath,
        iconUrl: version.iconUrl,
        variant: version.variant,
      }
    : tile;

const useAudienceNames = () => {
  const localized: Record<string, string> = useLocalizations();
  return (audience: LandmarkAudience): string[] => {
    if (audience.isEveryone) return [localized.mapLandmarksEveryone || "All factions"];
    if (audience.entries.length === 0) return [localized.mapLandmarksNobody || "No faction"];
    return audience.entries.map((entry) =>
      entry.kind === "faction"
        ? entry.localizedName
        : (localized.mapLandmarksWholeCulture || "{{name}} (all factions)").replace("{{name}}", entry.localizedName),
    );
  };
};

type VersionHeaderProps = {
  level: LandmarkLevel;
  version: LandmarkVersion;
  onSelectVersion: (versionKey: string) => void;
};

/**
 * Who gets the building as the card shows it, which an open filter does not say, and buttons for the versions other
 * factions get. The buttons come first, so a longer list of names does not move them.
 */
const VersionHeader = ({ level, version, onSelectVersion }: VersionHeaderProps) => {
  const localized: Record<string, string> = useLocalizations();
  const audienceNames = useAudienceNames();
  const names = audienceNames(version.audience);
  const hiddenCount = names.length - MAX_AUDIENCE_NAMES;
  return (
    <div className="mb-1 rounded border border-gray-700 bg-gray-900 px-2 py-1.5 text-xs text-gray-200">
      {level.versions.length > 1 && (
        <div
          className="mb-1.5 flex flex-wrap gap-1"
          role="group"
          aria-label={localized.mapLandmarksVersions || "Versions"}
        >
          {level.versions.map((entry) => {
            const isChosen = entry === version;
            const { audience } = entry;
            const label = audience.entries[0]?.localizedName ?? audienceNames(audience)[0];
            return (
              <button
                key={versionKeyOf(entry)}
                type="button"
                aria-pressed={isChosen}
                title={audienceNames(audience).join("\n")}
                onClick={() => onSelectVersion(versionKeyOf(entry))}
                className={`max-w-full truncate rounded px-2 py-1 ${
                  isChosen ? "bg-blue-700 text-white" : "bg-gray-800 text-gray-300 hover:bg-gray-700"
                }`}
              >
                {audience.entries.length > 1 ? `${label} +${audience.entries.length - 1}` : label}
              </button>
            );
          })}
        </div>
      )}
      <div title={names.join("\n")}>
        <span className="text-gray-400">{localized.mapLandmarksAvailableTo || "Available to:"}</span>{" "}
        <span className="font-medium text-amber-200">{names.slice(0, MAX_AUDIENCE_NAMES).join(", ")}</span>
        {hiddenCount > 0 && (
          <span className="text-gray-400">
            {" "}
            {(localized.mapLandmarksMoreFactions || "+{{count}} more").replace("{{count}}", `${hiddenCount}`)}
          </span>
        )}
      </div>
      {level.hasOtherVersions && (
        <div className="mt-0.5 text-gray-400">
          {localized.mapLandmarksOtherVersions || "Factions outside the filter get a different version."}
        </div>
      )}
    </div>
  );
};

type LandmarkListProps = {
  tiles: BuildingsTile[];
  levels: Record<string, LandmarkLevel>;
  versionKey: string | undefined;
  selected: BuildingsTile;
  onSelectLevel: (levelKey: string) => void;
};

/** The region's landmarks by name, each with its levels. A click switches at once, the mouse after resting on one. */
const LandmarkList = ({ tiles, levels: levelData, versionKey, selected, onSelectLevel }: LandmarkListProps) => {
  const audienceNames = useAudienceNames();
  const restTimer = useRef<ReturnType<typeof setTimeout>>(undefined);
  useEffect(() => () => clearTimeout(restTimer.current), []);
  const choose = (levelKey: string) => {
    clearTimeout(restTimer.current);
    onSelectLevel(levelKey);
  };
  const switchProps = (tile: BuildingsTile) => ({
    type: "button" as const,
    onClick: () => choose(tile.levelKey),
    onMouseEnter: () => {
      clearTimeout(restTimer.current);
      restTimer.current = setTimeout(() => onSelectLevel(tile.levelKey), tooltipAppearDelayMs);
    },
    onMouseLeave: () => clearTimeout(restTimer.current),
  });

  return (
    <div className="max-h-[80vh] w-56 shrink-0 space-y-1 overflow-y-auto rounded border border-gray-700 bg-gray-900 p-1">
      {groupByChain(tiles).map((levels) => {
        const isSelected = levels[0].chainKey === selected.chainKey;
        const level = isSelected ? selected : levels[levels.length - 1];
        const version = chosenVersion(levelData[level.levelKey], versionKey);
        const shown = tileOfVersion(level, version);
        const audience = version?.audience;
        return (
          <div
            key={shown.chainKey}
            className={`rounded border ${isSelected ? "border-blue-500 bg-blue-950/60" : "border-transparent hover:border-gray-500"}`}
          >
            <button
              {...switchProps(shown)}
              aria-label={shown.title}
              aria-pressed={isSelected}
              className="flex w-full items-center gap-2 p-1 text-left"
            >
              {shown.iconUrl ? (
                <img className="h-10 w-10 shrink-0 object-contain" src={shown.iconUrl} alt="" />
              ) : (
                <span className="h-10 w-10 shrink-0" />
              )}
              <span className="min-w-0">
                <span className="line-clamp-2 text-xs font-medium text-gray-100">{shown.title}</span>
                {audience && (
                  <span className="block truncate text-[0.7rem] text-gray-400">
                    {audienceNames(audience).join(", ")}
                  </span>
                )}
              </span>
            </button>
            {levels.length > 1 && (
              <div className="flex flex-wrap gap-1 px-1 pb-1">
                {levels.map((entry) => {
                  const tile = tileOfVersion(entry, chosenVersion(levelData[entry.levelKey], versionKey));
                  return (
                    <button
                      key={tile.levelKey}
                      {...switchProps(tile)}
                      aria-label={`${tile.title} ${tile.romanNumeral}`}
                      aria-pressed={tile.levelKey === selected.levelKey}
                      title={tile.title}
                      className={`h-6 min-w-7 rounded px-1.5 text-xs ${
                        tile.levelKey === selected.levelKey
                          ? "bg-blue-700 text-white"
                          : "bg-gray-800 text-gray-300 hover:bg-gray-700"
                      }`}
                    >
                      {tile.romanNumeral}
                    </button>
                  );
                })}
              </div>
            )}
          </div>
        );
      })}
    </div>
  );
};

export type LandmarkCardProps = {
  /** The icon the card opens beside. */
  anchor: HTMLElement;
  tiles: BuildingsTile[];
  levels: Record<string, LandmarkLevel>;
  selection: LandmarkSelection;
  onSelect: (patch: LandmarkSelection) => void;
  /** Whether the card stays open until closed. */
  isPinned: boolean;
  onClose: () => void;
  isLocked: boolean;
  /** Bumped each time the stick delay starts. */
  lockRun: number;
  onPointerEnter: () => void;
  onPointerLeave: () => void;
};

/**
 * The building card of a landmark, beside a list of the region's landmarks when it has more than one level. Until it has
 * stuck the mouse passes through it.
 */
const LandmarkCard = ({
  anchor,
  tiles,
  levels,
  selection,
  onSelect,
  isPinned,
  onClose,
  isLocked,
  lockRun,
  onPointerEnter,
  onPointerLeave,
}: LandmarkCardProps) => {
  const localized: Record<string, string> = useLocalizations();
  const { refs, floatingStyles, middlewareData } = useFloating({
    strategy: "fixed",
    placement: "right-start",
    elements: { reference: anchor },
    middleware: [offset(12), flip(), shift({ padding: 8, crossAxis: true }), hide()],
    // A pinned card follows its icon through the map's zoom, which moves it by a transform nothing else reports.
    whileElementsMounted: (reference, floating, update) =>
      autoUpdate(reference, floating, update, { animationFrame: isPinned }),
  });
  // Destructured once: React Compiler treats later reads of `refs` in render as ref reads.
  const { setFloating } = refs;
  const selected = tiles.find((tile) => tile.levelKey === selection.levelKey) ?? initialLandmarkTile(tiles);
  if (!selected) return null;
  const { versionKey } = selection;
  const isScrolledAway = isPinned && !!middlewareData.hide?.referenceHidden;

  return (
    <FloatingPortal>
      <div
        ref={setFloating}
        style={{ ...floatingStyles, zIndex: 60, visibility: isScrolledAway ? "hidden" : undefined }}
        className={`flex items-start gap-1 ${isLocked ? "" : "pointer-events-none"}`}
        role="tooltip"
        onMouseEnter={onPointerEnter}
        onMouseLeave={onPointerLeave}
        onFocus={onPointerEnter}
        onBlur={onPointerLeave}
      >
        {tiles.length > 1 && (
          <LandmarkList
            tiles={tiles}
            levels={levels}
            versionKey={versionKey}
            selected={selected}
            onSelectLevel={(levelKey) => onSelect({ levelKey })}
          />
        )}
        {/* All levels and versions share one cell, so the box is as tall as the tallest and nothing moves on a switch. */}
        <div className="relative grid items-start" style={{ width: CARD_WIDTH }}>
          {tiles.flatMap((tile) => {
            const level = levels[tile.levelKey];
            const chosen = chosenVersion(level, versionKey);
            return (level?.versions ?? [undefined]).map((version) => {
              const isShown = tile.levelKey === selected.levelKey && version === chosen;
              return (
                <div
                  key={`${tile.levelKey}:${version ? versionKeyOf(version) : ""}`}
                  aria-hidden={!isShown}
                  className="col-start-1 row-start-1"
                  // Inherits when shown, so it hides with a card whose icon is scrolled away.
                  style={{ visibility: isShown ? undefined : "hidden" }}
                >
                  {version && (
                    <VersionHeader
                      level={level}
                      version={version}
                      onSelectVersion={(key) => onSelect({ versionKey: key })}
                    />
                  )}
                  <div className="relative">
                    <BuildingTooltip tile={tileOfVersion(tile, version)} />
                    {isShown && (
                      <div className="pointer-events-none absolute" style={tooltipLockBarInset}>
                        <TooltipLockBar isLocked={isLocked} run={lockRun} tooltipWidth={CARD_WIDTH} />
                      </div>
                    )}
                  </div>
                </div>
              );
            });
          })}
        </div>
        {isPinned && (
          <button
            type="button"
            onClick={onClose}
            aria-label={localized.close || "Close"}
            className="flex h-7 w-7 shrink-0 items-center justify-center rounded border border-gray-700 bg-gray-900 text-gray-300 hover:bg-gray-700 hover:text-white"
          >
            <FaTimes size="0.8rem" />
          </button>
        )}
      </div>
    </FloatingPortal>
  );
};

export default LandmarkCard;
