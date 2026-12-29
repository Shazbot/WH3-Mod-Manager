import React, { useId } from "react";

import { enableAllGameOptimizations, toggleGameOptimization } from "../appSlice";
import { Modal } from "../flowbite";
import { gameOptimizationGroups, gameOptimizations } from "../gameOptimizations";
import { useAppDispatch, useAppSelector } from "../hooks";
import { useLocalizations } from "../localizationContext";
import PortalTooltip from "./SidebarTooltip";

interface GameOptimizationsModalProps {
  isOpen: boolean;
  onClose: () => void;
}

/** The body of the dialog, mounted only while it is open. */
const GameOptimizationsDialog = ({ onClose }: { onClose: () => void }) => {
  const dispatch = useAppDispatch();
  const localized = useLocalizations();
  const isEnabled = useAppSelector((state) => state.app.isGameOptimizationsEnabled);
  const disabled = useAppSelector((state) => state.app.disabledGameOptimizations);
  const enabled = useAppSelector((state) => state.app.enabledGameOptimizations);
  const idPrefix = useId();
  const isNothingOff = !gameOptimizations.some(({ id }) => disabled.includes(id));

  return (
    <Modal dismissible show onClose={onClose} size="2xl" position="center" aria-labelledby={`${idPrefix}-title`}>
      <Modal.Header>
        <span id={`${idPrefix}-title`}>{localized.gameOptimizationsTitle}</span>
      </Modal.Header>
      <Modal.Body style={{ maxHeight: "65vh" }}>
        <div className="space-y-3 text-sm text-gray-300">
          <p>{localized.gameOptimizationsPurpose}</p>
          <p className="text-gray-400">{localized.gameOptimizationsNote}</p>
          {!isEnabled && <p className="font-medium text-yellow-300">{localized.gameOptimizationsOff}</p>}
          {gameOptimizationGroups.map(({ group, title }) => (
            <fieldset key={group}>
              <legend className="mb-2 text-base font-medium text-white">{localized[title]}</legend>
              <div className="space-y-3">
                {gameOptimizations
                  .filter((optimization) => optimization.group === group)
                  .map(({ id, label, description, gain, caveat, caveatTooltip, offByDefault, replacedBy }) => {
                    const isReplaced = !!replacedBy && enabled.includes(replacedBy.id);
                    const dimmed = isReplaced ? "opacity-50" : "";
                    return (
                      <div className="flex items-start gap-3" key={id}>
                        <input
                          type="checkbox"
                          id={`${idPrefix}-${id}`}
                          className="mt-1 disabled:cursor-not-allowed disabled:opacity-50"
                          aria-describedby={`${idPrefix}-${id}-description`}
                          checked={!isReplaced && (offByDefault ? enabled.includes(id) : !disabled.includes(id))}
                          disabled={isReplaced}
                          onChange={() => dispatch(toggleGameOptimization(id))}
                        />
                        <div>
                          <label className={`font-medium text-white ${dimmed}`} htmlFor={`${idPrefix}-${id}`}>
                            {localized[label]}
                          </label>
                          <div id={`${idPrefix}-${id}-description`}>
                            {isReplaced && <p className="text-yellow-300">{localized[replacedBy.note]}</p>}
                            <div className={dimmed}>
                              <p>{localized[description]}</p>
                              <p className="text-gray-400">{localized[gain]}</p>
                              {caveat && !caveatTooltip && <p className="text-yellow-300">{localized[caveat]}</p>}
                              {caveat && caveatTooltip && (
                                <PortalTooltip content={<p className="max-w-xs">{localized[caveatTooltip]}</p>}>
                                  <span
                                    tabIndex={0}
                                    className="cursor-help text-yellow-300 underline decoration-dotted underline-offset-2 focus:outline-hidden focus-visible:ring-1 focus-visible:ring-blue-400"
                                  >
                                    {localized[caveat]}
                                  </span>
                                </PortalTooltip>
                              )}
                            </div>
                          </div>
                        </div>
                      </div>
                    );
                  })}
              </div>
            </fieldset>
          ))}
        </div>
      </Modal.Body>
      <Modal.Footer>
        <button
          type="button"
          className="rounded-lg bg-blue-600 px-4 py-2 text-sm font-medium text-white hover:bg-blue-700 focus:outline-hidden focus:ring-2 focus:ring-blue-400 disabled:cursor-not-allowed disabled:opacity-50"
          disabled={isNothingOff}
          onClick={() => dispatch(enableAllGameOptimizations())}
        >
          {localized.gameOptimizationsEnableAll}
        </button>
        <button
          type="button"
          autoFocus
          className="rounded-lg bg-gray-600 px-4 py-2 text-sm font-medium text-white hover:bg-gray-500 focus:outline-hidden focus:ring-2 focus:ring-gray-400"
          onClick={onClose}
        >
          {localized.close}
        </button>
      </Modal.Footer>
    </Modal>
  );
};

/** Which parts "Optimize game" uses. Opened from the Options drawer and from the Play button's menu. */
const GameOptimizationsModal = ({ isOpen, onClose }: GameOptimizationsModalProps) =>
  isOpen ? <GameOptimizationsDialog onClose={onClose} /> : null;

export default GameOptimizationsModal;
