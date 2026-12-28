import { autoUpdate, flip, offset, shift, size, useFloating } from "@floating-ui/react";
import type { CustomCellEditorProps } from "ag-grid-react";
import { useCallback, useEffect, useId, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { createPortal } from "react-dom";
import type { RunDbTableTool } from "../../../dbTableTools/types";
import { useEventCallback } from "../../../hooks";
import {
  findReferenceKeys,
  listReferenceKeysFrom,
  type ReferenceKeyRequest,
  type ReferenceKeyStore,
} from "./referenceKeys";

export interface ReferenceKeyEditorParams {
  store: ReferenceKeyStore;
  request: ReferenceKeyRequest;
  runTool: RunDbTableTool;
  localized: Record<string, string>;
}

const MAX_OPTIONS = 100;
const STEPS: Record<string, number> = { ArrowDown: 1, ArrowUp: -1, PageDown: 8, PageUp: -8 };

const getStartText = (value: unknown, eventKey: string | null): string => {
  // The same rules as AG Grid's own text editor: a typed character replaces the value.
  if (eventKey === "Backspace" || eventKey === "Delete") return "";
  if (eventKey?.length === 1) return eventKey;
  return value == null ? "" : String(value);
};

/**
 * A text editor with the keys of the referenced table below it.
 *
 * The input sits in the cell like AG Grid's own editor and only the list floats, so the grid keeps handling Enter, Tab
 * and Escape. It takes whatever was last passed to `onValueChange`, which is why moving the highlight passes the key on.
 */
const ReferenceKeyEditor = ({
  value,
  eventKey,
  onValueChange,
  stopEditing,
  store,
  request,
  runTool,
  localized,
}: CustomCellEditorProps & ReferenceKeyEditorParams) => {
  const [startText] = useState(() => getStartText(value, eventKey));
  const [text, setText] = useState(startText);
  const [isTyped, setIsTyped] = useState(eventKey?.length === 1);
  const [activeKey, setActiveKey] = useState<string>();
  const inputRef = useRef<HTMLInputElement>(null);
  const activeRef = useRef<HTMLDivElement>(null);
  const listId = useId();
  const entry = useSyncExternalStore(store.subscribe, () => store.get(request));
  const list = entry?.list;

  const { refs, floatingStyles } = useFloating({
    placement: "bottom-start",
    strategy: "fixed",
    whileElementsMounted: autoUpdate,
    middleware: [
      offset(4),
      flip({ padding: 8 }),
      shift({ padding: 8 }),
      size({
        padding: 8,
        apply: ({ availableHeight, elements, rects }) => {
          elements.floating.style.maxHeight = `${Math.max(80, Math.min(320, availableHeight))}px`;
          elements.floating.style.minWidth = `${Math.max(280, rects.reference.width)}px`;
        },
      }),
    ],
  });
  const { setReference, setFloating } = refs;
  const setInput = useCallback(
    (element: HTMLInputElement | null) => {
      inputRef.current = element;
      setReference(element);
    },
    [setReference],
  );

  // Once per opened cell: the grid makes a new editor for each.
  const start = useEventCallback(() => {
    if (startText !== value) onValueChange(startText);
    const input = inputRef.current;
    input?.focus();
    if (eventKey === "F2" || eventKey?.length === 1) input?.setSelectionRange(startText.length, startText.length);
    else input?.select();
    store.load(request, runTool);
  });
  useEffect(() => start(), [start]);

  useEffect(() => {
    if (activeKey !== undefined) activeRef.current?.scrollIntoView?.({ block: "nearest" });
  }, [activeKey]);

  const { options, total } = useMemo(() => {
    if (!list) return { options: [], total: 0 };
    return (
      (isTyped ? undefined : listReferenceKeysFrom(list, text, MAX_OPTIONS)) ??
      findReferenceKeys(list, text, MAX_OPTIONS)
    );
  }, [isTyped, list, text]);

  const activate = (key: string | undefined) => {
    setActiveKey(key);
    onValueChange(key ?? text);
  };

  const table = request.table;
  const isMissing = text !== "" && !!list?.complete && !list.keySet.has(text) && activeKey === undefined;
  const status = list
    ? undefined
    : entry?.status === "error"
      ? (localized.viewerReferenceKeysFailed || "Could not load the keys of {{table}}").replace("{{table}}", table)
      : localized.viewerReferenceKeysLoading || "Loading keys...";
  const isOpen = isMissing || status !== undefined || options.length > 0;

  return (
    <div className="ag-cell-edit-wrapper">
      <div className="ag-cell-editor ag-labeled ag-label-align-left ag-text-field ag-input-field">
        <div className="ag-wrapper ag-input-wrapper ag-text-field-input-wrapper">
          <input
            ref={setInput}
            className="ag-input-field-input ag-text-field-input"
            type="text"
            autoComplete="off"
            spellCheck={false}
            role="combobox"
            aria-autocomplete="list"
            aria-expanded={options.length > 0}
            aria-controls={listId}
            aria-activedescendant={
              activeKey === undefined
                ? undefined
                : `${listId}-${options.findIndex((option) => option.key === activeKey)}`
            }
            aria-invalid={isMissing}
            value={text}
            onChange={(event) => {
              setText(event.target.value);
              setIsTyped(true);
              setActiveKey(undefined);
              onValueChange(event.target.value);
            }}
            onKeyDown={(event) => {
              const step = STEPS[event.key];
              if (step === undefined || event.nativeEvent.isComposing) return;
              event.preventDefault();
              if (options.length === 0) return;
              const current = options.findIndex((option) => option.key === activeKey);
              const next = Math.min(current + step, options.length - 1);
              // Above the first option is the typed text again.
              activate(next < 0 ? undefined : options[next].key);
            }}
          />
        </div>
      </div>
      {isOpen &&
        createPortal(
          <div
            ref={setFloating}
            style={{ ...floatingStyles, zIndex: 9999 }}
            className="flex max-w-[40rem] flex-col rounded-md border border-gray-600 bg-gray-800 text-sm text-gray-100 shadow-lg"
            // The input keeps the focus: losing it would leave the grid with an editor nobody types in.
            onMouseDown={(event) => event.preventDefault()}
          >
            {isMissing && (
              <div role="status" className="shrink-0 px-3 py-1.5 text-xs text-amber-300">
                {(localized.viewerReferenceNotFound || "Not found in {{table}}").replace("{{table}}", table)}
              </div>
            )}
            {status !== undefined && <div className="shrink-0 px-3 py-1.5 text-xs text-gray-400">{status}</div>}
            <div id={listId} role="listbox" aria-label={table} className="min-h-0 overflow-y-auto">
              {options.map((option, index) => {
                const isActive = option.key === activeKey;
                return (
                  <div
                    key={option.key}
                    ref={isActive ? activeRef : undefined}
                    id={`${listId}-${index}`}
                    role="option"
                    aria-selected={isActive}
                    className={`flex cursor-pointer items-baseline gap-2 px-3 py-1 ${isActive ? "bg-gray-600" : "hover:bg-gray-700"}`}
                    onClick={() => {
                      onValueChange(option.key);
                      stopEditing(true);
                    }}
                  >
                    <span className="break-all">{option.key}</span>
                    {option.name && <span className="min-w-0 truncate text-gray-400">{option.name}</span>}
                    {option.source && (
                      <span className="ml-auto max-w-40 shrink-0 truncate rounded bg-blue-900 px-1.5 text-xs text-blue-200">
                        {option.source.origin === "current"
                          ? localized.viewerReferenceThisPack || "This pack"
                          : option.source.label}
                      </span>
                    )}
                  </div>
                );
              })}
            </div>
            {total > options.length && (
              <div className="shrink-0 border-t border-gray-600 px-3 py-1 text-xs text-gray-400">
                {(localized.viewerReferenceMoreKeys || "{{count}} more, type to narrow down").replace(
                  "{{count}}",
                  (total - options.length).toLocaleString(),
                )}
              </div>
            )}
          </div>,
          document.body,
        )}
    </div>
  );
};

export default ReferenceKeyEditor;
