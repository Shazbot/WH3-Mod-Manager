import React, { useEffect, useLayoutEffect, useRef } from "react";

export type TabContextMenuItem = { label: string; onSelect: () => void };

const VIEWPORT_MARGIN_PX = 8;

/** The right-click menu of a pack or file tab, at the pointer and kept inside the window. */
const TabContextMenu = ({
  x,
  y,
  items,
  onClose,
}: {
  x: number;
  y: number;
  items: TabContextMenuItem[];
  onClose: () => void;
}) => {
  const menuRef = useRef<HTMLDivElement>(null);

  useLayoutEffect(() => {
    const menu = menuRef.current;
    if (!menu) return;
    const { width, height } = menu.getBoundingClientRect();
    menu.style.left = `${Math.max(VIEWPORT_MARGIN_PX, Math.min(x, window.innerWidth - width - VIEWPORT_MARGIN_PX))}px`;
    menu.style.top = `${Math.max(VIEWPORT_MARGIN_PX, Math.min(y, window.innerHeight - height - VIEWPORT_MARGIN_PX))}px`;
  }, [x, y]);

  useEffect(() => {
    const previouslyFocused = document.activeElement;
    menuRef.current?.querySelector("button")?.focus();

    // Captured: the grid handles presses and keys of its own.
    const closeOnPressOutside = (event: PointerEvent) => {
      if (!menuRef.current?.contains(event.target as Node)) onClose();
    };
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.stopPropagation();
        onClose();
        if (previouslyFocused instanceof HTMLElement) previouslyFocused.focus();
      } else if (event.key === "ArrowDown" || event.key === "ArrowUp") {
        event.preventDefault();
        event.stopPropagation();
        const buttons = [...(menuRef.current?.querySelectorAll("button") ?? [])];
        const step = event.key === "ArrowDown" ? 1 : -1;
        const focusedIndex = buttons.findIndex((button) => button === document.activeElement);
        buttons[(focusedIndex + step + buttons.length) % buttons.length]?.focus();
      }
    };
    document.addEventListener("pointerdown", closeOnPressOutside, true);
    document.addEventListener("keydown", handleKeyDown, true);
    return () => {
      document.removeEventListener("pointerdown", closeOnPressOutside, true);
      document.removeEventListener("keydown", handleKeyDown, true);
    };
  }, [onClose]);

  return (
    <div
      ref={menuRef}
      role="menu"
      className="fixed z-50 w-max min-w-[150px] rounded border border-gray-600 bg-gray-800 shadow-lg"
      style={{ left: x, top: y }}
      onContextMenu={(event) => event.preventDefault()}
    >
      {items.map((item) => (
        <button
          key={item.label}
          type="button"
          role="menuitem"
          onClick={() => {
            onClose();
            item.onSelect();
          }}
          className="w-full px-4 py-2 text-left text-sm text-white hover:bg-gray-700"
        >
          {item.label}
        </button>
      ))}
    </div>
  );
};

export default TabContextMenu;
