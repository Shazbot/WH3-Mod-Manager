import { createSelector } from "@reduxjs/toolkit";
import React, { memo, useCallback, useMemo } from "react";
import type { ActionMeta, SingleValue } from "react-select";
import { useSelector } from "react-redux";
import {
  setModListDensity,
  setModListWidth,
  setSkillTreesDisplayMode,
  setTechnologyTreesDisplayMode,
  toggleAlwaysHiddenMods,
  toggleAreThumbnailsEnabled,
  toggleIgnoredMissingReqMods,
  toggleIsAuthorEnabled,
  toggleIsDualModListLayoutEnabled,
  toggleIsShowingDisabledModsLoadOrder,
  toggleIsSubbedTimeEnabled,
  toggleMainWindowTabHidden,
} from "../../appSlice";
import { Select as FormSelect } from "../../flowbite";
import { useAppDispatch, useAppSelector } from "../../hooks";
import { useLocalizations } from "../../localizationContext";
import { hideableMainWindowTabs } from "../../utility/frontend/mainWindowTabs";
import OptionsSelect from "./OptionsSelect";
import type { OptionDefinition, OptionSection } from "./types";

type OptionType = {
  value: string;
  label: string;
};

/**
 * Builds select options for stored mod names, labelled with the installed mod's human name when we still have it.
 * @param names Pack names to list.
 * @param mods Mods to look up human names from.
 * @returns One option per name.
 */
const toModNameOptions = (names: string[], mods: Mod[]): OptionType[] => {
  const humanNamesByName = new Map(mods.map((mod) => [mod.name, mod.humanName]));
  return names.map((name) => ({ value: name, label: humanNamesByName.get(name) || name }));
};

// hidden mods are stored as names, so the label comes from the installed mod when we still have it
const selectHiddenModOptions = createSelector(
  (state: { app: AppState }) => state.app.hiddenModNames,
  (state: { app: AppState }) => state.app.currentPreset.mods,
  toModNameOptions,
);

const DualListLayoutOption = memo(() => {
  const localized = useLocalizations();
  const dispatch = useAppDispatch();
  const isDualModListLayoutEnabled = useAppSelector((state) => state.app.isDualModListLayoutEnabled);

  return (
    <div>
      <div className="flex items-center ml-1">
        <input
          className="mt-1"
          type="checkbox"
          id="enable-dual-mod-list-layout"
          checked={!!isDualModListLayoutEnabled}
          onChange={() => dispatch(toggleIsDualModListLayoutEnabled())}
        ></input>
        <label className="ml-2 mt-1" htmlFor="enable-dual-mod-list-layout">
          {localized.dualModListLayout || "Dual List Layout"}
        </label>
      </div>
      <p className="ml-1 mt-1 text-sm text-gray-500 dark:text-gray-400">
        {localized.dualModListLayoutHelp ||
          "Split the All Mods tab into two lists: disabled mods on the left, enabled mods on the right. Click a mod to move it between them."}
      </p>
    </div>
  );
});

const RowSizeOption = memo(() => {
  const localized = useLocalizations();
  const dispatch = useAppDispatch();
  const modListDensity = useAppSelector((state) => state.app.modListDensity);
  const modListDensityOptions: { value: ModListDensity; label: string }[] = [
    { value: "compact", label: localized.modListDensityCompact || "Compact" },
    { value: "comfortable", label: localized.modListDensityComfortable || "Comfortable" },
    { value: "roomy", label: localized.modListDensityRoomy || "Roomy" },
  ];

  return (
    <div className="ml-6 mt-3">
      <label className="block mb-1" htmlFor="modListDensity">
        {localized.modListDensity || "Row Size"}
      </label>
      <FormSelect
        id="modListDensity"
        value={modListDensity}
        onChange={(event) => dispatch(setModListDensity(event.target.value as ModListDensity))}
      >
        {modListDensityOptions.map((option) => (
          <option key={option.value} value={option.value}>
            {option.label}
          </option>
        ))}
      </FormSelect>
      <p className="mt-1 text-sm text-gray-500 dark:text-gray-400">
        {localized.modListDensityHelp ||
          "How much room each mod gets in the two lists. Larger rows are easier to read but fewer fit on screen."}
      </p>
    </div>
  );
});

const DisabledModsNumberingOption = memo(() => {
  const localized = useLocalizations();
  const dispatch = useAppDispatch();
  const isShowingDisabledModsLoadOrder = useAppSelector((state) => state.app.isShowingDisabledModsLoadOrder);

  return (
    <div>
      <div className="flex items-center ml-6">
        <input
          className="mt-1"
          type="checkbox"
          id="show-disabled-mods-load-order"
          checked={!!isShowingDisabledModsLoadOrder}
          onChange={() => dispatch(toggleIsShowingDisabledModsLoadOrder())}
        ></input>
        <label className="ml-2 mt-1" htmlFor="show-disabled-mods-load-order">
          {localized.showDisabledModsLoadOrder || "Number The Disabled Mods List"}
        </label>
      </div>
      <p className="ml-6 mt-1 text-sm text-gray-500 dark:text-gray-400">
        {localized.showDisabledModsLoadOrderHelp ||
          "A disabled mod's position is its rank among all mods, which is not where it lands once enabled. Load orders you have pinned are shown either way."}
      </p>
    </div>
  );
});

