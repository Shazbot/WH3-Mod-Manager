import { useLayoutEffect, useMemo, useRef, useState } from "react";

import type { PackedFile } from "../../../packFileTypes";
import { BulkEditDialog, PasteOverflowDialog, PasteRowsDialog } from "./BulkEditDialogs";
import {
  blockWidth,
  buildNewRows,
  getNewRowColumns,
  getTargetCells,
  parseClipboardTable,
  planPaste,
  type PastePlan,
} from "./bulkEditOperations";
import type { TableActionTarget, TableEditBatch, TableEditOutcome, TableFeature, TableFeatureContext } from "./types";

/** `packFile` is the content the dialog was opened for: its rows mean nothing after an edit, undo or table change. */
type OpenDialog = { packFile: PackedFile } & (
  | { kind: "edit"; cells: Array<{ row: number; col: number }>; initialText: string }
  | { kind: "overflow"; plan: PastePlan }
  | { kind: "pasteRows"; visibleColumns: number[] }
);

const MAX_LISTED_COLUMNS = 8;

/** Applies one batch and tells the user what was left out of it. True when it was stored. */
const applyBatch = async (
  context: TableFeatureContext,
  batch: TableEditBatch,
  left: { rejectedColumns: number[]; droppedColumns: number },
  title: string,
): Promise<boolean> => {
  const { localized, showDialog } = context;
  let outcome: TableEditOutcome;
  try {
    outcome = await context.applyEdits(batch);
  } catch (error) {
    showDialog(error instanceof Error ? error.message : String(error), {
      title: localized.viewerSaveFailed || "Save Failed",
    });
    return false;
  }
  if (!outcome.success) return false;

  const messages: string[] = [];
  const rejectedColumns = [...left.rejectedColumns, ...outcome.rejected.map((edit) => edit.col)];
  if (rejectedColumns.length > 0) {
    const names = [...new Set(rejectedColumns)].map((col) => context.prepared.columnHeaders[col]);
    const listed = names.slice(0, MAX_LISTED_COLUMNS).join(", ");
    messages.push(
      (
        localized.viewerBulkEditRejected ||
        "{{count}} value(s) did not fit their column and were left out. Columns: {{columns}}"
      )
        .replace("{{count}}", String(rejectedColumns.length))
        .replace("{{columns}}", () => (names.length > MAX_LISTED_COLUMNS ? `${listed}, …` : listed)),
    );
  }
  if (left.droppedColumns > 0) {
    messages.push(
      (
        localized.viewerPasteDroppedColumns ||
        "{{count}} copied column(s) run past the last column of the table and were left out."
      ).replace("{{count}}", String(left.droppedColumns)),
    );
  }
  if (messages.length > 0) showDialog(messages.join("\n\n"), { title });
  return true;
};

const getPasteTitle = (context: TableFeatureContext): string => context.localized.viewerPasteTitle || "Paste";

/** Applies a paste, with the rows past the end added as new ones or left out. */
const applyPaste = (context: TableFeatureContext, plan: PastePlan, addRows: boolean): void => {
  const added = buildNewRows(addRows ? plan.overflow : [], plan.columns, context.schema);
  void applyBatch(
    context,
    { cells: plan.cells, insertRows: added.rows.length > 0 ? { rows: added.rows } : undefined },
    {
      rejectedColumns: [...plan.rejectedColumns, ...added.rejectedColumns],
      droppedColumns: plan.droppedColumns,
    },
    getPasteTitle(context),
  );
};

const pasteAsNewRows = async (context: TableFeatureContext, text: string, visibleColumns: number[]): Promise<void> => {
  const block = parseClipboardTable(text);
  const { rows, ...left } = buildNewRows(
    block,
    getNewRowColumns(block, visibleColumns, context.schema),
    context.schema,
  );
  const firstNewRow = context.prepared.data.length;
  if (await applyBatch(context, { insertRows: { rows } }, left, getPasteTitle(context))) {
    // New rows go to the end, which can be far from the row the menu was opened on.
    context.openTableRow({ packPath: context.packPath, filePath: context.packedFilePath, rowIndex: firstNewRow });
  }
};

const readClipboardText = async (): Promise<string | undefined> => {
  try {
    return await navigator.clipboard.readText();
  } catch {
    return undefined;
  }
};

const showNotOneBlock = (context: TableFeatureContext): void =>
  context.showDialog(
    context.localized.viewerBulkEditSelectionUnsupported ||
      "This works on one block of cells, or on several whose top left cell is selected too. Select the cells again.",
    { title: context.localized.viewerBulkEditTitle || "Edit selected cells" },
  );

/** Enough to decide on a menu item: listing the cells of a large selection is left for when it is chosen. */
const hasSeveralCells = (target: TableActionTarget): boolean =>
  target.selectedRows.length > 1 || target.getSelectedCells().length > 1;

