import React, {
  Fragment,
  useCallback,
  useContext,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  memo,
  useState,
} from "react";
import { createPortal } from "react-dom";
import { Resizable } from "re-resizable";
import { useAppDispatch, useAppSelector, useEventCallback } from "../../hooks";
import { AgGridReact, type CustomCellRendererProps } from "ag-grid-react";
import type {
  CellEditingStartedEvent,
  CellContextMenuEvent,
  CellDoubleClickedEvent,
  CellMouseDownEvent,
  CellMouseOverEvent,
  CellValueChangedEvent,
  ColDef,
} from "ag-grid-community";
import { AllCommunityModule, ModuleRegistry } from "ag-grid-community";
import { DEFAULT_DB_TABLE_ROOT, getDBPackedFilePath, getPackNameFromPath } from "../../utility/packFileHelpers";
import { buildDefaultCellValue, buildDefaultRowSchemaFields, parseEditedCellValue } from "../../utility/dbRowCells";
import { AmendedSchemaField, DBVersion, Field, PackedFile, SCHEMA_FIELD_TYPE } from "../../packFileTypes";
import { addToast, setDeepCloneTarget, setViewerTableOptions } from "@/src/appSlice";
import { dataFromBackend } from "./packDataStore";
import debounce from "just-debounce-it";
import {
  clearPreparedTableForPackedFile,
  ColumnWidthHint,
  getPreparedTable,
  PreparedTableData,
  PreparedRowData,
  setPreparedTable,
  TableCellValue,
} from "./tablePrepCache";
import type { ShowViewerDialog } from "./viewerDialogs";
import {
  buildKeyPrefixDisplay,
  getColumnDisplayOrder,
  getPercentileWidth,
  getPlacementKeyColumns,
  pickPercentileSamples,
  type KeyPrefixDisplay,
} from "./viewerHelpers";
import { VIEWER_TABLE_TEXT_SIZE_MAX, VIEWER_TABLE_TEXT_SIZE_MIN } from "../../utility/viewerTableOptions";
import { makeSelectCurrentPackData, makeSelectCurrentPackUnsavedFiles } from "./viewerSelectors";
import { vanillaPackNames } from "@/src/supportedGames";
import { isDBCloneTableIgnored } from "@/src/utility/dbCloneTableRouting";
import CopyIntoSubmenu from "./CopyIntoSubmenu";
import TableOptionsMenu, { TableOptionCheckbox } from "./TableOptionsMenu";
import type { CopyIntoSource, ViewerPackTarget } from "./PackTablesTreeView";
import { getFullySelectedRowIndices, getRowsForCopy, getSelectedRowIndices } from "./copyRows";
import localizationContext from "../../localizationContext";
import { getGridViewport, scrollGridBy, updateCellEditorSpace } from "./gridScrolling";
import type {
  TableActionTarget,
  TableCellEdit,
  TableEditBatch,
  TableEditOutcome,
  TableFeature,
  TableFeatureContext,
  TableRowTarget,
} from "./tableFeatures/types";
import { useTableFeatures } from "./tableFeatures/useTableFeatures";

const BIG_TABLE_ROW_THRESHOLD = 20000;
const BIG_TABLE_CELL_THRESHOLD = 2000000;
// What a row adds to the text size, so that row heights follow it. Less in large tables.
const BIG_TABLE_ROW_SPACING_PX = 12;
const NORMAL_TABLE_ROW_SPACING_PX = 16;
/** Floor for a numeric column; above this they are sized to their values like text ones. */
const NUMERIC_COLUMN_MIN_WIDTH_PX = 44;
const CHECKBOX_COL_WIDTH_PX = 32;
/** The most a column takes for its values, however long they are. Dragging it wider still works. */
const COLUMN_MAX_CONTENT_WIDTH_PX = 260;
/** Columns are sized to this share of their rows, so that a few long values do not set the width for all. */
const COLUMN_WIDTH_PERCENTILE = 0.95;
const COLUMN_WIDTH_MAX_SAMPLES = 8;
const FIXED_SIZING_ROW_THRESHOLD = 1000;
const TABLE_PREP_CACHE_VERSION = 6;
const ROW_INDEX_COLUMN_MIN_WIDTH = 50;
const ROW_INDEX_COLUMN_PADDING_PX = 20;
const SELECTION_AUTO_SCROLL_EDGE_PX = 32;
/** How far the pointer leaves the middle-button anchor before the table starts moving. */
const MIDDLE_AUTO_SCROLL_DEAD_ZONE_PX = 12;
const MIDDLE_AUTO_SCROLL_SPEED = 0.18;
const MIDDLE_AUTO_SCROLL_MAX_STEP_PX = 40;
/**
 * Narrower than this and hiding columns is not worth offering: the table already fits, and dropping
 * a column the reader can see would cost more than the width it saves. Above it, hiding is on
 * unless it is turned off, since a table this wide is the case the toggle exists for.
 */
const HIDE_DEFAULT_COLUMNS_MIN_COLUMN_COUNT = 12;
const NOTE_WIDTH_SAMPLE_ROWS = 2000;
const NOTE_WIDTH_TARGET_PERCENTILE = 0.95;
const NOTE_MAX_WIDTH_PX = 280;
/** The margin of `.pack-table-cell-note`. */
const NOTE_GAP_PX = 8;
/** Enough hidden columns named in the tooltip to be useful without turning it into a wall of text. */
const HIDDEN_COLUMN_TOOLTIP_LIMIT = 30;
/** Below this the middle button counts as a click, which leaves auto-scroll running after the release. */
const MIDDLE_AUTO_SCROLL_DRAG_THRESHOLD_PX = 8;
const SELECTION_AUTO_SCROLL_MAX_STEP_PX = 24;
const CONTEXT_MENU_VIEWPORT_PADDING_PX = 8;
/**
 * The font cells render in at the chosen text size. index.css draws them at the same size, through
 * `--pack-table-font-size`: measuring smaller than that leaves every column narrower than its contents.
 */
const getGridCellFont = (textSize: number): string => `400 ${textSize}px "Inter", "Roboto", Arial, sans-serif`;
const TEXT_COLUMN_WIDTH_CHAR_PX = 9;
/**
 * Space a cell needs around its value: twice the `--ag-cell-horizontal-padding` set on the grid in
 * index.css, plus the cell's 1px borders and a little slack.
 */
const CELL_CONTENT_PADDING_PX = 24;
/**
 * Fallback for the space a header puts around its text, used for the first paint only - after that
 * the real figure is measured off a rendered header. Deliberately generous: too small clips headers,
 * too large only wastes width for one frame.
 *
 * It is not worth deriving by hand. The gutters come from the header cell's padding, a negative
 * margin and a padding on the label inside it, and whatever the theme adds around those, and every
 * attempt to add that up from the stylesheets got a different answer than the browser did.
 */
const HEADER_CHROME_FALLBACK_PX = 40;
/** Ignore a measurement outside this range: the grid was not laid out yet, or the DOM moved on. */
const HEADER_CHROME_PLAUSIBLE_RANGE_PX = { min: 4, max: 200 };
const TEXT_COLUMN_WIDTH_MIN_PX = 64;
/**
 * How much width the pinned key column may take for its values.
 *
 * Pinned, this column is paid for by every column to its right - it is width the table never gets
 * back however far it is scrolled - so the longest value in it is not allowed to set the width for
 * all the rest. Past this the value ellipsises, and hovering the cell shows the whole of it.
 */
const PINNED_KEY_COLUMN_MAX_CONTENT_WIDTH_PX = 280;
const GRID_HEADER_FONT = '500 14px "Inter", "Roboto", Arial, sans-serif';
const HEADER_ICON_WIDTH_PX = 22;
const COLUMN_HEADER_DISPLAY_NAMES: Record<string, string> = {
  "additional building requirement": "viewerColumnBuildingRequirement",
  "campaign cap": "viewerColumnCampaignCap",
  "create time": "viewerColumnCreationTime",
  "multiplayer cap": "viewerColumnMultiplayerCap",
  "multiplayer cost": "viewerColumnMultiplayerCost",
  "num men": "viewerColumnMen",
  "num ships": "viewerColumnShips",
};

const TEXT_SIZE_OPTIONS = Array.from(
  { length: VIEWER_TABLE_TEXT_SIZE_MAX - VIEWER_TABLE_TEXT_SIZE_MIN + 1 },
  (_value, index) => VIEWER_TABLE_TEXT_SIZE_MIN + index,
);

const AG_GRID_MODULES_KEY = "__whmmAgGridModulesRegistered";
const globalAny = globalThis as unknown as Record<string, unknown>;
if (!globalAny[AG_GRID_MODULES_KEY]) {
  ModuleRegistry.registerModules([AllCommunityModule]);
  globalAny[AG_GRID_MODULES_KEY] = true;
}

type RowData = PreparedRowData;
type SelectionRange = { startRow: number; endRow: number; startCol: number; endCol: number };
type DragSelectionState = {
  mode: "cells" | "row";
  anchorRow: number;
  anchorCol: number;
  baseRanges: SelectionRange[];
};

export type GoToReferenceRequest = {
  sourcePackPath: string;
  sourceDBFolder?: string;
  sourceDBSubname: string;
  targetTableName: string;
  targetColumnName: string;
  value: string;
};

export type ReferenceNavigationRequest = {
  requestId: number;
  target: DBTableSelection;
  targetColumnName: string;
  value: string;
};

type ReferenceSelection = {
  requestId: number;
  /** Index of the row in the table's data, whatever the grid is sorted or filtered by. */
  sourceRowIndex: number;
  /** Selects this cell; the whole row when absent. */
  colIndex?: number;
};

export type SearchNavigationRequest = {
  requestId: number;
  target: DBTableSelection;
  /** Zero-based row index for a DB result. */
  rowIndex?: number;
  /** Loc results identify their row by its key because vanilla loc search is cache-backed. */
  rowKey?: string;
  /** Selects this column's cell instead of the whole row. */
  columnName?: string;
};

let textMeasureContext: CanvasRenderingContext2D | undefined;

const getColumnFieldKey = (colIndex: number): string => String(colIndex);

/** Every row carries its index in the table's data, so it is found again however the grid has moved it. */
const getSourceRowIndex = (row: Pick<PreparedRowData, "__rowId"> | undefined): number | undefined =>
  row === undefined ? undefined : Number(row.__rowId);

const IN_CELL_EDITOR_SELECTOR =
  "input, textarea, select, [contenteditable='true'], .ag-cell-inline-editing, .ag-rich-select, .ag-popup-editor";

const measureTextWidth = (text: string, font: string): number => {
  if (text.length === 0) return 0;
  if (typeof document === "undefined") {
    return Math.ceil(text.length * TEXT_COLUMN_WIDTH_CHAR_PX);
  }

  if (!textMeasureContext) {
    textMeasureContext = document.createElement("canvas").getContext("2d") ?? undefined;
  }

  if (!textMeasureContext) {
    return Math.ceil(text.length * TEXT_COLUMN_WIDTH_CHAR_PX);
  }

  textMeasureContext.font = font;
  return Math.ceil(textMeasureContext.measureText(text).width);
};

/** A cell's text width. Numeric cells use tabular figures, which the canvas does not: every digit is a zero there. */
const measureCellText = (text: string, font: string, isNumeric: boolean): number =>
  measureTextWidth(isNumeric ? text.replace(/\d/g, "0") : text, font);

/** The widest of a column's sample values, with the room a cell needs around it. Zero without any. */
const getSampleContentWidth = (samples: readonly string[], font: string, isNumeric: boolean): number => {
  if (samples.length === 0) return 0;
  const textWidth = samples.reduce((widest, sample) => Math.max(widest, measureCellText(sample, font, isNumeric)), 0);
  return Math.ceil(textWidth + CELL_CONTENT_PADDING_PX);
};

/**
 * Measured once per session, then reused: the header chrome is the same for every grid.
 */
let measuredHeaderChromePx: number | undefined;

/**
 * How much of a header cell's width is taken by everything other than its text, read off the
 * rendered grid.
 *
 * An unsorted header specifically, because a sorted one widens its left gutter for the arrow and
 * would have every column reserving space for a sort that is not there. Spelled as "not sorted
 * either way" rather than looking for `ag-header-cell-sorted-none`, which ag-grid does not put on a
 * header until that header has been sorted once.
 */
const measureHeaderChrome = (gridRoot: HTMLElement): number | undefined => {
  const headerCell = gridRoot.querySelector<HTMLElement>(
    ".pack-table-header:not(.ag-header-cell-sorted-asc):not(.ag-header-cell-sorted-desc)",
  );
  // The text element is flex-sized to whatever the label leaves it, so the difference is the chrome.
  const headerText = headerCell?.querySelector<HTMLElement>(".ag-header-cell-text");
  if (!headerCell || !headerText) return undefined;

  const chrome = Math.ceil(headerCell.getBoundingClientRect().width - headerText.getBoundingClientRect().width);
  if (chrome < HEADER_CHROME_PLAUSIBLE_RANGE_PX.min) return undefined;
  if (chrome > HEADER_CHROME_PLAUSIBLE_RANGE_PX.max) return undefined;
  return chrome;
};

const fieldTypeToCellType = (fieldType: SCHEMA_FIELD_TYPE): "numeric" | "checkbox" | "text" => {
  switch (fieldType) {
    case "I64":
    case "F32":
    case "I32":
    case "I16":
    case "F64":
      return "numeric";
    case "Boolean":
      return "checkbox";
    default:
      return "text";
  }
};

const resolveCellValue = (cell: AmendedSchemaField): TableCellValue => {
  if (cell.type === "Boolean") {
    return cell.resolvedKeyValue !== "0";
  }
  if (cell.type === "OptionalStringU8" && cell.resolvedKeyValue === "0") {
    return "";
  }
  return cell.resolvedKeyValue;
};

const compareNumericCells = (first: unknown, second: unknown): number => Number(first) - Number(second);

const getReferenceValue = (value: TableCellValue | string | undefined): string => {
  if (typeof value === "boolean") return value ? "1" : "0";
  return value == null ? "" : String(value);
};

const formatFloatDisplayValue = (value: TableCellValue | null | undefined): string => {
  if (typeof value !== "string") return value == null ? "" : String(value);

  const normalizedValue = value.trim();
  if (!/^-?\d+\.0+$/.test(normalizedValue)) return value;

  return normalizedValue.replace(/\.0+$/, "");
};

/**
 * A cell value reduced to the string the grid draws, so two of them can be compared. Floats go
 * through the display formatter because the schema default for one is written "0" while the stored
 * cell reads "0.0" - the same value, and the same thing on screen.
 */
const toComparableCellValue = (value: TableCellValue | null | undefined, fieldType: SCHEMA_FIELD_TYPE): string => {
  if (typeof value === "boolean") return value ? "1" : "0";
  const text = value == null ? "" : String(value);
  return fieldType === "F32" || fieldType === "F64" ? formatFloatDisplayValue(text) : text;
};

/**
 * What each column holds where nobody has set anything: exactly what Add Row would put there, since
 * both go through buildDefaultCellValue.
 */
const getColumnDefaultValues = (currentSchema: DBVersion): string[] =>
  currentSchema.fields.map((field) =>
    toComparableCellValue(
      resolveCellValue(buildDefaultCellValue(field.name, field.field_type, field.default_value ?? "", field.is_key)),
      field.field_type,
    ),
  );

/**
 * Columns where every row still holds the schema default. Most tables in a mod touch a handful of
 * columns and leave dozens untouched, and those dozens are what makes the table unreadably wide.
 *
 * Key columns are never reported, whatever they hold: they are what identifies the row, so hiding
 * one would leave the rows it names anonymous. An empty table reports nothing either - every column
 * of it is trivially all-default, and hiding the lot would leave nothing to add a row to.
 */
const findAllDefaultColumnIndexes = (
  rows: RowData[],
  currentSchema: DBVersion,
  keyColumnNamesUnderscore: string[],
): Set<number> => {
  const allDefaultColumns = new Set<number>();
  if (rows.length === 0) return allDefaultColumns;

  const columnDefaultValues = getColumnDefaultValues(currentSchema);
  const keyColumnSet = new Set(keyColumnNamesUnderscore);

  for (let colIndex = 0; colIndex < currentSchema.fields.length; colIndex++) {
    const field = currentSchema.fields[colIndex];
    if (!field || field.is_key || keyColumnSet.has(field.name)) continue;

    const fieldKey = getColumnFieldKey(colIndex);
    const defaultValue = columnDefaultValues[colIndex];
    const isAllDefault = rows.every((row) => toComparableCellValue(row[fieldKey], field.field_type) === defaultValue);
    if (isAllDefault) allDefaultColumns.add(colIndex);
  }

  return allDefaultColumns;
};