const ModListWidthOption = memo(() => {
  const localized = useLocalizations();
  const dispatch = useAppDispatch();
  const modListWidth = useAppSelector((state) => state.app.modListWidth);
  const modListWidthOptions: { value: ModListWidth; label: string }[] = [
    { value: "default", label: localized.modListWidthDefault || "Default (1600px)" },
    { value: "wide", label: localized.modListWidthWide || "Wide (1920px)" },
    { value: "full", label: localized.modListWidthFull || "Full width" },
  ];

  return (
    <div className="ml-6 mt-3">
      <label className="block mb-1" htmlFor="modListWidth">
        {localized.modListWidth || "Mod List Width"}
      </label>
      <FormSelect
        id="modListWidth"
        value={modListWidth}
        onChange={(event) => dispatch(setModListWidth(event.target.value as ModListWidth))}
      >
        {modListWidthOptions.map((option) => (
          <option key={option.value} value={option.value}>
            {option.label}
          </option>
        ))}
      </FormSelect>
    </div>
  );
});

const ThumbnailColumnOption = memo(() => {
  const localized = useLocalizations();
  const dispatch = useAppDispatch();
  const areThumbnailsEnabled = useAppSelector((state) => state.app.areThumbnailsEnabled);

  return (
    <div className="flex items-center ml-1">
      <input
        className="mt-1"
        type="checkbox"
        id="enable-thumbnails"
        checked={!!areThumbnailsEnabled}
        onChange={() => dispatch(toggleAreThumbnailsEnabled())}
      ></input>
      <label className="ml-2 mt-1" htmlFor="enable-thumbnails">
        {localized.modThumbnailColumn}
      </label>
    </div>
  );
});

const AuthorColumnOption = memo(() => {
  const localized = useLocalizations();
  const dispatch = useAppDispatch();
  const isAuthorEnabled = useAppSelector((state) => state.app.isAuthorEnabled);

  return (
    <div className="flex items-center ml-1">
      <input
        className="mt-1"
        type="checkbox"
        id="enable-mod-author"
        checked={!!isAuthorEnabled}
        onChange={() => dispatch(toggleIsAuthorEnabled())}
      ></input>
      <label className="ml-2 mt-1" htmlFor="enable-mod-author">
        {localized.modAuthorColumn}
      </label>
    </div>
  );
});

const SubbedTimeColumnOption = memo(() => {
  const localized = useLocalizations();
  const dispatch = useAppDispatch();
  const isSubbedTimeEnabled = useAppSelector((state) => state.app.isSubbedTimeEnabled);

  return (
    <div className="flex items-center ml-1">
      <input
        className="mt-1"
        type="checkbox"
        id="enable-subbed-time"
        checked={!!isSubbedTimeEnabled}
        onChange={() => dispatch(toggleIsSubbedTimeEnabled())}
      ></input>
      <label className="ml-2 mt-1" htmlFor="enable-subbed-time">
        {localized.lastSubscribedColumn}
      </label>
    </div>
  );
});

const SidebarTabsOption = memo(() => {
  const localized = useLocalizations();
  const dispatch = useAppDispatch();
  const hiddenMainWindowTabs = useAppSelector((state) => state.app.hiddenMainWindowTabs);
  // Tabs that need Features For Modders stay listed, with a badge, so they can be set up ahead of time.
  const sidebarTabOptions = hideableMainWindowTabs;
  // Their labels are looked up by key, which the type generated from the English translations cannot index.
  const localizedByKey = localized as Record<string, string | undefined>;

  return (
    <div className="max-w-md">
      <div className="block text-sm font-medium text-gray-900 dark:text-gray-100">
        {localized.sidebarTabs || "Sidebar Tabs"}
      </div>
      <p className="mt-2 text-sm text-gray-500 dark:text-gray-400">
        {localized.sidebarTabsDescription ||
          "Uncheck a tab to hide it from the left sidebar. All Mods is always shown, and Skill Trees and Tech Trees are set above."}
      </p>
      <div className="mt-3 grid gap-2">
        {sidebarTabOptions.map((tabOption) => (
          <div key={tabOption.tab} className="flex items-center ml-1">
            <input
              type="checkbox"
              id={`toggleSidebarTab-${tabOption.tab}`}
              checked={!hiddenMainWindowTabs.includes(tabOption.tab)}
              onChange={() => dispatch(toggleMainWindowTabHidden(tabOption.tab))}
            ></input>
            <label className="ml-2" htmlFor={`toggleSidebarTab-${tabOption.tab}`}>
              {localizedByKey[tabOption.labelKey] || tabOption.fallbackLabel}
              {tabOption.isForModders && (
                <span className="ml-2 text-xs text-gray-500 dark:text-gray-400">
                  ({localized.needsFeaturesForModders || "needs Features For Modders"})
                </span>
              )}
            </label>
          </div>
        ))}
      </div>
    </div>
  );
});

