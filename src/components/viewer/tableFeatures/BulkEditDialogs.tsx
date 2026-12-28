import React, { useDeferredValue, useMemo, useState } from "react";

import { Modal } from "../../../flowbite";
import {
  parseBulkEditForm,
  planBulkEdit,
  type BulkEditForm,
  type BulkEditFormError,
  type BulkEditKind,
} from "./bulkEditOperations";
import type { TableCellEdit, TableFeatureContext } from "./types";

const INPUT_CLASS =
  "w-full rounded border border-gray-600 bg-gray-700 px-3 py-2 text-white focus:border-blue-400 focus:outline-hidden";
const PRIMARY_BUTTON_CLASS =
  "rounded bg-blue-600 px-4 py-2 font-medium text-white hover:bg-blue-700 disabled:cursor-not-allowed disabled:opacity-50";
const NEUTRAL_BUTTON_CLASS = "rounded bg-gray-600 px-4 py-2 font-medium text-white hover:bg-gray-500";

const FORM_ID = "viewer-bulk-edit-form";

const isNumberKind = (kind: BulkEditKind): boolean => ["add", "subtract", "multiply", "divide"].includes(kind);

const getFormErrorText = (error: BulkEditFormError, localized: Record<string, string>): string => {
  switch (error.code) {
    case "notANumber":
      return localized.viewerBulkEditNotANumber || "Enter a number.";
    case "divideByZero":
      return localized.viewerBulkEditDivideByZero || "Cannot divide by zero.";
    case "minAboveMax":
      return localized.viewerBulkEditMinAboveMax || "The minimum is larger than the maximum.";
    case "invalidRegex":
      return `${localized.viewerInvalidRegularExpression || "Invalid regular expression:"} ${error.message}`;
    default:
      return "";
  }
};

type BulkEditDialogProps = {
  context: TableFeatureContext;
  cells: Array<{ row: number; col: number }>;
  initialText: string;
  onClose: () => void;
  onApply: (edits: TableCellEdit[]) => void;
};