const NO_HIDDEN_COLUMNS: ReadonlySet<number> = new Set<number>();

const toggleButtonClass = (isActive: boolean): string =>
  "px-2 py-1 text-sm rounded border " +
  (isActive
    ? "bg-blue-700 border-blue-500 text-white hover:bg-blue-600"
    : "bg-gray-700 border-gray-600 text-gray-200 hover:bg-gray-600");

const getDisplayColumnHeader = (headerName: string, localized: Record<string, string>): string => {
  const localizationKey = COLUMN_HEADER_DISPLAY_NAMES[headerName];
  return (
    (localizationKey && localized[localizationKey]) ||
    (localizationKey
      ? ({
          viewerColumnBuildingRequirement: "building req.",
          viewerColumnCampaignCap: "camp. cap",
          viewerColumnCreationTime: "creation time",
          viewerColumnMultiplayerCap: "MP cap",
          viewerColumnMultiplayerCost: "MP cost",
          viewerColumnMen: "men",
          viewerColumnShips: "ships",
        }[localizationKey] ?? headerName)
      : headerName)
  );
};

const getColumnHeaderTooltip = (
  tableName: string,
  field: DBVersion["fields"][number],
  headerName: string,
  localized: Record<string, string>,
): string => {
  const referencingTables = [
    ...new Set(
      (dataFromBackend.DBFieldsReferencedBy?.[tableName]?.[field.name] ?? [])
        .map(([referencingTable]) => referencingTable)
        .filter(Boolean),
    ),
  ];

  const lines = [headerName];
  const referencedTable = field.is_reference?.[0];
  if (referencedTable) {
    lines.push(localized.viewerReferencesTable || "References table:", referencedTable);
  }
  if (referencingTables.length > 0) {
    lines.push(localized.viewerReferencedByTables || "Referenced by tables:", ...referencingTables);
  }
  return lines.join("\n");
};

/**
 * What the header alone needs, with no floor of its own.
 *
 * A floor here would apply to every column type, which is what made a checkbox column as wide as a
 * column of text. The per-type floor belongs with the content width instead.
 */
const getHeaderMinWidth = (headerName: string, iconCount: number, chromePx: number): number => {
  const iconWidth = iconCount * HEADER_ICON_WIDTH_PX;
  if (headerName.length === 0) return chromePx + iconWidth;

  const words = headerName.split(/\s+/).filter(Boolean);
  // The header wraps onto two lines, so it has to fit whichever is wider: its longest single word,
  // or half of the whole thing.
  const longestWordWidth = words.reduce((maxWidth, word) => {
    return Math.max(maxWidth, measureTextWidth(word, GRID_HEADER_FONT));
  }, 0);
  const fullHeaderWidth = measureTextWidth(headerName, GRID_HEADER_FONT);
  const twoLineWidth = Math.ceil(fullHeaderWidth / 2);

  return Math.ceil(Math.max(longestWordWidth, twoLineWidth) + chromePx + iconWidth);
};

const buildTableCacheKey = (
  packPath: string,
  packedFilePath: string,
  packFile: PackedFile,
  schema: DBVersion,
): string => {
  // The paths come first: `clearPreparedTableForPackedFile` finds a table's entries by them.
  return [
    packPath,
    packedFilePath,
    TABLE_PREP_CACHE_VERSION,
    packFile.file_size,
    packFile.start_pos,
    schema.version,
    packFile.schemaFields?.length ?? 0,
  ].join("|");
};

/** Independent of the font, so that another text size only measures the samples again. */
const getColumnWidthHint = (
  rows: RowData[],
  columnType: "numeric" | "checkbox" | "text",
  colIndex: number,
): ColumnWidthHint | undefined => {
  // Checkboxes are a fixed size.
  if (columnType === "checkbox") return undefined;

  const fieldKey = getColumnFieldKey(colIndex);
  const values = rows.map((row) =>
    columnType === "numeric" ? formatFloatDisplayValue(row[fieldKey]) : String(row[fieldKey] ?? ""),
  );
  return { samples: pickPercentileSamples(values, COLUMN_WIDTH_PERCENTILE, COLUMN_WIDTH_MAX_SAMPLES) };
};

const prepareTableData = (
  packFile: PackedFile,
  currentSchema: DBVersion,
  keyColumnNamesUnderscore: string[],
): PreparedTableData => {
  const schemaFields = (packFile.schemaFields as AmendedSchemaField[] | undefined) || [];
  const columnCount = currentSchema.fields.length;
  const rowCount = columnCount > 0 ? Math.ceil(schemaFields.length / columnCount) : 0;

  const keyColumnNames = currentSchema.fields
    .filter((field) => keyColumnNamesUnderscore.includes(field.name))
    .map((field) => field.name.replaceAll("_", " "));

  const columnHeaders = currentSchema.fields.map((field) => field.name.replaceAll("_", " "));
  const columns = currentSchema.fields.map((field) => ({ type: fieldTypeToCellType(field.field_type) }));
  const keyColumnNameSet = new Set(keyColumnNames);

  const columnFilterOptions = [...columnHeaders]
    .map((header, index) => ({ header, index }))
    .sort((first, second) => {
      const isFirstKey = keyColumnNameSet.has(first.header);
      const isSecondKey = keyColumnNameSet.has(second.header);
      if (isFirstKey === isSecondKey) return first.index - second.index;
      return isFirstKey ? -1 : 1;
    })
    .map(({ header }) => header);

  const chunkedTable: AmendedSchemaField[][] = Array.from({ length: rowCount }, () => []);
  const data: RowData[] = Array.from({ length: rowCount }, (_value, rowIndex) => ({ __rowId: String(rowIndex) }));
  const lowerCaseColumnValues: string[][] = Array.from({ length: columnCount }, () => new Array(rowCount));

  for (let rowIndex = 0; rowIndex < rowCount; rowIndex++) {
    for (let colIndex = 0; colIndex < columnCount; colIndex++) {
      const fieldIndex = rowIndex * columnCount + colIndex;
      const cell = schemaFields[fieldIndex];
      if (!cell) continue;

      chunkedTable[rowIndex].push(cell);
      const cellValue = resolveCellValue(cell);
      data[rowIndex][getColumnFieldKey(colIndex)] = cellValue;
      lowerCaseColumnValues[colIndex][rowIndex] = String(cell.resolvedKeyValue).toLowerCase();
    }
  }

  const columnWidthHints = columns.map((column, colIndex) => getColumnWidthHint(data, column.type, colIndex));

  return {
    chunkedTable,
    data,
    columnHeaders,
    columns,
    columnWidthHints,
    columnFilterOptions,
    keyColumnNames,
    lowerCaseColumnValues,
  };
};

const getResolvedCellLowerCase = (value: string): string => value.toLowerCase();

const updatePreparedTableDataCell = (
  preparedTableData: PreparedTableData,
  rowIndex: number,
  colIndex: number,
  nextValue: TableCellValue,
  resolvedKeyValue: string,
): PreparedTableData => {
  const nextRow = {
    ...preparedTableData.data[rowIndex],
    [getColumnFieldKey(colIndex)]: nextValue,
  };
  const nextData = [...preparedTableData.data];
  nextData[rowIndex] = nextRow;

  const nextChunkedRow = [...preparedTableData.chunkedTable[rowIndex]];
  const previousCell = nextChunkedRow[colIndex];
  if (previousCell) {
    nextChunkedRow[colIndex] = {
      ...previousCell,
      resolvedKeyValue,
    };
  }
  const nextChunkedTable = [...preparedTableData.chunkedTable];
  nextChunkedTable[rowIndex] = nextChunkedRow;

  const nextLowerCaseColumn = [...(preparedTableData.lowerCaseColumnValues[colIndex] || [])];
  nextLowerCaseColumn[rowIndex] = getResolvedCellLowerCase(resolvedKeyValue);
  const nextLowerCaseColumnValues = [...preparedTableData.lowerCaseColumnValues];
  nextLowerCaseColumnValues[colIndex] = nextLowerCaseColumn;

  const nextColumnWidthHints = [...preparedTableData.columnWidthHints];
  nextColumnWidthHints[colIndex] = getColumnWidthHint(nextData, preparedTableData.columns[colIndex].type, colIndex);

  return {
    ...preparedTableData,
    data: nextData,
    chunkedTable: nextChunkedTable,
    lowerCaseColumnValues: nextLowerCaseColumnValues,
    columnWidthHints: nextColumnWidthHints,
  };
};

const appendPreparedTableDataRow = (
  preparedTableData: PreparedTableData,
  appendedRowFields: AmendedSchemaField[],
): PreparedTableData => {
  const nextRowIndex = preparedTableData.data.length;
  const nextRow: RowData = { __rowId: String(nextRowIndex) };
  appendedRowFields.forEach((cell, colIndex) => {
    nextRow[getColumnFieldKey(colIndex)] = resolveCellValue(cell);
  });

  const nextData = [...preparedTableData.data, nextRow];
  const nextChunkedTable = [...preparedTableData.chunkedTable, appendedRowFields];
  const nextLowerCaseColumnValues = preparedTableData.lowerCaseColumnValues.map((columnValues, colIndex) => [
    ...columnValues,
    getResolvedCellLowerCase(appendedRowFields[colIndex]?.resolvedKeyValue ?? ""),
  ]);
  const nextPreparedTableData = {
    ...preparedTableData,
    data: nextData,
    chunkedTable: nextChunkedTable,
    lowerCaseColumnValues: nextLowerCaseColumnValues,
  };
  const nextColumnWidthHints = preparedTableData.columns.map((column, colIndex) =>
    getColumnWidthHint(nextData, column.type, colIndex),
  );

  return {
    ...nextPreparedTableData,
    columnWidthHints: nextColumnWidthHints,
  };
};

const removePreparedTableDataRows = (preparedTableData: PreparedTableData, rowIndices: number[]): PreparedTableData => {
  const rowsToRemove = new Set(rowIndices);
  if (rowsToRemove.size === 0) return preparedTableData;

  const nextData = preparedTableData.data
    .filter((_row, rowIndex) => !rowsToRemove.has(rowIndex))
    .map((row, rowIndex) => ({ ...row, __rowId: String(rowIndex) }));
  const nextPreparedTableData = {
    ...preparedTableData,
    data: nextData,
    chunkedTable: preparedTableData.chunkedTable.filter((_row, rowIndex) => !rowsToRemove.has(rowIndex)),
    lowerCaseColumnValues: preparedTableData.lowerCaseColumnValues.map((columnValues) =>
      columnValues.filter((_value, rowIndex) => !rowsToRemove.has(rowIndex)),
    ),
  };

  return {
    ...nextPreparedTableData,
    columnWidthHints: preparedTableData.columns.map((column, colIndex) =>
      getColumnWidthHint(nextData, column.type, colIndex),
    ),
  };
};

const copyTextToClipboard = async (text: string): Promise<void> => {
  try {
    await navigator.clipboard.writeText(text);
    return;
  } catch {
    // Fallback for environments where `navigator.clipboard` is unavailable/blocked.
    const el = document.createElement("textarea");
    el.value = text;
    el.setAttribute("readonly", "true");
    el.style.position = "fixed";
    el.style.top = "0";
    el.style.left = "0";
    el.style.opacity = "0";
    document.body.appendChild(el);
    el.focus();
    el.select();
    document.execCommand("copy");
    document.body.removeChild(el);
  }
};

const normalizeSelectionRange = (
  startRow: number,
  startCol: number,
  endRow: number,
  endCol: number,
): SelectionRange => ({
  startRow: Math.min(startRow, endRow),
  endRow: Math.max(startRow, endRow),
  startCol: Math.min(startCol, endCol),
  endCol: Math.max(startCol, endCol),
});

const appendSelectionRange = (ranges: SelectionRange[], nextRange: SelectionRange): SelectionRange[] => {
  const normalizedRange = normalizeSelectionRange(
    nextRange.startRow,
    nextRange.startCol,
    nextRange.endRow,
    nextRange.endCol,
  );
  const alreadyPresent = ranges.some(
    (range) =>
      range.startRow === normalizedRange.startRow &&
      range.endRow === normalizedRange.endRow &&
      range.startCol === normalizedRange.startCol &&
      range.endCol === normalizedRange.endCol,
  );

  return alreadyPresent ? ranges : [...ranges, normalizedRange];
};

const filterFullColumnSelections = (ranges: SelectionRange[], rowCount: number): SelectionRange[] => {
  if (rowCount <= 0) return [];
  return ranges.filter((range) => range.startRow === 0 && range.endRow === rowCount - 1);
};

const hasAdditiveSelectionModifier = (event?: Pick<MouseEvent, "shiftKey" | "ctrlKey" | "metaKey"> | null): boolean =>
  !!event && (event.shiftKey || event.ctrlKey || event.metaKey);

/** One frame of middle-button auto-scroll: still inside the dead zone, or faster the further out. */
const getMiddleAutoScrollStep = (distance: number): number => {
  const magnitude = Math.abs(distance) - MIDDLE_AUTO_SCROLL_DEAD_ZONE_PX;
  if (magnitude <= 0) return 0;

  const step = Math.min(MIDDLE_AUTO_SCROLL_MAX_STEP_PX, magnitude * MIDDLE_AUTO_SCROLL_SPEED);
  return distance < 0 ? -step : step;
};

const getAutoScrollDelta = (pointer: number, start: number, end: number): number => {
  const distanceToStart = pointer - start;
  if (distanceToStart < SELECTION_AUTO_SCROLL_EDGE_PX) {
    const intensity = (SELECTION_AUTO_SCROLL_EDGE_PX - distanceToStart) / SELECTION_AUTO_SCROLL_EDGE_PX;
    return -Math.ceil(SELECTION_AUTO_SCROLL_MAX_STEP_PX * Math.min(Math.max(intensity, 0), 1));
  }

  const distanceToEnd = end - pointer;
  if (distanceToEnd < SELECTION_AUTO_SCROLL_EDGE_PX) {
    const intensity = (SELECTION_AUTO_SCROLL_EDGE_PX - distanceToEnd) / SELECTION_AUTO_SCROLL_EDGE_PX;
    return Math.ceil(SELECTION_AUTO_SCROLL_MAX_STEP_PX * Math.min(Math.max(intensity, 0), 1));
  }

  return 0;
};

/**
 * The value of a pinned key cell, in a span of its own.
 *
 * The cell element is the full column width, so a background on it would reach across the columns
 * beside it. The span is only as wide as the text, which is what the hover expansion needs: a box
 * that covers the value and nothing else.
 *
 * The repeated prefix is a span of its own inside that one, drawn only while the cell is hovered:
 * out of the way when the column is being scanned, and back - dimmed, in place, and without the
 * value having moved - when the expansion is showing the whole key.
 */
type GetCellNote = (row: RowData | undefined, colIndex: number) => string | undefined;

const NO_NOTE_WIDTHS: ReadonlyMap<number, number> = new Map<number, number>();

/** The room each text column needs for its notes, beside what its own values take. */
const getNoteWidths = (
  rows: RowData[],
  columns: Array<{ type?: string }>,
  getNote: NonNullable<TableFeature["getCellNote"]>,
  font: string,
): ReadonlyMap<number, number> => {
  const widths = new Map<number, number>();
  const sample = rows.slice(0, NOTE_WIDTH_SAMPLE_ROWS);
  columns.forEach((column, colIndex) => {
    if (column.type !== "text") return;
    const noteWidths = sample.flatMap((row) => {
      const note = getNote(Number(row.__rowId), colIndex);
      return note ? [measureTextWidth(note, font)] : [];
    });
    if (noteWidths.length === 0) return;
    const width = getPercentileWidth(noteWidths, NOTE_WIDTH_TARGET_PERCENTILE, 0, NOTE_MAX_WIDTH_PX);
    widths.set(colIndex, width + NOTE_GAP_PX);
  });
  return widths;
};

const PinnedKeyCellRenderer = (
  props: CustomCellRendererProps & { shortened?: Map<string, string>; getNote?: GetCellNote },
) => {
  const full = props.value == null ? "" : String(props.value);
  const shown = props.shortened?.get(full);
  const note = props.getNote?.(props.data, Number(props.column?.getColId()));
  return (
    <span className="pack-table-pinned-key-value">
      {shown !== undefined && (
        <span className="pack-table-pinned-key-prefix">{full.slice(0, full.length - shown.length)}</span>
      )}
      {shown ?? full}
      {note && <span className="pack-table-cell-note">{note}</span>}
    </span>
  );
};

