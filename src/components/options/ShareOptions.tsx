import React, { memo } from "react";
import { useSelector } from "react-redux";
import { setIsCreateSteamCollectionOpen, setIsImportSteamCollectionOpen } from "../../appSlice";
import { useAppDispatch } from "../../hooks";
import { useLocalizations } from "../../localizationContext";
import { useOptionsContext } from "./OptionsContext";
import { selectEnabledMods } from "./selectors";
import type { OptionDefinition, OptionSection } from "./types";

const exportModNamesToClipboard = (enabledMods: Mod[]) => {
  window.api?.exportModNamesToClipboard(enabledMods);
};

const ShareModListsOption = memo(() => {
  const localized = useLocalizations();
  const { openShareMods } = useOptionsContext();

  return (
    <div>
      <p className="mb-2 text-sm text-gray-500 dark:text-gray-400">{localized.shareModsMsg}</p>
      <div className="flex mt-2 w-full">
        <button
          className="make-tooltip-w-full inline-block px-6 py-2 bg-purple-600 text-white font-medium text-xs leading-tight rounded shadow-md hover:bg-purple-700 hover:shadow-lg focus:bg-purple-700 focus:shadow-lg focus:outline-hidden focus:ring-0 active:bg-purple-800 active:shadow-lg transition duration-150 ease-in-out m-auto w-[70%]"
          onClick={openShareMods}
        >
          <span className="uppercase">{localized.shareModLists}</span>
        </button>
      </div>
    </div>
  );
});

const CopyModNamesOption = memo(() => {
  const localized = useLocalizations();
  const enabledMods = useSelector(selectEnabledMods);

  return (
    <div>
      <p className="mt-3 text-sm text-gray-500 dark:text-gray-400">{localized.copyModNames}</p>
      <div className="flex mt-2 w-full">
        <button
          className="make-tooltip-w-full inline-block px-6 py-2 bg-purple-600 text-white font-medium text-xs leading-tight rounded shadow-md hover:bg-purple-700 hover:shadow-lg focus:bg-purple-700 focus:shadow-lg focus:outline-hidden focus:ring-0 active:bg-purple-800 active:shadow-lg transition duration-150 ease-in-out m-auto w-[70%]"
          onClick={() => exportModNamesToClipboard(enabledMods)}
        >
          <span className="uppercase">{localized.copyModList}</span>
        </button>
      </div>
    </div>
  );
});

const CreateSteamCollectionOption = memo(() => {
  const localized = useLocalizations();
  const dispatch = useAppDispatch();

  return (
    <div>
      <p className="mt-3 text-sm text-gray-500 dark:text-gray-400">{localized.createSteamCollectionMsg}</p>
      <div className="flex mt-2 w-full">
        <button
          className="make-tooltip-w-full inline-block px-6 py-2 bg-purple-600 text-white font-medium text-xs leading-tight rounded shadow-md hover:bg-purple-700 hover:shadow-lg focus:bg-purple-700 focus:shadow-lg focus:outline-hidden focus:ring-0 active:bg-purple-800 active:shadow-lg transition duration-150 ease-in-out m-auto w-[70%]"
          onClick={() => dispatch(setIsCreateSteamCollectionOpen(true))}
        >
          <span className="uppercase">{localized.createSteamCollection}</span>
        </button>
      </div>
    </div>
  );
});

const ImportSteamCollectionOption = memo(() => {
  const localized = useLocalizations();
  const dispatch = useAppDispatch();

  return (
    <div>
      <p className="mt-3 text-sm text-gray-500 dark:text-gray-400">{localized.importSteamCollectionOptionsMsg}</p>
      <div className="flex mt-2 w-full">
        <button
          className="make-tooltip-w-full inline-block px-6 py-2 bg-purple-600 text-white font-medium text-xs leading-tight rounded shadow-md hover:bg-purple-700 hover:shadow-lg focus:bg-purple-700 focus:shadow-lg focus:outline-hidden focus:ring-0 active:bg-purple-800 active:shadow-lg transition duration-150 ease-in-out m-auto w-[70%]"
          onClick={() => dispatch(setIsImportSteamCollectionOpen(true))}
        >
          <span className="uppercase">{localized.importSteamCollection}</span>
        </button>
      </div>
    </div>
  );
});

const shareMods: OptionSection = { id: "shareMods", title: { key: "shareMods" } };

export const shareOptions: OptionDefinition[] = [
  {
    id: "shareModLists",
    category: "share",
    section: shareMods,
    label: { key: "shareModLists" },
    help: [{ key: "shareModsMsg" }],
    Component: ShareModListsOption,
  },
  {
    id: "copyModNames",
    category: "share",
    section: shareMods,
    label: { key: "copyModList" },
    help: [{ key: "copyModNames" }],
    Component: CopyModNamesOption,
  },
  {
    id: "createSteamCollection",
    category: "share",
    section: shareMods,
    label: { key: "createSteamCollection" },
    help: [{ key: "createSteamCollectionMsg" }],
    isVisible: ({ isEpic }) => !isEpic,
    Component: CreateSteamCollectionOption,
  },
  {
    id: "importSteamCollection",
    category: "share",
    section: shareMods,
    label: { key: "importSteamCollection" },
    help: [{ key: "importSteamCollectionOptionsMsg" }],
    isVisible: ({ isEpic }) => !isEpic,
    Component: ImportSteamCollectionOption,
  },
];
