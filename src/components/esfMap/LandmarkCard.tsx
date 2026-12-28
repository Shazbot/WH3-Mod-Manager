import React, { useEffect, useRef, useState } from "react";
import { autoUpdate, flip, FloatingPortal, hide, offset, shift, size, useFloating } from "@floating-ui/react";
import { FaTimes } from "react-icons/fa";
import type { BuildingsTile, LandmarkAudience, LandmarkLevel, LandmarkVersion } from "../../buildingsData/types";
import { useLocalizations } from "../../localizationContext";
import BuildingTooltip from "../buildings/BuildingTooltip";
import TooltipLockBar, { tooltipAppearDelayMs, tooltipLockBarInset } from "../TooltipLockBar";

/** `BuildingTooltip`'s width. */
const CARD_WIDTH = 330;
/** The tallest the list and the card get; what does not fit scrolls. Less when the map is lower than this. */
const MAX_HEIGHT = 560;
const MAX_HEIGHT_VARIABLE = "--landmark-card-max-height";
const MAX_HEIGHT_STYLE = `var(${MAX_HEIGHT_VARIABLE}, ${MAX_HEIGHT}px)`;
/** How many of an audience's names are written out; the rest are in the title. */
const MAX_AUDIENCE_NAMES = 4;
/** With more buildings than this, the list has a search box. */
const SEARCH_THRESHOLD = 8;

/** Marks the scrolling box around the map, which the card stays inside of. */
export const MAP_SCROLLER_ATTRIBUTE = "data-map-scroller";

/** What is chosen in a card. */
export type LandmarkSelection = { optionKey?: string; levelKey?: string };

type OptionLevel = { tile: BuildingsTile; level: LandmarkLevel | undefined; version: LandmarkVersion | undefined };

/** One culture's version of a building chain, with its levels ascending. */
type LandmarkOption = { key: string; versionKey: string; title: string; levels: OptionLevel[] };

/** The options that carry the same name, which are mostly one landmark as several cultures build it. */
type LandmarkGroup = { title: string; options: LandmarkOption[] };

const versionKeyOf = (version: LandmarkVersion | undefined) =>
  version?.variant ? `${version.variant.culture}|${version.variant.subculture}|${version.variant.faction}` : "";

const topLevel = (option: LandmarkOption) => option.levels[option.levels.length - 1];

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

/** The region's landmarks by name, in the order of the tiles: chain by chain, each chain's levels ascending. */
export const groupLandmarks = (tiles: BuildingsTile[], levels: Record<string, LandmarkLevel>): LandmarkGroup[] => {
  const options = new Map<string, LandmarkOption>();
  for (const tile of tiles) {
    const level = levels[tile.levelKey];
    for (const version of level?.versions ?? [undefined]) {
      const versionKey = versionKeyOf(version);
      const key = `${tile.chainKey}:${versionKey}`;
      const option = options.get(key) ?? { key, versionKey, title: "", levels: [] };
      const shown = tileOfVersion(tile, version);
      option.levels.push({ tile: shown, level, version });
      option.title = shown.title;
      options.set(key, option);
    }
  }
  const groups = new Map<string, LandmarkGroup>();
  for (const option of options.values()) {
    const group = groups.get(option.title) ?? { title: option.title, options: [] };
    group.options.push(option);
    groups.set(option.title, group);
  }
  return [...groups.values()];
};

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

const chipClass = (isChosen: boolean) =>
  `max-w-full truncate rounded px-2 py-1 ${
    isChosen ? "bg-blue-700 text-white" : "bg-gray-800 text-gray-300 hover:bg-gray-700"
  }`;

type CardHeaderProps = {
  group: LandmarkGroup;
  option: LandmarkOption;
  current: OptionLevel;
  onSelect: (selection: LandmarkSelection) => void;
  onClose: (() => void) | undefined;
};

