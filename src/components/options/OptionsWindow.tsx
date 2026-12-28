import React, { memo, useEffect, useRef, useState } from "react";
import { HiOutlineX } from "react-icons/hi";
import { isEpicGame } from "../../gameFolderPaths";
import { useAppSelector } from "../../hooks";
import { useLocalizations } from "../../localizationContext";
import { gameToSupportedGameOptions } from "../../supportedGames";
import { Modal } from "../../flowbite";
import { OptionGroup, OptionHeading } from "./OptionRow";
import { optionCategories, visibleOptions } from "./registry";
import { searchOptions } from "./search";
import { useOptionText } from "./text";
import type { OptionCategoryId, OptionDefinition, OptionSection } from "./types";

// Kept until the app closes.
let rememberedCategory: OptionCategoryId = "general";
const getRememberedCategory = () => rememberedCategory;
const rememberCategory = (category: OptionCategoryId) => {
  rememberedCategory = category;
};

/** Consecutive options of one section, shown under one heading, or an option with its sub-options. */
type Block = { key: string; section?: OptionSection; options: OptionDefinition[] };

const toBlocks = (options: OptionDefinition[]) => {
  const blocks: Block[] = [];
  for (const option of options) {
    const previous = blocks[blocks.length - 1];
    const isInSection = option.section && previous?.section?.id === option.section.id;
    const isSubOption = option.parent && previous?.options.some((other) => other.id === option.parent);
    if (previous && (isInSection || isSubOption)) previous.options.push(option);
    else blocks.push({ key: option.section?.id ?? option.id, section: option.section, options: [option] });
  }
  return blocks;
};

const TEXT = {
  search: { key: "optionsSearch", fallback: "Search options" },
  noResults: { key: "optionsNoResults", fallback: "No options match your search." },
  close: { key: "close", fallback: "Close" },
};

// A line between blocks, so what belongs together reads as one.
const blockListClassName = "divide-y divide-gray-200 dark:divide-gray-700";

const OptionBlocks = memo(({ options }: { options: OptionDefinition[] }) => {
  const text = useOptionText();

  return (
    <>
      {toBlocks(options).map((block) => {
        const rows = block.options.map((option) => <option.Component key={option.id} optionId={option.id} />);
        return (
          <div key={block.key} className="py-5 first:pt-0 last:pb-0">
            {block.section ? (
              <>
                <OptionHeading
                  title={text(block.section.title)}
                  help={block.section.help && <p className={block.section.helpClassName}>{text(block.section.help)}</p>}
                />
                <OptionGroup>{rows}</OptionGroup>
              </>
            ) : (
              rows
            )}
          </div>
        );
      })}
    </>
  );
});
OptionBlocks.displayName = "OptionBlocks";

type OptionsWindowProps = { onClose: () => void };