/** A text value with a feature's dimmed note after it. */
const NotedCellRenderer = (props: CustomCellRendererProps & { getNote?: GetCellNote }) => {
  const value = props.value == null ? "" : String(props.value);
  const note = props.getNote?.(props.data, Number(props.column?.getColId()));
  if (!note) return <>{value}</>;
  return (
    <>
      {value}
      <span className="pack-table-cell-note">{note}</span>
    </>
  );
};

/** A cell's whole value when the grid draws only part of it, for its tooltip. */
const getCutOffValue = (
  gridRoot: HTMLElement | null,
  rowIndex: number | null | undefined,
  colId: string,
  value: string,
): string | undefined => {
  const cell = gridRoot?.querySelector<HTMLElement>(`.ag-row[row-index="${rowIndex}"] .ag-cell[col-id="${colId}"]`);
  if (!cell) return undefined;
  const text = cell.querySelector<HTMLElement>(".ag-cell-value") ?? cell;
  return [cell, text].some((element) => element.scrollWidth > element.clientWidth) ? value : undefined;
};

const BLOCKED_EDIT_TOAST_MS = 5000;

const AgGridWrapper = memo(
  ({
    rowData,
    columns,
    columnHeaders,
    columnWidthHints,
    canEditTable,
    canDeepCloneTable,
    onBlockedEdit,
    onCellValueChangedCallback,
    onAddRow,
    onDeleteRows,
    onContextMenuCallback,
    onGoToReference,
    referenceSelection,
    onReferenceSelectionHandled,
    searchSelection,
    onSearchSelectionHandled,
    onCopyRowsInto,
    otherOpenPacks,
    showDialog,
    sourcePackPath,
    sourceDBFolder,
    sourceDBSubname,
    tableName,
    keyColumnNamesUnderscore,
    currentSchema,
    isBigTable,
    rowCount,
    tableSelectionKey,
    hiddenColumnIndexes,
    columnToReveal,
    keyColumnIndexes,
    isKeyColumnFirst,
    isKeyColumnPinned,
    textSize,
    features,
    getSourceRowNote,
  }: {
    rowData: RowData[];
    columns: Array<{ type: "numeric" | "checkbox" | "text" }>;
    columnHeaders: string[];
    columnWidthHints: Array<ColumnWidthHint | undefined>;
    canEditTable: boolean;
    canDeepCloneTable: boolean;
    /** Somebody tried to edit a cell of a table that cannot be edited. */
    onBlockedEdit: () => void;
    onCellValueChangedCallback: (event: CellValueChangedEvent<RowData>) => void;
    onAddRow?: () => void | Promise<void>;
    onDeleteRows?: (rowIndices: number[]) => Promise<boolean>;
    onContextMenuCallback: (row: number, col: number) => void;
    onGoToReference?: (request: GoToReferenceRequest) => void;
    referenceSelection?: ReferenceSelection;
    onReferenceSelectionHandled?: (requestId: number) => void;
    searchSelection?: ReferenceSelection;
    onSearchSelectionHandled?: (requestId: number) => void;
    onCopyRowsInto?: (rowIndices: number[], targetPackPath: string, openAfterCopy: boolean) => void | Promise<void>;
    otherOpenPacks?: ViewerPackTarget[];
    showDialog: ShowViewerDialog;
    sourcePackPath: string;
    sourceDBFolder?: string;
    sourceDBSubname: string;
    tableName: string;
    keyColumnNamesUnderscore: string[];
    currentSchema: DBVersion;
    isBigTable: boolean;
    rowCount: number;
    tableSelectionKey: string;
    hiddenColumnIndexes: ReadonlySet<number>;
    /** Scrolled to when this is a new object. */
    columnToReveal: { col: number } | undefined;
    /** The columns that identify a row, in schema order. */
    keyColumnIndexes: number[];
    isKeyColumnFirst: boolean;
    isKeyColumnPinned: boolean;
    textSize: number;
    features: TableFeature[];
    /** `getCellNote` of the feature that has it. By itself, so that notes can key the column widths. */
    getSourceRowNote: TableFeature["getCellNote"];
  }) => {
    const localized: Record<string, string> = useContext(localizationContext);
    const keyColumnSet = useMemo(() => new Set(keyColumnNamesUnderscore), [keyColumnNamesUnderscore]);
    const cellFont = getGridCellFont(textSize);
    // Columns are identified by their schema index. A selection range is a range of places on screen, so that it
    // covers what lies between its corners: `displayOrder` goes from a place to a column, `displayPosition` back.
    const displayOrder = useMemo(
      () => getColumnDisplayOrder(currentSchema.fields.length, isKeyColumnFirst ? keyColumnIndexes : []),
      [currentSchema.fields.length, isKeyColumnFirst, keyColumnIndexes],
    );
    const displayPosition = useMemo(() => {
      const positions: number[] = [];
      displayOrder.forEach((colIndex, position) => (positions[colIndex] = position));
      return positions;
    }, [displayOrder]);
    const displayOrderKey = displayOrder.join(",");
    // A pinned column is always the first on screen, so there is none unless the key is.
    const pinnedKeyColumnIndex = isKeyColumnFirst && isKeyColumnPinned ? (keyColumnIndexes[0] ?? -1) : -1;
    const gridRef = useRef<AgGridReact<RowData>>(null);
    const gridRootRef = useRef<HTMLDivElement | null>(null);
    const [selectionRanges, setSelectionRanges] = useState<SelectionRange[]>([]);
    const [gridReadyVersion, setGridReadyVersion] = useState(0);
    const selectionRangesRef = useRef<SelectionRange[]>([]);
    // Read by the grid's callbacks, so that a feature that changes does not rebuild every column definition.
    const featuresRef = useRef<TableFeature[]>([]);
    // For the column definitions, which may not hold functions that read a ref themselves.
    const getFeatureCellClasses = useEventCallback((row: number, colIndex: number): string[] =>
      features.flatMap((feature) => feature.getCellClass?.(row, colIndex)?.split(" ") ?? []),
    );
    const getFeatureCellEditor = useEventCallback((colIndex: number) =>
      features.map((feature) => feature.getCellEditor?.(colIndex)).find(Boolean),
    );
    const hasCellNotes = getSourceRowNote !== undefined;
    // Not read through the ref: the cell renderers only draw again when the function they are given is another one.
    const getCellNote = useCallback<GetCellNote>(
      (row, colIndex) => {
        const rowIndex = getSourceRowIndex(row);
        return rowIndex === undefined ? undefined : getSourceRowNote?.(rowIndex, colIndex);
      },
      [getSourceRowNote],
    );

    const toSourceRows = useCallback((displayedRows: number[]): number[] => {
      const api = gridRef.current?.api;
      if (!api) return [];
      return displayedRows
        .map((rowIndex) => getSourceRowIndex(api.getDisplayedRowAtIndex(rowIndex)?.data))
        .filter((rowIndex): rowIndex is number => rowIndex !== undefined);
    }, []);

    /** What a menu, key or paste acts on: the cell given (in display rows), with the selection around it. */
    const buildActionTarget = useCallback(
      (displayedRow: number, col: number, isWholeSelection = false): TableActionTarget | undefined => {
        const api = gridRef.current?.api;
        const data = api?.getDisplayedRowAtIndex(displayedRow)?.data;
        const row = getSourceRowIndex(data);
        if (!api || row === undefined) return undefined;

        const visibleColumns = api
          .getAllDisplayedColumns()
          .map((column) => Number(column.getColId()))
          .filter((colIndex) => Number.isInteger(colIndex) && colIndex >= 0);
        const visibleColumnSet = new Set(visibleColumns);
        const ranges = selectionRangesRef.current;
        const position = col === -1 ? -1 : displayPosition[col];
        const isInSelection =
          isWholeSelection ||
          ranges.some(
            (range) =>
              displayedRow >= range.startRow &&
              displayedRow <= range.endRow &&
              (col === -1 || (position >= range.startCol && position <= range.endCol)),
          );

        return {
          row,
          col,
          selectedRows: toSourceRows(
            isWholeSelection
              ? getSelectedRowIndices(ranges, Math.min(...ranges.map((range) => range.startRow)))
              : getSelectedRowIndices(ranges, displayedRow),
          ),
          getSelectedCells: () => {
            if (!isInSelection)
              return col === -1 ? visibleColumns.map((colIndex) => ({ row, col: colIndex })) : [{ row, col }];

            const columnsByRow = new Map<number, Set<number>>();
            for (const range of ranges) {
              for (let rowIndex = range.startRow; rowIndex <= range.endRow; rowIndex++) {
                const selectedColumns = columnsByRow.get(rowIndex) ?? new Set<number>();
                for (let place = range.startCol; place <= range.endCol; place++) {
                  const colIndex = displayOrder[place];
                  if (visibleColumnSet.has(colIndex)) selectedColumns.add(colIndex);
                }
                columnsByRow.set(rowIndex, selectedColumns);
              }
            }
            return [...columnsByRow.entries()]
              .sort(([first], [second]) => first - second)
              .flatMap(([rowIndex, selectedColumns]) => {
                const sourceRow = getSourceRowIndex(api.getDisplayedRowAtIndex(rowIndex)?.data);
                if (sourceRow === undefined) return [];
                return visibleColumns
                  .filter((colIndex) => selectedColumns.has(colIndex))
                  .map((colIndex) => ({ row: sourceRow, col: colIndex }));
              });
          },
          getRowBelow: (offset) => getSourceRowIndex(api.getDisplayedRowAtIndex(displayedRow + offset)?.data),
          visibleColumns,
          value: col === -1 ? undefined : data?.[getColumnFieldKey(col)],
        };
      },
      [displayOrder, displayPosition, toSourceRows],
    );

    /** The target of a key press or paste: the top left of the selection, or the focused cell. */
    const getKeyboardTarget = useCallback((): TableActionTarget | undefined => {
      const ranges = selectionRangesRef.current;
      if (ranges.length > 0) {
        const startRow = Math.min(...ranges.map((range) => range.startRow));
        const startCol = Math.min(...ranges.map((range) => range.startCol));
        // That corner is not itself selected when separate ranges make up the selection.
        return buildActionTarget(startRow, displayOrder[startCol], true);
      }
      const focused = gridRef.current?.api?.getFocusedCell();
      if (!focused) return undefined;
      const colId = focused.column.getColId();
      return buildActionTarget(focused.rowIndex, colId === "__rowIndex" ? -1 : Number(colId));
    }, [buildActionTarget, displayOrder]);
    const dragSelectionRef = useRef<DragSelectionState | null>(null);
    const dragPointerRef = useRef<{ clientX: number; clientY: number } | null>(null);
    const autoScrollFrameRef = useRef<number | null>(null);
    const middleAutoScrollRef = useRef<{
      anchorX: number;
      anchorY: number;
      pointerX: number;
      pointerY: number;
      startedAt: number;
      hasDragged: boolean;
      frame: number;
    } | null>(null);
    const [middleAutoScrollAnchor, setMiddleAutoScrollAnchor] = useState<{
      clientX: number;
      clientY: number;
    } | null>(null);

    const handleGridReady = useCallback(() => {
      setGridReadyVersion((version) => version + 1);
    }, []);

    const [headerChromePx, setHeaderChromePx] = useState(measuredHeaderChromePx ?? HEADER_CHROME_FALLBACK_PX);

    // Read the real header chrome off the grid once it has been laid out, and size columns from that
    // instead of a constant. Two frames because the first one can land before ag-grid has drawn the
    // header, and the measurement is cached, so this settles on the first table opened.
    useEffect(() => {
      if (measuredHeaderChromePx != null) return;

      let secondFrame = 0;
      const firstFrame = requestAnimationFrame(() => {
        secondFrame = requestAnimationFrame(() => {
          const gridRoot = gridRootRef.current;
          if (!gridRoot) return;

          const measured = measureHeaderChrome(gridRoot);
          if (measured == null) return;
          measuredHeaderChromePx = measured;
          setHeaderChromePx(measured);
        });
      });

      return () => {
        cancelAnimationFrame(firstFrame);
        cancelAnimationFrame(secondFrame);
      };
    }, []);

    // Keep Shift+wheel support over pinned cells, using the shared viewport for both axes.
    useEffect(() => {
      const gridRoot = gridRootRef.current;
      if (!gridRoot) return;

      const onWheel = (event: WheelEvent) => {
        const delta = event.deltaX !== 0 ? event.deltaX : event.shiftKey ? event.deltaY : 0;
        if (delta === 0) return;

        const target = event.target as Element | null;
        if (!target?.closest(".ag-grid-pinned-left-cells, .ag-grid-pinned-right-cells")) return;

        scrollGridBy(gridRoot, delta, 0);
        event.preventDefault();
      };

      gridRoot.addEventListener("wheel", onWheel, { passive: false });
      return () => gridRoot.removeEventListener("wheel", onWheel);
    }, []);

    const stopMiddleAutoScroll = useCallback(() => {
      const autoScroll = middleAutoScrollRef.current;
      if (!autoScroll) return;

      if (autoScroll.frame !== 0) cancelAnimationFrame(autoScroll.frame);
      middleAutoScrollRef.current = null;
      setMiddleAutoScrollAnchor(null);
    }, []);

    /**
     * Middle-button auto-scroll, taken over for the whole grid body.
     *
     * Keep the existing speed, diagonal motion, click-to-toggle and Escape behavior while
     * driving AG Grid 36's shared viewport. The anchor replaces the browser's own marker.
     */
    const startMiddleAutoScroll = useCallback(
      (event: React.MouseEvent<HTMLDivElement>): boolean => {
        const gridRoot = gridRootRef.current;
        if (!gridRoot) return false;

        // Already running: a second press ends it rather than re-anchoring, as it would in the browser.
        if (middleAutoScrollRef.current) {
          event.preventDefault();
          stopMiddleAutoScroll();
          return true;
        }

        // The rows, pinned and unpinned alike. Not the header, which has nothing to scroll to.
        if (!(event.target as Element | null)?.closest(".ag-grid-scrolling-rows")) return false;

        // Prevent the browser from starting another auto-scroll gesture on top of ours.
        event.preventDefault();

        const autoScroll = {
          anchorX: event.clientX,
          anchorY: event.clientY,
          pointerX: event.clientX,
          pointerY: event.clientY,
          startedAt: event.nativeEvent.timeStamp,
          hasDragged: false,
          frame: 0,
        };

        const runFrame = () => {
          if (middleAutoScrollRef.current !== autoScroll) return;

          scrollGridBy(
            gridRoot,
            getMiddleAutoScrollStep(autoScroll.pointerX - autoScroll.anchorX),
            getMiddleAutoScrollStep(autoScroll.pointerY - autoScroll.anchorY),
          );
          autoScroll.frame = requestAnimationFrame(runFrame);
        };

        middleAutoScrollRef.current = autoScroll;
        setMiddleAutoScrollAnchor({ clientX: event.clientX, clientY: event.clientY });
        autoScroll.frame = requestAnimationFrame(runFrame);
        return true;
      },
      [stopMiddleAutoScroll],
    );

    useEffect(() => {
      const onWindowMouseMove = (event: MouseEvent) => {
        const autoScroll = middleAutoScrollRef.current;
        if (!autoScroll) return;

        autoScroll.pointerX = event.clientX;
        autoScroll.pointerY = event.clientY;
        if (
          Math.abs(event.clientX - autoScroll.anchorX) > MIDDLE_AUTO_SCROLL_DRAG_THRESHOLD_PX ||
          Math.abs(event.clientY - autoScroll.anchorY) > MIDDLE_AUTO_SCROLL_DRAG_THRESHOLD_PX
        ) {
          autoScroll.hasDragged = true;
        }
      };

      const onWindowMouseUp = () => {
        // A release that ends a drag stops it; a release that ends a plain click does not, which is
        // the browser's own rule.
        if (middleAutoScrollRef.current?.hasDragged) stopMiddleAutoScroll();
      };

      const onWindowMouseDown = (event: MouseEvent) => {
        // Not the press that started it: that one is still propagating when this listener is added.
        if (middleAutoScrollRef.current && event.timeStamp !== middleAutoScrollRef.current.startedAt) {
          stopMiddleAutoScroll();
        }
      };

      const onWindowKeyDown = (event: KeyboardEvent) => {
        if (event.key === "Escape") stopMiddleAutoScroll();
      };

      window.addEventListener("mousemove", onWindowMouseMove);
      window.addEventListener("mouseup", onWindowMouseUp);
      window.addEventListener("mousedown", onWindowMouseDown);
      window.addEventListener("keydown", onWindowKeyDown);
      window.addEventListener("blur", stopMiddleAutoScroll);

      return () => {
        window.removeEventListener("mousemove", onWindowMouseMove);
        window.removeEventListener("mouseup", onWindowMouseUp);
        window.removeEventListener("mousedown", onWindowMouseDown);
        window.removeEventListener("keydown", onWindowKeyDown);
        window.removeEventListener("blur", stopMiddleAutoScroll);
        stopMiddleAutoScroll();
      };
    }, [stopMiddleAutoScroll]);

    // Only the row height still varies with table size; column widths come from the contents either
    // way now.
    const isDenseTable = isBigTable || rowCount >= FIXED_SIZING_ROW_THRESHOLD;
    const rowHeight = textSize + (isDenseTable ? BIG_TABLE_ROW_SPACING_PX : NORMAL_TABLE_ROW_SPACING_PX);
    const rowIndexColumnWidth = useMemo(() => {
      const maxRowNumberWidth = measureTextWidth(String(Math.max(rowCount, 1)), cellFont);
      return Math.max(ROW_INDEX_COLUMN_MIN_WIDTH, Math.ceil(maxRowNumberWidth + ROW_INDEX_COLUMN_PADDING_PX));
    }, [cellFont, rowCount]);

    const columnDefaultValues = useMemo(() => getColumnDefaultValues(currentSchema), [currentSchema]);

    const firstKeyColumnIndex = useMemo(() => {
      if (keyColumnSet.size === 0) return -1;
      return currentSchema.fields.findIndex((field) => keyColumnSet.has(field.name));
    }, [currentSchema.fields, keyColumnSet]);

    /**
     * The prefix the pinned key column repeats, and what the column is left drawing once it is
     * hidden. Only worth working out while the column is pinned - unpinned it costs the table
     * nothing to show a key in full.
     */
    const pinnedKeyPrefix = useMemo<KeyPrefixDisplay | undefined>(() => {
      if (pinnedKeyColumnIndex < 0) return undefined;
      if (columns[pinnedKeyColumnIndex]?.type !== "text") return undefined;

      const fieldKey = getColumnFieldKey(pinnedKeyColumnIndex);
      return buildKeyPrefixDisplay(rowData.map((row) => String(row[fieldKey] ?? "")));
    }, [columns, pinnedKeyColumnIndex, rowData]);

    /**
     * Measure what the column now draws rather than the width hint, which knows only the full values
     * - sizing to those would hold open the width the hidden prefix used to take. Use a percentile
     * rather than the widest row so one unusually long key does not make every other row pay for it.
     */
    const pinnedKeyContentWidth = useMemo(() => {
      if (!pinnedKeyPrefix || pinnedKeyColumnIndex < 0) return undefined;

      const fieldKey = getColumnFieldKey(pinnedKeyColumnIndex);
      const displayedValues = rowData.flatMap((row) => {
        const full = String(row[fieldKey] ?? "");
        const shown = pinnedKeyPrefix.shortened.get(full) ?? full;
        return shown.length === 0 ? [] : [shown];
      });
      const samples = pickPercentileSamples(displayedValues, COLUMN_WIDTH_PERCENTILE, COLUMN_WIDTH_MAX_SAMPLES);

      const contentWidth = getSampleContentWidth(samples, cellFont, false);
      return Math.min(PINNED_KEY_COLUMN_MAX_CONTENT_WIDTH_PX, Math.max(TEXT_COLUMN_WIDTH_MIN_PX, contentWidth));
    }, [cellFont, pinnedKeyColumnIndex, pinnedKeyPrefix, rowData]);

    /**
     * The room a column takes for its values. The header is not considered here - getHeaderMinWidth
     * covers it, and it knows the header wraps onto two lines, so folding the unwrapped header width in
     * here as well would size every column for a header that is never drawn on one line.
     */
    const getColumnWidth = useCallback(
      (columnIndex: number) => {
        const columnType = columns[columnIndex]?.type;
        // A checkbox is the same size whatever the value, so its content width is a constant.
        if (columnType === "checkbox") return CHECKBOX_COL_WIDTH_PX;
        const isNumeric = columnType === "numeric";
        const contentWidth = getSampleContentWidth(columnWidthHints[columnIndex]?.samples ?? [], cellFont, isNumeric);
        const minWidth = isNumeric ? NUMERIC_COLUMN_MIN_WIDTH_PX : TEXT_COLUMN_WIDTH_MIN_PX;
        return Math.min(COLUMN_MAX_CONTENT_WIDTH_PX, Math.max(minWidth, contentWidth));
      },
      [cellFont, columns, columnWidthHints],
    );

    const noteWidths = useMemo(
      () => (getSourceRowNote ? getNoteWidths(rowData, columns, getSourceRowNote, cellFont) : NO_NOTE_WIDTHS),
      [cellFont, columns, getSourceRowNote, rowData],
    );

    const defaultColDef = useMemo<ColDef<RowData>>(
      () => ({
        editable: canEditTable,
        sortable: true,
        filter: true,
        resizable: true,
        suppressHeaderMenuButton: true,
        suppressMovable: true,
        tooltipValueGetter: (params) => {
          const rowIndex = getSourceRowIndex(params.data);
          const colIndex = Number(params.colDef && "colId" in params.colDef ? params.colDef.colId : undefined);
          if (rowIndex === undefined || !Number.isInteger(colIndex)) return undefined;
          // The pinned key shows the rest of itself on hover, and a checkbox has no text to cut off.
          const isPinnedKey = colIndex === pinnedKeyColumnIndex && columns[colIndex]?.type === "text";
          const cutOffValue =
            isPinnedKey || columns[colIndex]?.type === "checkbox"
              ? undefined
              : getCutOffValue(
                  gridRootRef.current,
                  params.node?.rowIndex,
                  String(colIndex),
                  params.valueFormatted ?? String(params.value ?? ""),
                );
          const lines = [
            cutOffValue,
            ...featuresRef.current.map((feature) => feature.getCellTooltip?.(rowIndex, colIndex)),
          ].filter(Boolean);
          return lines.length > 0 ? lines.join("\n") : undefined;
        },
        // autoHeaderHeight: true,
        // wrapHeaderText: true,
      }),
      [canEditTable, columns, pinnedKeyColumnIndex],
    );

    const isCellSelected = useCallback(
      (rowIndex: number, colIndex: number) => {
        const position = displayPosition[colIndex];
        return selectionRangesRef.current.some(
          (range) =>
            rowIndex >= range.startRow &&
            rowIndex <= range.endRow &&
            position >= range.startCol &&
            position <= range.endCol,
        );
      },
      [displayPosition],
    );

    const isRowSelected = useCallback(
      (rowIndex: number) => {
        const lastColumnIndex = currentSchema.fields.length - 1;
        if (lastColumnIndex < 0) return false;

        return selectionRangesRef.current.some(
          (range) =>
            rowIndex >= range.startRow &&
            rowIndex <= range.endRow &&
            range.startCol === 0 &&
            range.endCol === lastColumnIndex,
        );
      },
      [currentSchema.fields.length],
    );

    const selectedColumnSignature = useMemo(() => {
      if (rowCount <= 0) return "";

      const selectedColumns = new Set<number>();
      for (const range of selectionRanges) {
        if (range.startRow !== 0 || range.endRow !== rowCount - 1) continue;
        for (let place = range.startCol; place <= range.endCol; place++) {
          selectedColumns.add(displayOrder[place]);
        }
      }

      return Array.from(selectedColumns)
        .sort((a, b) => a - b)
        .join(",");
    }, [displayOrder, rowCount, selectionRanges]);

    const columnDefs = useMemo<Array<ColDef<RowData>>>(() => {
      const rowIndexDef: ColDef<RowData> = {
        headerName: "",
        colId: "__rowIndex",
        editable: false,
        width: rowIndexColumnWidth,
        minWidth: rowIndexColumnWidth,
        resizable: false,
        pinned: "left",
        sortable: false,
        filter: false,
        suppressMovable: true,
        valueGetter: (p) => (typeof p.node?.rowIndex === "number" ? p.node.rowIndex + 1 : ""),
        cellClass: (p) => {
          const rowIndex = p.node?.rowIndex;
          const classes = ["pack-table-row-index-cell", "text-right", "tabular-nums"];
          if (typeof rowIndex === "number" && isRowSelected(rowIndex)) {
            classes.push("pack-table-row-index-selected");
          }
          return classes;
        },
      };

      const fieldDefs = displayOrder.map((colIndex): ColDef<RowData> => {
        const field = currentSchema.fields[colIndex];
        const colType = columns[colIndex]?.type;
        const isFloatColumn = field?.field_type === "F32" || field?.field_type === "F64";
        const isKey = !!field && keyColumnSet.has(field.name);
        const fullHeaderName = columnHeaders[colIndex] ?? "";
        const displayHeaderName = getDisplayColumnHeader(fullHeaderName, localized);
        const isReference = !!field?.is_reference?.[0];
        const headerName = (isKey ? "🔑 " : "") + (isReference ? "🔗 " : "") + displayHeaderName;

        const isPinned = colIndex === pinnedKeyColumnIndex;
        const isPinnedKeyColumn = isPinned && colType === "text";
        // The cap covers the values only. A header squeezed below what it needs would ellipsise with
        // nothing to reveal the rest of it, and headers are read once rather than scanned.
        const contentWidth = isPinnedKeyColumn
          ? Math.min(pinnedKeyContentWidth ?? getColumnWidth(colIndex), PINNED_KEY_COLUMN_MAX_CONTENT_WIDTH_PX)
          : getColumnWidth(colIndex);
        const width = Math.max(
          contentWidth + (noteWidths.get(colIndex) ?? 0),
          getHeaderMinWidth(displayHeaderName, Number(isKey) + Number(isReference), headerChromePx),
        );
        const columnDefaultValue = columnDefaultValues[colIndex];
        return {
          headerName,
          headerTooltip: getColumnHeaderTooltip(tableName, field, fullHeaderName, localized),
          hide: hiddenColumnIndexes.has(colIndex),
          // Beside the row number, so a row keeps its name however far right the table is scrolled.
          //
          // `null` rather than `undefined` for the unpinned case: on a column definition update
          // ag-grid only re-applies `pinned` when it is not undefined (updateSomeColumnState),
          // so leaving it off the def keeps whatever pinning the column already had - which made
          // the toggle a one-way trip.
          pinned: isPinned ? "left" : null,
          autoHeaderHeight: true,
          wrapHeaderText: true,
          headerClass: colType === "numeric" ? "pack-table-header pack-table-header-right" : "pack-table-header",
          colId: String(colIndex),
          cellDataType: colType === "checkbox" ? "boolean" : undefined,
          editable: canEditTable,
          // Sized to its contents, never stretched to fill the window. Text columns used to take a
          // flex share of the leftover space, which on a two-column table made one column as wide as
          // the window with its values stranded at the far left of it.
          width,
          // The pinned key column's values are the only ones that need a wrapper element: see
          // PinnedKeyCellRenderer for why the hover expansion cannot use the cell itself.
          cellRenderer:
            colType === "checkbox"
              ? "agCheckboxCellRenderer"
              : isPinnedKeyColumn
                ? PinnedKeyCellRenderer
                : hasCellNotes && colType === "text"
                  ? NotedCellRenderer
                  : undefined,
          // Display only. The cell's value stays the whole key, so sorting, filtering and editing
          // all still work off it - a sort on this column orders by the full key, prefix included.
          cellRendererParams: isPinnedKeyColumn
            ? { shortened: pinnedKeyPrefix?.shortened, getNote: getCellNote }
            : hasCellNotes && colType === "text"
              ? { getNote: getCellNote }
              : undefined,
          cellEditor: colType === "checkbox" ? "agCheckboxCellEditor" : undefined,
          cellEditorSelector: colType === "checkbox" ? undefined : () => getFeatureCellEditor(colIndex),
          field: getColumnFieldKey(colIndex),
          // Numbers are held as text, which would sort 10 before 9.
          comparator: colType === "numeric" ? compareNumericCells : undefined,
          valueFormatter: isFloatColumn ? (p) => formatFloatDisplayValue(p.value) : undefined,
          cellClass: (p) => {
            const rowIndex = p.node?.rowIndex;
            const classes: string[] = [];
            if (colType === "numeric") classes.push("text-right", "tabular-nums");
            // Use a class rather than cellStyle: AG Grid does not clear old inline styles when a
            // reused column's new definition omits cellStyle.
            if (colType === "checkbox") classes.push("pack-table-cell-checkbox", "text-center");
            if (isPinnedKeyColumn) classes.push("pack-table-pinned-key-cell");
            // Untouched cells are most of a dense table and none of what the reader is looking for,
            // so they are dimmed to let the values somebody actually set carry the eye.
            if (field && toComparableCellValue(p.value, field.field_type) === columnDefaultValue) {
              classes.push("pack-table-cell-default");
            }
            if (typeof rowIndex === "number" && isCellSelected(rowIndex, colIndex)) {
              classes.push("pack-table-cell-selected");
            }
            const sourceRowIndex = getSourceRowIndex(p.data);
            if (sourceRowIndex !== undefined) {
              classes.push(...getFeatureCellClasses(sourceRowIndex, colIndex));
            }
            return classes;
          },
        };
      });

      return [rowIndexDef, ...fieldDefs];
    }, [
      columnHeaders,
      columns,
      currentSchema.fields,
      getColumnWidth,
      headerChromePx,
      canEditTable,
      getCellNote,
      getFeatureCellClasses,
      getFeatureCellEditor,
      hasCellNotes,
      noteWidths,
      keyColumnSet,
      rowIndexColumnWidth,
      isCellSelected,
      isRowSelected,
      columnDefaultValues,
      displayOrder,
      hiddenColumnIndexes,
      pinnedKeyColumnIndex,
      pinnedKeyContentWidth,
      pinnedKeyPrefix,
      localized,
      tableName,
    ]);

    const [menuState, setMenuState] = useState<
      | {
          clientX: number;
          clientY: number;
          row: number;
          col: number;
          label?: string;
          reference?: GoToReferenceRequest;
          copyRows: number[];
          target?: TableActionTarget;
        }
      | undefined
    >(undefined);
    const menuRef = useRef<HTMLDivElement | null>(null);
    const [menuPosition, setMenuPosition] = useState<{ left: number; top: number } | undefined>();

    const updateMenuPosition = useCallback(() => {
      if (!menuState || !menuRef.current) return;

      const { width, height } = menuRef.current.getBoundingClientRect();
      const maxLeft = Math.max(
        CONTEXT_MENU_VIEWPORT_PADDING_PX,
        window.innerWidth - width - CONTEXT_MENU_VIEWPORT_PADDING_PX,
      );
      const maxTop = Math.max(
        CONTEXT_MENU_VIEWPORT_PADDING_PX,
        window.innerHeight - height - CONTEXT_MENU_VIEWPORT_PADDING_PX,
      );
      const preferredLeft =
        menuState.clientX + width > window.innerWidth - CONTEXT_MENU_VIEWPORT_PADDING_PX
          ? menuState.clientX - width
          : menuState.clientX;
      const preferredTop =
        menuState.clientY + height > window.innerHeight - CONTEXT_MENU_VIEWPORT_PADDING_PX
          ? menuState.clientY - height
          : menuState.clientY;
      const nextPosition = {
        left: Math.min(Math.max(preferredLeft, CONTEXT_MENU_VIEWPORT_PADDING_PX), maxLeft),
        top: Math.min(Math.max(preferredTop, CONTEXT_MENU_VIEWPORT_PADDING_PX), maxTop),
      };

      setMenuPosition((current) =>
        current?.left === nextPosition.left && current.top === nextPosition.top ? current : nextPosition,
      );
    }, [menuState]);

    useLayoutEffect(() => {
      if (!menuState) {
        setMenuPosition(undefined);
        return;
      }

      updateMenuPosition();
      const frame = window.requestAnimationFrame(updateMenuPosition);
      const onResize = () => updateMenuPosition();
      window.addEventListener("resize", onResize);

      return () => {
        window.cancelAnimationFrame(frame);
        window.removeEventListener("resize", onResize);
      };
    }, [menuState, updateMenuPosition]);

    useEffect(() => {
      if (!menuState) return;

      const onWindowMouseDown = (ev: MouseEvent) => {
        const target = ev.target as Node | null;
        if (target && menuRef.current && menuRef.current.contains(target)) return;
        setMenuState(undefined);
      };
      const onWindowKeyDown = (ev: KeyboardEvent) => {
        if (ev.key === "Escape") setMenuState(undefined);
      };
      window.addEventListener("mousedown", onWindowMouseDown);
      window.addEventListener("keydown", onWindowKeyDown);
      return () => {
        window.removeEventListener("mousedown", onWindowMouseDown);
        window.removeEventListener("keydown", onWindowKeyDown);
      };
    }, [menuState]);

    useEffect(() => {
      selectionRangesRef.current = selectionRanges;
      const api = gridRef.current?.api;
      if (!api) return;
      api.refreshCells({ force: true });
    }, [selectionRanges]);

    useEffect(() => {
      featuresRef.current = features;
      gridRef.current?.api?.refreshCells({ force: true });
    }, [features]);

    useEffect(() => {
      const root = gridRootRef.current;
      if (!root) return;

      const selectedColumnIds = new Set(selectedColumnSignature === "" ? [] : selectedColumnSignature.split(","));
      const headerCells = root.querySelectorAll(".ag-header-cell[col-id]");
      headerCells.forEach((headerCell) => {
        const rawColId = headerCell.getAttribute("col-id") ?? "";
        const isSelected = rawColId !== "__rowIndex" && selectedColumnIds.has(rawColId);
        headerCell.classList.toggle("pack-table-header-selected", isSelected);
      });
    }, [selectedColumnSignature]);

    useEffect(() => {
      dragSelectionRef.current = null;
      dragPointerRef.current = null;
      if (autoScrollFrameRef.current != null) {
        window.cancelAnimationFrame(autoScrollFrameRef.current);
        autoScrollFrameRef.current = null;
      }
      // Ranges are places on screen, so another column order would leave them on other columns.
      setSelectionRanges([]);
    }, [tableSelectionKey, displayOrderKey]);

    /** Selects and scrolls to a row or cell of the data. False when the grid does not hold it (yet). */
    const revealSelection = useCallback(
      (selection: ReferenceSelection): boolean => {
        const api = gridRef.current?.api;
        if (!api) return false;
        const node = api.getRowNode(String(selection.sourceRowIndex));
        if (!node) return false;
        // A filter set from a column menu hides the row: the table's own filters were cleared before this.
        if (node.rowIndex == null) api.setFilterModel(null);
        if (node.rowIndex == null) return false;

        const lastColumnIndex = Math.max(0, currentSchema.fields.length - 1);
        const position = selection.colIndex === undefined ? undefined : displayPosition[selection.colIndex];
        setSelectionRanges([
          normalizeSelectionRange(node.rowIndex, position ?? 0, node.rowIndex, position ?? lastColumnIndex),
        ]);
        api.ensureIndexVisible(node.rowIndex, "middle");
        if (selection.colIndex !== undefined) api.ensureColumnVisible(String(selection.colIndex));
        return true;
      },
      [currentSchema.fields.length, displayPosition],
    );

    useEffect(() => {
      // To the left edge: a column that gets notes becomes wider a moment later.
      if (columnToReveal) gridRef.current?.api?.ensureColumnVisible(String(columnToReveal.col), "start");
    }, [columnToReveal]);

    useEffect(() => {
      if (!referenceSelection || !revealSelection(referenceSelection)) return;
      onReferenceSelectionHandled?.(referenceSelection.requestId);
    }, [gridReadyVersion, onReferenceSelectionHandled, referenceSelection, revealSelection, rowData]);

    useEffect(() => {
      if (!searchSelection || !revealSelection(searchSelection)) return;
      onSearchSelectionHandled?.(searchSelection.requestId);
    }, [gridReadyVersion, onSearchSelectionHandled, revealSelection, rowData, searchSelection]);

    useEffect(() => {
      const onWindowMouseUp = () => {
        dragSelectionRef.current = null;
        dragPointerRef.current = null;
        if (autoScrollFrameRef.current != null) {
          window.cancelAnimationFrame(autoScrollFrameRef.current);
          autoScrollFrameRef.current = null;
        }
      };

      window.addEventListener("mouseup", onWindowMouseUp);
      return () => {
        window.removeEventListener("mouseup", onWindowMouseUp);
      };
    }, []);

    const updateDragSelection = useCallback(
      (rowIndex: number, colIndex: number) => {
        const dragSelection = dragSelectionRef.current;
        if (!dragSelection) return;
        if (rowIndex < 0 || currentSchema.fields.length === 0) return;

        const nextRange =
          dragSelection.mode === "row"
            ? normalizeSelectionRange(dragSelection.anchorRow, 0, rowIndex, currentSchema.fields.length - 1)
            : normalizeSelectionRange(dragSelection.anchorRow, dragSelection.anchorCol, rowIndex, colIndex);

        setSelectionRanges(appendSelectionRange(dragSelection.baseRanges, nextRange));
      },
      [currentSchema.fields.length],
    );

    const updateDragSelectionFromPoint = useCallback(
      (clientX: number, clientY: number) => {
        const target = document.elementFromPoint(clientX, clientY);
        if (!(target instanceof Element)) return;

        const cellElement = target.closest(".ag-cell[col-id]");
        if (!(cellElement instanceof HTMLElement)) return;

        const rowElement = cellElement.closest(".ag-row[row-index]");
        if (!(rowElement instanceof HTMLElement)) return;

        const rowIndex = Number(rowElement.getAttribute("row-index"));
        if (!Number.isFinite(rowIndex) || rowIndex < 0) return;

        const rawColId = cellElement.getAttribute("col-id") ?? "";
        const position = rawColId === "__rowIndex" ? 0 : displayPosition[Number(rawColId)];
        if (position === undefined) return;

        updateDragSelection(rowIndex, position);
      },
      [displayPosition, updateDragSelection],
    );

    const stopAutoScroll = useCallback(() => {
      if (autoScrollFrameRef.current != null) {
        window.cancelAnimationFrame(autoScrollFrameRef.current);
        autoScrollFrameRef.current = null;
      }
    }, []);

    const startAutoScroll = useCallback(() => {
      if (autoScrollFrameRef.current != null) return;
      // Each frame schedules the next until the drag stops or there is nothing left to scroll.
      function runAutoScroll() {
        autoScrollFrameRef.current = null;

        const dragSelection = dragSelectionRef.current;
        const pointer = dragPointerRef.current;
        const root = gridRootRef.current;
        if (!dragSelection || !pointer || !root) return;

        const viewport = getGridViewport(root);
        if (!viewport) return;

        const viewportRect = viewport.getBoundingClientRect();
        // The shared viewport also contains the sticky header; selection scrolls at the row edge.
        const headerBottom = root.querySelector(".ag-header")?.getBoundingClientRect().bottom ?? viewportRect.top;
        const bodyTop = Math.max(viewportRect.top, headerBottom);
        const deltaY = getAutoScrollDelta(pointer.clientY, bodyTop, viewportRect.bottom);
        const deltaX = getAutoScrollDelta(pointer.clientX, viewportRect.left, viewportRect.right);
        const didScroll = scrollGridBy(root, deltaX, deltaY);

        if (didScroll) {
          updateDragSelectionFromPoint(pointer.clientX, pointer.clientY);
        }

        autoScrollFrameRef.current = window.requestAnimationFrame(runAutoScroll);
      }
      autoScrollFrameRef.current = window.requestAnimationFrame(runAutoScroll);
    }, [updateDragSelectionFromPoint]);

    useEffect(() => {
      const onWindowMouseMove = (event: MouseEvent) => {
        if (!dragSelectionRef.current) return;

        if ((event.buttons & 1) !== 1) {
          dragSelectionRef.current = null;
          dragPointerRef.current = null;
          stopAutoScroll();
          return;
        }

        dragPointerRef.current = { clientX: event.clientX, clientY: event.clientY };
      };

      window.addEventListener("mousemove", onWindowMouseMove);
      return () => {
        window.removeEventListener("mousemove", onWindowMouseMove);
      };
    }, [stopAutoScroll]);

    const onCellContextMenu = useCallback(
      (ev: CellContextMenuEvent<RowData>) => {
        ev.event?.preventDefault();
        ev.event?.stopPropagation();

        const displayedRowIndex = ev.node?.rowIndex;
        if (typeof displayedRowIndex !== "number" || displayedRowIndex < 0) {
          setMenuPosition(undefined);
          setMenuState(undefined);
          return;
        }

        const rawColId = ev.column?.getColId() ?? "";
        const clickedColIndex = rawColId === "__rowIndex" ? -1 : Number(rawColId);
        const clickedField = Number.isFinite(clickedColIndex) ? currentSchema.fields[clickedColIndex] : undefined;
        const referenceTableName = clickedField?.is_reference?.[0];
        const referenceColumnName = clickedField?.is_reference?.[1];
        const reference =
          referenceTableName && referenceColumnName && ev.data
            ? {
                sourcePackPath,
                sourceDBFolder,
                sourceDBSubname,
                targetTableName: referenceTableName,
                targetColumnName: referenceColumnName,
                value: getReferenceValue(ev.data[getColumnFieldKey(clickedColIndex)]),
              }
            : undefined;

        const target = buildActionTarget(displayedRowIndex, Number.isFinite(clickedColIndex) ? clickedColIndex : -1);
        if (
          !onAddRow &&
          !onDeleteRows &&
          (!canDeepCloneTable || keyColumnSet.size === 0) &&
          !onCopyRowsInto &&
          !reference &&
          !(target && featuresRef.current.some((feature) => (feature.getMenuItems?.(target).length ?? 0) > 0))
        ) {
          setMenuPosition(undefined);
          setMenuState(undefined);
          return;
        }

        const deepCloneColIndex =
          clickedField && keyColumnSet.has(clickedField.name) ? clickedColIndex : firstKeyColumnIndex;
        const canShowDeepClone = canDeepCloneTable && keyColumnSet.size > 0 && deepCloneColIndex !== -1;
        const deepCloneValue = canShowDeepClone ? ev.data?.[getColumnFieldKey(deepCloneColIndex)] : undefined;
        const label = canShowDeepClone
          ? (localized.viewerDeepClone || "Deep clone {{value}}")
              .replace("{{value}}", String(deepCloneValue ?? ""))
              .trimEnd()
          : undefined;
        const mouse = ev.event as MouseEvent | undefined;
        setMenuPosition(undefined);
        setMenuState({
          clientX: mouse?.clientX ?? 0,
          clientY: mouse?.clientY ?? 0,
          row: target?.row ?? displayedRowIndex,
          col: deepCloneColIndex === -1 ? 0 : deepCloneColIndex,
          label,
          reference,
          copyRows: target?.selectedRows ?? [],
          target,
        });
      },
      [
        buildActionTarget,
        canDeepCloneTable,
        currentSchema.fields,
        firstKeyColumnIndex,
        keyColumnSet,
        onAddRow,
        onDeleteRows,
        onCopyRowsInto,
        sourceDBFolder,
        sourcePackPath,
        localized,
        sourceDBSubname,
      ],
    );

    const onCellMouseDown = useCallback(
      (event: CellMouseDownEvent<RowData>) => {
        const mouseEvent = event.event as MouseEvent | null;
        if (!mouseEvent || mouseEvent.button !== 0) return;

        const rowIndex = event.node?.rowIndex;
        if (typeof rowIndex !== "number" || rowIndex < 0 || currentSchema.fields.length === 0) return;

        const colId = event.column?.getColId() ?? "";
        const isRowHeader = colId === "__rowIndex";
        const position = isRowHeader ? 0 : displayPosition[Number(colId)];
        if (position === undefined) return;

        const baseRanges = hasAdditiveSelectionModifier(mouseEvent) ? selectionRangesRef.current : [];
        const nextRange = isRowHeader
          ? normalizeSelectionRange(rowIndex, 0, rowIndex, currentSchema.fields.length - 1)
          : normalizeSelectionRange(rowIndex, position, rowIndex, position);

        dragSelectionRef.current = {
          mode: isRowHeader ? "row" : "cells",
          anchorRow: rowIndex,
          anchorCol: position,
          baseRanges,
        };
        dragPointerRef.current = { clientX: mouseEvent.clientX, clientY: mouseEvent.clientY };
        setSelectionRanges(appendSelectionRange(baseRanges, nextRange));
        startAutoScroll();

        if (isRowHeader) {
          mouseEvent.preventDefault();
        }
      },
      [currentSchema.fields, displayPosition, startAutoScroll],
    );

    const onCellMouseOver = useCallback(
      (event: CellMouseOverEvent<RowData>) => {
        const dragSelection = dragSelectionRef.current;
        if (!dragSelection) return;

        const mouseEvent = event.event as MouseEvent | null;
        if (!mouseEvent || (mouseEvent.buttons & 1) !== 1) {
          dragSelectionRef.current = null;
          dragPointerRef.current = null;
          stopAutoScroll();
          return;
        }

        dragPointerRef.current = { clientX: mouseEvent.clientX, clientY: mouseEvent.clientY };
        const rowIndex = event.node?.rowIndex;
        if (typeof rowIndex !== "number" || rowIndex < 0) return;

        const colId = event.column?.getColId() ?? "";
        const hoveredPosition = colId === "__rowIndex" ? dragSelection.anchorCol : displayPosition[Number(colId)];
        if (hoveredPosition === undefined) return;

        updateDragSelection(rowIndex, hoveredPosition);
      },
      [displayPosition, stopAutoScroll, updateDragSelection],
    );

    const onCellDoubleClicked = (event: CellDoubleClickedEvent<RowData>) => {
      if (!canEditTable && event.column.getColId() !== "__rowIndex") onBlockedEdit();
    };

    const onKeyDownCapture = useCallback(
      async (ev: React.KeyboardEvent) => {
        const isEditing = !!(ev.target as Element | null)?.closest(IN_CELL_EDITOR_SELECTOR);
        if (!isEditing) {
          const target = getKeyboardTarget();
          if (featuresRef.current.some((feature) => feature.onKeyDown?.(ev, target))) {
            ev.preventDefault();
            ev.stopPropagation();
            return;
          }
        }

        // The keys that open an editor in a cell.
        if (
          !canEditTable &&
          !(ev.ctrlKey || ev.metaKey || ev.altKey) &&
          (ev.key === "F2" || ev.key === "Enter" || (ev.key.length === 1 && ev.key !== " ")) &&
          (ev.target as Element | null)?.closest('.ag-cell:not([col-id="__rowIndex"])')
        ) {
          onBlockedEdit();
          return;
        }

        if (ev.key === "Delete" && onDeleteRows) {
          if (isEditing) return;

          const selectedRows = getFullySelectedRowIndices(
            selectionRangesRef.current,
            rowData.length,
            currentSchema.fields.length,
          );
          if (selectedRows.length === 0) return;

          ev.preventDefault();
          ev.stopPropagation();
          if (await onDeleteRows(toSourceRows(selectedRows))) {
            setSelectionRanges([]);
          }
          return;
        }

        const isCopy = (ev.ctrlKey || ev.metaKey) && !ev.shiftKey && !ev.altKey && ev.key.toLowerCase() === "c";
        if (!isCopy) return;

        const api = gridRef.current?.api;
        if (!api) return;

        if (selectionRangesRef.current.length > 0) {
          const rangeGroups = new Map<string, SelectionRange[]>();
          for (const range of selectionRangesRef.current) {
            const key = `${range.startRow}:${range.endRow}`;
            const existingRanges = rangeGroups.get(key);
            if (existingRanges) {
              existingRanges.push(range);
            } else {
              rangeGroups.set(key, [range]);
            }
          }

          const rangeBlocks = Array.from(rangeGroups.entries())
            .sort(([firstKey], [secondKey]) => {
              const [firstStartRow, firstEndRow] = firstKey.split(":").map(Number);
              const [secondStartRow, secondEndRow] = secondKey.split(":").map(Number);
              if (firstStartRow !== secondStartRow) return firstStartRow - secondStartRow;
              return firstEndRow - secondEndRow;
            })
            .map(([, groupedRanges]) => {
              const startRow = Math.min(...groupedRanges.map((range) => range.startRow));
              const endRow = Math.max(...groupedRanges.map((range) => range.endRow));
              const selectedColumns = new Set<number>();
              for (const range of groupedRanges) {
                for (let place = range.startCol; place <= range.endCol; place++) {
                  selectedColumns.add(place);
                }
              }

              // Whole rows are copied complete and in the schema's order, whatever the screen shows: that is the
              // table's own format, which pasting a full width block reads back. A part of a row is copied as it is
              // seen: in the order on screen, and without hidden columns, whose values nobody saw and which would
              // shift the ones after them when the block is pasted over the visible columns again.
              const orderedColumns =
                selectedColumns.size === currentSchema.fields.length
                  ? currentSchema.fields.map((_field, colIndex) => colIndex)
                  : Array.from(selectedColumns)
                      .sort((first, second) => first - second)
                      .map((place) => displayOrder[place])
                      .filter((colIndex) => api.getColumn(String(colIndex))?.isVisible());
              if (orderedColumns.length === 0) return "";

              const lines: string[] = [];
              for (let rowIndex = startRow; rowIndex <= endRow; rowIndex++) {
                const rowNode = api.getDisplayedRowAtIndex(rowIndex);
                const row = rowNode?.data;
                if (!row) continue;

                const cells = orderedColumns.map((colIndex) => {
                  if (colIndex < 0 || colIndex >= currentSchema.fields.length) {
                    return "";
                  }
                  const value = row[getColumnFieldKey(colIndex)];
                  return value == null ? "" : String(value);
                });
                lines.push(cells.join("\t"));
              }

              return lines.join("\n");
            })
            .filter((block) => block !== "");

          if (rangeBlocks.length > 0) {
            await copyTextToClipboard(rangeBlocks.join("\n\n"));
            ev.preventDefault();
            return;
          }
        }

        const focused = api.getFocusedCell();
        if (!focused) return;

        const rowNode = api.getDisplayedRowAtIndex(focused.rowIndex);
        const row = rowNode?.data;
        if (!row) return;

        const colId = focused.column.getColId();
        if (colId === "__rowIndex") return;
        const colIndex = Number(colId);
        if (!Number.isFinite(colIndex)) return;

        const value = row[getColumnFieldKey(colIndex)];
        await copyTextToClipboard(value == null ? "" : String(value));
        ev.preventDefault();
      },
      [
        canEditTable,
        currentSchema.fields,
        displayOrder,
        getKeyboardTarget,
        onBlockedEdit,
        onDeleteRows,
        rowData.length,
        toSourceRows,
      ],
    );

    const onPaste = (ev: React.ClipboardEvent) => {
      if ((ev.target as Element | null)?.closest(IN_CELL_EDITOR_SELECTOR)) return;
      const target = getKeyboardTarget();
      if (features.some((feature) => feature.onPaste?.(ev, target))) {
        ev.preventDefault();
        ev.stopPropagation();
      }
    };

    const menuTarget = menuState?.target;
    const featureMenuItems = menuTarget ? features.flatMap((feature) => feature.getMenuItems?.(menuTarget) ?? []) : [];
    const renderFeatureMenuItems = (group: "inspect" | "edit") =>
      featureMenuItems
        .filter((item) => item.group === group)
        .map((item) => (
          <button
            key={item.id}
            type="button"
            disabled={item.disabled}
            className="block w-full text-left px-3 py-2 text-sm hover:bg-gray-700 disabled:opacity-50 disabled:cursor-not-allowed disabled:hover:bg-transparent"
            onClick={() => {
              setMenuState(undefined);
              item.onSelect();
            }}
          >
            {item.label}
          </button>
        ));

    const contextMenu = menuState ? (
      <div
        ref={menuRef}
        style={{
          position: "fixed",
          left: menuPosition?.left ?? menuState.clientX,
          top: menuPosition?.top ?? menuState.clientY,
          zIndex: 9999,
          minWidth: 200,
          visibility: menuPosition ? "visible" : "hidden",
        }}
        className="rounded-md border border-gray-600 bg-gray-800 text-gray-100 shadow-lg overflow-visible"
        onMouseDownCapture={(e) => e.stopPropagation()}
      >
        {renderFeatureMenuItems("inspect")}
        {renderFeatureMenuItems("edit")}
        {onAddRow && (
          <button
            type="button"
            className="w-full text-left px-3 py-2 text-sm hover:bg-gray-700"
            onClick={() => {
              setMenuState(undefined);
              void onAddRow();
            }}
          >
            {localized.viewerAddNewRow || "Add new row"}
          </button>
        )}
        {onDeleteRows && menuState.copyRows.length > 0 && (
          <button
            type="button"
            className="w-full text-left px-3 py-2 text-sm hover:bg-gray-700"
            onClick={async () => {
              const rowsToDelete = menuState.copyRows;
              setMenuState(undefined);
              if (await onDeleteRows(rowsToDelete)) {
                setSelectionRanges([]);
              }
            }}
          >
            {menuState.copyRows.length === 1
              ? localized.viewerDeleteRow || "Delete row"
              : localized.viewerDeleteRows || "Delete rows"}
          </button>
        )}
        {menuState.reference && onGoToReference && (
          <button
            type="button"
            className="w-full text-left px-3 py-2 text-sm hover:bg-gray-700"
            onClick={() => {
              const reference = menuState.reference;
              if (!reference) return;
              setMenuState(undefined);
              onGoToReference(reference);
            }}
          >
            {localized.viewerGoToReference || "Go to reference"}
          </button>
        )}
        {menuState.label && (
          <button
            type="button"
            className="w-full text-left px-3 py-2 text-sm hover:bg-gray-700"
            onClick={() => {
              onContextMenuCallback(menuState.row, menuState.col);
              setMenuState(undefined);
            }}
          >
            {menuState.label}
          </button>
        )}
        {onCopyRowsInto && (
          <CopyIntoSubmenu
            sourcePackPath={sourcePackPath}
            otherOpenPacks={otherOpenPacks}
            showDialog={showDialog}
            label={
              menuState.copyRows.length === 1
                ? localized.viewerCopyRowInto || "Copy row into"
                : localized.viewerCopyRowsInto || "Copy rows into"
            }
            onSelectTarget={(targetPackPath, openAfterCopy) => {
              const selectedRows = menuState.copyRows;
              setMenuState(undefined);
              void onCopyRowsInto(selectedRows, targetPackPath, openAfterCopy);
            }}
          />
        )}
      </div>
    ) : null;

    const onCellEditingStarted = (event: CellEditingStartedEvent<RowData>) => {
      const gridRoot = gridRootRef.current;
      const cell = gridRoot?.querySelector<HTMLElement>(
        `.ag-row[row-index="${event.rowIndex}"] .ag-cell[col-id="${event.column.getColId()}"]`,
      );
      if (gridRoot && cell) updateCellEditorSpace(gridRoot, cell);
    };
    const onBodyScroll = () => {
      if (gridRootRef.current) updateCellEditorSpace(gridRootRef.current);
    };

    return (
      <div
        ref={gridRootRef}
        className="ag-theme-material-dark pack-tables-grid"
        style={{ height: "100%", width: "100%", "--pack-table-font-size": `${textSize}px` } as React.CSSProperties}
        onKeyDownCapture={onKeyDownCapture}
        onPaste={onPaste}
        onMouseDownCapture={(ev) => {
          if (ev.button === 1) {
            ev.stopPropagation();
            if (startMiddleAutoScroll(ev)) return;
          }

          if (!hasAdditiveSelectionModifier(ev) || rowCount <= 0) return;
          if ((ev.target as Element | null)?.closest(".ag-header-cell-resize")) return;
          if ((ev.target as Element | null)?.closest(".ag-header-cell-menu-button, .ag-header-cell-filter-button"))
            return;

          const headerCell = (ev.target as Element | null)?.closest(".ag-header-cell[col-id]");
          if (!(headerCell instanceof HTMLElement)) return;

          const rawColId = headerCell.getAttribute("col-id") ?? "";
          if (rawColId === "__rowIndex") return;

          const position = displayPosition[Number(rawColId)];
          if (position === undefined) return;

          setSelectionRanges((currentRanges) =>
            appendSelectionRange(
              filterFullColumnSelections(currentRanges, rowCount),
              normalizeSelectionRange(0, position, rowCount - 1, position),
            ),
          );
          ev.preventDefault();
          ev.stopPropagation();
        }}
        onContextMenu={(ev) => ev.preventDefault()}
      >
        <AgGridReact<RowData>
          ref={gridRef}
          onGridReady={handleGridReady}
          theme="legacy"
          rowData={rowData}
          getRowId={(params) => params.data.__rowId}
          columnDefs={columnDefs}
          defaultColDef={defaultColDef}
          rowHeight={rowHeight}
          headerHeight={rowHeight}
          animateRows={false}
          onCellMouseDown={onCellMouseDown}
          onCellMouseOver={onCellMouseOver}
          onCellDoubleClicked={onCellDoubleClicked}
          onCellContextMenu={onCellContextMenu}
          onCellValueChanged={onCellValueChangedCallback}
          onCellEditingStarted={onCellEditingStarted}
          onBodyScroll={onBodyScroll}
        />

        {middleAutoScrollAnchor && (
          <div
            aria-hidden="true"
            className="pack-table-autoscroll-anchor"
            style={{
              position: "fixed",
              left: middleAutoScrollAnchor.clientX,
              top: middleAutoScrollAnchor.clientY,
            }}
          >
            ↔
          </div>
        )}

        {contextMenu && createPortal(contextMenu, document.body)}
      </div>
    );
  },
);