/**
 * Buttons for the cultures' versions and for the levels, then who gets the building as the card shows it, which an open
 * filter does not say. The buttons come first, so a longer list of names does not move them.
 */
const CardHeader = ({ group, option, current, onSelect, onClose }: CardHeaderProps) => {
  const localized: Record<string, string> = useLocalizations();
  const audienceNames = useAudienceNames();
  const audience = current.version?.audience;
  const hasVersions = group.options.length > 1;
  const hasLevels = option.levels.length > 1;
  if (!hasVersions && !hasLevels && !audience && !onClose) return null;
  const names = audience ? audienceNames(audience) : [];
  const hiddenCount = names.length - MAX_AUDIENCE_NAMES;
  const selectOption = (next: LandmarkOption) => {
    const sameLevel = next.levels.find((entry) => entry.tile.level === current.tile.level) ?? topLevel(next);
    onSelect({ optionKey: next.key, levelKey: sameLevel.tile.levelKey });
  };
  return (
    <div className="mb-1 flex shrink-0 items-start gap-2 rounded border border-gray-700 bg-gray-900 px-2 py-1.5 text-xs text-gray-200">
      <div className="min-w-0 flex-1 space-y-1.5">
        {hasVersions && (
          <div
            className="thin-scrollbar flex max-h-24 flex-wrap gap-1 overflow-y-auto"
            role="group"
            aria-label={localized.mapLandmarksVersions || "Versions"}
          >
            {group.options.map((entry) => {
              const shown = topLevel(entry).version?.audience;
              const all = shown ? audienceNames(shown) : [entry.key];
              const label = shown?.entries[0]?.localizedName ?? all[0];
              return (
                <button
                  key={entry.key}
                  type="button"
                  aria-pressed={entry === option}
                  title={all.join("\n")}
                  onClick={() => selectOption(entry)}
                  className={chipClass(entry === option)}
                >
                  {all.length > 1 ? `${label} +${all.length - 1}` : label}
                </button>
              );
            })}
          </div>
        )}
        {hasLevels && (
          <div className="flex flex-wrap gap-1" role="group" aria-label={localized.mapLandmarksLevels || "Levels"}>
            {option.levels.map(({ tile }) => (
              <button
                key={tile.levelKey}
                type="button"
                aria-pressed={tile.levelKey === current.tile.levelKey}
                title={tile.title}
                onClick={() => onSelect({ optionKey: option.key, levelKey: tile.levelKey })}
                className={`${chipClass(tile.levelKey === current.tile.levelKey)} min-w-8`}
              >
                {tile.romanNumeral}
              </button>
            ))}
          </div>
        )}
        {audience && (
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
        )}
        {current.level?.hasOtherVersions && (
          <div className="text-gray-400">
            {localized.mapLandmarksOtherVersions || "Factions outside the filter get a different version."}
          </div>
        )}
      </div>
      {onClose && (
        <button
          type="button"
          onClick={onClose}
          aria-label={localized.close || "Close"}
          className="flex h-6 w-6 shrink-0 items-center justify-center rounded text-gray-300 hover:bg-gray-700 hover:text-white"
        >
          <FaTimes size="0.8rem" />
        </button>
      )}
    </div>
  );
};

type LandmarkListProps = {
  groups: LandmarkGroup[];
  selected: LandmarkGroup;
  onSelect: (group: LandmarkGroup) => void;
};