const TreeDisplayOption = memo(() => {
  const localized = useLocalizations();
  const dispatch = useAppDispatch();
  const skillTreesDisplayMode = useAppSelector((state) => state.app.skillTreesDisplayMode);
  const technologyTreesDisplayMode = useAppSelector((state) => state.app.technologyTreesDisplayMode);
  const treeDisplayModeOptions: { value: TreeDisplayMode; label: string }[] = [
    { value: "off", label: localized.off || "Off" },
    { value: "tab", label: localized.tab || "Tab" },
    { value: "window", label: localized.window || "Window" },
  ];

  return (
    <div className="max-w-md">
      <div className="block text-sm font-medium text-gray-900 dark:text-gray-100">
        {localized.treeDisplayModes || "Tree Display"}
      </div>
      <p className="mt-2 text-sm text-gray-500 dark:text-gray-400">
        {localized.treeDisplayModesDescription ||
          "Choose whether Skill Trees and Tech Trees appear as tabs, standalone windows, or not at all."}
      </p>
      <div className="mt-3 grid gap-3">
        <label className="block text-sm text-gray-900 dark:text-gray-100" htmlFor="skillTreesDisplayMode">
          {localized.skillTrees || "Skill Trees"}
        </label>
        <FormSelect
          id="skillTreesDisplayMode"
          value={skillTreesDisplayMode}
          onChange={(event) => dispatch(setSkillTreesDisplayMode(event.target.value as TreeDisplayMode))}
        >
          {treeDisplayModeOptions.map((option) => (
            <option key={option.value} value={option.value}>
              {option.label}
            </option>
          ))}
        </FormSelect>
        <label className="block text-sm text-gray-900 dark:text-gray-100" htmlFor="technologyTreesDisplayMode">
          {localized.techTreesTab || "Tech Trees"}
        </label>
        <FormSelect
          id="technologyTreesDisplayMode"
          value={technologyTreesDisplayMode}
          onChange={(event) => dispatch(setTechnologyTreesDisplayMode(event.target.value as TreeDisplayMode))}
        >
          {treeDisplayModeOptions.map((option) => (
            <option key={option.value} value={option.value}>
              {option.label}
            </option>
          ))}
        </FormSelect>
      </div>
    </div>
  );
});

const HiddenModsOption = memo(() => {
  const localized = useLocalizations();
  const dispatch = useAppDispatch();
  const hiddenModNames = useAppSelector((state) => state.app.hiddenModNames);
  const options: OptionType[] = useSelector(selectHiddenModOptions);

  const onDeleteChange = useCallback(
    (newValue: SingleValue<OptionType>, actionMeta: ActionMeta<OptionType>) => {
      if (!newValue) return;
      console.log(newValue.label, newValue.value, actionMeta.action);
      if (!hiddenModNames.includes(newValue.value)) return;
      if (actionMeta.action === "select-option") dispatch(toggleAlwaysHiddenMods([newValue.value]));
    },
    [hiddenModNames, dispatch],
  );

  return (
    <div>
      <h6>{localized.hiddenMods}</h6>
      <p className="mb-3 text-sm text-gray-500 dark:text-gray-400">{localized.unhideMods}</p>

      <div>
        <OptionsSelect options={options} onChange={onDeleteChange} value={null}></OptionsSelect>
      </div>
    </div>
  );
});

const IgnoredRequiredModsOption = memo(() => {
  const localized = useLocalizations();
  const dispatch = useAppDispatch();
  const ignoredMissingReqModNames = useAppSelector((state) => state.app.ignoredMissingReqModNames);
  const currentMods = useAppSelector((state) => state.app.currentPreset.mods);
  const ignoredMissingReqModOptions = useMemo(
    () => toModNameOptions(ignoredMissingReqModNames, currentMods),
    [currentMods, ignoredMissingReqModNames],
  );

  const onUnignoreMissingReqModChange = useCallback(
    (newValue: SingleValue<OptionType>, actionMeta: ActionMeta<OptionType>) => {
      if (newValue && actionMeta.action === "select-option") dispatch(toggleIgnoredMissingReqMods([newValue.value]));
    },
    [dispatch],
  );

  return (
    <div>
      <h6>{localized.ignoredMissingRequiredModsOption || "Ignored Required Mods"}</h6>
      <p className="mb-3 text-sm text-gray-500 dark:text-gray-400">
        {localized.unignoreMissingRequiredMods || "Select a mod to warn about its missing required mods again:"}
      </p>

      <div>
        <OptionsSelect
          options={ignoredMissingReqModOptions}
          onChange={onUnignoreMissingReqModChange}
          value={null}
        ></OptionsSelect>
      </div>
    </div>
  );
});

