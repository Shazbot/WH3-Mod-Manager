import { Tooltip } from "flowbite-react";
import React, { memo } from "react";
import { useSelector } from "react-redux";
import {
  setCanDisableAlwaysEnabledMods,
  setModdersPrefix,
  toggleCompressModsOnUpload,
  toggleIsCompatCheckingVanillaPacks,
  toggleIsFeaturesForModdersEnabled,
} from "../../appSlice";
import { useAppDispatch, useAppSelector } from "../../hooks";
import { useLocalizations } from "../../localizationContext";
import { useOptionsContext } from "./OptionsContext";
import { selectEnabledMods } from "./selectors";
import type { OptionDefinition, OptionSection } from "./types";

const FeaturesForModdersOption = memo(() => {
  const localized = useLocalizations();
  const dispatch = useAppDispatch();
  const isFeaturesForModdersEnabled = useAppSelector((state) => state.app.isFeaturesForModdersEnabled);

  return (
    <div className="flex items-center ml-1 mt-2">
      <input
        className=""
        type="checkbox"
        id="toggleIsFeaturesForModdersEnabled"
        checked={!!isFeaturesForModdersEnabled}
        onChange={() => {
          dispatch(toggleIsFeaturesForModdersEnabled());
          const newValue = !isFeaturesForModdersEnabled;
          window.api?.syncIsFeaturesForModdersEnabled(newValue);
        }}
      ></input>
      <label className="ml-2" htmlFor="toggleIsFeaturesForModdersEnabled">
        <Tooltip
          placement="bottom"
          style="light"
          content={
            <>
              <div>
                {localized.featuresForModdersHelp || "Enables features inside the Mod Manager intended for modders."}
              </div>
            </>
          }
        >
          {localized.featuresForModders || "Features For Modders"}
        </Tooltip>
      </label>
    </div>
  );
});

const AllowDisablingAlwaysEnabledOption = memo(() => {
  const localized = useLocalizations();
  const dispatch = useAppDispatch();
  const canDisableAlwaysEnabledMods = useAppSelector((state) => state.app.canDisableAlwaysEnabledMods);

  return (
    <label className="ml-1 mt-3 flex items-start cursor-pointer" htmlFor="allow-disabling-always-enabled-mods">
      <input
        className="mt-1"
        type="checkbox"
        id="allow-disabling-always-enabled-mods"
        checked={!!canDisableAlwaysEnabledMods}
        onChange={(event) => dispatch(setCanDisableAlwaysEnabledMods(event.target.checked))}
      />
      <span className="ml-3">
        <span className="block">
          {localized.allowDisablingAlwaysEnabledMods || "Allow disabling always-enabled mods"}
        </span>
        <span className="mt-1 block text-xs text-gray-400">
          {localized.allowDisablingAlwaysEnabledModsDescription ||
            "Lets you turn off mods marked as always enabled. They remain purple in the mod manager."}
        </span>
      </span>
    </label>
  );
});

const CompressOnUploadOption = memo(() => {
  const localized = useLocalizations();
  const dispatch = useAppDispatch();
  const currentGame = useAppSelector((state) => state.app.currentGame);
  const compressModsOnUpload = useAppSelector((state) => state.app.compressModsOnUpload);

  return (
    <label
      className={
        "ml-1 mt-3 flex items-start " + (currentGame === "wh3" ? "cursor-pointer" : "cursor-not-allowed opacity-50")
      }
      htmlFor="compress-mods-on-upload"
    >
      <input
        className="mt-1"
        type="checkbox"
        id="compress-mods-on-upload"
        checked={!!compressModsOnUpload}
        disabled={currentGame !== "wh3"}
        onChange={() => dispatch(toggleCompressModsOnUpload())}
      />
      <span className="ml-3">
        <span className="block">{localized.compressModsOnUpload || "Compress mod on upload"}</span>
        <span className="mt-1 block text-xs text-gray-400">
          {localized.compressModsOnUploadDescription ||
            "Compresses the pack before updating it on the Steam Workshop and backs up the original in whmm_backups."}
        </span>
      </span>
    </label>
  );
});

const ModdersPrefixOption = memo(() => {
  const localized = useLocalizations();
  const dispatch = useAppDispatch();
  const moddersPrefix = useAppSelector((state) => state.app.moddersPrefix);

  return (
    <div className="ml-7 mt-3">
      <label className="block text-sm font-medium text-gray-900 dark:text-gray-100" htmlFor="moddersPrefix">
        {localized.prefixForModders || "Prefix For Modders"}
      </label>
      <input
        id="moddersPrefix"
        type="text"
        value={moddersPrefix}
        onChange={(event) => {
          dispatch(setModdersPrefix(event.target.value));
          window.api?.syncModdersPrefix(event.target.value);
        }}
        className="mt-2 block w-full max-w-md rounded-lg border border-gray-300 bg-white px-3 py-2 text-sm text-gray-900 focus:border-blue-500 focus:outline-hidden dark:border-gray-600 dark:bg-gray-700 dark:text-white"
      />
      <p className="mt-2 max-w-md text-sm text-gray-500 dark:text-gray-400">
        {localized.prefixForModdersDescription ||
          "Use this prefix as default when auto-generating database keys and table names."}
      </p>
    </div>
  );
});

