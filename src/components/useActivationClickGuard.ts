import { RefObject, useEffect } from "react";

/** A press this soon after the window gained focus is the one that gave it that focus. */
const ACTIVATION_WINDOW_MS = 100;

/**
 * Keeps the click that brings the window to the front from toggling a mod: the click of such a press on a
 * mod row inside `containerRef` is cancelled. Keyboard activation is never affected.
 */
export const useActivationClickGuard = (containerRef: RefObject<HTMLElement | null>) => {
  useEffect(() => {
    // Whether the focus or the pointerdown of an activating click comes first differs between webviews,
    // so both orders are handled: not focused yet, or focused only just now.
    let isWindowFocused = document.hasFocus();
    let focusedAt = -Infinity;
    let isPressCancelled = false;
    let hasCancelledClickInSequence = false;

    const onFocus = (event: FocusEvent) => {
      isWindowFocused = true;
      focusedAt = event.timeStamp;
    };
    const onBlur = () => {
      isWindowFocused = false;
    };

    const isOnModRow = (event: Event) =>
      event.target instanceof Element &&
      !!containerRef.current?.contains(event.target) &&
      !!event.target.closest(".row-div-paddings");

    const cancel = (event: Event) => {
      event.preventDefault();
      event.stopPropagation();
    };

    const onPointerDown = (event: PointerEvent) => {
      const isActivationPress = !isWindowFocused || event.timeStamp - focusedAt < ACTIVATION_WINDOW_MS;
      isPressCancelled = event.button === 0 && isActivationPress;
      // A press focuses the window. Recording that here means a focus event that never arrives cannot
      // leave every later click cancelled.
      isWindowFocused = true;
    };

    const onClick = (event: MouseEvent) => {
      // detail 0 is a keyboard or programmatic click, which no pointer press belongs to.
      if (event.detail === 0) return;
      const isCancelled = isPressCancelled && isOnModRow(event);
      isPressCancelled = false;
      if (event.detail === 1) hasCancelledClickInSequence = false;
      if (!isCancelled) return;

      hasCancelledClickInSequence = true;
      cancel(event);
    };

    const onDoubleClick = (event: MouseEvent) => {
      if (hasCancelledClickInSequence && isOnModRow(event)) cancel(event);
    };

    // Capture on the window runs ahead of React's own listeners, the row's capture handlers included.
    window.addEventListener("focus", onFocus);
    window.addEventListener("blur", onBlur);
    window.addEventListener("pointerdown", onPointerDown, true);
    window.addEventListener("click", onClick, true);
    window.addEventListener("dblclick", onDoubleClick, true);
    return () => {
      window.removeEventListener("focus", onFocus);
      window.removeEventListener("blur", onBlur);
      window.removeEventListener("pointerdown", onPointerDown, true);
      window.removeEventListener("click", onClick, true);
      window.removeEventListener("dblclick", onDoubleClick, true);
    };
  }, [containerRef]);
};
