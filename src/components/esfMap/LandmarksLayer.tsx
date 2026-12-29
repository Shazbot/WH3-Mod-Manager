import React, { useCallback, useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { FaMapMarkerAlt } from "react-icons/fa";
import type { BuildingsTile, LandmarkLevel } from "../../buildingsData/types";
import {
  tooltipAppearDelayMs,
  tooltipHideDelayMs,
  tooltipLockedHideDelayMs,
  tooltipStickDelayMs,
} from "../TooltipLockBar";
import LandmarkCard, { DockedLandmarkCard, DockedLandmarkList, type LandmarkSelection } from "./LandmarkCard";

/** A landmark's icon size on screen, whatever the zoom. */
const ICON_SIZE = 28;
/** Pointer travel that turns a press on an icon into a drag of the map. */
const DRAG_THRESHOLD = 3;

/** CSS variables the map sets while it previews a wheel zoom, undoing that scale for things of a constant size. */
export const FIXED_SIZE_PREVIEW_SCALE_X = "--fixed-size-preview-scale-x";
export const FIXED_SIZE_PREVIEW_SCALE_Y = "--fixed-size-preview-scale-y";

export type LandmarkMarker = {
  region: string;
  /** The region's centre in the laid-out map's pixels. */
  x: number;
  y: number;
  tiles: BuildingsTile[];
  levels: Record<string, LandmarkLevel>;
};

type OpenCard = { region: string; anchor: HTMLElement };

export type LandmarksLayerProps = {
  markers: LandmarkMarker[];
  iconUrl: string | undefined;
  width: number;
  height: number;
  /** The scrolling box around the map. */
  scrollerRef: React.RefObject<HTMLDivElement | null>;
  onSelect: (region: string) => void;
  /** The region whose card stays docked, until it is closed or another region is chosen. */
  pinnedRegion: string | undefined;
  onUnpin: () => void;
  /** Where the pinned region's building card and list of buildings go. */
  cardSlot: HTMLElement | null;
  listSlot: HTMLElement | null;
};

/**
 * The landmark icons over the map and the card of the one the mouse rests on: it opens after the appear delay, sticks
 * after the stick delay so the mouse can move into it, and hides after a delay once the mouse leaves. Scrolling, zooming
 * and dragging the map close it. Remount (by `key`) to close it when what is marked changes. The pinned region's card
 * and list are docked outside the map: they have none of these timers and stay while another card is hovered.
 */
const LandmarksLayer = ({
  markers,
  iconUrl,
  width,
  height,
  scrollerRef,
  onSelect,
  pinnedRegion,
  onUnpin,
  cardSlot,
  listSlot,
}: LandmarksLayerProps) => {
  /** What was chosen in each region's card, kept while another region's is shown. */
  const [selectionByRegion, setSelectionByRegion] = useState<Record<string, LandmarkSelection>>({});
  const [card, setCard] = useState<OpenCard>();
  const [isLocked, setIsLocked] = useState(false);
  const [lockRun, setLockRun] = useState(0);
  const openTimer = useRef<ReturnType<typeof setTimeout>>(undefined);
  const lockTimer = useRef<ReturnType<typeof setTimeout>>(undefined);
  const hideTimer = useRef<ReturnType<typeof setTimeout>>(undefined);
  const dragRef = useRef<{
    pointerId: number;
    startX: number;
    startY: number;
    scrollLeft: number;
    scrollTop: number;
    hasMoved: boolean;
  }>(undefined);
  const suppressClickRef = useRef(false);

  const clearTimers = useCallback(() => {
    clearTimeout(openTimer.current);
    clearTimeout(lockTimer.current);
    clearTimeout(hideTimer.current);
  }, []);
  const close = useCallback(() => {
    clearTimers();
    setCard(undefined);
    setIsLocked(false);
  }, [clearTimers]);
  useEffect(() => clearTimers, [clearTimers]);

  const startStickDelay = () => {
    setLockRun((run) => run + 1);
    clearTimeout(lockTimer.current);
    lockTimer.current = setTimeout(() => setIsLocked(true), tooltipStickDelayMs);
  };
  const enterIcon = (region: string, anchor: HTMLElement) => {
    clearTimeout(openTimer.current);
    if (region === pinnedRegion) return;
    if (card?.region === region) {
      clearTimeout(hideTimer.current);
      if (!isLocked) startStickDelay();
      return;
    }
    openTimer.current = setTimeout(() => {
      clearTimeout(hideTimer.current);
      setCard({ region, anchor });
      setIsLocked(false);
      startStickDelay();
    }, tooltipAppearDelayMs);
  };
  const hideAfter = (delayMs: number) => {
    clearTimeout(hideTimer.current);
    hideTimer.current = setTimeout(close, delayMs);
  };
  const leaveIcon = () => {
    clearTimeout(openTimer.current);
    if (!card) return;
    if (!isLocked) clearTimeout(lockTimer.current);
    hideAfter(isLocked ? tooltipLockedHideDelayMs : tooltipHideDelayMs);
  };
  const enterCard = () => {
    if (isLocked) clearTimeout(hideTimer.current);
  };
  const leaveCard = () => {
    if (isLocked) hideAfter(tooltipHideDelayMs);
  };

  useEffect(() => {
    const scroller = scrollerRef.current;
    if (!scroller) return;
    // A press on an icon only closes the card once it turns into a drag.
    const onPointerDown = (event: PointerEvent) => {
      if (!(event.target as Element).closest("[data-landmark-icon]")) close();
    };
    // Escape closes a hovered card first, then the docked one.
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      close();
      if (!card) onUnpin();
    };
    scroller.addEventListener("wheel", close, { passive: true });
    scroller.addEventListener("scroll", close, { passive: true });
    scroller.addEventListener("pointerdown", onPointerDown);
    window.addEventListener("keydown", onKeyDown);
    return () => {
      scroller.removeEventListener("wheel", close);
      scroller.removeEventListener("scroll", close);
      scroller.removeEventListener("pointerdown", onPointerDown);
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [card, close, onUnpin, scrollerRef]);
  // The zoom buttons move the icons without a wheel or scroll event.
  useEffect(() => close, [close, height, width]);

  const beginDrag = (event: React.PointerEvent<HTMLButtonElement>) => {
    const scroller = scrollerRef.current;
    suppressClickRef.current = false;
    if (event.button !== 0 || !scroller) return;
    dragRef.current = {
      pointerId: event.pointerId,
      startX: event.clientX,
      startY: event.clientY,
      scrollLeft: scroller.scrollLeft,
      scrollTop: scroller.scrollTop,
      hasMoved: false,
    };
  };
  const moveDrag = (event: React.PointerEvent<HTMLButtonElement>) => {
    const drag = dragRef.current;
    const scroller = scrollerRef.current;
    if (!drag || drag.pointerId !== event.pointerId || !scroller) return;
    const deltaX = event.clientX - drag.startX;
    const deltaY = event.clientY - drag.startY;
    if (!drag.hasMoved) {
      if (Math.hypot(deltaX, deltaY) <= DRAG_THRESHOLD) return;
      drag.hasMoved = true;
      suppressClickRef.current = true;
      event.currentTarget.setPointerCapture(event.pointerId);
      close();
    }
    scroller.scrollLeft = drag.scrollLeft - deltaX;
    scroller.scrollTop = drag.scrollTop - deltaY;
  };
  const endDrag = () => {
    dragRef.current = undefined;
  };

  const hoveredMarker = card && markers.find((marker) => marker.region === card.region);
  const pinnedMarker = markers.find((marker) => marker.region === pinnedRegion);
  const cardDataOf = ({ region, tiles, levels }: LandmarkMarker) => ({
    tiles,
    levels,
    selection: selectionByRegion[region] ?? {},
    onSelect: (selection: LandmarkSelection) =>
      setSelectionByRegion((previous) => ({ ...previous, [region]: selection })),
  });

  return (
    <div className="pointer-events-none absolute left-0 top-0 z-20" style={{ width, height }}>
      {markers.map((marker) => (
        <button
          key={marker.region}
          type="button"
          data-landmark-icon=""
          aria-label={marker.region}
          onMouseEnter={(event) => enterIcon(marker.region, event.currentTarget)}
          onMouseLeave={leaveIcon}
          onFocus={(event) => enterIcon(marker.region, event.currentTarget)}
          onBlur={leaveIcon}
          onPointerDown={beginDrag}
          onPointerMove={moveDrag}
          onPointerUp={endDrag}
          onPointerCancel={endDrag}
          onClick={() => {
            if (!suppressClickRef.current) {
              // The docked card takes over from the hovered one.
              close();
              onSelect(marker.region);
            }
            suppressClickRef.current = false;
          }}
          className="pointer-events-auto absolute flex touch-none select-none items-center justify-center"
          style={{
            left: marker.x,
            top: marker.y,
            width: ICON_SIZE,
            height: ICON_SIZE,
            transform: `translate(-50%, -50%) scale(var(${FIXED_SIZE_PREVIEW_SCALE_X}, 1), var(${FIXED_SIZE_PREVIEW_SCALE_Y}, 1))`,
            filter: "drop-shadow(0 0 2px rgba(0, 0, 0, 0.8))",
          }}
        >
          {iconUrl ? (
            <img src={iconUrl} alt="" draggable={false} className="h-full w-full object-contain" />
          ) : (
            <FaMapMarkerAlt size={ICON_SIZE * 0.8} className="text-yellow-300" />
          )}
        </button>
      ))}
      {card && hoveredMarker && (
        <LandmarkCard
          key={card.region}
          anchor={card.anchor}
          {...cardDataOf(hoveredMarker)}
          isLocked={isLocked}
          lockRun={lockRun}
          onPointerEnter={enterCard}
          onPointerLeave={leaveCard}
        />
      )}
      {pinnedMarker &&
        cardSlot &&
        createPortal(
          <DockedLandmarkCard key={pinnedMarker.region} {...cardDataOf(pinnedMarker)} onClose={onUnpin} />,
          cardSlot,
        )}
      {pinnedMarker &&
        listSlot &&
        createPortal(<DockedLandmarkList key={pinnedMarker.region} {...cardDataOf(pinnedMarker)} />, listSlot)}
    </div>
  );
};

export default LandmarksLayer;
