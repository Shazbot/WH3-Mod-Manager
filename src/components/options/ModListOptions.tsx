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
  toggleIsSingleClickDisablePrevented,
  toggleIsSubbedTimeEnabled,
  toggleMainWindowTabHidden,
} from "../../appSlice";
import { Select as FormSelect } from "../../flowbite";
import { useAppDispatch, useAppSelector } from "../../hooks";
import { hideableMainWindowTabs } from "../../utility/frontend/mainWindowTabs";
import OptionsSelect from "./OptionsSelect";
import { CheckboxRow, OptionGroup, OptionHeading, OptionRow } from "./OptionRow";
import { useOptionText } from "./text";
import type { OptionDefinition, OptionSection, OptionText } from "./types";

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

const TEXT = {
  dualList: { key: "dualModListLayout", fallback: "Dual List Layout" },
  dualListHelp: {
    key: "dualModListLayoutHelp",
    fallback:
      "Split the All Mods tab into two lists: disabled mods on the left, enabled mods on the right. Click a mod to move it between them.",
  },
  density: { key: "modListDensity", fallback: "Row Size" },
  densityHelp: {
    key: "modListDensityHelp",
    fallback: "How much room each mod gets in the two lists. Larger rows are easier to read but fewer fit on screen.",
  },
  numbering: { key: "showDisabledModsLoadOrder", fallback: "Number The Disabled Mods List" },
  numberingHelp: {
    key: "showDisabledModsLoadOrderHelp",
    fallback:
      "A disabled mod's position is its rank among all mods, which is not where it lands once enabled. Load orders you have pinned are shown either way.",
  },
  singleClick: { key: "preventSingleClickDisable", fallback: "Prevent disabling mods with a single click" },
  singleClickHelp: {
    key: "preventSingleClickDisableHelp",
    fallback: "Mods in the enabled list are then disabled with the remove button or a double-click.",
  },
  width: { key: "modListWidth", fallback: "Mod List Width" },
  thumbnails: { key: "modThumbnailColumn" },
  author: { key: "modAuthorColumn" },
  subbedTime: { key: "lastSubscribedColumn" },
  extraColumns: { key: "extraColumns" },
  sidebarTabs: { key: "sidebarTabs", fallback: "Sidebar Tabs" },
  sidebarTabsHelp: {
    key: "sidebarTabsDescription",
    fallback:
      "Uncheck a tab to hide it from the left sidebar. All Mods is always shown, and Skill Trees and Tech Trees are set above.",
  },
  needsModders: { key: "needsFeaturesForModders", fallback: "needs Features For Modders" },
  treeDisplay: { key: "treeDisplayModes", fallback: "Tree Display" },
  treeDisplayHelp: {
    key: "treeDisplayModesDescription",
    fallback: "Choose whether Skill Trees and Tech Trees appear as tabs, standalone windows, or not at all.",
  },
  skillTrees: { key: "skillTrees", fallback: "Skill Trees" },
  techTrees: { key: "techTreesTab", fallback: "Tech Trees" },
  hiddenMods: { key: "hiddenMods" },
  unhideMods: { key: "unhideMods" },
  ignoredMods: { key: "ignoredMissingRequiredModsOption", fallback: "Ignored Required Mods" },
  ignoredModsHelp: {
    key: "unignoreMissingRequiredMods",
    fallback: "Select a mod to warn about its missing required mods again:",
  },
};