const OptionsWindow = memo(({ onClose }: OptionsWindowProps) => {
  const localized = useLocalizations();
  const localizedByKey = localized as unknown as Record<string, string | undefined>;
  const text = useOptionText();

  const appFolderPaths = useAppSelector((state) => state.app.appFolderPaths);
  const currentGame = useAppSelector((state) => state.app.currentGame);
  const isModder = useAppSelector((state) => state.app.isFeaturesForModdersEnabled);
  const isDualModListLayoutEnabled = useAppSelector((state) => state.app.isDualModListLayoutEnabled);
  const options = visibleOptions({
    isEpic: isEpicGame(appFolderPaths),
    isModder,
    isDualModListLayoutEnabled,
    gameOptions: gameToSupportedGameOptions[currentGame],
  });
  // A game without launch options has no launch category.
  const categories = optionCategories.filter((category) => options.some((option) => option.category === category.id));

  const [chosenCategory, setChosenCategory] = useState<OptionCategoryId>(getRememberedCategory);
  const selected = categories.some((category) => category.id === chosenCategory) ? chosenCategory : categories[0].id;

  const [query, setQuery] = useState("");
  const isSearching = query.trim() !== "";
  const results = isSearching
    ? searchOptions(
        options,
        query,
        localizedByKey,
        (option) => optionCategories.find((category) => category.id === option.category)!.label,
      )
    : [];

  const searchRef = useRef<HTMLInputElement>(null);
  const tabRefs = useRef(new Map<OptionCategoryId, HTMLButtonElement>());
  useEffect(() => {
    searchRef.current?.focus();
  }, []);

  const selectCategory = (category: OptionCategoryId) => {
    rememberCategory(category);
    setChosenCategory(category);
    setQuery("");
  };

  const onEscape = () => {
    if (!query) {
      onClose();
      return;
    }
    setQuery("");
    searchRef.current?.focus();
  };

  const onTabKeyDown = (event: React.KeyboardEvent) => {
    const index = categories.findIndex((category) => category.id === selected);
    const targets: Record<string, number> = {
      ArrowUp: (index + categories.length - 1) % categories.length,
      ArrowDown: (index + 1) % categories.length,
      Home: 0,
      End: categories.length - 1,
    };
    const target = targets[event.key];
    if (target === undefined) return;
    event.preventDefault();
    const category = categories[target].id;
    selectCategory(category);
    tabRefs.current.get(category)?.focus();
  };

  return (
    <Modal
      show
      dismissible
      onClose={onClose}
      onEscape={onEscape}
      size="5xl"
      position="center"
      aria-modal="true"
      aria-labelledby="options-window-title"
      // Fixed height, clear of the title bar, so switching category does not resize the window.
      // The left padding keeps it clear of the navigation rail, which is drawn above modals.
      explicitClasses={["h-[min(48rem,calc(100vh-3.5rem))]!", "pl-18!"]}
    >
      <div className="flex h-full min-h-0 flex-col overflow-hidden rounded-lg text-gray-900 dark:bg-gray-800 dark:text-gray-100">
        <div className="flex items-center gap-3 border-b border-gray-200 p-4 dark:border-gray-600">
          <h3 id="options-window-title" className="shrink-0 text-xl font-medium">
            {localized.otherOptions}
          </h3>
          <input
            ref={searchRef}
            type="search"
            aria-label={text(TEXT.search)}
            placeholder={text(TEXT.search)}
            value={query}
            onChange={(event) => setQuery(event.target.value)}
            className="ml-auto block w-full min-w-0 max-w-sm rounded-lg border border-gray-300 bg-white p-2 text-base text-gray-900 focus:border-blue-500 focus:outline-hidden dark:border-gray-600 dark:bg-gray-700 dark:text-white"
          />
          <button
            type="button"
            aria-label={text(TEXT.close)}
            className="shrink-0 rounded-lg p-1.5 text-gray-400 hover:bg-gray-200 hover:text-gray-900 focus:outline-hidden focus:ring-2 focus:ring-blue-500 dark:hover:bg-gray-600 dark:hover:text-white"
            onClick={onClose}
          >
            <HiOutlineX aria-hidden className="h-5 w-5" />
          </button>
        </div>
        <div className="flex min-h-0 flex-1">
          <div
            role="tablist"
            aria-orientation="vertical"
            aria-labelledby="options-window-title"
            className="w-40 shrink-0 overflow-y-auto border-r border-gray-200 py-3 md:w-52 dark:border-gray-600"
          >
            {categories.map((category) => {
              const isCurrent = category.id === selected;
              // Search results are not the panel of a category, so no tab is selected while they show.
              const isSelected = isCurrent && !isSearching;
              return (
                <button
                  key={category.id}
                  ref={(element) => {
                    if (element) tabRefs.current.set(category.id, element);
                    else tabRefs.current.delete(category.id);
                  }}
                  type="button"
                  role="tab"
                  id={`options-tab-${category.id}`}
                  aria-selected={isSelected}
                  aria-controls={isSearching ? undefined : "options-panel"}
                  tabIndex={isCurrent ? 0 : -1}
                  onClick={() => selectCategory(category.id)}
                  onKeyDown={onTabKeyDown}
                  className={
                    "block w-full border-l-4 px-4 py-2 text-left text-base focus:outline-hidden focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-blue-500 " +
                    (isSelected
                      ? "border-blue-500 font-medium text-blue-600 dark:text-blue-400"
                      : "border-transparent text-gray-500 hover:text-gray-900 dark:text-gray-400 dark:hover:text-white")
                  }
                >
                  {text(category.label)}
                </button>
              );
            })}
          </div>
          <div
            key={isSearching ? "search" : selected}
            role={isSearching ? "region" : "tabpanel"}
            id={isSearching ? "options-results" : "options-panel"}
            aria-label={isSearching ? text(TEXT.search) : undefined}
            aria-labelledby={isSearching ? undefined : `options-tab-${selected}`}
            tabIndex={0}
            className="min-w-0 flex-1 overflow-y-auto overflow-x-hidden p-4 md:p-6 scrollbar scrollbar-track-gray-700 scrollbar-thumb-blue-700"
          >
            <div
              className={
                // About is a short page rather than a list, so it sits in the middle of the pane.
                "flex flex-col gap-8" + (selected === "about" && !isSearching ? " min-h-full justify-center" : "")
              }
            >
              {!isSearching && (
                <div className={blockListClassName}>
                  <OptionBlocks options={options.filter((option) => option.category === selected)} />
                </div>
              )}
              {isSearching && results.length === 0 && (
                <p role="status" className="text-base text-gray-500 dark:text-gray-400">
                  {text(TEXT.noResults)}
                </p>
              )}
              {isSearching &&
                categories
                  .filter((category) => results.some((option) => option.category === category.id))
                  .map((category) => (
                    <section key={category.id} aria-labelledby={`options-results-${category.id}`}>
                      <h4
                        id={`options-results-${category.id}`}
                        className="mb-3 border-b border-gray-200 pb-1 text-lg font-semibold text-blue-600 dark:border-gray-600 dark:text-blue-400"
                      >
                        {text(category.label)}
                      </h4>
                      <div className={blockListClassName}>
                        <OptionBlocks options={results.filter((option) => option.category === category.id)} />
                      </div>
                    </section>
                  ))}
            </div>
          </div>
        </div>
      </div>
    </Modal>
  );
});
OptionsWindow.displayName = "OptionsWindow";

export default OptionsWindow;
