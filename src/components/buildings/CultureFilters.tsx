import React, { useMemo } from "react";
import VirtualizedSelect from "../VirtualizedSelect";
import { useLocalizations } from "../../localizationContext";
import selectStyle from "../../styles/selectStyle";
import type { BuildingsFactionOption, BuildingsOption, LandmarkCount, LandmarkCounts } from "../../buildingsData/types";

/**
 * `label` stays the `Name — key` pair so the built-in filter still matches either half; `name` is
 * what the menu draws on its own line, and `value` doubles as the key line under it.
 */
export type SelectOption = {
  value: string;
  label: string;
  name?: string;
  tone?: "quest" | "rebel" | "empty";
  landmarks?: LandmarkCount;
};

const hasOwnLandmarks = (option: SelectOption) => (option.landmarks?.own ?? 0) > 0;

/** Adds the landmark numbers at the end of each row and puts the rows with landmarks of their own first. */
const withLandmarks = (options: SelectOption[], counts: Record<string, LandmarkCount> | undefined): SelectOption[] =>
  counts
    ? options
        .map((option) => ({ ...option, landmarks: counts[option.value] }))
        .sort((first, second) => Number(hasOwnLandmarks(second)) - Number(hasOwnLandmarks(first)))
    : options;

const optionLabel = (option: BuildingsOption) =>
  option.localizedName === option.key ? option.key : `${option.localizedName} — ${option.key}`;

const isUnlocalized = (option: BuildingsOption) => option.localizedName === option.key;

const compareLocalizedOptions = (first: BuildingsOption, second: BuildingsOption) => {
  const unlocalizedDifference = Number(isUnlocalized(first)) - Number(isUnlocalized(second));
  return (
    unlocalizedDifference ||
    first.localizedName.localeCompare(second.localizedName) ||
    first.key.localeCompare(second.key)
  );
};

export const sortLocalizedOptions = <T extends BuildingsOption>(options: T[]): T[] =>
  [...options].sort(compareLocalizedOptions);

export const toOptions = (options: BuildingsOption[], putUnlocalizedLast = false): SelectOption[] =>
  (putUnlocalizedLast ? sortLocalizedOptions(options) : options).map((option) => ({
    value: option.key,
    label: optionLabel(option),
    name: option.localizedName,
  }));

/**
 * Keeps exceptional factions easy to find without allowing quest/rebel entries to crowd the normal
 * choices. A military group is unique only when exactly one currently visible ordinary faction
 * names it; quest-battle and rebel factions do not affect that count.
 */
export const buildFactionOptions = (factions: BuildingsFactionOption[]): SelectOption[] => {
  const militaryGroupCounts = new Map<string, number>();
  for (const faction of factions) {
    if (faction.militaryGroup && !faction.isQuestFaction && !faction.isRebel) {
      militaryGroupCounts.set(faction.militaryGroup, (militaryGroupCounts.get(faction.militaryGroup) ?? 0) + 1);
    }
  }

  const rank = (faction: BuildingsFactionOption) => {
    if (faction.isQuestFaction) return 3;
    if (faction.isRebel) return 2;
    if (faction.militaryGroup && militaryGroupCounts.get(faction.militaryGroup) === 1) return 0;
    return 1;
  };

  return [...factions]
    .sort((first, second) => {
      const unlocalizedDifference = Number(isUnlocalized(first)) - Number(isUnlocalized(second));
      if (unlocalizedDifference) return unlocalizedDifference;
      if (isUnlocalized(first)) return first.key.localeCompare(second.key);
      return (
        rank(first) - rank(second) ||
        first.localizedName.localeCompare(second.localizedName) ||
        first.key.localeCompare(second.key)
      );
    })
    .map((faction) => ({
      value: faction.key,
      label: optionLabel(faction),
      name: faction.localizedName,
      tone: faction.isQuestFaction ? "quest" : faction.isRebel ? "rebel" : undefined,
    }));
};

