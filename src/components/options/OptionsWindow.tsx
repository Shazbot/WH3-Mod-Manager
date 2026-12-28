import React, { memo, useEffect, useRef, useState } from "react";
import { isEpicGame } from "../../gameFolderPaths";
import { useAppSelector } from "../../hooks";
import { useLocalizations } from "../../localizationContext";
import { gameToSupportedGameOptions } from "../../supportedGames";
import { Modal } from "../../flowbite";
import { optionCategories, visibleOptions } from "./registry";
import type { OptionCategoryId, OptionDefinition, OptionSection, OptionText } from "./types";

// Kept until the app closes.
let rememberedCategory: OptionCategoryId = "general";
const getRememberedCategory = () => rememberedCategory;
const rememberCategory = (category: OptionCategoryId) => {
  rememberedCategory = category;
};

/** Consecutive options of one section, shown under one heading. */
type Block = { key: string; section?: OptionSection; options: OptionDefinition[] };

const toBlocks = (options: OptionDefinition[]) => {
  const blocks: Block[] = [];
  for (const option of options) {
    const previous = blocks[blocks.length - 1];
    if (option.section && previous?.section?.id === option.section.id) previous.options.push(option);
    else blocks.push({ key: option.section?.id ?? option.id, section: option.section, options: [option] });
  }
  return blocks;
};

type OptionsWindowProps = { onClose: () => void };

const OptionsWindow = memo(({ onClose }: OptionsWindowProps) => {
  const localized = useLocalizations();
  const localizedByKey = localized as Record<string, string | undefined>;
  const text = ({ key, fallback }: OptionText) => localizedByKey[key] || fallback || key;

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
  const blocks = toBlocks(options.filter((option) => option.category === selected));

  const tabRefs = useRef(new Map<OptionCategoryId, HTMLButtonElement>());
  const initialCategoryRef = useRef(selected);
  useEffect(() => {
    tabRefs.current.get(initialCategoryRef.current)?.focus();
  }, []);

  const selectCategory = (category: OptionCategoryId) => {
    rememberCategory(category);
    setChosenCategory(category);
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
      size="7xl"
      position="center"
      aria-modal="true"
      aria-labelledby="options-window-title"
      // Fixed height, clear of the title bar, so switching category does not resize the window.
      explicitClasses={["h-[min(48rem,calc(100vh-3.5rem))]!"]}
    >
      <div className="flex h-full min-h-0 flex-col overflow-hidden rounded-lg text-gray-900 dark:bg-gray-800 dark:text-gray-100">
        <Modal.Header>
          <span id="options-window-title">{localized.otherOptions}</span>
        </Modal.Header>
        <div className="flex min-h-0 flex-1">
          <div
            role="tablist"
            aria-orientation="vertical"
            aria-labelledby="options-window-title"
            className="w-52 shrink-0 border-r border-gray-200 py-3 dark:border-gray-600"
          >
            {categories.map((category) => (
              <button
                key={category.id}
                ref={(element) => {
                  if (element) tabRefs.current.set(category.id, element);
                  else tabRefs.current.delete(category.id);
                }}
                type="button"
                role="tab"
                id={`options-tab-${category.id}`}
                aria-selected={category.id === selected}
                aria-controls="options-panel"
                tabIndex={category.id === selected ? 0 : -1}
                onClick={() => selectCategory(category.id)}
                onKeyDown={onTabKeyDown}
                className={
                  "block w-full border-l-4 px-4 py-2 text-left text-sm focus:outline-hidden focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-blue-500 " +
                  (category.id === selected
                    ? "border-blue-500 font-medium text-blue-600 dark:text-blue-400"
                    : "border-transparent text-gray-500 hover:text-gray-900 dark:text-gray-400 dark:hover:text-white")
                }
              >
                {text(category.label)}
              </button>
            ))}
          </div>
          <div
            key={selected}
            role="tabpanel"
            id="options-panel"
            aria-labelledby={`options-tab-${selected}`}
            tabIndex={0}
            className="min-w-0 flex-1 overflow-y-auto p-6 scrollbar scrollbar-track-gray-700 scrollbar-thumb-blue-700"
          >
            <div className="flex max-w-3xl flex-col gap-6">
              {blocks.map((block) => (
                <div key={block.key}>
                  {block.section && (
                    <>
                      <h6>{text(block.section.title)}</h6>
                      {block.section.help && (
                        <p className={block.section.helpClassName ?? "mb-4 text-sm text-gray-500 dark:text-gray-400"}>
                          {text(block.section.help)}
                        </p>
                      )}
                    </>
                  )}
                  {block.options.map((option) => (
                    <option.Component key={option.id} optionId={option.id} />
                  ))}
                </div>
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
