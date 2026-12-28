import React, { memo } from "react";
import { useSelector } from "react-redux";
import { setIsCreateSteamCollectionOpen, setIsImportSteamCollectionOpen } from "../../appSlice";
import { useAppDispatch } from "../../hooks";
import { useOptionsContext } from "./OptionsContext";
import { OptionButton, OptionRow } from "./OptionRow";
import { selectEnabledMods } from "./selectors";
import { useOptionText } from "./text";
import type { OptionDefinition, OptionText } from "./types";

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

/** A row whose one button is named like the option. */
const ShareRow = memo(
  ({ id, label, help, onClick }: { id: string; label: OptionText; help: OptionText; onClick: () => void }) => {
    const text = useOptionText();

    return (
      <OptionRow label={text(label)} help={text(help)} helpId={`option-${id}-help`}>
        <OptionButton aria-describedby={`option-${id}-help`} onClick={onClick}>
          {text(label)}
        </OptionButton>
      </OptionRow>
    );
  },
);

const ShareModListsOption = memo(() => {
  const { openShareMods } = useOptionsContext();

  return <ShareRow id="shareModLists" label={TEXT.shareLists} help={TEXT.shareListsHelp} onClick={openShareMods} />;
});

const CopyModNamesOption = memo(() => {
  const enabledMods = useSelector(selectEnabledMods);

  return (
    <ShareRow
      id="copyModNames"
      label={TEXT.copyList}
      help={TEXT.copyListHelp}
      onClick={() => exportModNamesToClipboard(enabledMods)}
    />
  );
});

const CreateSteamCollectionOption = memo(() => {
  const dispatch = useAppDispatch();

  return (
    <ShareRow
      id="createSteamCollection"
      label={TEXT.createCollection}
      help={TEXT.createCollectionHelp}
      onClick={() => dispatch(setIsCreateSteamCollectionOpen(true))}
    />
  );
});

const ImportSteamCollectionOption = memo(() => {
  const dispatch = useAppDispatch();

  return (
    <ShareRow
      id="importSteamCollection"
      label={TEXT.importCollection}
      help={TEXT.importCollectionHelp}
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