const CompatCheckVanillaOption = memo(() => {
  const localized = useLocalizations();
  const dispatch = useAppDispatch();
  const isCompatCheckingVanillaPacks = useAppSelector((state) => state.app.isCompatCheckingVanillaPacks);

  return (
    <div>
      <h6>{localized.compatCheckVanillaPacks}</h6>
      <p className="mb-3 text-sm text-gray-500 dark:text-gray-400">{localized.compatCheckVanillaPacksMsg}</p>
      <div className="flex mt-3 w-ful items-center">
        <input
          className=""
          type="checkbox"
          id="enable-compatCheckVanillaPacksMsg"
          checked={!!isCompatCheckingVanillaPacks}
          onChange={() => dispatch(toggleIsCompatCheckingVanillaPacks())}
        ></input>
        <label className="ml-2" htmlFor="enable-compatCheckVanillaPacksMsg">
          {localized.compatCheckVanillaPacks}
        </label>
      </div>
    </div>
  );
});

const CompressionAnalysisOption = memo(() => {
  const localized = useLocalizations();
  const currentGame = useAppSelector((state) => state.app.currentGame);
  const enabledMods = useSelector(selectEnabledMods);
  const { openCompressionAnalysis } = useOptionsContext();

  return (
    <div>
      <h6>{localized.compressionAnalysis || "Compression Analysis"}</h6>
      <p className="text-sm text-gray-500 dark:text-gray-400">
        {localized.compressionAnalysisDescription ||
          "Benchmark currently enabled Warhammer 3 mod packs and optionally compress them."}
      </p>
      <div className="flex mt-2 w-full">
        <button
          type="button"
          disabled={currentGame !== "wh3" || enabledMods.length === 0}
          title={
            currentGame !== "wh3"
              ? localized.compressionAnalysisOnlyWH3 || "Compression analysis is available for Warhammer 3 only."
              : enabledMods.length === 0
                ? localized.compressionAnalysisNoEnabledMods || "Enable at least one mod first."
                : undefined
          }
          className="make-tooltip-w-full inline-block px-6 py-2.5 bg-purple-600 text-white font-medium text-xs leading-tight rounded shadow-md hover:bg-purple-700 hover:shadow-lg focus:bg-purple-700 focus:shadow-lg focus:outline-hidden focus:ring-0 active:bg-purple-800 active:shadow-lg transition duration-150 ease-in-out m-auto w-[70%] disabled:cursor-not-allowed disabled:opacity-40"
          onClick={openCompressionAnalysis}
        >
          <span className="uppercase">{localized.compressionAnalysis || "Compression Analysis"}</span>
        </button>
        {(currentGame !== "wh3" || enabledMods.length === 0) && (
          <p className="mt-2 text-center text-xs text-yellow-200">
            {currentGame !== "wh3"
              ? localized.compressionAnalysisOnlyWH3 || "Compression analysis is available for Warhammer 3 only."
              : localized.compressionAnalysisNoEnabledMods || "Enable at least one mod first."}
          </p>
        )}
      </div>
    </div>
  );
});

const forModders: OptionSection = { id: "forModders", title: { key: "forModders" } };

export const modderOptions: OptionDefinition[] = [
  {
    id: "featuresForModders",
    category: "modders",
    section: forModders,
    label: { key: "featuresForModders", fallback: "Features For Modders" },
    help: [
      { key: "featuresForModdersHelp", fallback: "Enables features inside the Mod Manager intended for modders." },
    ],
    Component: FeaturesForModdersOption,
  },
  {
    id: "allowDisablingAlwaysEnabledMods",
    category: "modders",
    section: forModders,
    label: { key: "allowDisablingAlwaysEnabledMods", fallback: "Allow disabling always-enabled mods" },
    help: [
      {
        key: "allowDisablingAlwaysEnabledModsDescription",
        fallback: "Lets you turn off mods marked as always enabled. They remain purple in the mod manager.",
      },
    ],
    Component: AllowDisablingAlwaysEnabledOption,
  },
  {
    id: "compressModsOnUpload",
    category: "modders",
    section: forModders,
    label: { key: "compressModsOnUpload", fallback: "Compress mod on upload" },
    help: [
      {
        key: "compressModsOnUploadDescription",
        fallback:
          "Compresses the pack before updating it on the Steam Workshop and backs up the original in whmm_backups.",
      },
    ],
    Component: CompressOnUploadOption,
  },
  {
    id: "moddersPrefix",
    category: "modders",
    section: forModders,
    label: { key: "prefixForModders", fallback: "Prefix For Modders" },
    help: [
      {
        key: "prefixForModdersDescription",
        fallback: "Use this prefix as default when auto-generating database keys and table names.",
      },
    ],
    isVisible: ({ isModder }) => isModder,
    Component: ModdersPrefixOption,
  },
  {
    id: "compatCheckVanillaPacks",
    category: "modders",
    label: { key: "compatCheckVanillaPacks" },
    help: [{ key: "compatCheckVanillaPacksMsg" }],
    isVisible: ({ isModder }) => isModder,
    Component: CompatCheckVanillaOption,
  },
  {
    id: "compressionAnalysis",
    category: "modders",
    label: { key: "compressionAnalysis", fallback: "Compression Analysis" },
    help: [
      {
        key: "compressionAnalysisDescription",
        fallback: "Benchmark currently enabled Warhammer 3 mod packs and optionally compress them.",
      },
    ],
    isVisible: ({ isModder }) => isModder,
    Component: CompressionAnalysisOption,
  },
];
