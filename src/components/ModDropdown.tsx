import React, { memo, useRef, useLayoutEffect } from "react";
import ModDropdownOptions from "./ModDropdownOptions";

type ModDropdownProps = {
  isOpen: boolean;
  positionX: number;
  positionY: number;
  mod?: Mod;
  referenceElement: HTMLElement | undefined;
  mods: Mod[];
};

const VIEWPORT_PADDING = 8; // Padding from viewport edges
const TOP_PADDING = 28 + VIEWPORT_PADDING; // The fixed application title bar is 28px tall.

type Position = { x: number; y: number };

const clampPosition = (position: Position, menu: DOMRect): Position => ({
  x: Math.max(VIEWPORT_PADDING, Math.min(position.x, window.innerWidth - menu.width - VIEWPORT_PADDING)),
  y: Math.max(TOP_PADDING, Math.min(position.y, window.innerHeight - menu.height - VIEWPORT_PADDING)),
});

const ModDropdown = memo((props: ModDropdownProps) => {
  const modDropdownRef = useRef<HTMLDivElement>(null);

  // A newly opened menu starts at its first action, not the last menu's scroll position.
  useLayoutEffect(() => {
    if (props.isOpen && modDropdownRef.current) modDropdownRef.current.scrollTop = 0;
  }, [props.isOpen]);

  // Position using the rendered (height-capped) menu, then keep it in bounds while the row moves.
  useLayoutEffect(() => {
    const menu = modDropdownRef.current;
    if (!props.isOpen || !menu) return;

    const menuRect = menu.getBoundingClientRect();
    const positionAbove = props.positionY - menuRect.height;
    const shouldFlip = props.positionY + menuRect.height > window.innerHeight - VIEWPORT_PADDING;
    const initialPosition = clampPosition(
      { x: props.positionX, y: shouldFlip && positionAbove >= TOP_PADDING ? positionAbove : props.positionY },
      menuRect,
    );
    const initialReference = props.referenceElement?.getBoundingClientRect();

    const updatePosition = () => {
      const reference = props.referenceElement?.getBoundingClientRect();
      const position = clampPosition(
        {
          x: initialPosition.x + (reference && initialReference ? reference.left - initialReference.left : 0),
          y: initialPosition.y + (reference && initialReference ? reference.top - initialReference.top : 0),
        },
        menu.getBoundingClientRect(),
      );
      menu.style.left = `${position.x}px`;
      menu.style.top = `${position.y}px`;
    };

    updatePosition();
    // Keep the existing row tracking, including virtualized rows whose position changes without a resize event.
    const interval = props.referenceElement ? window.setInterval(updatePosition, 10) : undefined;
    window.addEventListener("resize", updatePosition);
    const observer = typeof ResizeObserver !== "undefined" ? new ResizeObserver(updatePosition) : undefined;
    observer?.observe(menu);

    return () => {
      if (interval !== undefined) window.clearInterval(interval);
      window.removeEventListener("resize", updatePosition);
      observer?.disconnect();
    };
  }, [props.isOpen, props.positionX, props.positionY, props.mod, props.referenceElement]);

  return (
    (props.mod == null && <></>) || (
      <>
        <div
          id="modDropdown"
          className={
            `${props.isOpen ? "" : "hidden"}` +
            ` fixed w-52 overflow-y-auto overscroll-contain bg-white rounded divide-y divide-gray-100 shadow-sm dark:bg-gray-700`
          }
          style={{
            maxHeight: `calc(100vh - ${TOP_PADDING + VIEWPORT_PADDING}px)`,
            maxWidth: `calc(100vw - ${2 * VIEWPORT_PADDING}px)`,
          }}
          ref={modDropdownRef}
        >
          <ModDropdownOptions mod={props.mod} mods={props.mods} isMenuOpen={props.isOpen}></ModDropdownOptions>
        </div>
      </>
    )
  );
});
export default ModDropdown;