const densityOptions: { value: ModListDensity; text: OptionText }[] = [
  { value: "compact", text: { key: "modListDensityCompact", fallback: "Compact" } },
  { value: "comfortable", text: { key: "modListDensityComfortable", fallback: "Comfortable" } },
  { value: "roomy", text: { key: "modListDensityRoomy", fallback: "Roomy" } },
];
const widthOptions: { value: ModListWidth; text: OptionText }[] = [
  { value: "default", text: { key: "modListWidthDefault", fallback: "Default (1600px)" } },
  { value: "wide", text: { key: "modListWidthWide", fallback: "Wide (1920px)" } },
  { value: "full", text: { key: "modListWidthFull", fallback: "Full width" } },
];
const treeDisplayOptions: { value: TreeDisplayMode; text: OptionText }[] = [
  { value: "off", text: { key: "off", fallback: "Off" } },
  { value: "tab", text: { key: "tab", fallback: "Tab" } },
  { value: "window", text: { key: "window", fallback: "Window" } },
];

const DualListLayoutOption = memo(() => {
  const text = useOptionText();
  const dispatch = useAppDispatch();
  const isDualModListLayoutEnabled = useAppSelector((state) => state.app.isDualModListLayoutEnabled);

  return (
    <CheckboxRow
      id="enable-dual-mod-list-layout"
      label={text(TEXT.dualList)}
      help={text(TEXT.dualListHelp)}
      checked={!!isDualModListLayoutEnabled}
      onChange={() => dispatch(toggleIsDualModListLayoutEnabled())}
    />
  );
});

const RowSizeOption = memo(() => {
  const text = useOptionText();
  const dispatch = useAppDispatch();
  const modListDensity = useAppSelector((state) => state.app.modListDensity);

  return (
    <OptionRow label={text(TEXT.density)} help={text(TEXT.densityHelp)} controlId="modListDensity" level={1}>
      <FormSelect
        id="modListDensity"
        aria-describedby="modListDensity-help"
        value={modListDensity}
        onChange={(event) => dispatch(setModListDensity(event.target.value as ModListDensity))}
      >
        {densityOptions.map((option) => (
          <option key={option.value} value={option.value}>
            {text(option.text)}
          </option>
        ))}
      </FormSelect>
    </OptionRow>
  );
});

const DisabledModsNumberingOption = memo(() => {
  const text = useOptionText();
  const dispatch = useAppDispatch();
  const isShowingDisabledModsLoadOrder = useAppSelector((state) => state.app.isShowingDisabledModsLoadOrder);

  return (
    <CheckboxRow
      id="show-disabled-mods-load-order"
      label={text(TEXT.numbering)}
      help={text(TEXT.numberingHelp)}
      level={1}
      checked={!!isShowingDisabledModsLoadOrder}
      onChange={() => dispatch(toggleIsShowingDisabledModsLoadOrder())}
    />
  );
});

const SingleClickDisableOption = memo(() => {
  const text = useOptionText();
  const dispatch = useAppDispatch();
  const isSingleClickDisablePrevented = useAppSelector((state) => state.app.isSingleClickDisablePrevented);

  return (
    <CheckboxRow
      id="prevent-single-click-disable"
      label={text(TEXT.singleClick)}
      help={text(TEXT.singleClickHelp)}
      level={1}
      checked={!!isSingleClickDisablePrevented}
      onChange={() => dispatch(toggleIsSingleClickDisablePrevented())}
    />
  );
});

const ModListWidthOption = memo(() => {
  const text = useOptionText();
  const dispatch = useAppDispatch();
  const modListWidth = useAppSelector((state) => state.app.modListWidth);

  return (
    <OptionRow label={text(TEXT.width)} controlId="modListWidth">
      <FormSelect
        id="modListWidth"
        value={modListWidth}
        onChange={(event) => dispatch(setModListWidth(event.target.value as ModListWidth))}
      >
        {widthOptions.map((option) => (
          <option key={option.value} value={option.value}>
            {text(option.text)}
          </option>
        ))}
      </FormSelect>
    </OptionRow>
  );
});

const ThumbnailColumnOption = memo(() => {
  const text = useOptionText();
  const dispatch = useAppDispatch();
  const areThumbnailsEnabled = useAppSelector((state) => state.app.areThumbnailsEnabled);

  return (
    <CheckboxRow
      id="enable-thumbnails"
      label={text(TEXT.thumbnails)}
      checked={!!areThumbnailsEnabled}
      onChange={() => dispatch(toggleAreThumbnailsEnabled())}
    />
  );
});