/** Mounted only while open, so nothing is computed for a closed dialog. */
export const BulkEditDialog = ({ context, cells, initialText, onClose, onApply }: BulkEditDialogProps) => {
  const { localized, schema, prepared } = context;
  const table = prepared.chunkedTable;
  const [form, setForm] = useState<BulkEditForm>({
    kind: "set",
    text: initialText,
    replacement: "",
    isRegex: false,
    isCaseSensitive: true,
    decimals: "",
    min: "",
    max: "",
  });
  const change = (part: Partial<BulkEditForm>) => setForm((current) => ({ ...current, ...part }));

  // The preview may lag behind the typing in a large selection; applying always uses the current inputs.
  const deferredForm = useDeferredValue(form);
  const preview = useMemo(() => {
    const parsed = parseBulkEditForm(deferredForm);
    return "error" in parsed ? undefined : planBulkEdit(parsed.operation, cells, schema, table, false);
  }, [cells, deferredForm, schema, table]);

  const parsedForm = parseBulkEditForm(form);
  const formError = "error" in parsedForm ? getFormErrorText(parsedForm.error, localized) : "";
  const canApply = !("error" in parsedForm) && (deferredForm !== form || (preview?.changed ?? 0) > 0);

  const handleSubmit = (event: React.FormEvent) => {
    event.preventDefault();
    if (!canApply || "error" in parsedForm) return;
    const { edits } = planBulkEdit(parsedForm.operation, cells, schema, table, true);
    if (edits.length > 0) onApply(edits);
  };

  const textLabels: Record<BulkEditKind, string> = {
    set: localized.viewerBulkEditNewValue || "New value",
    add: localized.viewerBulkEditNumber || "Number",
    subtract: localized.viewerBulkEditNumber || "Number",
    multiply: localized.viewerBulkEditNumber || "Number",
    divide: localized.viewerBulkEditNumber || "Number",
    replace: localized.viewerFind || "Find",
    prefix: localized.viewerBulkEditText || "Text",
    suffix: localized.viewerBulkEditText || "Text",
  };
  const showBlank = (text: string) => text || localized.viewerBulkEditEmpty || "(empty)";

  return (
    <Modal onClose={onClose} show size="xl" position="center">
      <Modal.Header>{localized.viewerBulkEditTitle || "Edit selected cells"}</Modal.Header>
      <Modal.Body>
        <form id={FORM_ID} onSubmit={handleSubmit} className="space-y-3 text-sm text-gray-200">
          <div className="grid gap-3 md:grid-cols-2">
            <label className="block">
              <span className="mb-1 block text-gray-300">{localized.viewerBulkEditOperation || "Operation"}</span>
              <select
                value={form.kind}
                onChange={(event) => {
                  const kind = event.target.value as BulkEditKind;
                  // The prefilled value is only a useful start for "set".
                  change({ kind, text: kind === "set" || form.kind === "set" ? "" : form.text });
                }}
                className={INPUT_CLASS}
              >
                <option value="set">{localized.viewerBulkEditSet || "Set to a value"}</option>
                <optgroup label={localized.viewerBulkEditNumbers || "Numbers"}>
                  <option value="add">{localized.viewerBulkEditAdd || "Add"}</option>
                  <option value="subtract">{localized.viewerBulkEditSubtract || "Subtract"}</option>
                  <option value="multiply">{localized.viewerBulkEditMultiply || "Multiply by"}</option>
                  <option value="divide">{localized.viewerBulkEditDivide || "Divide by"}</option>
                </optgroup>
                <optgroup label={localized.viewerBulkEditText || "Text"}>
                  <option value="replace">{localized.viewerBulkEditReplace || "Find and replace"}</option>
                  <option value="prefix">{localized.viewerBulkEditPrefix || "Add prefix"}</option>
                  <option value="suffix">{localized.viewerBulkEditSuffix || "Add suffix"}</option>
                </optgroup>
              </select>
            </label>
            <label className="block">
              <span className="mb-1 block text-gray-300">{textLabels[form.kind]}</span>
              <input
                value={form.text}
                onChange={(event) => change({ text: event.target.value })}
                onFocus={(event) => event.target.select()}
                className={INPUT_CLASS}
                spellCheck={false}
                autoFocus
              />
            </label>
          </div>

          {isNumberKind(form.kind) && (
            <div className="grid gap-3 md:grid-cols-3">
              <label className="block">
                <span className="mb-1 block text-gray-300">
                  {localized.viewerBulkEditDecimals || "Decimals (float columns)"}
                </span>
                <select
                  value={form.decimals}
                  onChange={(event) => change({ decimals: event.target.value })}
                  className={INPUT_CLASS}
                >
                  <option value="">{localized.viewerBulkEditAllDecimals || "Keep all"}</option>
                  {["0", "1", "2", "3", "4", "5", "6"].map((decimals) => (
                    <option key={decimals} value={decimals}>
                      {decimals}
                    </option>
                  ))}
                </select>
              </label>
              <label className="block">
                <span className="mb-1 block text-gray-300">{localized.viewerBulkEditMin || "Minimum (optional)"}</span>
                <input
                  value={form.min}
                  onChange={(event) => change({ min: event.target.value })}
                  className={INPUT_CLASS}
                />
              </label>
              <label className="block">
                <span className="mb-1 block text-gray-300">{localized.viewerBulkEditMax || "Maximum (optional)"}</span>
                <input
                  value={form.max}
                  onChange={(event) => change({ max: event.target.value })}
                  className={INPUT_CLASS}
                />
              </label>
            </div>
          )}

          {form.kind === "replace" && (
            <>
              <label className="block">
                <span className="mb-1 block text-gray-300">{localized.viewerReplaceWith || "Replace with"}</span>
                <input
                  value={form.replacement}
                  onChange={(event) => change({ replacement: event.target.value })}
                  className={INPUT_CLASS}
                  spellCheck={false}
                />
              </label>
              <div className="flex flex-wrap gap-x-6 gap-y-2">
                <label className="flex cursor-pointer items-center gap-2 text-white">
                  <input
                    type="checkbox"
                    checked={form.isCaseSensitive}
                    onChange={(event) => change({ isCaseSensitive: event.target.checked })}
                    className="h-4 w-4"
                  />
                  {localized.globalSearchCaseSensitive || "Case sensitive"}
                </label>
                <label className="flex cursor-pointer items-center gap-2 text-white">
                  <input
                    type="checkbox"
                    checked={form.isRegex}
                    onChange={(event) => change({ isRegex: event.target.checked })}
                    className="h-4 w-4"
                  />
                  {localized.viewerUseRegularExpression || "Use regular expression"}
                </label>
              </div>
            </>
          )}

          {formError && (
            <p role="alert" className="text-red-300">
              {formError}
            </p>
          )}

          <div data-testid="bulk-edit-preview" className="rounded border border-gray-700 p-3">
            <p className="font-medium text-white">
              {(localized.viewerBulkEditWillChange || "{{count}} of {{total}} selected cells will change")
                .replace("{{count}}", String(preview?.changed ?? 0))
                .replace("{{total}}", String(cells.length))}
            </p>
            {preview && preview.wrongType > 0 && (
              <p className="mt-1 text-amber-300">
                {(
                  localized.viewerBulkEditWrongType ||
                  "Skipped, the operation does not work on this type of column: {{count}}"
                ).replace("{{count}}", String(preview.wrongType))}
              </p>
            )}
            {preview && preview.invalidValue > 0 && (
              <p className="mt-1 text-amber-300">
                {(
                  localized.viewerBulkEditInvalidValue || "Skipped, the new value does not fit the column: {{count}}"
                ).replace("{{count}}", String(preview.invalidValue))}
              </p>
            )}
            {preview && preview.examples.length > 0 && (
              <ul className="mt-2 space-y-1">
                {preview.examples.map(({ row, col, before, after }) => (
                  <li key={`${row}-${col}`} className="flex min-w-0 gap-2">
                    <span className="max-w-[35%] shrink-0 truncate text-gray-400">{prepared.columnHeaders[col]}</span>
                    <span className="min-w-0 truncate text-gray-300" title={before}>
                      {showBlank(before)}
                    </span>
                    <span className="text-gray-500">→</span>
                    <span className="min-w-0 truncate text-white" title={after}>
                      {showBlank(after)}
                    </span>
                  </li>
                ))}
              </ul>
            )}
          </div>
        </form>
      </Modal.Body>
      <Modal.Footer>
        <button type="button" onClick={onClose} className={NEUTRAL_BUTTON_CLASS}>
          {localized.cancel || "Cancel"}
        </button>
        <button type="submit" form={FORM_ID} disabled={!canApply} className={PRIMARY_BUTTON_CLASS}>
          {localized.viewerApply || "Apply"}
        </button>
      </Modal.Footer>
    </Modal>
  );
};

