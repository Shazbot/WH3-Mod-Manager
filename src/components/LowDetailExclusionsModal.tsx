import React, { useId, useState } from "react";

import { clearLowDetailExcludedMods, toggleLowDetailExcludedMod } from "../appSlice";
import { Modal } from "../flowbite";
import { useAppDispatch, useAppSelector } from "../hooks";
import { useLocalizations } from "../localizationContext";

interface LowDetailExclusionsModalProps {
  isOpen: boolean;
  onClose: () => void;
}

/** The body of the dialog, mounted only while it is open. */
const LowDetailExclusionsDialog = ({ onClose }: { onClose: () => void }) => {
  const dispatch = useAppDispatch();
  const localized = useLocalizations();
  const isEnabled = useAppSelector((state) => state.app.isLowDetailAssetsEnabled);
  const excluded = useAppSelector((state) => state.app.lowDetailExcludedMods);
  const mods = useAppSelector((state) => state.app.currentPreset.mods);
  const [filter, setFilter] = useState("");
  // Fixed while the dialog is open, so that a row stays where it was ticked.
  const [initiallyExcluded] = useState(excluded);
  const idPrefix = useId();

  const humanNames = new Map(mods.map((mod) => [mod.name, mod.humanName]));
  const enabledNames = new Set(mods.filter((mod) => mod.isEnabled).map((mod) => mod.name));
  const rank = (name: string) => (initiallyExcluded.includes(name) ? 0 : enabledNames.has(name) ? 1 : 2);
  const needle = filter.trim().toLowerCase();
  // An excluded mod that is not installed is listed too, so it can be taken off the list.
  const names = [...new Set([...initiallyExcluded, ...mods.map((mod) => mod.name)])]
    .filter((name) => `${name}\n${humanNames.get(name) ?? ""}`.toLowerCase().includes(needle))
    .sort((first, second) => rank(first) - rank(second) || first.localeCompare(second));

  return (
    <Modal dismissible show onClose={onClose} size="2xl" position="center" aria-labelledby={`${idPrefix}-title`}>
      <Modal.Header>
        <span id={`${idPrefix}-title`}>{localized.lowDetailExclusionsTitle}</span>
      </Modal.Header>
      <Modal.Body style={{ maxHeight: "65vh" }}>
        <div className="space-y-3 text-sm text-gray-300">
          <p>{localized.lowDetailExclusionsPurpose}</p>
          {!isEnabled && <p className="font-medium text-yellow-300">{localized.lowDetailExclusionsOff}</p>}
          <input
            type="text"
            autoFocus
            aria-label={localized.searchMods}
            placeholder={localized.searchMods}
            className="block w-full rounded-lg border border-gray-600 bg-gray-700 p-2.5 text-sm text-white placeholder-gray-400 focus:border-blue-500 focus:ring-blue-500"
            value={filter}
            onChange={(event) => setFilter(event.target.value)}
          />
          <div className="space-y-2">
            {names.map((name) => (
              <label className="flex items-start gap-3" key={name}>
                <input
                  type="checkbox"
                  className="mt-1"
                  checked={excluded.includes(name)}
                  onChange={() => dispatch(toggleLowDetailExcludedMod(name))}
                />
                <span className="min-w-0 wrap-anywhere">
                  <span className="font-medium text-white">{name}</span>
                  {humanNames.get(name) && <span className="block text-gray-400">{humanNames.get(name)}</span>}
                </span>
              </label>
            ))}
          </div>
        </div>
      </Modal.Body>
      <Modal.Footer>
        <button
          type="button"
          className="rounded-lg bg-blue-600 px-4 py-2 text-sm font-medium text-white hover:bg-blue-700 focus:outline-hidden focus:ring-2 focus:ring-blue-400 disabled:cursor-not-allowed disabled:opacity-50"
          disabled={excluded.length === 0}
          onClick={() => dispatch(clearLowDetailExcludedMods())}
        >
          {localized.lowDetailExclusionsClear}
        </button>
        <button
          type="button"
          className="rounded-lg bg-gray-600 px-4 py-2 text-sm font-medium text-white hover:bg-gray-500 focus:outline-hidden focus:ring-2 focus:ring-gray-400"
          onClick={onClose}
        >
          {localized.close}
        </button>
      </Modal.Footer>
    </Modal>
  );
};

/** The mods "Low-detail test assets" leaves sharp. Opened from the Options drawer and from the Play button's menu. */
const LowDetailExclusionsModal = ({ isOpen, onClose }: LowDetailExclusionsModalProps) =>
  isOpen ? <LowDetailExclusionsDialog onClose={onClose} /> : null;

export default LowDetailExclusionsModal;
