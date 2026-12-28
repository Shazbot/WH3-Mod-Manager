import { useCallback, useEffect, useMemo, useState } from "react";
import type { CompareTableResult, RowOverride } from "../../../dbTableTools/compare";
import { useAppSelector } from "../../../hooks";
import type { PackedFile } from "../../../packFileTypes";
import { vanillaPackNames } from "../../../supportedGames";
import { getPackNameFromPath } from "../../../utility/packFileHelpers";
import type { PreparedTableData } from "../tablePrepCache";
import type { TableActionTarget, TableCellEdit, TableFeature, TableFeatureContext, TableMenuItem } from "./types";
import {
  buildComparisonView,
  type ComparisonFilter,
  getRevertText,
  mapMovedRows,
  passesComparisonFilter,
} from "./vanillaComparison";

const REFRESH_DELAY_MS = 400;
/** Above this many selected rows the menu offers "Revert cells" without looking for a changed cell in the selection. */
const MAX_ROWS_SEARCHED_FOR_MENU = 2000;

/** Outlives the grid, which is unmounted while a script or loc file is shown. */
let isComparisonOn = false;
const rememberComparisonOn = (isOn: boolean) => {
  isComparisonOn = isOn;
};

interface ComparisonAnswer {
  tableKey: string;
  /** What the answer was made for: it is out of date once the grid holds something else. */
  packFile: PackedFile;
  unsavedPacks: Record<string, PackedFile[]>;
  chunkedTable: PreparedTableData["chunkedTable"];
  result?: CompareTableResult;
  error?: string;
}

const requestComparison = async (packPath: string, table: string, filePath: string): Promise<CompareTableResult> => {
  if (!window.api) throw new Error("The backend is not available");
  return window.api.runDbTableTool("compareTable", packPath, { table, filePath });
};

const getOverrideText = (override: RowOverride, localized: Record<string, string>): string =>
  (override.isCertain
    ? localized.viewerCompareOverriddenBy || "Overridden: the game uses the row in {{file}} ({{pack}})"
    : localized.viewerCompareSameFileName ||
      "Also in {{pack}}, same file name: which of the rows the game uses is not certain"
  )
    .replace("{{file}}", () => override.filePath)
    .replace("{{pack}}", () => override.packLabels.join(", "));

