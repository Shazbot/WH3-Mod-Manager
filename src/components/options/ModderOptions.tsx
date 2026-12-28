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
import { useOptionsContext } from "./OptionsContext";
import { CheckboxRow, OptionButton, OptionRow } from "./OptionRow";
import { selectEnabledMods } from "./selectors";
import { useOptionText } from "./text";
import type { OptionDefinition } from "./types";

const TEXT = {
  features: { key: "featuresForModders", fallback: "Features For Modders" },
  featuresHelp: {
    key: "featuresForModdersHelp",
    fallback: "Enables features inside the Mod Manager intended for modders.",
  },
  allowDisabling: { key: "allowDisablingAlwaysEnabledMods", fallback: "Allow disabling always-enabled mods" },
  allowDisablingHelp: {
    key: "allowDisablingAlwaysEnabledModsDescription",
    fallback: "Lets you turn off mods marked as always enabled. They remain purple in the mod manager.",
  },
  compressUpload: { key: "compressModsOnUpload", fallback: "Compress mod on upload" },
  compressUploadHelp: {
    key: "compressModsOnUploadDescription",
    fallback: "Compresses the pack before updating it on the Steam Workshop and backs up the original in whmm_backups.",
  },
  prefix: { key: "prefixForModders", fallback: "Prefix For Modders" },
  prefixHelp: {
    key: "prefixForModdersDescription",
    fallback: "Use this prefix as default when auto-generating database keys and table names.",
  },
  compat: { key: "compatCheckVanillaPacks" },
  compatHelp: { key: "compatCheckVanillaPacksMsg" },
  compression: { key: "compressionAnalysis", fallback: "Compression Analysis" },
  compressionHelp: {
    key: "compressionAnalysisDescription",
    fallback: "Benchmark currently enabled Warhammer 3 mod packs and optionally compress them.",
  },
  compressionOnlyWH3: {
    key: "compressionAnalysisOnlyWH3",
    fallback: "Compression analysis is available for Warhammer 3 only.",
  },
  compressionNoMods: { key: "compressionAnalysisNoEnabledMods", fallback: "Enable at least one mod first." },
};

const FeaturesForModdersOption = memo(() => {
  const text = useOptionText();
  const dispatch = useAppDispatch();
  const isFeaturesForModdersEnabled = useAppSelector((state) => state.app.isFeaturesForModdersEnabled);

  return (
    <CheckboxRow
      id="toggleIsFeaturesForModdersEnabled"
      label={text(TEXT.features)}
      help={text(TEXT.featuresHelp)}
      checked={!!isFeaturesForModdersEnabled}
      onChange={() => {
        dispatch(toggleIsFeaturesForModdersEnabled());
        const newValue = !isFeaturesForModdersEnabled;
        window.api?.syncIsFeaturesForModdersEnabled(newValue);
      }}
    />
  );
});

const AllowDisablingAlwaysEnabledOption = memo(() => {
  const text = useOptionText();
  const dispatch = useAppDispatch();
  const canDisableAlwaysEnabledMods = useAppSelector((state) => state.app.canDisableAlwaysEnabledMods);

  return (
    <CheckboxRow
      id="allow-disabling-always-enabled-mods"
      label={text(TEXT.allowDisabling)}
      help={text(TEXT.allowDisablingHelp)}
      checked={!!canDisableAlwaysEnabledMods}
      onChange={(checked) => dispatch(setCanDisableAlwaysEnabledMods(checked))}
    />
  );
});

const CompressOnUploadOption = memo(() => {
  const text = useOptionText();
  const dispatch = useAppDispatch();
  const currentGame = useAppSelector((state) => state.app.currentGame);
  const compressModsOnUpload = useAppSelector((state) => state.app.compressModsOnUpload);

  return (
    <CheckboxRow
      id="compress-mods-on-upload"
      label={text(TEXT.compressUpload)}
      help={text(TEXT.compressUploadHelp)}
      disabled={currentGame !== "wh3"}
      checked={!!compressModsOnUpload}
      onChange={() => dispatch(toggleCompressModsOnUpload())}
    />
  );
});