/**
 * Cultures the board draws nothing for are sorted below the ones it does and marked.
 *
 * They stay selectable rather than being dropped: a modder may be about to write the first chain for
 * one, and a culture silently missing from the list is harder to explain than one that is present
 * and visibly empty. Within each group the usual localised ordering applies.
 */
export const buildCultureOptions = (cultures: BuildingsOption[], withoutChains: ReadonlySet<string>): SelectOption[] =>
  [...cultures]
    .sort(
      (first, second) =>
        Number(withoutChains.has(first.key)) - Number(withoutChains.has(second.key)) ||
        compareLocalizedOptions(first, second),
    )
    .map((culture) => ({
      value: culture.key,
      label: optionLabel(culture),
      name: culture.localizedName,
      tone: withoutChains.has(culture.key) ? ("empty" as const) : undefined,
    }));

const findOption = (options: SelectOption[], value: string | undefined) =>
  (value && options.find((option) => option.value === value)) || null;

const labelClass = "flex flex-col gap-1 text-sm text-gray-300";
const selectWidth = { minWidth: "15rem" };
/**
 * The filter bar sits above a dense board, so its own text was left small enough to be hard to
 * read. These bump the control and its menu to the body size. Menu rows carry the localized name
 * over the key on two lines instead of wrapping one long `Name — key` string, and the height that
 * costs has to be stated here because the shared virtualized menu uses this row height directly.
 */
const CONTROL_HEIGHT = 38;
const OPTION_HEIGHT = 50;
const filterSelectStyle = {
  ...selectStyle,
  control: (base: any, state: any) => ({
    ...selectStyle.control(base, state),
    fontSize: "0.875rem",
    minHeight: CONTROL_HEIGHT,
  }),
  menu: (base: any) => ({ ...selectStyle.menu(base), fontSize: "0.875rem" }),
  option: (base: any, state: any) => ({
    ...selectStyle.option(base, state),
    height: OPTION_HEIGHT,
    padding: "6px 12px",
    display: "flex",
    alignItems: "center",
    overflow: "hidden",
  }),
};

/** Above this many options the menu is virtualised; regions and factions are well past it. */
const WINDOW_THRESHOLD = 60;

export const FilterSelect = ({
  label,
  options,
  value,
  onSelect,
  disabled = false,
  width = selectWidth,
}: {
  label: string;
  options: SelectOption[];
  value: string | undefined;
  onSelect: (value: string) => void;
  disabled?: boolean;
  width?: React.CSSProperties;
}) => {
  const localized: Record<string, string> = useLocalizations();
  const landmarksTitle = (own: number, total: number) =>
    (localized.mapLandmarksRowCounts || "{{own}} only for this, {{total}} in total")
      .replace("{{own}}", `${own}`)
      .replace("{{total}}", `${total}`);
  return (
    <label className={`${labelClass}${disabled ? " cursor-not-allowed opacity-60" : ""}`} style={width}>
      {label}
      <VirtualizedSelect
        // The visible label is the wrapping `<label>`'s own text, which a screen reader reads together
        // with everything react-select renders inside it. Naming the control directly keeps it short.
        aria-label={label}
        windowThreshold={WINDOW_THRESHOLD}
        styles={filterSelectStyle}
        options={options}
        value={findOption(options, value)}
        isDisabled={disabled}
        onChange={(option) => onSelect((option as SelectOption | null)?.value ?? "")}
        formatOptionLabel={(option, meta) => {
          const entry = option as SelectOption;
          const toneClass =
            entry.tone === "quest" || entry.tone === "empty"
              ? "text-yellow-300"
              : entry.tone === "rebel"
                ? "text-red-400"
                : "text-slate-100";
          // The closed control has one line to work with, and an option whose key is its own name
          // would only repeat itself on a second line.
          if (meta.context === "value") return <span className={toneClass}>{entry.label}</span>;
          const text =
            !entry.name || entry.name === entry.value ? (
              <span className={`w-full min-w-0 truncate ${toneClass}`}>{entry.label}</span>
            ) : (
              <span className="flex w-full min-w-0 flex-col leading-tight">
                <span className={`truncate ${toneClass}`}>{entry.name}</span>
                <span className="truncate text-[0.8125rem] text-gray-300">{entry.value}</span>
              </span>
            );
          if (!entry.landmarks) return text;
          const { own, total } = entry.landmarks;
          return (
            <span className="flex w-full min-w-0 items-center gap-2">
              {text}
              <span className="shrink-0 tabular-nums text-gray-400" title={landmarksTitle(own, total)}>
                <span className={own > 0 ? "font-medium text-slate-100" : ""}>{own}</span> / {total}
              </span>
            </span>
          );
        }}
      />
    </label>
  );
};