/** Marks rows and cells that differ from vanilla, and rows another file overrides. */
export const useVanillaComparison = (context: TableFeatureContext | undefined): TableFeature => {
  const [isOn, setIsOn] = useState(() => isComparisonOn);
  const [answer, setAnswer] = useState<ComparisonAnswer | undefined>(undefined);
  const [filterChoice, setFilterChoice] = useState<{ tableKey: string; filter: ComparisonFilter } | undefined>();
  // Replaced once an edit has reached the backend, in this pack or another: only then does an answer include it.
  const unsavedPacks = useAppSelector((state) => state.app.unsavedPacksData);

  const packPath = context?.packPath ?? "";
  const filePath = context?.packedFilePath ?? "";
  const table = context?.selection.dbName ?? "";
  const packFile = context?.packFile;
  const chunkedTable = context?.prepared.chunkedTable;
  const isVanillaPack = vanillaPackNames.includes(getPackNameFromPath(packPath) ?? packPath);
  const isActive = isOn && !!context && !isVanillaPack;
  const tableKey = `${packPath}|${filePath}`;

  const tableAnswer = isActive && answer?.tableKey === tableKey ? answer : undefined;
  const isUpToDate = tableAnswer?.packFile === packFile && tableAnswer?.unsavedPacks === unsavedPacks;
  const hasAnswer = !!tableAnswer;

  useEffect(() => {
    if (!isActive || !packFile || !chunkedTable || isUpToDate) return;
    let isStale = false;
    const store = (outcome: Pick<ComparisonAnswer, "result" | "error">) => {
      if (!isStale) setAnswer({ tableKey, packFile, unsavedPacks, chunkedTable, ...outcome });
    };
    const timer = setTimeout(
      () => {
        requestComparison(packPath, table, filePath).then(
          (result) => store({ result }),
          (error: unknown) => store({ error: error instanceof Error ? error.message : String(error) }),
        );
      },
      hasAnswer ? REFRESH_DELAY_MS : 0,
    );
    return () => {
      isStale = true;
      clearTimeout(timer);
    };
  }, [chunkedTable, filePath, hasAnswer, isActive, isUpToDate, packFile, packPath, table, tableKey, unsavedPacks]);

  const result = tableAnswer?.result;
  const answeredTable = tableAnswer?.chunkedTable;
  const rowCount = chunkedTable?.length ?? 0;
  const movedRows = useMemo(
    () => (answeredTable && chunkedTable ? mapMovedRows(answeredTable, chunkedTable) : undefined),
    [answeredTable, chunkedTable],
  );
  const view = useMemo(
    () => (result?.hasKeys ? buildComparisonView(result, rowCount, movedRows) : undefined),
    [movedRows, result, rowCount],
  );
  const filter = view && filterChoice?.tableKey === tableKey ? filterChoice.filter : "all";
  const clearRowFilter = useCallback(() => setFilterChoice(undefined), []);

  // The vanilla values belong to the keys the answer was made for, so nothing is reverted from an older answer.
  const canRevertNow = tableAnswer?.packFile === packFile;
  const getMenuItems = useCallback(
    (target: TableActionTarget): TableMenuItem[] => {
      if (!context?.canEdit || !view) return [];
      const { applyEdits, localized, prepared, schema, showDialog } = context;
      const changedRows = target.selectedRows.filter((row) => view.changedRows.has(row));
      if (changedRows.length === 0) return [];

      const revert = async (cells: Array<{ row: number; col: number }>) => {
        const edits = cells.flatMap(({ row, col }): TableCellEdit[] => {
          const vanilla = view.changedRows.get(row)?.get(col);
          const type = schema.fields[col]?.field_type;
          if (vanilla === undefined || !type) return [];
          const currentText = prepared.chunkedTable[row]?.[col]?.resolvedKeyValue;
          return [{ row, col, value: getRevertText(vanilla, currentText, type) }];
        });
        if (edits.length === 0) return;
        const outcome = await applyEdits({ cells: edits });
        if (!outcome.success || outcome.rejected.length === 0) return;
        showDialog(
          (
            localized.viewerCompareRevertRejected ||
            "{{count}} cells were left alone: the vanilla value does not fit the column."
          ).replace("{{count}}", String(outcome.rejected.length)),
        );
      };

      const items: TableMenuItem[] = [];
      const isRowSelection = target.col < 0;
      const hasChangedCell = () =>
        target.selectedRows.length > MAX_ROWS_SEARCHED_FOR_MENU ||
        target.getSelectedCells().some(({ row, col }) => view.changedRows.get(row)?.has(col));
      if (!isRowSelection && hasChangedCell()) {
        items.push({
          id: "comparison-revert-cells",
          group: "edit",
          label: localized.viewerCompareRevertCells || "Revert cells to vanilla",
          disabled: !canRevertNow,
          onSelect: () => void revert(target.getSelectedCells()),
        });
      }
      items.push({
        id: "comparison-revert-rows",
        group: "edit",
        label: localized.viewerCompareRevertRows || "Revert rows to vanilla",
        disabled: !canRevertNow,
        onSelect: () =>
          void revert(
            changedRows.flatMap((row) => Array.from(view.changedRows.get(row)?.keys() ?? [], (col) => ({ row, col }))),
          ),
      });
      return items;
    },
    [canRevertNow, context, view],
  );

  const localized = context?.localized;
  const schema = context?.schema;
  const gridParts = useMemo<Partial<TableFeature>>(() => {
    if (!view || !localized || !schema) return {};
    return {
      rowFilter: filter === "all" ? undefined : (row) => passesComparisonFilter(view, filter, row),
      getCellClass: (row, col) => {
        const classes: string[] = [];
        if (view.newRows.has(row)) classes.push("pack-table-cell-new");
        else if (view.changedRows.get(row)?.has(col)) classes.push("pack-table-cell-changed");
        const override = view.overrides.get(row);
        if (override) {
          classes.push(override.isCertain ? "pack-table-cell-overridden" : "pack-table-cell-same-name");
          // Lines through every value would leave the row unreadable, so only its key has one.
          if (schema.fields[col]?.is_key) classes.push("pack-table-cell-override-key");
        }
        return classes.length > 0 ? classes.join(" ") : undefined;
      },
      getCellTooltip: (row, col) => {
        const lines: string[] = [];
        const vanilla = view.changedRows.get(row)?.get(col);
        if (view.newRows.has(row))
          lines.push(localized.viewerCompareNewRow || "New row: vanilla does not have this key");
        else if (vanilla !== undefined) {
          const value = vanilla === "" ? localized.viewerCompareEmptyValue || "(empty)" : vanilla;
          lines.push((localized.viewerCompareVanillaValue || "Vanilla: {{value}}").replace("{{value}}", () => value));
        }
        const override = view.overrides.get(row);
        if (override) lines.push(getOverrideText(override, localized));
        return lines.length > 0 ? lines.join("\n") : undefined;
      },
    };
  }, [filter, localized, schema, view]);

  const toolbar = useMemo(() => {
    if (!localized) return undefined;
    const buttonClass =
      "px-2 py-1 text-sm rounded border disabled:opacity-50 disabled:cursor-not-allowed " +
      (isActive
        ? "bg-blue-700 border-blue-500 text-white hover:bg-blue-600"
        : "bg-gray-700 border-gray-600 text-gray-200 hover:bg-gray-600");
    const toggle = () => {
      rememberComparisonOn(!isOn);
      setIsOn(!isOn);
    };
    const renderOption = (value: ComparisonFilter, label: string) => (
      <option value={value}>{`${label} (${view?.counts[value] ?? 0})`}</option>
    );
    const skippedFiles = result?.skippedFiles ?? [];
    const error = tableAnswer?.error;
    return (
      <>
        {/* A disabled button shows no tooltip in some browsers, so its wrapper has it. */}
        <span
          title={
            isVanillaPack
              ? localized.viewerCompareVanillaPack || "This is a vanilla pack: there is nothing to compare it with"
              : localized.viewerCompareTitle ||
                "Mark what this table changes compared with vanilla, and the rows another file overrides"
          }
        >
          <button
            type="button"
            onClick={toggle}
            disabled={isVanillaPack}
            aria-pressed={isActive}
            className={buttonClass}
          >
            {localized.viewerCompareWithVanilla || "Compare with vanilla"}
          </button>
        </span>
        {isActive && view && (
          <select
            value={filter}
            onChange={(event) => setFilterChoice({ tableKey, filter: event.target.value as ComparisonFilter })}
            aria-label={localized.viewerCompareFilter || "Rows to show"}
            title={localized.viewerCompareFilter || "Rows to show"}
            className="px-2 py-1 text-sm border border-gray-300 rounded dark:border-gray-600 dark:bg-gray-700 dark:text-white"
          >
            {renderOption("all", localized.viewerCompareAllRows || "All rows")}
            <optgroup label={localized.viewerCompareGroupChanges || "Compared with vanilla"}>
              {renderOption("changed", localized.viewerCompareChangedRows || "Changed or new")}
              {renderOption("identical", localized.viewerCompareIdenticalRows || "Identical to vanilla")}
            </optgroup>
            <optgroup label={localized.viewerCompareGroupEffect || "Effect in the game"}>
              {renderOption("overridden", localized.viewerCompareOverriddenRows || "Overridden by another file")}
              {(view.counts.sameName > 0 || filter === "sameName") &&
                renderOption("sameName", localized.viewerCompareSameNameRows || "Same file name in another pack")}
            </optgroup>
          </select>
        )}
        {isActive && !isUpToDate && (
          <span role="status" className="text-sm text-gray-400">
            {localized.viewerComparing || "Comparing…"}
          </span>
        )}
        {error !== undefined && isUpToDate && (
          <span role="alert" title={error} className="max-w-xs truncate text-sm text-red-400">
            {(localized.viewerCompareFailed || "Comparison failed: {{error}}").replace("{{error}}", () => error)}
          </span>
        )}
        {result?.hasKeys === false && (
          <span role="status" className="text-sm text-amber-400">
            {localized.viewerCompareNoKeys || "This table has no key columns, so its rows cannot be compared"}
          </span>
        )}
        {skippedFiles.length > 0 && (
          <span
            title={skippedFiles.map((file) => `${file.packLabel}: ${file.filePath}`).join("\n")}
            className="text-sm text-amber-400"
          >
            {(localized.viewerCompareSkippedFiles || "Files not fully compared: {{count}}").replace(
              "{{count}}",
              String(skippedFiles.length),
            )}
          </span>
        )}
      </>
    );
  }, [filter, isActive, isOn, isUpToDate, isVanillaPack, localized, result, tableAnswer, tableKey, view]);

  return useMemo(
    () => ({ id: "comparison", ...gridParts, clearRowFilter, getMenuItems, toolbar }),
    [clearRowFilter, getMenuItems, gridParts, toolbar],
  );
};
