import React, { memo } from "react";
import { useSelector } from "react-redux";
import { setIsCreateSteamCollectionOpen, setIsImportSteamCollectionOpen } from "../../appSlice";
import { useAppDispatch } from "../../hooks";
import { useOptionsContext } from "./OptionsContext";
import { ActionRow } from "./OptionRow";
import { selectEnabledMods } from "./selectors";
import { useOptionText } from "./text";
import type { OptionDefinition } from "./types";

const TEXT = {
  shareLists: { key: "shareModLists" },
  shareListsHelp: { key: "shareModsMsg" },
  copyList: { key: "copyModList" },
  copyListHelp: { key: "copyModNames" },
  createCollection: { key: "createSteamCollection" },
  createCollectionHelp: { key: "createSteamCollectionMsg" },
  importCollection: { key: "importSteamCollection" },
  importCollectionHelp: { key: "importSteamCollectionOptionsMsg" },
};

const exportModNamesToClipboard = (enabledMods: Mod[]) => {
  window.api?.exportModNamesToClipboard(enabledMods);
};

const ShareModListsOption = memo(() => {
  const text = useOptionText();
  const { openShareMods } = useOptionsContext();

  return (
    <ActionRow
      id="shareModLists"
      action="open"
      label={TEXT.shareLists}
      help={text(TEXT.shareListsHelp)}
      onClick={openShareMods}
    />
  );
});

const CopyModNamesOption = memo(() => {
  const text = useOptionText();
  const enabledMods = useSelector(selectEnabledMods);

  return (
    <ActionRow
      id="copyModNames"
      action="copy"
      label={TEXT.copyList}
      help={text(TEXT.copyListHelp)}
      onClick={() => exportModNamesToClipboard(enabledMods)}
    />
  );
});

const CreateSteamCollectionOption = memo(() => {
  const text = useOptionText();
  const dispatch = useAppDispatch();

  return (
    <ActionRow
      id="createSteamCollection"
      action="create"
      label={TEXT.createCollection}
      help={text(TEXT.createCollectionHelp)}
      onClick={() => dispatch(setIsCreateSteamCollectionOpen(true))}
    />
  );
});

const ImportSteamCollectionOption = memo(() => {
  const text = useOptionText();
  const dispatch = useAppDispatch();

  return (
    <ActionRow
      id="importSteamCollection"
      action="import"
      label={TEXT.importCollection}
      help={text(TEXT.importCollectionHelp)}
      onClick={() => dispatch(setIsImportSteamCollectionOpen(true))}
    />
  );
});

export const shareOptions: OptionDefinition[] = [
  {
    id: "shareModLists",
    category: "share",
    label: TEXT.shareLists,
    help: [TEXT.shareListsHelp],
    Component: ShareModListsOption,
  },
  {
    id: "copyModNames",
    category: "share",
    label: TEXT.copyList,
    help: [TEXT.copyListHelp],
    Component: CopyModNamesOption,
  },
  {
    id: "createSteamCollection",
    category: "share",
    label: TEXT.createCollection,
    help: [TEXT.createCollectionHelp],
    isVisible: ({ isEpic }) => !isEpic,
    Component: CreateSteamCollectionOption,
  },
  {
    id: "importSteamCollection",
    category: "share",
    label: TEXT.importCollection,
    help: [TEXT.importCollectionHelp],
    isVisible: ({ isEpic }) => !isEpic,
    Component: ImportSteamCollectionOption,
  },
];
