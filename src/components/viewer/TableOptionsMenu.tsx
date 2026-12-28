import React, { useContext, useEffect, useId, useRef, useState } from "react";
import localizationContext from "../../localizationContext";

/**
 * The table's display options, which are set once and kept: a button at the end of the bottom bar that opens a panel
 * above it. The button keeps to the right edge, also on a wrapped line, so that the panel never leaves the pane.
 */
const TableOptionsMenu = ({ children }: { children: React.ReactNode }) => {
  const localized: Record<string, string> = useContext(localizationContext);
  const [isOpen, setIsOpen] = useState(false);
  const rootRef = useRef<HTMLDivElement>(null);
  const buttonRef = useRef<HTMLButtonElement>(null);
  const panelId = useId();
  const label = localized.options || "Options";

  useEffect(() => {
    if (!isOpen) return;

    // Captured: the grid handles presses and keys of its own.
    const closeOnPressOutside = (event: PointerEvent) => {
      if (!rootRef.current?.contains(event.target as Node)) setIsOpen(false);
    };
    const closeOnEscape = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      event.stopPropagation();
      setIsOpen(false);
      buttonRef.current?.focus();
    };
    document.addEventListener("pointerdown", closeOnPressOutside, true);
    document.addEventListener("keydown", closeOnEscape, true);
    return () => {
      document.removeEventListener("pointerdown", closeOnPressOutside, true);
      document.removeEventListener("keydown", closeOnEscape, true);
    };
  }, [isOpen]);

  return (
    <div ref={rootRef} className="relative ml-auto">
      <button
        ref={buttonRef}
        type="button"
        onClick={() => setIsOpen((wasOpen) => !wasOpen)}
        aria-expanded={isOpen}
        aria-controls={isOpen ? panelId : undefined}
        className={
          "px-2 py-1 text-sm rounded border border-gray-600 text-gray-200 hover:bg-gray-600 " +
          (isOpen ? "bg-gray-600" : "bg-gray-700")
        }
      >
        {label}
      </button>
      {isOpen && (
        <div
          id={panelId}
          role="group"
          aria-label={label}
          className="absolute bottom-full right-0 z-50 mb-2 flex w-max max-w-80 flex-col gap-1 rounded border border-gray-600 bg-gray-800 p-2 text-sm text-gray-200 shadow-lg"
        >
          {children}
        </div>
      )}
    </div>
  );
};

/** One on/off option of the panel. */
export const TableOptionCheckbox = ({
  label,
  title,
  note,
  checked,
  disabled = false,
  isSubOption = false,
  onChange,
}: {
  label: string;
  title: string;
  /** Shown under the label: why the option changes nothing in this table. */
  note?: string;
  checked: boolean;
  disabled?: boolean;
  isSubOption?: boolean;
  onChange: (checked: boolean) => void;
}) => (
  <label
    title={title}
    className={
      `flex items-center gap-2 rounded py-1 pr-2 ${isSubOption ? "pl-8" : "pl-2"} ` +
      (disabled ? "cursor-not-allowed opacity-50" : "cursor-pointer hover:bg-gray-700")
    }
  >
    <input type="checkbox" checked={checked} disabled={disabled} onChange={(event) => onChange(event.target.checked)} />
    <span>
      {label}
      {note && <span className="block text-xs text-gray-400">{note}</span>}
    </span>
  </label>
);

export default TableOptionsMenu;