const AuthorColumnOption = memo(() => {
  const text = useOptionText();
  const dispatch = useAppDispatch();
  const isAuthorEnabled = useAppSelector((state) => state.app.isAuthorEnabled);

  return (
    <CheckboxRow
      id="enable-mod-author"
      label={text(TEXT.author)}
      checked={!!isAuthorEnabled}
      onChange={() => dispatch(toggleIsAuthorEnabled())}
    />
  );
});

const SubbedTimeColumnOption = memo(() => {
  const text = useOptionText();
  const dispatch = useAppDispatch();
  const isSubbedTimeEnabled = useAppSelector((state) => state.app.isSubbedTimeEnabled);

  return (
    <CheckboxRow
      id="enable-subbed-time"
      label={text(TEXT.subbedTime)}
      checked={!!isSubbedTimeEnabled}
      onChange={() => dispatch(toggleIsSubbedTimeEnabled())}
    />
  );
});

const SidebarTabsOption = memo(() => {
  const text = useOptionText();
  const dispatch = useAppDispatch();
  const hiddenMainWindowTabs = useAppSelector((state) => state.app.hiddenMainWindowTabs);

  return (
    <div>
      <OptionHeading title={text(TEXT.sidebarTabs)} help={text(TEXT.sidebarTabsHelp)} />
      <OptionGroup>
        {/* Tabs that need Features For Modders stay listed, with a note, so they can be set up ahead of time. */}
        {hideableMainWindowTabs.map((tabOption) => (
          <CheckboxRow
            key={tabOption.tab}
            id={`toggleSidebarTab-${tabOption.tab}`}
            label={text({ key: tabOption.labelKey, fallback: tabOption.fallbackLabel })}
            help={tabOption.isForModders ? `(${text(TEXT.needsModders)})` : undefined}

            checked={!hiddenMainWindowTabs.includes(tabOption.tab)}
            onChange={() => dispatch(toggleMainWindowTabHidden(tabOption.tab))}
          />
        ))}
      </OptionGroup>
    </div>
  );
});

const TreeDisplayOption = memo(() => {
  const text = useOptionText();
  const dispatch = useAppDispatch();
  const skillTreesDisplayMode = useAppSelector((state) => state.app.skillTreesDisplayMode);
  const technologyTreesDisplayMode = useAppSelector((state) => state.app.technologyTreesDisplayMode);
  const modes = treeDisplayOptions.map((option) => (
    <option key={option.value} value={option.value}>
      {text(option.text)}
    </option>
  ));

  return (
    <div>
      <OptionHeading title={text(TEXT.treeDisplay)} help={text(TEXT.treeDisplayHelp)} />
      <OptionGroup>
        <OptionRow label={text(TEXT.skillTrees)} controlId="skillTreesDisplayMode">
          <FormSelect
            id="skillTreesDisplayMode"
            value={skillTreesDisplayMode}
            onChange={(event) => dispatch(setSkillTreesDisplayMode(event.target.value as TreeDisplayMode))}
          >
            {modes}
          </FormSelect>
        </OptionRow>
        <OptionRow label={text(TEXT.techTrees)} controlId="technologyTreesDisplayMode">
          <FormSelect
            id="technologyTreesDisplayMode"
            value={technologyTreesDisplayMode}
            onChange={(event) => dispatch(setTechnologyTreesDisplayMode(event.target.value as TreeDisplayMode))}
          >
            {modes}
          </FormSelect>
        </OptionRow>
      </OptionGroup>
    </div>
  );
});