type PasteOverflowDialogProps = {
  localized: Record<string, string>;
  rowCount: number;
  /** False when every copied row is past the end, so that leaving them out would paste nothing. */
  canSkipRows: boolean;
  onClose: () => void;
  onPaste: (addRows: boolean) => void;
};

export const PasteOverflowDialog = ({
  localized,
  rowCount,
  canSkipRows,
  onClose,
  onPaste,
}: PasteOverflowDialogProps) => (
  <Modal onClose={onClose} show size="lg" position="center">
    <Modal.Header>{localized.viewerPasteTitle || "Paste"}</Modal.Header>
    <Modal.Body>
      <p className="text-sm text-gray-200">
        {(
          localized.viewerPasteOverflow ||
          "{{count}} copied row(s) run past the end of the table. Add them as new rows?"
        ).replace("{{count}}", String(rowCount))}
      </p>
    </Modal.Body>
    <Modal.Footer>
      <button type="button" onClick={onClose} className={NEUTRAL_BUTTON_CLASS}>
        {localized.cancel || "Cancel"}
      </button>
      {canSkipRows && (
        <button type="button" onClick={() => onPaste(false)} className={NEUTRAL_BUTTON_CLASS}>
          {localized.viewerPasteWithoutRows || "Paste without them"}
        </button>
      )}
      <button type="button" autoFocus onClick={() => onPaste(true)} className={PRIMARY_BUTTON_CLASS}>
        {localized.viewerPasteAddRows || "Add rows"}
      </button>
    </Modal.Footer>
  </Modal>
);

type PasteRowsDialogProps = {
  localized: Record<string, string>;
  onClose: () => void;
  onPasteText: (text: string) => void;
};

/** For when the clipboard may not be read from a menu click: a real paste is always allowed to. */
export const PasteRowsDialog = ({ localized, onClose, onPasteText }: PasteRowsDialogProps) => (
  <Modal onClose={onClose} show size="lg" position="center">
    <Modal.Header>{localized.viewerPasteAsNewRows || "Paste as new rows"}</Modal.Header>
    <Modal.Body>
      <label className="block text-sm text-gray-200">
        <span className="mb-2 block">
          {localized.viewerPasteClipboardRefused ||
            "The clipboard could not be read from the menu. Press Ctrl+V here to add the copied rows."}
        </span>
        <textarea
          autoFocus
          readOnly
          rows={2}
          value=""
          onPaste={(event) => {
            event.preventDefault();
            const text = event.clipboardData.getData("text/plain");
            if (text) onPasteText(text);
          }}
          className={INPUT_CLASS}
        />
      </label>
    </Modal.Body>
    <Modal.Footer>
      <button type="button" onClick={onClose} className={NEUTRAL_BUTTON_CLASS}>
        {localized.cancel || "Cancel"}
      </button>
    </Modal.Footer>
  </Modal>
);