const extraColumns: OptionSection = { id: "extraColumns", title: { key: "extraColumns" } };

export const modListOptions: OptionDefinition[] = [
  {
    id: "dualModListLayout",
    category: "modList",
    label: { key: "dualModListLayout", fallback: "Dual List Layout" },
    help: [
      {
        key: "dualModListLayoutHelp",
        fallback:
          "Split the All Mods tab into two lists: disabled mods on the left, enabled mods on the right. Click a mod to move it between them.",
      },
    ],
    Component: DualListLayoutOption,
  },
  {
    id: "modListDensity",
    category: "modList",
    label: { key: "modListDensity", fallback: "Row Size" },
    help: [
      {
        key: "modListDensityHelp",
        fallback:
          "How much room each mod gets in the two lists. Larger rows are easier to read but fewer fit on screen.",
      },
      { key: "modListDensityCompact", fallback: "Compact" },
      { key: "modListDensityComfortable", fallback: "Comfortable" },
      { key: "modListDensityRoomy", fallback: "Roomy" },
    ],
    isVisible: ({ isDualModListLayoutEnabled }) => isDualModListLayoutEnabled,
    Component: RowSizeOption,
  },
  {
    id: "disabledModsLoadOrder",
    category: "modList",
    label: { key: "showDisabledModsLoadOrder", fallback: "Number The Disabled Mods List" },
    help: [
      {
        key: "showDisabledModsLoadOrderHelp",
        fallback:
          "A disabled mod's position is its rank among all mods, which is not where it lands once enabled. Load orders you have pinned are shown either way.",
      },
    ],
    isVisible: ({ isDualModListLayoutEnabled }) => isDualModListLayoutEnabled,
    Component: DisabledModsNumberingOption,
  },
  {
    id: "modListWidth",
    category: "modList",
    label: { key: "modListWidth", fallback: "Mod List Width" },
    help: [
      { key: "modListWidthDefault", fallback: "Default (1600px)" },
      { key: "modListWidthWide", fallback: "Wide (1920px)" },
      { key: "modListWidthFull", fallback: "Full width" },
    ],
    Component: ModListWidthOption,
  },
  {
    id: "thumbnailColumn",
    category: "modList",
    section: extraColumns,
    label: { key: "modThumbnailColumn" },
    help: [],
    Component: ThumbnailColumnOption,
  },
  {
    id: "authorColumn",
    category: "modList",
    section: extraColumns,
    label: { key: "modAuthorColumn" },
    help: [],
    Component: AuthorColumnOption,
  },
  {
    id: "subbedTimeColumn",
    category: "modList",
    section: extraColumns,
    label: { key: "lastSubscribedColumn" },
    help: [],
    Component: SubbedTimeColumnOption,
  },
  {
    id: "sidebarTabs",
    category: "modList",
    label: { key: "sidebarTabs", fallback: "Sidebar Tabs" },
    help: [
      {
        key: "sidebarTabsDescription",
        fallback:
          "Uncheck a tab to hide it from the left sidebar. All Mods is always shown, and Skill Trees and Tech Trees are set above.",
      },
      ...hideableMainWindowTabs.map((tabOption) => ({ key: tabOption.labelKey, fallback: tabOption.fallbackLabel })),
    ],
    Component: SidebarTabsOption,
  },
  {
    id: "treeDisplayModes",
    category: "modList",
    label: { key: "treeDisplayModes", fallback: "Tree Display" },
    help: [
      {
        key: "treeDisplayModesDescription",
        fallback: "Choose whether Skill Trees and Tech Trees appear as tabs, standalone windows, or not at all.",
      },
      { key: "skillTrees", fallback: "Skill Trees" },
      { key: "techTreesTab", fallback: "Tech Trees" },
    ],
    Component: TreeDisplayOption,
  },
  {
    id: "hiddenMods",
    category: "modList",
    label: { key: "hiddenMods" },
    help: [{ key: "unhideMods" }],
    Component: HiddenModsOption,
  },
  {
    id: "ignoredRequiredMods",
    category: "modList",
    label: { key: "ignoredMissingRequiredModsOption", fallback: "Ignored Required Mods" },
    help: [
      { key: "unignoreMissingRequiredMods", fallback: "Select a mod to warn about its missing required mods again:" },
    ],
    Component: IgnoredRequiredModsOption,
  },
];
