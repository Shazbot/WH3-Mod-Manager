import React from "react";
import { skillArt, skillTooltip, skillTooltipLockBar } from "./skillsViewer/skillPanelLayout";

// The game's default tooltip Appear, Stick and Hide delays. A tooltip sticks once it has been up for the stick delay,
// so the mouse can move into it, and the hide delay gives the mouse time to cross the gap.
export const tooltipAppearDelayMs = 250;
export const tooltipStickDelayMs = 700;
export const tooltipHideDelayMs = 150;
// A locked tooltip waits longer after the mouse leaves its card, so a slow or crooked move into it does not close it.
export const tooltipLockedHideDelayMs = 300;

// The lock bar's holder sits in the tooltip frame's padding box, so the bar is moved out into the frame's border.
const lockBarStyle = {
  left: skillTooltipLockBar.x - skillTooltip.frameSliceX,
  top:
    skillTooltipLockBar.holderHeight +
    skillTooltip.frameSliceY -
    skillTooltipLockBar.frameEdgeInset -
    skillTooltipLockBar.height,
  width: skillTooltipLockBar.width,
  height: skillTooltipLockBar.height,
};
const lockBarFillingStyle = {
  opacity: skillTooltipLockBar.fillingOpacity,
  filter: `brightness(${skillTooltipLockBar.fillingBrightness})`,
  animationDuration: `${tooltipStickDelayMs}ms`,
};
const lockGlowStyle = {
  top: skillTooltipLockBar.glowY,
  height: skillTooltipLockBar.glowHeight,
  maskImage: `url('${skillArt.stickyFlameMask}')`,
  maskSize: "100% 100%",
};
const lockLineStyle = { top: skillTooltipLockBar.lineY, height: 1 };

/**
 * Where to put a box holding the bar on a tooltip that has no frame border of its own: the skill tooltip's content box,
 * so the bar lands where it does there.
 */
export const tooltipLockBarInset = {
  left: skillTooltip.frameSliceX,
  right: skillTooltip.frameSliceX,
  bottom: skillTooltip.frameSliceY,
};

/** Props for TooltipLockBar. */
type TooltipLockBarProps = {
  /** Whether the tooltip has stuck, which shows the full bar. */
  isLocked: boolean;
  /** Bumped each time the stick delay starts, so the fill starts over. */
  run: number;
  /** The tooltip's width, which the bar spans less the game's insets. */
  tooltipWidth: number;
};

/**
 * Draws the game's stick_progress_bar on a tooltip's bottom edge, filling while the tooltip sticks.
 * @param props.isLocked Whether the tooltip has stuck.
 * @param props.run Bumped each time the stick delay starts.
 * @param props.tooltipWidth The tooltip's width.
 * @returns The bar.
 */
const TooltipLockBar = ({ isLocked, run, tooltipWidth }: TooltipLockBarProps) => {
  const barStyle = { ...lockBarStyle, width: tooltipWidth - (skillTooltip.width - skillTooltipLockBar.width) };
  return (
    <div className="relative" style={{ height: skillTooltipLockBar.holderHeight }}>
      <div
        key={isLocked ? "locked" : run}
        className={`absolute pointer-events-none ${isLocked ? "" : "skillTooltipLockFill"}`}
        style={isLocked ? barStyle : { ...barStyle, ...lockBarFillingStyle }}
      >
        <div className="absolute w-full skillTooltipLockGlow" style={lockGlowStyle} />
        <img className="absolute w-full" style={lockLineStyle} src={skillArt.stickyBarFill} alt="lockBar" />
      </div>
    </div>
  );
};

export default TooltipLockBar;