/** The region's landmarks by name. A click switches at once, the mouse after resting on one. */
const LandmarkList = ({ groups, selected, onSelect }: LandmarkListProps) => {
  const localized: Record<string, string> = useLocalizations();
  const audienceNames = useAudienceNames();
  const [search, setSearch] = useState("");
  const restTimer = useRef<ReturnType<typeof setTimeout>>(undefined);
  useEffect(() => () => clearTimeout(restTimer.current), []);

  const hasSearch = groups.length > SEARCH_THRESHOLD;
  const rows = groups.map((group) => {
    const names = group.options.flatMap(({ levels }) => {
      const audience = levels[levels.length - 1].version?.audience;
      return audience ? audienceNames(audience) : [];
    });
    return { group, audience: [...new Set(names)].join(", ") };
  });
  const query = search.trim().toLowerCase();
  const listed = rows.filter((row) => `${row.group.title} ${row.audience}`.toLowerCase().includes(query));

  return (
    <div
      className="flex w-60 shrink-0 flex-col rounded border border-gray-700 bg-gray-900"
      // A searched list keeps its height, so the card does not move while typing.
      style={{ maxHeight: MAX_HEIGHT_STYLE, height: hasSearch ? MAX_HEIGHT_STYLE : undefined }}
    >
      {hasSearch && (
        <input
          type="text"
          value={search}
          onChange={(event) => setSearch(event.target.value)}
          placeholder={(localized.mapLandmarksSearch || "Search {{count}} buildings or factions").replace(
            "{{count}}",
            `${groups.length}`,
          )}
          aria-label={localized.mapLandmarksSearchLabel || "Search buildings"}
          className="m-1 shrink-0 rounded border border-gray-600 bg-gray-800 px-2 py-1 text-xs text-gray-100 focus:border-blue-500 focus:outline-hidden"
        />
      )}
      <div className="thin-scrollbar min-h-0 flex-1 space-y-0.5 overflow-y-auto p-1">
        {listed.map(({ group, audience }) => {
          const isSelected = group === selected;
          const { tile } = topLevel(group.options[0]);
          return (
            <button
              key={group.title}
              type="button"
              aria-label={group.title}
              aria-pressed={isSelected}
              title={audience ? `${group.title}\n${audience}` : group.title}
              onClick={() => {
                clearTimeout(restTimer.current);
                onSelect(group);
              }}
              onMouseEnter={() => {
                clearTimeout(restTimer.current);
                restTimer.current = setTimeout(() => onSelect(group), tooltipAppearDelayMs);
              }}
              onMouseLeave={() => clearTimeout(restTimer.current)}
              className={`flex w-full items-center gap-2 rounded border p-1 text-left ${
                isSelected ? "border-blue-500 bg-blue-950/60" : "border-transparent hover:bg-gray-800"
              }`}
            >
              <span className="h-8 w-8 shrink-0 rounded bg-gray-600">
                {tile.iconUrl && <img className="h-full w-full object-contain" src={tile.iconUrl} alt="" />}
              </span>
              <span className="min-w-0 flex-1">
                <span className="block truncate text-xs font-medium text-gray-100">{group.title}</span>
                <span className="block truncate text-[0.7rem] text-gray-400">{audience}</span>
              </span>
              {group.options.length > 1 && (
                <span className="shrink-0 rounded bg-gray-700 px-1.5 text-[0.7rem] text-gray-200">
                  {group.options.length}
                </span>
              )}
            </button>
          );
        })}
        {listed.length === 0 && (
          <div className="px-2 py-3 text-xs text-gray-400">
            {localized.mapLandmarksNoMatch || "No matching buildings."}
          </div>
        )}
      </div>
    </div>
  );
};