const ModdersPrefixOption = memo(() => {
  const text = useOptionText();
  const dispatch = useAppDispatch();
  const moddersPrefix = useAppSelector((state) => state.app.moddersPrefix);

  return (
    <OptionRow label={text(TEXT.prefix)} help={text(TEXT.prefixHelp)} controlId="moddersPrefix" level={1}>
      <input
        id="moddersPrefix"
        type="text"
        aria-describedby="moddersPrefix-help"
        value={moddersPrefix}
        onChange={(event) => {
          dispatch(setModdersPrefix(event.target.value));
          window.api?.syncModdersPrefix(event.target.value);
        }}
        className="block w-56 max-w-full rounded-lg border border-gray-300 bg-white px-3 py-2 text-sm text-gray-900 focus:border-blue-500 focus:outline-hidden dark:border-gray-600 dark:bg-gray-700 dark:text-white"
      />
    </OptionRow>
  );
});

const CompatCheckVanillaOption = memo(() => {
  const text = useOptionText();
  const dispatch = useAppDispatch();
  const isCompatCheckingVanillaPacks = useAppSelector((state) => state.app.isCompatCheckingVanillaPacks);

  return (
    <CheckboxRow
      id="enable-compatCheckVanillaPacksMsg"
      level={1}
      label={text(TEXT.compat)}
      help={text(TEXT.compatHelp)}
      checked={!!isCompatCheckingVanillaPacks}
      onChange={() => dispatch(toggleIsCompatCheckingVanillaPacks())}
    />
  );
});

const CompressionAnalysisOption = memo(() => {
  const text = useOptionText();
  const currentGame = useAppSelector((state) => state.app.currentGame);
  const enabledMods = useSelector(selectEnabledMods);
  const { openCompressionAnalysis } = useOptionsContext();
  const unavailable =
    currentGame !== "wh3"
      ? text(TEXT.compressionOnlyWH3)
      : enabledMods.length === 0
        ? text(TEXT.compressionNoMods)
        : undefined;

  return (
    <OptionRow
      label={text(TEXT.compression)}
      help={
        <>
          <p>{text(TEXT.compressionHelp)}</p>
          {unavailable && <p className="text-amber-300">{unavailable}</p>}
        </>
      }
      helpId="option-compressionAnalysis-help"
      level={1}
    >
      <OptionButton
        disabled={!!unavailable}
        title={unavailable}
        aria-describedby="option-compressionAnalysis-help"
        onClick={openCompressionAnalysis}
      >
        {text(TEXT.compression)}
      </OptionButton>
    </OptionRow>
  );
});

export const modderOptions: OptionDefinition[] = [
  {
    id: "featuresForModders",
    category: "modders",
    label: TEXT.features,
    help: [TEXT.featuresHelp],
    Component: FeaturesForModdersOption,
  },
  {
    id: "moddersPrefix",
    category: "modders",
    parent: "featuresForModders",
    label: TEXT.prefix,
    help: [TEXT.prefixHelp],
    isVisible: ({ isModder }) => isModder,
    Component: ModdersPrefixOption,
  },
  {
    id: "compatCheckVanillaPacks",
    category: "modders",
    parent: "featuresForModders",
    label: TEXT.compat,
    help: [TEXT.compatHelp],
    isVisible: ({ isModder }) => isModder,
    Component: CompatCheckVanillaOption,
  },
  {
    id: "compressionAnalysis",
    category: "modders",
    parent: "featuresForModders",
    label: TEXT.compression,
    help: [TEXT.compressionHelp, TEXT.compressionOnlyWH3, TEXT.compressionNoMods],
    isVisible: ({ isModder }) => isModder,
    Component: CompressionAnalysisOption,
  },
  {
    id: "allowDisablingAlwaysEnabledMods",
    category: "modders",
    label: TEXT.allowDisabling,
    help: [TEXT.allowDisablingHelp],
    Component: AllowDisablingAlwaysEnabledOption,
  },
  {
    id: "compressModsOnUpload",
    category: "modders",
    label: TEXT.compressUpload,
    help: [TEXT.compressUploadHelp],
    Component: CompressOnUploadOption,
  },
];
