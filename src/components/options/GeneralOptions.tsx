import ISO6391 from "iso-639-1";
import React, { memo, useCallback, useMemo } from "react";
import type { ActionMeta, SingleValue } from "react-select";
import { Tooltip } from "flowbite-react";
import { toggleIsAppControlEnabled, toggleIsClosedOnPlay, toggleIsUsingEnglishLocalizations } from "../../appSlice";
import { useAppDispatch, useAppSelector } from "../../hooks";
import { useLocalizations } from "../../localizationContext";
import { rendererLanguages } from "../../rendererLocalization";
import { useOptionsContext } from "./OptionsContext";
import OptionsSelect from "./OptionsSelect";
import type { OptionDefinition } from "./types";

type OptionType = {
  value: string;
  label: string;
};

const LanguageOption = memo(() => {
  const localized = useLocalizations();
  const availableLanguages = rendererLanguages;
  const currentLanguage = useAppSelector((state) => state.app.currentLanguage);
  const languageOptions = useMemo(
    () =>
      rendererLanguages
        .map((value) => ({ value, label: ISO6391.getName(value) }))
        .toSorted((a, b) => a.label.localeCompare(b.label)),
    [],
  );

  const onLanguageChange = useCallback(
    (newValue: SingleValue<OptionType>, actionMeta: ActionMeta<OptionType>) => {
      if (!newValue) return;
      console.log(newValue.label, newValue.value, actionMeta.action);
      const language = availableLanguages.find((language) => language == newValue.value);
      if (!language) return;
      if (actionMeta.action === "select-option") {
        window.api?.requestLanguageChange(language);
      }
    },
    [availableLanguages],
  );

  return (
    <div className="flex justify-center items-center">
      <label className="" htmlFor="languageSelect">
        {localized.language}
      </label>
      <OptionsSelect
        className="ml-2"
        id="languageSelect"
        options={languageOptions}
        onChange={onLanguageChange}
        isClearable={false}
        isSearchable={false}
        value={languageOptions.find((option) => option.value === currentLanguage) ?? null}
      ></OptionsSelect>
    </div>
  );
});

const EnglishLocalizationsOption = memo(() => {
  const localized = useLocalizations();
  const dispatch = useAppDispatch();
  const isUsingEnglishLocalizations = useAppSelector((state) => state.app.isUsingEnglishLocalizations);

  return (
    <div>
      <div className="flex items-center ml-1">
        <input
          className="mt-1"
          type="checkbox"
          id="use-english-localizations"
          checked={!!isUsingEnglishLocalizations}
          onChange={() => dispatch(toggleIsUsingEnglishLocalizations())}
        ></input>
        <label className="ml-2 mt-1" htmlFor="use-english-localizations">
          {localized.useEnglishLocalizations || "Use English Localizations"}
        </label>
      </div>
      <p className="ml-1 mt-1 text-sm text-gray-500 dark:text-gray-400">
        {localized.useEnglishLocalizationsHelp ||
          "Read the game's English text even when the manager is set to another language."}
      </p>
    </div>
  );
});

const CloseOnPlayOption = memo(() => {
  const localized = useLocalizations();
  const dispatch = useAppDispatch();
  const isClosedOnPlay = useAppSelector((state) => state.app.isClosedOnPlay);

  return (
    <div className="flex items-center ml-1">
      <input
        className="mt-1"
        type="checkbox"
        id="enable-closed-on-play"
        checked={!!isClosedOnPlay}
        onChange={() => dispatch(toggleIsClosedOnPlay())}
      ></input>
      <label className="ml-2 mt-1" htmlFor="enable-closed-on-play">
        {localized.closeOnPlay}
      </label>
    </div>
  );
});

const AppControlOption = memo(() => {
  const localized = useLocalizations();
  const dispatch = useAppDispatch();
  const isAppControlEnabled = useAppSelector((state) => state.app.isAppControlEnabled);

  return (
    <div>
      <h6>{localized.appControl}</h6>
      <div className="flex items-center ml-1 mt-2">
        <input
          className=""
          type="checkbox"
          id="toggleIsAppControlEnabled"
          checked={!!isAppControlEnabled}
          onChange={() => dispatch(toggleIsAppControlEnabled())}
        ></input>
        <label className="ml-2" htmlFor="toggleIsAppControlEnabled">
          <Tooltip
            placement="bottom"
            style="light"
            content={
              <>
                <div>{localized.appControlEnabled1}</div>
                <div>{localized.appControlEnabled2}</div>
              </>
            }
          >
            {localized.appControlEnabled}
          </Tooltip>
        </label>
      </div>
    </div>
  );
});

const AboutOption = memo(() => {
  const localized = useLocalizations();
  const { openAbout } = useOptionsContext();

  return (
    <div className="flex">
      <button
        className="inline-block px-6 py-2.5 bg-purple-600 text-white font-medium text-xs leading-tight rounded shadow-md hover:bg-purple-700 hover:shadow-lg focus:bg-purple-700 focus:shadow-lg focus:outline-hidden focus:ring-0 active:bg-purple-800 active:shadow-lg transition duration-150 ease-in-out m-auto w-[50%]"
        onClick={openAbout}
      >
        <span className="uppercase">{localized.about}</span>
      </button>
    </div>
  );
});

export const generalOptions: OptionDefinition[] = [
  { id: "language", category: "general", label: { key: "language" }, help: [], Component: LanguageOption },
  {
    id: "englishLocalizations",
    category: "general",
    label: { key: "useEnglishLocalizations", fallback: "Use English Localizations" },
    help: [
      {
        key: "useEnglishLocalizationsHelp",
        fallback: "Read the game's English text even when the manager is set to another language.",
      },
    ],
    Component: EnglishLocalizationsOption,
  },
  { id: "closeOnPlay", category: "general", label: { key: "closeOnPlay" }, help: [], Component: CloseOnPlayOption },
  {
    id: "appControl",
    category: "general",
    label: { key: "appControlEnabled" },
    help: [{ key: "appControl" }, { key: "appControlEnabled1" }, { key: "appControlEnabled2" }],
    Component: AppControlOption,
  },
  { id: "about", category: "general", label: { key: "about" }, help: [], Component: AboutOption },
];