export type LandmarkCardProps = {
  /** The icon the card opens beside. */
  anchor: HTMLElement;
  tiles: BuildingsTile[];
  levels: Record<string, LandmarkLevel>;
  selection: LandmarkSelection;
  onSelect: (selection: LandmarkSelection) => void;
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
 * The building card of a landmark, beside a list of the region's landmarks when it has more than one. Until it has stuck
 * the mouse passes through it, and always through the empty space under the list and the card.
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
  const boundary = anchor.closest(`[${MAP_SCROLLER_ATTRIBUTE}]`) ?? undefined;
  const { refs, floatingStyles, middlewareData } = useFloating({
    strategy: "fixed",
    placement: "right-start",
    elements: { reference: anchor },
    middleware: [
      size({
        apply: ({ elements }) => {
          const room = (boundary?.getBoundingClientRect().height || window.innerHeight) - 16;
          elements.floating.style.setProperty(MAX_HEIGHT_VARIABLE, `${Math.min(MAX_HEIGHT, room)}px`);
        },
      }),
      offset(12),
      // Only from side to side: `shift` alone keeps it in the map's height, as near the icon as it fits.
      flip({ boundary, padding: 8, crossAxis: false, flipAlignment: false }),
      shift({ boundary, padding: 8, crossAxis: true }),
      hide(),
    ],
    // A pinned card follows its icon through the map's zoom, which moves it by a transform nothing else reports.
    whileElementsMounted: (reference, floating, update) =>
      autoUpdate(reference, floating, update, { animationFrame: isPinned }),
  });
  // Destructured once: React Compiler treats later reads of `refs` in render as ref reads.
  const { setFloating } = refs;
  const groups = groupLandmarks(tiles, levels);
  if (groups.length === 0) return null;
  const isChosen = (option: LandmarkOption) => option.key === selection.optionKey;
  const group = groups.find(({ options }) => options.some(isChosen)) ?? groups[0];
  const option = group.options.find(isChosen) ?? group.options[0];
  const current = option.levels.find(({ tile }) => tile.levelKey === selection.levelKey) ?? topLevel(option);
  const isScrolledAway = isPinned && !!middlewareData.hide?.referenceHidden;
  const surfaceClass = isLocked ? "pointer-events-auto" : "";

  return (
    <FloatingPortal>
      <div
        ref={setFloating}
        style={{ ...floatingStyles, zIndex: 60, visibility: isScrolledAway ? "hidden" : undefined }}
        className="pointer-events-none flex items-start gap-1"
        role="tooltip"
        data-locked={isLocked}
        onMouseEnter={onPointerEnter}
        onMouseLeave={onPointerLeave}
        onFocus={onPointerEnter}
        onBlur={onPointerLeave}
      >
        {groups.length > 1 && (
          <div className={surfaceClass}>
            <LandmarkList
              groups={groups}
              selected={group}
              onSelect={(next) => {
                if (next === group) return;
                // The version chosen before, where the other building has it too.
                const kept = next.options.find((entry) => entry.versionKey === option.versionKey) ?? next.options[0];
                onSelect({ optionKey: kept.key });
              }}
            />
          </div>
        )}
        {/* All cards share one cell, which is as tall as the tallest, so nothing moves on a switch. */}
        <div className="grid items-start" style={{ width: CARD_WIDTH }}>
          {groups.flatMap((entryGroup) =>
            entryGroup.options.flatMap((entryOption) =>
              entryOption.levels.map((entry) => {
                const isShown = entryOption === option && entry === current;
                return (
                  <div
                    key={`${entryOption.key}:${entry.tile.levelKey}`}
                    aria-hidden={!isShown}
                    className={`col-start-1 row-start-1 flex min-w-0 flex-col ${isShown ? surfaceClass : ""}`}
                    // Visibility is inherited when shown, so it hides with a card whose icon is scrolled away.
                    style={{ maxHeight: MAX_HEIGHT_STYLE, visibility: isShown ? undefined : "hidden" }}
                  >
                    <CardHeader
                      group={entryGroup}
                      option={entryOption}
                      current={entry}
                      onSelect={onSelect}
                      onClose={isPinned ? onClose : undefined}
                    />
                    <div className="relative flex min-h-0 flex-col">
                      <BuildingTooltip tile={entry.tile} />
                      {isShown && (
                        <div className="pointer-events-none absolute" style={tooltipLockBarInset}>
                          <TooltipLockBar isLocked={isLocked} run={lockRun} tooltipWidth={CARD_WIDTH} />
                        </div>
                      )}
                    </div>
                  </div>
                );
              }),
            ),
          )}
        </div>
      </div>
    </FloatingPortal>
  );
};

export default LandmarkCard;