/** Pastes blocks of cells or rows and edits every selected cell at once. */
export const useBulkEdit = (context: TableFeatureContext | undefined): TableFeature => {
  const [dialog, setDialog] = useState<OpenDialog | undefined>(undefined);
  const openDialog = dialog && context?.canEdit && dialog.packFile === context.packFile ? dialog : undefined;
  // Dropped rather than hidden, or it would come back with the table.
  if (dialog && !openDialog) setDialog(undefined);

  // Reading the clipboard takes a moment, in which the table can be edited or another one opened.
  const contextRef = useRef(context);
  useLayoutEffect(() => {
    contextRef.current = context;
  });

  const actions = useMemo((): Pick<TableFeature, "getMenuItems" | "onKeyDown" | "onPaste"> => {
    if (!context?.canEdit) return {};
    const { localized, packFile, schema, prepared } = context;

    const openEdit = (target: TableActionTarget) => {
      const cells = getTargetCells(target);
      if (!cells) {
        showNotOneBlock(context);
        return;
      }
      const first = prepared.data[cells[0].row]?.[String(cells[0].col)];
      setDialog({ kind: "edit", packFile, cells, initialText: String(first ?? "") });
    };

    const pasteRowsFromMenu = async (visibleColumns: number[]) => {
      const text = await readClipboardText();
      const latest = contextRef.current;
      if (latest?.packFile !== packFile) return;
      if (text) await pasteAsNewRows(latest, text, visibleColumns);
      else setDialog({ kind: "pasteRows", packFile, visibleColumns });
    };

    return {
      getMenuItems: (target) => [
        ...(hasSeveralCells(target)
          ? [
              {
                id: "bulkEdit.edit",
                label: localized.viewerBulkEditMenu || "Edit selected cells…",
                group: "edit" as const,
                onSelect: () => openEdit(target),
              },
            ]
          : []),
        {
          id: "bulkEdit.pasteRows",
          label: localized.viewerPasteAsNewRows || "Paste as new rows",
          group: "edit" as const,
          onSelect: () => void pasteRowsFromMenu(target.visibleColumns),
        },
      ],
      onKeyDown: (event, target) => {
        const isEditShortcut =
          (event.ctrlKey || event.metaKey) && event.shiftKey && !event.altKey && event.key.toLowerCase() === "e";
        if (!isEditShortcut || !target || !hasSeveralCells(target)) return false;
        openEdit(target);
        return true;
      },
      onPaste: (event, target) => {
        const text = event.clipboardData.getData("text/plain");
        if (!text) return false;
        const block = parseClipboardTable(text);

        if (!target) {
          // Without rows there is no cell to paste at. A table whose rows are all filtered out is left alone.
          if (prepared.data.length > 0) return false;
          const allColumns = schema.fields.map((_field, col) => col);
          const droppedColumns = Math.max(0, blockWidth(block) - allColumns.length);
          const plan = { cells: [], overflow: block, columns: allColumns, droppedColumns, rejectedColumns: [] };
          setDialog({ kind: "overflow", packFile, plan });
          return true;
        }

        const selected = getTargetCells(target);
        if (!selected) {
          showNotOneBlock(context);
          return true;
        }
        const plan = planPaste(block, target, selected, schema, prepared.chunkedTable);
        if (plan.overflow.length > 0) setDialog({ kind: "overflow", packFile, plan });
        else applyPaste(context, plan, false);
        return true;
      },
    };
  }, [context]);

  const overlay = useMemo(() => {
    if (!openDialog || !context) return undefined;
    // Closed before the edit is stored: a failed save brings the old content back, and the dialog with it.
    const close = () => setDialog(undefined);
    switch (openDialog.kind) {
      case "edit":
        return (
          <BulkEditDialog
            context={context}
            cells={openDialog.cells}
            initialText={openDialog.initialText}
            onClose={close}
            onApply={(cells) => {
              close();
              void applyBatch(
                context,
                { cells },
                { rejectedColumns: [], droppedColumns: 0 },
                context.localized.viewerBulkEditTitle || "Edit selected cells",
              );
            }}
          />
        );
      case "overflow":
        return (
          <PasteOverflowDialog
            localized={context.localized}
            rowCount={openDialog.plan.overflow.length}
            canSkipRows={openDialog.plan.cells.length > 0}
            onClose={close}
            onPaste={(addRows) => {
              close();
              applyPaste(context, openDialog.plan, addRows);
            }}
          />
        );
      case "pasteRows":
        return (
          <PasteRowsDialog
            localized={context.localized}
            onClose={close}
            onPasteText={(text) => {
              close();
              void pasteAsNewRows(context, text, openDialog.visibleColumns);
            }}
          />
        );
    }
  }, [context, openDialog]);

  return useMemo(() => ({ id: "bulkEdit", ...actions, overlay }), [actions, overlay]);
};