const HiddenModsOption = memo(() => {
  const text = useOptionText();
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
    <OptionRow label={text(TEXT.hiddenMods)} help={text(TEXT.unhideMods)}>
      <div className="w-64">
        <OptionsSelect
          aria-label={text(TEXT.hiddenMods)}
          options={options}
          onChange={onDeleteChange}
          value={null}
        ></OptionsSelect>
      </div>
    </OptionRow>
  );
});

const IgnoredRequiredModsOption = memo(() => {
  const text = useOptionText();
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
    <OptionRow label={text(TEXT.ignoredMods)} help={text(TEXT.ignoredModsHelp)}>
      <div className="w-64">
        <OptionsSelect
          aria-label={text(TEXT.ignoredMods)}
          options={ignoredMissingReqModOptions}
          onChange={onUnignoreMissingReqModChange}
          value={null}
        ></OptionsSelect>
      </div>
    </OptionRow>
  );
});

const extraColumns: OptionSection = { id: "extraColumns", title: TEXT.extraColumns };

export const modListOptions: OptionDefinition[] = [
  {
    id: "dualModListLayout",
    category: "modList",
    label: TEXT.dualList,
    help: [TEXT.dualListHelp],
    Component: DualListLayoutOption,
  },
  {
    id: "modListDensity",
    category: "modList",
    parent: "dualModListLayout",
    label: TEXT.density,
    help: [TEXT.densityHelp, ...densityOptions.map((option) => option.text)],
    isVisible: ({ isDualModListLayoutEnabled }) => isDualModListLayoutEnabled,
    Component: RowSizeOption,
  },
  {
    id: "disabledModsLoadOrder",
    category: "modList",
    parent: "dualModListLayout",
    label: TEXT.numbering,
    help: [TEXT.numberingHelp],
    isVisible: ({ isDualModListLayoutEnabled }) => isDualModListLayoutEnabled,
    Component: DisabledModsNumberingOption,
  },
  {
    id: "singleClickDisable",
    category: "modList",
    parent: "dualModListLayout",
    label: TEXT.singleClick,
    help: [TEXT.singleClickHelp],
    isVisible: ({ isDualModListLayoutEnabled }) => isDualModListLayoutEnabled,
    Component: SingleClickDisableOption,
  },
  {
    id: "modListWidth",
    category: "modList",
    label: TEXT.width,
    help: widthOptions.map((option) => option.text),
    Component: ModListWidthOption,
  },
  {
    id: "thumbnailColumn",
    category: "modList",
    section: extraColumns,
    label: TEXT.thumbnails,
    help: [],
    Component: ThumbnailColumnOption,
  },
  {
    id: "authorColumn",
    category: "modList",
    section: extraColumns,
    label: TEXT.author,
    help: [],
    Component: AuthorColumnOption,
  },
  {
    id: "subbedTimeColumn",
    category: "modList",
    section: extraColumns,
    label: TEXT.subbedTime,
    help: [],
    Component: SubbedTimeColumnOption,
  },
  {
    id: "treeDisplayModes",
    category: "modList",
    label: TEXT.treeDisplay,
    help: [TEXT.treeDisplayHelp, TEXT.skillTrees, TEXT.techTrees, ...treeDisplayOptions.map((option) => option.text)],
    Component: TreeDisplayOption,
  },
  {
    id: "sidebarTabs",
    category: "modList",
    label: TEXT.sidebarTabs,
    help: [
      TEXT.sidebarTabsHelp,
      ...hideableMainWindowTabs.map((tabOption) => ({ key: tabOption.labelKey, fallback: tabOption.fallbackLabel })),
    ],
    Component: SidebarTabsOption,
  },
  {
    id: "hiddenMods",
    category: "modList",
    label: TEXT.hiddenMods,
    help: [TEXT.unhideMods],
    Component: HiddenModsOption,
  },
  {
    id: "ignoredRequiredMods",
    category: "modList",
    label: TEXT.ignoredMods,
    help: [TEXT.ignoredModsHelp],
    Component: IgnoredRequiredModsOption,
  },
];
