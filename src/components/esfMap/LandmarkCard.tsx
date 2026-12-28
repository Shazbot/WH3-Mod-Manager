import React, { useState } from "react";
import { autoUpdate, flip, FloatingPortal, offset, shift, useFloating } from "@floating-ui/react";
import type { BuildingsTile } from "../../buildingsData/types";
import BuildingTooltip from "../buildings/BuildingTooltip";
import TooltipLockBar, { tooltipLockBarInset } from "../TooltipLockBar";

/** `BuildingTooltip`'s width. */
const CARD_WIDTH = 330;

/** The highest level of the first chain: tiles come chain by chain, each chain's levels ascending. */
export const initialLandmarkTile = (tiles: BuildingsTile[]) =>
  tiles.findLast((tile) => tile.chainKey === tiles[0]?.chainKey);

export type LandmarkCardProps = {
  /** The icon the card opens beside. */
  anchor: HTMLElement;
  tiles: BuildingsTile[];
  isLocked: boolean;
  /** Bumped each time the stick delay starts. */
  lockRun: number;
  onPointerEnter: () => void;
  onPointerLeave: () => void;
};

/**
 * The building card of a landmark, with a row of the region's building levels when it has more than one. Until it has
 * stuck the mouse passes through it.
 */
const LandmarkCard = ({ anchor, tiles, isLocked, lockRun, onPointerEnter, onPointerLeave }: LandmarkCardProps) => {
  const [selectedKey, setSelectedKey] = useState<string>();
  const { refs, floatingStyles } = useFloating({
    strategy: "fixed",
    placement: "right-start",
    elements: { reference: anchor },
    middleware: [offset(12), flip(), shift({ padding: 8, crossAxis: true })],
    whileElementsMounted: autoUpdate,
  });
  // Destructured once: React Compiler treats later reads of `refs` in render as ref reads.
  const { setFloating } = refs;
  const selected = tiles.find((tile) => tile.levelKey === selectedKey) ?? initialLandmarkTile(tiles);
  if (!selected) return null;

  return (
    <FloatingPortal>
      <div
        ref={setFloating}
        style={{ ...floatingStyles, zIndex: 60, width: CARD_WIDTH }}
        className={isLocked ? "" : "pointer-events-none"}
        role="tooltip"
        onMouseEnter={onPointerEnter}
        onMouseLeave={onPointerLeave}
        onFocus={onPointerEnter}
        onBlur={onPointerLeave}
      >
        {tiles.length > 1 && (
          <div className="mb-1 flex flex-wrap gap-1 rounded border border-gray-700 bg-gray-900 p-1">
            {tiles.map((tile) => (
              <button
                key={tile.levelKey}
                type="button"
                aria-label={tile.title}
                aria-pressed={tile.levelKey === selected.levelKey}
                title={tile.title}
                onMouseEnter={() => setSelectedKey(tile.levelKey)}
                onFocus={() => setSelectedKey(tile.levelKey)}
                onClick={() => setSelectedKey(tile.levelKey)}
                className={`flex h-8 w-8 items-center justify-center rounded border text-xs text-gray-200 ${
                  tile.levelKey === selected.levelKey
                    ? "border-blue-500 bg-blue-950/60"
                    : "border-transparent hover:border-gray-500"
                }`}
              >
                {tile.iconUrl ? (
                  <img className="h-full w-full object-contain" src={tile.iconUrl} alt="" />
                ) : (
                  tile.romanNumeral
                )}
              </button>
            ))}
          </div>
        )}
        <div className="relative">
          <BuildingTooltip tile={selected} />
          <div className="pointer-events-none absolute" style={tooltipLockBarInset}>
            <TooltipLockBar isLocked={isLocked} run={lockRun} tooltipWidth={CARD_WIDTH} />
          </div>
        </div>
      </div>
    </FloatingPortal>
  );
};

export default LandmarkCard;