export type CultureFiltersPatch = { culture?: string; subculture?: string; faction?: string };

export type CultureFiltersProps = {
  cultures: BuildingsOption[];
  subcultures: Array<BuildingsOption & { culture: string }>;
  factions: BuildingsFactionOption[];
  culture: string | undefined;
  subculture: string | undefined;
  faction: string | undefined;
  /** Narrows the three lists to these keys, as a foreign slot type does. */
  allowed?: { cultures: string[]; subcultures: string[]; factions: string[] };
  /** Cultures to sort last and mark as drawing nothing. */
  culturesWithoutChains?: string[];
  /** Landmark numbers to show at the end of the rows. */
  landmarkCounts?: LandmarkCounts;
  /**
   * What the choice changes. Picking a culture clears the subculture and faction, picking a subculture clears the
   * faction.
   */
  onChange: (patch: CultureFiltersPatch) => void;
};

/** The culture, subculture and faction dropdowns, each narrowed by the ones before it. */
const CultureFilters = ({
  cultures,
  subcultures,
  factions,
  culture,
  subculture,
  faction,
  allowed,
  culturesWithoutChains,
  landmarkCounts,
  onChange,
}: CultureFiltersProps) => {
  const localized = useLocalizations();
  const noneOption = useMemo<SelectOption>(
    () => ({ value: "", label: localized.buildingsNone || "(none)" }),
    [localized.buildingsNone],
  );
  const emptyCultures = useMemo(() => new Set(culturesWithoutChains), [culturesWithoutChains]);
  const cultureOptions = useMemo(
    () => [
      noneOption,
      ...withLandmarks(
        buildCultureOptions(
          cultures.filter((entry) => !allowed || allowed.cultures.includes(entry.key)),
          emptyCultures,
        ),
        landmarkCounts?.cultures,
      ),
    ],
    [allowed, landmarkCounts, cultures, emptyCultures, noneOption],
  );
  const subcultureOptions = useMemo(
    () => [
      noneOption,
      ...withLandmarks(
        toOptions(
          subcultures.filter(
            (entry) => (!culture || entry.culture === culture) && (!allowed || allowed.subcultures.includes(entry.key)),
          ),
          true,
        ),
        landmarkCounts?.subcultures,
      ),
    ],
    [allowed, landmarkCounts, culture, noneOption, subcultures],
  );
  const factionOptions = useMemo(
    () => [
      noneOption,
      ...withLandmarks(
        buildFactionOptions(
          factions.filter(
            (entry) =>
              (!subculture || entry.subculture === subculture) &&
              (!culture || entry.culture === culture) &&
              (!allowed || allowed.factions.includes(entry.key)),
          ),
        ),
        landmarkCounts?.factions,
      ),
    ],
    [allowed, landmarkCounts, culture, factions, noneOption, subculture],
  );

  return (
    <>
      <FilterSelect
        label={localized.buildingsCulture || "Culture"}
        options={cultureOptions}
        value={culture}
        onSelect={(next) => onChange({ culture: next || undefined, subculture: undefined, faction: undefined })}
      />
      <FilterSelect
        label={localized.buildingsSubculture || "Subculture"}
        options={subcultureOptions}
        value={subculture}
        onSelect={(next) => onChange({ subculture: next || undefined, faction: undefined })}
      />
      <FilterSelect
        label={localized.buildingsFaction || "Faction"}
        options={factionOptions}
        value={faction}
        onSelect={(next) => onChange({ faction: next || undefined })}
      />
    </>
  );
};

export default CultureFilters;