type PackTablesTableViewProps = {
  /** False while the pane shows something else. Nothing is rendered then, but the features keep their results. */
  isActive?: boolean;
  showDialog: ShowViewerDialog;
  otherOpenPacks?: ViewerPackTarget[];
  onCopyInto?: (source: CopyIntoSource, targetPackPath: string, openAfterCopy: boolean) => void | Promise<void>;
  onGoToReference?: (request: GoToReferenceRequest) => void;
  referenceNavigation?: ReferenceNavigationRequest;
  onReferenceNavigationHandled?: (requestId: number) => void;
  searchNavigation?: SearchNavigationRequest;
  onSearchNavigationHandled?: (requestId: number) => void;
  /** Opens a row of any table of any pack, loading the pack when needed. */
  onOpenTableRow?: (target: TableRowTarget) => void;
};

// Kept outside the component so the try/catch that awaits it holds no optional chaining, which React Compiler
// cannot compile.
const saveDBTableEdits = (packPath: string, packFile: PackedFile) => window.api?.saveDBTableEdits(packPath, packFile);

const PackTablesTableView = memo((props: PackTablesTableViewProps) => {
  const {
    isActive = true,
    showDialog,
    otherOpenPacks,
    onCopyInto,
    onGoToReference,
    referenceNavigation,
    onReferenceNavigationHandled,
    searchNavigation,
    onSearchNavigationHandled,
    onOpenTableRow,
  } = props;
  const dispatch = useAppDispatch();
  const localized: Record<string, string> = useContext(localizationContext);
  const currentDBTableSelection = useAppSelector((state) => state.app.currentDBTableSelection);
  const isFeaturesForModdersEnabled = useAppSelector((state) => state.app.isFeaturesForModdersEnabled);
  const startArgs = useAppSelector((state) => state.app.startArgs);

  const [keyFilter, setKeyFilter] = useState<string>("");
  const isKeyColumnFirst = useAppSelector((state) => state.app.isViewerKeyColumnFirst);
  const isKeyColumnPinned = useAppSelector((state) => state.app.isViewerKeyColumnPinned);
  const textSize = useAppSelector((state) => state.app.viewerTableTextSize);
  const [hideDefaultColumns, setHideDefaultColumns] = useState(true);
  const [tableFilterInput, setTableFilterInput] = useState<string>("");
  const [tableFilter, setTableFilter] = useState<string>("");
  const [referenceSelection, setReferenceSelection] = useState<ReferenceSelection | undefined>(undefined);
  const [searchSelection, setSearchSelection] = useState<ReferenceSelection | undefined>(undefined);
  const handledReferenceRequestIdRef = useRef<number | null>(null);
  const handledSearchNavigationRequestIdRef = useRef<number | null>(null);
  const selectCurrentPackData = useMemo(() => makeSelectCurrentPackData(), []);
  const selectCurrentPackUnsavedFiles = useMemo(() => makeSelectCurrentPackUnsavedFiles(), []);

  const setTableFilterDebounced = useMemo(
    () =>
      debounce((value: string) => {
        setTableFilter(value.toLowerCase());
      }, 250),
    [],
  );

  useEffect(() => {
    return () => {
      (setTableFilterDebounced as unknown as { cancel?: () => void }).cancel?.();
    };
  }, [setTableFilterDebounced]);

  useEffect(() => {
    if (!startArgs.includes("-testDBClone")) return;

    const autoDispatchTimer = setTimeout(() => {
      dispatch(setDeepCloneTarget({ row: 3, col: 14 }));
    }, 2000);

    return () => {
      clearTimeout(autoDispatchTimer);
    };
  }, [dispatch, startArgs]);

  const packPath = currentDBTableSelection?.packPath ?? "";
  const packData = useAppSelector((state) => selectCurrentPackData(state, packPath));
  const unsavedFiles = useAppSelector((state) => selectCurrentPackUnsavedFiles(state, packPath));

  const packedFilePath = useMemo(() => {
    if (!currentDBTableSelection) return "";
    return getDBPackedFilePath(currentDBTableSelection);
  }, [currentDBTableSelection]);

  const selectedPackFile = useMemo(() => {
    if (!packedFilePath) return undefined;

    const unsavedDirectMatch = unsavedFiles.find((file) => file.name === packedFilePath);
    if (unsavedDirectMatch) return unsavedDirectMatch;

    const unsavedPrefixMatch = unsavedFiles.find((file) => file.name.startsWith(packedFilePath));
    if (unsavedPrefixMatch) return unsavedPrefixMatch;

    if (!packData || !packData.packedFiles) return undefined;

    const directMatch = packData.packedFiles[packedFilePath];
    if (directMatch) return directMatch;

    for (const [iterPackedFilePath, iterPackedFile] of Object.entries(packData.packedFiles)) {
      if (iterPackedFilePath.startsWith(packedFilePath)) {
        return iterPackedFile;
      }
    }

    return undefined;
  }, [packData, packedFilePath, unsavedFiles]);

  const [workingPackFile, setWorkingPackFile] = useState<PackedFile | undefined>(undefined);
  const keyColumnNamesUnderscore = useMemo(() => {
    if (!currentDBTableSelection) return [];
    return dataFromBackend.referencedColums[currentDBTableSelection.dbName] || [];
  }, [currentDBTableSelection]);

  const currentSchema = selectedPackFile?.tableSchema;
  const keyColumnIndexes = useMemo(
    () => (currentSchema ? getPlacementKeyColumns(currentSchema.fields, keyColumnNamesUnderscore) : []),
    [currentSchema, keyColumnNamesUnderscore],
  );
  const packName = getPackNameFromPath(packPath) ?? packPath;
  const canEditTable =
    isFeaturesForModdersEnabled && !vanillaPackNames.includes(packName) && !selectedPackFile?.readOnly;
  const blockedEditToastRef = useRef({ message: "", shownAt: -Infinity });
  const handleBlockedEdit = useEventCallback(() => {
    const message = vanillaPackNames.includes(packName)
      ? localized.viewerCannotEditVanilla || "Packs that come with the game can't be edited"
      : selectedPackFile?.readOnly
        ? localized.viewerCannotEditUnreadable || "This table can't be edited because it could not be read completely"
        : localized.viewerCannotEditModders || 'Turn on "Features For Modders" in the options to edit tables';
    const now = Date.now();
    const last = blockedEditToastRef.current;
    // Once while the toast is up, not for every key pressed.
    if (last.message === message && now - last.shownAt < BLOCKED_EDIT_TOAST_MS) return;
    blockedEditToastRef.current = { message, shownAt: now };
    dispatch(addToast({ type: "info", messages: [message], startTime: now, duration: BLOCKED_EDIT_TOAST_MS }));
  });
  const openedTableKey = packedFilePath ? `${packPath}|${packedFilePath}` : "";

  const tableCacheKey = useMemo(() => {
    if (!selectedPackFile || !currentSchema || !packedFilePath || !packPath) return "";
    return buildTableCacheKey(packPath, packedFilePath, selectedPackFile, currentSchema);
  }, [packPath, packedFilePath, selectedPackFile, currentSchema]);

  const preparedTableData = useMemo(() => {
    if (!selectedPackFile || !currentSchema || !tableCacheKey) return undefined;

    const cached = getPreparedTable(tableCacheKey);
    if (cached) return cached;

    const prepared = prepareTableData(selectedPackFile, currentSchema, keyColumnNamesUnderscore);
    setPreparedTable(tableCacheKey, prepared);
    return prepared;
  }, [tableCacheKey, selectedPackFile, currentSchema, keyColumnNamesUnderscore]);

  const [workingPreparedTableData, setWorkingPreparedTableData] = useState<PreparedTableData | undefined>(undefined);
  const historyPastRef = useRef<PackedFile[]>([]);
  const historyFutureRef = useRef<PackedFile[]>([]);
  const hydratedTableKeyRef = useRef<string | null>(null);
  const [hydratedTableKey, setHydratedTableKey] = useState<string | null>(null);
  const [historySize, setHistorySize] = useState({ past: 0, future: 0 });

  const syncHistorySize = useCallback(() => {
    setHistorySize({
      past: historyPastRef.current.length,
      future: historyFutureRef.current.length,
    });
  }, []);

  useEffect(() => {
    // Out of sight, the table lets go of its working copy: the file may change before it is shown again.
    if (!openedTableKey || !isActive) {
      hydratedTableKeyRef.current = null;
      setHydratedTableKey(null);
      setWorkingPackFile(undefined);
      setWorkingPreparedTableData(undefined);
      return;
    }

    if (!selectedPackFile || !preparedTableData) return;

    const isNewTable = hydratedTableKeyRef.current !== openedTableKey;
    const isUninitialized = !workingPackFile || !workingPreparedTableData;
    if (!isNewTable && !isUninitialized) return;

    hydratedTableKeyRef.current = openedTableKey;
    setHydratedTableKey(openedTableKey);
    setWorkingPackFile(selectedPackFile);
    setWorkingPreparedTableData(preparedTableData);
  }, [isActive, openedTableKey, preparedTableData, selectedPackFile, workingPackFile, workingPreparedTableData]);

  useEffect(() => {
    historyPastRef.current = [];
    historyFutureRef.current = [];
    setHistorySize({ past: 0, future: 0 });
  }, [isActive, openedTableKey]);

  const activePackFile = workingPackFile ?? selectedPackFile;
  const activePreparedTableData = workingPreparedTableData ?? preparedTableData;

  useEffect(() => {
    if (!activePreparedTableData || activePreparedTableData.columnFilterOptions.length === 0) return;
    if (keyFilter !== "" && activePreparedTableData.columnFilterOptions.includes(keyFilter)) return;
    setKeyFilter(activePreparedTableData.columnFilterOptions[0]);
  }, [activePreparedTableData, keyFilter]);

  const onFilterInputChange = (value: string) => {
    setTableFilterInput(value);
    setTableFilterDebounced(value);
  };

  const keyFilterOrDefault = keyFilter !== "" ? keyFilter : (activePreparedTableData?.columnFilterOptions[0] ?? "");
  const indexOfFilteredColumn = activePreparedTableData?.columnHeaders.indexOf(keyFilterOrDefault) ?? -1;
  const normalizedTableFilter = tableFilter.trim();
  const rowCount = activePreparedTableData?.data.length ?? 0;
  const colCount = activePreparedTableData?.columnHeaders.length ?? 0;
  const isBigTable = rowCount >= BIG_TABLE_ROW_THRESHOLD || rowCount * colCount >= BIG_TABLE_CELL_THRESHOLD;

  const applyPackFileLocally = useCallback(
    (nextPackFile: PackedFile, nextPreparedTableData?: PreparedTableData) => {
      const resolvedPreparedTableData =
        nextPreparedTableData ?? prepareTableData(nextPackFile, currentSchema!, keyColumnNamesUnderscore);
      clearPreparedTableForPackedFile(packPath, nextPackFile.name);
      setWorkingPackFile(nextPackFile);
      setWorkingPreparedTableData(resolvedPreparedTableData);
      return resolvedPreparedTableData;
    },
    [currentSchema, keyColumnNamesUnderscore, packPath],
  );

  const commitPackFileChange = useCallback(
    async (
      nextPackFile: PackedFile,
      previousPackFile: PackedFile,
      previousPreparedTableData: PreparedTableData,
      nextPreparedTableData?: PreparedTableData,
      historyMode: "push" | "undo" | "redo" | "none" = "push",
    ) => {
      if (!currentSchema) {
        return false;
      }

      applyPackFileLocally(nextPackFile, nextPreparedTableData);

      // The try only awaits the call: React Compiler cannot compile a throw, or optional chaining, inside try/catch.
      let result: Awaited<ReturnType<typeof saveDBTableEdits>> = undefined;
      let saveError: unknown;
      try {
        result = await saveDBTableEdits(packPath, nextPackFile);
      } catch (error) {
        saveError = error;
      }
      const saved = saveError === undefined && !!result?.success;
      if (!saved && saveError === undefined) {
        saveError = new Error(
          result?.error || localized.viewerFailedToStoreDbTableEdits || "Failed to store DB table edits",
        );
      }

      if (!saved) {
        clearPreparedTableForPackedFile(packPath, previousPackFile.name);
        setWorkingPackFile(previousPackFile);
        setWorkingPreparedTableData(previousPreparedTableData);
        showDialog(
          (localized.viewerFailedToSaveDbTableEdits || "Failed to save DB table edits: {{error}}").replace(
            "{{error}}",
            saveError instanceof Error ? saveError.message : localized.viewerUnknownError || "Unknown error",
          ),
          { title: localized.viewerSaveFailed || "Save Failed" },
        );
        return false;
      }

      if (historyMode === "push") {
        historyPastRef.current.push(previousPackFile);
        if (historyPastRef.current.length > 100) {
          historyPastRef.current.shift();
        }
        historyFutureRef.current = [];
        syncHistorySize();
      } else if (historyMode === "undo") {
        historyPastRef.current.pop();
        historyFutureRef.current.push(previousPackFile);
        syncHistorySize();
      } else if (historyMode === "redo") {
        historyFutureRef.current.pop();
        historyPastRef.current.push(previousPackFile);
        syncHistorySize();
      }

      return true;
    },
    [applyPackFileLocally, currentSchema, localized, packPath, showDialog, syncHistorySize],
  );

  const applyEdits = useCallback(
    async (batch: TableEditBatch): Promise<TableEditOutcome> => {
      if (!canEditTable || !activePackFile?.schemaFields || !currentSchema || !activePreparedTableData) {
        return { success: false, rejected: batch.cells ?? [] };
      }

      const columnCount = currentSchema.fields.length;
      let nextSchemaFields = [...(activePackFile.schemaFields as AmendedSchemaField[])];
      const rejected: TableCellEdit[] = [];
      let hasChanges = false;

      for (const edit of batch.cells ?? []) {
        const fieldDefinition = currentSchema.fields[edit.col];
        const flatFieldIndex = edit.row * columnCount + edit.col;
        const previousCell = nextSchemaFields[flatFieldIndex];
        const parsed = fieldDefinition && parseEditedCellValue(fieldDefinition.field_type, edit.value);
        if (!previousCell || !parsed) {
          rejected.push(edit);
          continue;
        }
        // An empty optional cell reads "0" like one that holds the text 0: only its first field tells them apart.
        const isSamePresence =
          fieldDefinition.field_type !== "OptionalStringU8" || parsed.fields[0]?.val === previousCell.fields[0]?.val;
        if (parsed.resolvedKeyValue === previousCell.resolvedKeyValue && isSamePresence) continue;
        nextSchemaFields[flatFieldIndex] = {
          ...previousCell,
          fields: parsed.fields,
          resolvedKeyValue: parsed.resolvedKeyValue,
        };
        hasChanges = true;
      }

      const insertedRows = batch.insertRows?.rows.filter((row) => row.length === columnCount) ?? [];
      if (insertedRows.length > 0) {
        const insertAt =
          batch.insertRows?.at === undefined ? nextSchemaFields.length : batch.insertRows.at * columnCount;
        // Not a splice: spreading that many arguments overflows the stack for a large paste.
        nextSchemaFields = nextSchemaFields
          .slice(0, insertAt)
          .concat(insertedRows.flat(), nextSchemaFields.slice(insertAt));
        hasChanges = true;
      }
      if (!hasChanges) return { success: true, rejected };

      const success = await commitPackFileChange(
        { ...activePackFile, schemaFields: nextSchemaFields } as PackedFile,
        activePackFile,
        activePreparedTableData,
      );
      return { success, rejected };
    },
    [activePackFile, activePreparedTableData, canEditTable, commitPackFileChange, currentSchema],
  );

  const [activePanelId, setActivePanelId] = useState<string | undefined>(undefined);
  // An object, so that asking for the same column again scrolls again.
  const [columnToReveal, setColumnToReveal] = useState<{ col: number } | undefined>(undefined);
  const revealColumn = useCallback((col: number) => setColumnToReveal({ col }), []);
  const featureContext = useMemo<TableFeatureContext | undefined>(() => {
    // Until the opened table is hydrated, the working copy is still the one of the previous table.
    if (!currentDBTableSelection || !currentSchema || !activePackFile || !activePreparedTableData || !onOpenTableRow) {
      return undefined;
    }
    if (hydratedTableKey !== openedTableKey) return undefined;
    return {
      packPath,
      packedFilePath: activePackFile.name || packedFilePath,
      selection: currentDBTableSelection,
      schema: currentSchema,
      packFile: activePackFile,
      prepared: activePreparedTableData,
      keyColumnNames: keyColumnNamesUnderscore,
      canEdit: canEditTable,
      localized,
      showDialog,
      applyEdits,
      openTableRow: onOpenTableRow,
      activePanelId,
      setActivePanelId,
      revealColumn,
    };
  }, [
    activePackFile,
    activePanelId,
    revealColumn,
    activePreparedTableData,
    applyEdits,
    canEditTable,
    currentDBTableSelection,
    currentSchema,
    hydratedTableKey,
    keyColumnNamesUnderscore,
    localized,
    onOpenTableRow,
    openedTableKey,
    packPath,
    packedFilePath,
    showDialog,
  ]);
  const features = useTableFeatures(featureContext);
  const activePanel = features.find((feature) => feature.id === activePanelId)?.panel;

  const filteredRowIndices = useMemo(() => {
    if (!activePreparedTableData) return [];
    const rowFilters = features.flatMap((feature) => feature.rowFilter ?? []);
    const passesFeatures = (rowIndex: number) => rowFilters.every((rowFilter) => rowFilter(rowIndex));
    if (indexOfFilteredColumn === -1 || normalizedTableFilter === "") {
      return activePreparedTableData.data.map((_row, rowIndex) => rowIndex).filter(passesFeatures);
    }

    const lowerCaseColumn = activePreparedTableData.lowerCaseColumnValues[indexOfFilteredColumn] || [];
    const filteredIndices: number[] = [];
    for (let rowIndex = 0; rowIndex < lowerCaseColumn.length; rowIndex++) {
      const value = lowerCaseColumn[rowIndex];
      if (value && value.includes(normalizedTableFilter) && passesFeatures(rowIndex)) {
        filteredIndices.push(rowIndex);
      }
    }

    return filteredIndices;
  }, [activePreparedTableData, features, indexOfFilteredColumn, normalizedTableFilter]);

  const filteredData = useMemo(() => {
    if (!activePreparedTableData) return [];
    return filteredRowIndices.map((rowIndex) => activePreparedTableData.data[rowIndex]);
  }, [activePreparedTableData, filteredRowIndices]);

  const clearTableFilter = useCallback(() => {
    (setTableFilterDebounced as unknown as { cancel?: () => void }).cancel?.();
    setTableFilterInput("");
    setTableFilter("");
    for (const feature of features) feature.clearRowFilter?.();
  }, [features, setTableFilterDebounced]);

  const handleSearchSelectionHandled = useCallback(
    (requestId: number) => {
      setSearchSelection((current) => (current?.requestId === requestId ? undefined : current));
      onSearchNavigationHandled?.(requestId);
    },
    [onSearchNavigationHandled],
  );

  useEffect(() => {
    setReferenceSelection(undefined);
    setSearchSelection(undefined);
  }, [openedTableKey]);

  useEffect(() => {
    if (!referenceNavigation) setReferenceSelection(undefined);
  }, [referenceNavigation]);

  useEffect(() => {
    if (!referenceNavigation || handledReferenceRequestIdRef.current === referenceNavigation.requestId) return;

    const target = referenceNavigation.target;
    const current = currentDBTableSelection;
    if (
      !current ||
      current.packPath !== target.packPath ||
      current.dbName !== target.dbName ||
      current.dbSubname !== target.dbSubname ||
      (current.dbFolder ?? DEFAULT_DB_TABLE_ROOT) !== (target.dbFolder ?? DEFAULT_DB_TABLE_ROOT)
    ) {
      return;
    }

    // The table component stays mounted while the active tab changes. Do not inspect the previous
    // table's prepared data during that handoff.
    if (!currentSchema || !activePreparedTableData || !openedTableKey || hydratedTableKey !== openedTableKey) {
      return;
    }

    if (normalizedTableFilter !== "") {
      clearTableFilter();
      return;
    }

    const targetColumnIndex = currentSchema.fields.findIndex(
      (field) => field.name === referenceNavigation.targetColumnName,
    );
    if (targetColumnIndex < 0) {
      handledReferenceRequestIdRef.current = referenceNavigation.requestId;
      onReferenceNavigationHandled?.(referenceNavigation.requestId);
      return;
    }

    const targetField = currentSchema.fields[targetColumnIndex];
    const targetValue = toComparableCellValue(referenceNavigation.value, targetField.field_type);
    const targetRowIndex = activePreparedTableData.data.findIndex(
      (row) => toComparableCellValue(row[getColumnFieldKey(targetColumnIndex)], targetField.field_type) === targetValue,
    );
    if (targetRowIndex < 0) {
      handledReferenceRequestIdRef.current = referenceNavigation.requestId;
      onReferenceNavigationHandled?.(referenceNavigation.requestId);
      return;
    }

    if (!filteredRowIndices.includes(targetRowIndex)) {
      clearTableFilter();
      return;
    }

    handledReferenceRequestIdRef.current = referenceNavigation.requestId;
    setReferenceSelection({ requestId: referenceNavigation.requestId, sourceRowIndex: targetRowIndex });
  }, [
    activePreparedTableData,
    clearTableFilter,
    currentDBTableSelection,
    currentSchema,
    filteredRowIndices,
    hydratedTableKey,
    normalizedTableFilter,
    onReferenceNavigationHandled,
    openedTableKey,
    referenceNavigation,
  ]);

  useEffect(() => {
    if (!searchNavigation || handledSearchNavigationRequestIdRef.current === searchNavigation.requestId) {
      return;
    }

    const target = searchNavigation.target;
    const current = currentDBTableSelection;
    if (
      !current ||
      current.packPath !== target.packPath ||
      current.dbName !== target.dbName ||
      current.dbSubname !== target.dbSubname ||
      (current.dbFolder ?? DEFAULT_DB_TABLE_ROOT) !== (target.dbFolder ?? DEFAULT_DB_TABLE_ROOT)
    ) {
      return;
    }

    // The table component remains mounted while a tab is being switched. Wait for this target's
    // prepared data rather than trying to navigate the table that was active one render ago.
    if (!currentSchema || !activePreparedTableData || !openedTableKey || hydratedTableKey !== openedTableKey) {
      return;
    }

    if (normalizedTableFilter !== "") {
      clearTableFilter();
      return;
    }

    const targetRowIndex =
      typeof searchNavigation.rowIndex === "number"
        ? searchNavigation.rowIndex
        : searchNavigation.rowKey === undefined
          ? -1
          : activePreparedTableData.data.findIndex(
              (row) => String(row[getColumnFieldKey(0)] ?? "") === searchNavigation.rowKey,
            );
    if (targetRowIndex < 0 || targetRowIndex >= activePreparedTableData.data.length) {
      handledSearchNavigationRequestIdRef.current = searchNavigation.requestId;
      onSearchNavigationHandled?.(searchNavigation.requestId);
      return;
    }

    if (!filteredRowIndices.includes(targetRowIndex)) {
      clearTableFilter();
      return;
    }

    handledSearchNavigationRequestIdRef.current = searchNavigation.requestId;
    const targetColIndex = currentSchema.fields.findIndex((field) => field.name === searchNavigation.columnName);
    setSearchSelection({
      requestId: searchNavigation.requestId,
      sourceRowIndex: targetRowIndex,
      colIndex: targetColIndex === -1 ? undefined : targetColIndex,
    });
  }, [
    activePreparedTableData,
    clearTableFilter,
    currentDBTableSelection,
    currentSchema,
    filteredRowIndices,
    hydratedTableKey,
    normalizedTableFilter,
    openedTableKey,
    onSearchNavigationHandled,
    searchNavigation,
  ]);

  const canHideDefaultColumns = colCount > HIDE_DEFAULT_COLUMNS_MIN_COLUMN_COUNT;

  /**
   * Scanned over the whole table rather than the filtered rows: which columns are hidden should not
   * change under you as you type in the filter box. Only computed while the toggle is on and the
   * table is wide enough to offer it, since it is a pass over every cell.
   */
  const hiddenColumnIndexes = useMemo(() => {
    if (!hideDefaultColumns || !canHideDefaultColumns || !activePreparedTableData || !currentSchema) {
      return NO_HIDDEN_COLUMNS;
    }
    return findAllDefaultColumnIndexes(activePreparedTableData.data, currentSchema, keyColumnNamesUnderscore);
  }, [activePreparedTableData, canHideDefaultColumns, currentSchema, hideDefaultColumns, keyColumnNamesUnderscore]);

  /** Which columns went missing, named, so the toggle can say what it took away. */
  const hiddenColumnsTooltip = useMemo(() => {
    if (hiddenColumnIndexes.size === 0 || !activePreparedTableData) {
      return localized.viewerHideDefaultColumnsTooltip || "Hide columns where every row still holds the schema default";
    }

    const hiddenNames = [...hiddenColumnIndexes]
      .sort((first, second) => first - second)
      .map((colIndex) => activePreparedTableData.columnHeaders[colIndex] ?? String(colIndex));
    const namedColumns = hiddenNames.slice(0, HIDDEN_COLUMN_TOOLTIP_LIMIT).join("\n");
    const remaining = hiddenNames.length - HIDDEN_COLUMN_TOOLTIP_LIMIT;

    return (
      `${localized.viewerHiddenColumns || "Hidden columns:"}\n${namedColumns}` +
      (remaining > 0
        ? `\n${(localized.viewerMoreColumns || "+{{count}} more").replace("{{count}}", String(remaining))}`
        : "")
    );
  }, [activePreparedTableData, hiddenColumnIndexes, localized]);

  const handleContextMenuCallback = useCallback(
    (row: number, col: number) => {
      dispatch(setDeepCloneTarget({ row, col }));
    },
    [dispatch],
  );

  const handleCopyRowsInto = useCallback(
    (rowIndices: number[], targetPackPath: string, openAfterCopy: boolean) => {
      if (!onCopyInto || !currentDBTableSelection || !activePackFile || !currentSchema) return;

      const columnCount = currentSchema.fields.length;
      if (columnCount === 0 || !activePackFile.schemaFields) return;

      const sourceSchemaFields = activePackFile.schemaFields as AmendedSchemaField[];
      const rows = getRowsForCopy(sourceSchemaFields, rowIndices, columnCount);
      if (rows.length === 0) return;

      const source: CopyIntoSource = {
        packPath,
        filePath: activePackFile.name || packedFilePath,
        kind: "dbRows",
        dbSelection: currentDBTableSelection,
        rows,
        tableSchema: currentSchema,
        version: activePackFile.version,
      };
      void onCopyInto(source, targetPackPath, openAfterCopy);
    },
    [activePackFile, currentDBTableSelection, currentSchema, onCopyInto, packPath, packedFilePath],
  );

  const handleCellValueChangedCallback = useCallback(
    async (event: CellValueChangedEvent<RowData>) => {
      if (!canEditTable || !activePackFile?.schemaFields || !currentSchema || !activePreparedTableData) {
        return;
      }
      if (event.newValue === event.oldValue) return;

      const colId = event.column?.getColId() ?? "";
      if (colId === "__rowIndex") return;

      const colIndex = Number(colId);
      if (!Number.isFinite(colIndex) || colIndex < 0) return;

      // Not the row's position in the grid: sorting or a column filter moves it.
      const unfilteredRowIndex = getSourceRowIndex(event.data);
      if (unfilteredRowIndex === undefined) return;

      const fieldDefinition = currentSchema.fields[colIndex];
      if (!fieldDefinition) return;

      const parsedCellValue = parseEditedCellValue(fieldDefinition.field_type, event.newValue);
      if (!parsedCellValue) {
        event.node?.setDataValue(colId, event.oldValue);
        return;
      }

      const previousPackFile = activePackFile;
      const previousPreparedTableData = activePreparedTableData;
      const nextSchemaFields = [...(activePackFile.schemaFields as AmendedSchemaField[])];
      const flatFieldIndex = unfilteredRowIndex * currentSchema.fields.length + colIndex;
      const previousCell = nextSchemaFields[flatFieldIndex] as AmendedSchemaField | undefined;
      if (!previousCell) {
        event.node?.setDataValue(colId, event.oldValue);
        return;
      }

      nextSchemaFields[flatFieldIndex] = {
        ...previousCell,
        fields: parsedCellValue.fields,
        resolvedKeyValue: parsedCellValue.resolvedKeyValue,
      };

      const nextPackFile = {
        ...activePackFile,
        schemaFields: nextSchemaFields,
      } as PackedFile;
      const nextPreparedTableData = updatePreparedTableDataCell(
        previousPreparedTableData,
        unfilteredRowIndex,
        colIndex,
        parsedCellValue.value,
        parsedCellValue.resolvedKeyValue,
      );
      const didSave = await commitPackFileChange(
        nextPackFile,
        previousPackFile,
        previousPreparedTableData,
        nextPreparedTableData,
        "push",
      );
      if (!didSave) {
        event.node?.setDataValue(colId, event.oldValue);
      }
    },
    [activePackFile, activePreparedTableData, canEditTable, commitPackFileChange, currentSchema],
  );

  const handleAddRow = useCallback(async () => {
    if (!canEditTable || !activePackFile || !currentSchema || !activePreparedTableData) {
      return;
    }

    const previousPackFile = activePackFile;
    const previousPreparedTableData = activePreparedTableData;
    const appendedRowFields = buildDefaultRowSchemaFields(currentSchema);
    const nextPackFile = {
      ...activePackFile,
      schemaFields: [
        ...((activePackFile.schemaFields as AmendedSchemaField[] | undefined) || []),
        ...appendedRowFields,
      ],
    } as PackedFile;
    const nextPreparedTableData = appendPreparedTableDataRow(previousPreparedTableData, appendedRowFields);

    await commitPackFileChange(
      nextPackFile,
      previousPackFile,
      previousPreparedTableData,
      nextPreparedTableData,
      "push",
    );
  }, [activePackFile, activePreparedTableData, canEditTable, commitPackFileChange, currentSchema]);

  const handleDeleteRows = useCallback(
    async (rowIndices: number[]) => {
      if (!canEditTable || !activePackFile || !currentSchema || !activePreparedTableData) {
        return false;
      }

      const columnCount = currentSchema.fields.length;
      if (columnCount === 0) return false;

      const rowIndicesToDelete = [...new Set(rowIndices)].sort((first, second) => first - second);
      if (rowIndicesToDelete.length === 0) return false;

      const rowsToDelete = new Set(rowIndicesToDelete);
      const previousPackFile = activePackFile;
      const previousPreparedTableData = activePreparedTableData;
      const nextSchemaFields = ((activePackFile.schemaFields as AmendedSchemaField[] | undefined) ?? []).filter(
        (_cell, fieldIndex) => !rowsToDelete.has(Math.floor(fieldIndex / columnCount)),
      );
      const nextPackFile = {
        ...activePackFile,
        schemaFields: nextSchemaFields,
      } as PackedFile;
      const nextPreparedTableData = removePreparedTableDataRows(previousPreparedTableData, rowIndicesToDelete);

      return commitPackFileChange(
        nextPackFile,
        previousPackFile,
        previousPreparedTableData,
        nextPreparedTableData,
        "push",
      );
    },
    [activePackFile, activePreparedTableData, canEditTable, commitPackFileChange, currentSchema],
  );

  const handleUndo = useCallback(async () => {
    if (!canEditTable || !activePackFile || !activePreparedTableData) {
      return;
    }

    const previousSnapshot = historyPastRef.current[historyPastRef.current.length - 1];
    if (!previousSnapshot) return;

    await commitPackFileChange(previousSnapshot, activePackFile, activePreparedTableData, undefined, "undo");
  }, [activePackFile, activePreparedTableData, canEditTable, commitPackFileChange]);

  const handleRedo = useCallback(async () => {
    if (!canEditTable || !activePackFile || !activePreparedTableData) {
      return;
    }

    const nextSnapshot = historyFutureRef.current[historyFutureRef.current.length - 1];
    if (!nextSnapshot) return;

    await commitPackFileChange(nextSnapshot, activePackFile, activePreparedTableData, undefined, "redo");
  }, [activePackFile, activePreparedTableData, canEditTable, commitPackFileChange]);

  useEffect(() => {
    if (!canEditTable || !isActive) return;

    const onWindowKeyDown = (event: KeyboardEvent) => {
      if (!(event.ctrlKey || event.metaKey)) return;
      if (event.altKey) return;

      const target = event.target as HTMLElement | null;
      if (
        target?.closest(
          "input, textarea, select, [contenteditable='true'], .ag-cell-inline-editing, .ag-rich-select, .ag-popup-editor",
        )
      ) {
        return;
      }

      const key = event.key.toLowerCase();
      if (event.shiftKey && key === "a") {
        if (!activePackFile || !currentSchema || !activePreparedTableData) return;
        event.preventDefault();
        void handleAddRow();
        return;
      }

      if (!event.shiftKey && key === "z") {
        if (historyPastRef.current.length === 0) return;
        event.preventDefault();
        void handleUndo();
        return;
      }

      if (key === "y" || (event.shiftKey && key === "z")) {
        if (historyFutureRef.current.length === 0) return;
        event.preventDefault();
        void handleRedo();
      }
    };

    window.addEventListener("keydown", onWindowKeyDown);
    return () => {
      window.removeEventListener("keydown", onWindowKeyDown);
    };
  }, [
    activePackFile,
    activePreparedTableData,
    canEditTable,
    currentSchema,
    handleAddRow,
    handleRedo,
    handleUndo,
    isActive,
  ]);

  if (
    !isActive ||
    !currentDBTableSelection ||
    !packData ||
    !activePackFile ||
    !currentSchema ||
    !activePreparedTableData
  ) {
    return <></>;
  }

  return (
    <div className="flex flex-col h-full min-h-0">
      {activePackFile.readOnly && activePackFile.parseError && (
        <div role="status" className="shrink-0 px-3 py-1 text-sm text-amber-200 bg-gray-800">
          {activePackFile.parseError}
        </div>
      )}
      <div id="packTablesTableParent" className="flex-1 min-h-0 w-full overflow-hidden bg-gray-900">
        <AgGridWrapper
          rowData={filteredData}
          columns={activePreparedTableData.columns}
          columnHeaders={activePreparedTableData.columnHeaders}
          columnWidthHints={activePreparedTableData.columnWidthHints}
          canEditTable={canEditTable}
          canDeepCloneTable={!activePackFile.readOnly && !isDBCloneTableIgnored(currentDBTableSelection.dbName)}
          onBlockedEdit={handleBlockedEdit}
          onCellValueChangedCallback={handleCellValueChangedCallback}
          onAddRow={canEditTable ? handleAddRow : undefined}
          onDeleteRows={canEditTable ? handleDeleteRows : undefined}
          onContextMenuCallback={handleContextMenuCallback}
          onGoToReference={onGoToReference}
          referenceSelection={referenceSelection}
          onReferenceSelectionHandled={onReferenceNavigationHandled}
          searchSelection={searchSelection}
          onSearchSelectionHandled={handleSearchSelectionHandled}
          onCopyRowsInto={onCopyInto ? handleCopyRowsInto : undefined}
          otherOpenPacks={otherOpenPacks}
          showDialog={showDialog}
          sourcePackPath={packPath}
          sourceDBFolder={currentDBTableSelection.dbFolder}
          sourceDBSubname={currentDBTableSelection.dbSubname}
          tableName={currentDBTableSelection.dbName}
          keyColumnNamesUnderscore={keyColumnNamesUnderscore}
          currentSchema={currentSchema}
          isBigTable={isBigTable}
          rowCount={rowCount}
          tableSelectionKey={`${currentDBTableSelection.packPath}|${currentDBTableSelection.dbFolder ?? DEFAULT_DB_TABLE_ROOT}|${currentDBTableSelection.dbName}|${currentDBTableSelection.dbSubname}`}
          hiddenColumnIndexes={hiddenColumnIndexes}
          columnToReveal={columnToReveal}
          keyColumnIndexes={keyColumnIndexes}
          isKeyColumnFirst={isKeyColumnFirst}
          isKeyColumnPinned={isKeyColumnPinned}
          textSize={textSize}
          features={features}
          getSourceRowNote={features.find((feature) => feature.getCellNote)?.getCellNote}
        />
      </div>
      {activePanel && (
        <Resizable
          defaultSize={{ width: "100%", height: 260 }}
          minHeight={120}
          maxHeight="60%"
          enable={{ top: true }}
          className="mt-2 shrink-0 min-h-0 overflow-hidden border-t border-gray-600 bg-gray-800 text-gray-100"
        >
          {activePanel}
        </Resizable>
      )}
      {features.map((feature) => feature.overlay && <Fragment key={feature.id}>{feature.overlay}</Fragment>)}
      <div className="mt-3 px-2 flex gap-4 shrink-0 items-center flex-wrap">
        {canEditTable && (
          <>
            <button
              type="button"
              onClick={() => void handleAddRow()}
              title={localized.viewerAddRowShortcut || "Add Row (Ctrl/Cmd+Shift+A)"}
              className="px-3 py-2 text-sm rounded bg-blue-600 hover:bg-blue-700 text-white"
            >
              {localized.viewerAddRow || "Add Row"}
            </button>
            <button
              type="button"
              onClick={() => void handleUndo()}
              disabled={historySize.past === 0}
              title={localized.viewerUndoShortcut || "Undo (Ctrl/Cmd+Z)"}
              className="px-3 py-2 text-sm rounded bg-gray-700 hover:bg-gray-600 text-white disabled:opacity-50 disabled:hover:bg-gray-700"
            >
              {localized.viewerUndo || "Undo"}
            </button>
            <button
              type="button"
              onClick={() => void handleRedo()}
              disabled={historySize.future === 0}
              title={localized.viewerRedoShortcut || "Redo (Ctrl/Cmd+Y or Ctrl/Cmd+Shift+Z)"}
              className="px-3 py-2 text-sm rounded bg-gray-700 hover:bg-gray-600 text-white disabled:opacity-50 disabled:hover:bg-gray-700"
            >
              {localized.viewerRedo || "Redo"}
            </button>
          </>
        )}
        <select
          value={keyFilterOrDefault}
          onChange={(e) => setKeyFilter(e.target.value)}
          className="px-2 py-1 text-sm border border-gray-300 rounded dark:border-gray-600 dark:bg-gray-700 dark:text-white"
        >
          {activePreparedTableData.columnFilterOptions.map((option) => (
            <option key={option} value={option}>
              {option}
            </option>
          ))}
        </select>
        <input
          value={tableFilterInput}
          placeholder={localized.viewerFilterSelectedColumn || "filter by selected column"}
          onChange={(e) => onFilterInputChange(e.target.value)}
          className="bg-gray-50 w-48 border border-gray-300 text-gray-900 text-sm rounded-lg focus:ring-blue-500 focus:border-blue-500 block px-2 py-1 dark:bg-gray-700 dark:border-gray-600 dark:placeholder-gray-400 dark:text-white dark:focus:ring-blue-500 dark:focus:border-blue-500 focus:outline-hidden"
        />
        {canHideDefaultColumns && (
          <button
            type="button"
            onClick={() => setHideDefaultColumns((isHidden) => !isHidden)}
            aria-pressed={hideDefaultColumns}
            title={hiddenColumnsTooltip}
            className={toggleButtonClass(hideDefaultColumns)}
          >
            {hideDefaultColumns && hiddenColumnIndexes.size > 0
              ? (localized.viewerEmptyColumnsHidden || "Empty columns hidden ({{count}})").replace(
                  "{{count}}",
                  String(hiddenColumnIndexes.size),
                )
              : localized.viewerHideEmptyColumns || "Hide empty columns"}
          </button>
        )}
        {features.map((feature) => feature.toolbar && <Fragment key={feature.id}>{feature.toolbar}</Fragment>)}
        <TableOptionsMenu>
          <TableOptionCheckbox
            label={localized.viewerKeyColumnFirst || "Key column first"}
            title={localized.viewerKeyColumnFirstTitle || "Show the key column beside the row numbers"}
            checked={isKeyColumnFirst}
            onChange={(isViewerKeyColumnFirst) => dispatch(setViewerTableOptions({ isViewerKeyColumnFirst }))}
          />
          <TableOptionCheckbox
            label={localized.viewerPinKeyColumn || "Pin key column"}
            title={
              localized.viewerPinKeyColumnTitle ||
              "Keep the first key column beside the row numbers when scrolling right"
            }
            checked={isKeyColumnFirst && isKeyColumnPinned}
            disabled={!isKeyColumnFirst}
            isSubOption
            onChange={(isViewerKeyColumnPinned) => dispatch(setViewerTableOptions({ isViewerKeyColumnPinned }))}
          />
          {features.map((feature) => feature.options && <Fragment key={feature.id}>{feature.options}</Fragment>)}
          <label className="flex items-center justify-between gap-4 py-1 px-2">
            {localized.viewerTextSize || "Text size"}
            <select
              value={textSize}
              onChange={(e) => dispatch(setViewerTableOptions({ viewerTableTextSize: Number(e.target.value) }))}
              className="px-2 py-1 text-sm border border-gray-300 rounded dark:border-gray-600 dark:bg-gray-700 dark:text-white"
            >
              {TEXT_SIZE_OPTIONS.map((size) => (
                <option key={size} value={size}>
                  {size}px
                </option>
              ))}
            </select>
          </label>
        </TableOptionsMenu>
      </div>
    </div>
  );
});

export default PackTablesTableView;
