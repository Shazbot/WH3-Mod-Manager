import ISO6391 from "iso-639-1";
import React, { memo, useCallback, useMemo } from "react";
import type { ActionMeta, SingleValue } from "react-select";
import { toggleIsAppControlEnabled, toggleIsClosedOnPlay, toggleIsUsingEnglishLocalizations } from "../../appSlice";
import { useAppDispatch, useAppSelector } from "../../hooks";
import { rendererLanguages } from "../../rendererLocalization";
import { useOptionsContext } from "./OptionsContext";
import OptionsSelect from "./OptionsSelect";
import { CheckboxRow, OptionButton, OptionHeading, OptionRow } from "./OptionRow";
import { useOptionText } from "./text";
import type { OptionDefinition } from "./types";

const TEXT = {
  language: { key: "language" },
  englishLocalizations: { key: "useEnglishLocalizations", fallback: "Use English Localizations" },
  englishLocalizationsHelp: {
    key: "useEnglishLocalizationsHelp",
    fallback: "Read the game's English text even when the manager is set to another language.",
  },
  closeOnPlay: { key: "closeOnPlay" },
  appControl: { key: "appControl" },
  appControlEnabled: { key: "appControlEnabled" },
  appControlEnabled1: { key: "appControlEnabled1" },
  appControlEnabled2: { key: "appControlEnabled2" },
  about: { key: "about" },
};

type OptionType = {
  value: string;
  label: string;
};

const LanguageOption = memo(() => {
  const text = useOptionText();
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
    <OptionRow label={text(TEXT.language)} controlId="languageSelectInput">
      <OptionsSelect
        className="w-56"
        id="languageSelect"
        inputId="languageSelectInput"
        options={languageOptions}
        onChange={onLanguageChange}
        isClearable={false}
        isSearchable={false}
        value={languageOptions.find((option) => option.value === currentLanguage) ?? null}
      ></OptionsSelect>
    </OptionRow>
  );
});

const EnglishLocalizationsOption = memo(() => {
  const text = useOptionText();
  const dispatch = useAppDispatch();
  const isUsingEnglishLocalizations = useAppSelector((state) => state.app.isUsingEnglishLocalizations);

  return (
    <CheckboxRow
      id="use-english-localizations"
      label={text(TEXT.englishLocalizations)}
      help={text(TEXT.englishLocalizationsHelp)}
      checked={!!isUsingEnglishLocalizations}
      onChange={() => dispatch(toggleIsUsingEnglishLocalizations())}
    />
  );
});

const CloseOnPlayOption = memo(() => {
  const text = useOptionText();
  const dispatch = useAppDispatch();
  const isClosedOnPlay = useAppSelector((state) => state.app.isClosedOnPlay);

  return (
    <CheckboxRow
      id="enable-closed-on-play"
      label={text(TEXT.closeOnPlay)}
      checked={!!isClosedOnPlay}
      onChange={() => dispatch(toggleIsClosedOnPlay())}
    />
  );
});

const AppControlOption = memo(() => {
  const text = useOptionText();
  const dispatch = useAppDispatch();
  const isAppControlEnabled = useAppSelector((state) => state.app.isAppControlEnabled);

  return (
    <div>
      <OptionHeading title={text(TEXT.appControl)} />
      <CheckboxRow
        id="toggleIsAppControlEnabled"
        label={text(TEXT.appControlEnabled)}
        help={`${text(TEXT.appControlEnabled1)} ${text(TEXT.appControlEnabled2)}`}
        checked={!!isAppControlEnabled}
        onChange={() => dispatch(toggleIsAppControlEnabled())}
      />
    </div>
  );
});

const AboutOption = memo(() => {
  const text = useOptionText();
  const { openAbout } = useOptionsContext();

  return (
    <OptionRow label={text(TEXT.about)}>
      <OptionButton onClick={openAbout}>{text(TEXT.about)}</OptionButton>
    </OptionRow>
  );
});

export const generalOptions: OptionDefinition[] = [
  { id: "language", category: "general", label: TEXT.language, help: [], Component: LanguageOption },
  {
    id: "englishLocalizations",
    category: "general",
    label: TEXT.englishLocalizations,
    help: [TEXT.englishLocalizationsHelp],
    Component: EnglishLocalizationsOption,
  },
  { id: "closeOnPlay", category: "general", label: TEXT.closeOnPlay, help: [], Component: CloseOnPlayOption },
  {
    id: "appControl",
    category: "general",
    label: TEXT.appControlEnabled,
    help: [TEXT.appControl, TEXT.appControlEnabled1, TEXT.appControlEnabled2],
    Component: AppControlOption,
  },
  { id: "about", category: "general", label: TEXT.about, help: [], Component: AboutOption },
];
