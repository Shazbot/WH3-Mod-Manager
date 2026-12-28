/**
 * The seam between the DB table grid (`PackTablesTableView`) and the features built on it.
 *
 * A feature is a hook that takes the `TableFeatureContext` and returns a `TableFeature`: the parts of the grid it wants
 * a say in. `useTableFeatures` runs them all and the grid asks the combined result.
 *
 * Rows are always SOURCE rows here (the row's index in `packFile.schemaFields` and `prepared.data`), never the
 * position on screen: sorting and filtering move rows around on screen only.
 */
import type { ClipboardEvent, KeyboardEvent, ReactNode } from "react";
import type { CellEditorSelectorResult } from "ag-grid-community";
import type { AmendedSchemaField, DBVersion, PackedFile } from "../../../packFileTypes";
import type { TableCellValue } from "../../../utility/dbRowCells";
import type { PreparedTableData } from "../tablePrepCache";
import type { ShowViewerDialog } from "../viewerDialogs";

export interface TableCellEdit {
  row: number;
  col: number;
  /** What a person would type into the cell; parsed by `parseEditedCellValue` for the column's type. */
  value: unknown;
}

export interface TableEditBatch {
  cells?: TableCellEdit[];
  /** Complete rows (one cell per schema field), inserted before the source row `at`; at the end when absent. */
  insertRows?: { at?: number; rows: AmendedSchemaField[][] };
}

export interface TableEditOutcome {
  /** False when nothing was stored; a save failure has already been shown to the user. */
  success: boolean;
  /** Cells whose value does not fit the column's type. They were left alone; the rest was applied. */
  rejected: TableCellEdit[];
}

/** A row in any table of any pack. */
export interface TableRowTarget {
  packPath: string;
  /** `db\units_tables\my_mod` */
  filePath: string;
  rowIndex: number;
  /** Scrolled to and selected when given; otherwise the whole row is selected. */
  columnName?: string;
}

export interface TableFeatureContext {
  packPath: string;
  /** `db\units_tables\my_mod` */
  packedFilePath: string;
  selection: DBTableSelection;
  schema: DBVersion;
  /** Replaced by every edit, undo and redo, so it can key an effect that has to follow the table's content. */
  packFile: PackedFile;
  prepared: PreparedTableData;
  /** Columns other tables reference (underscore names). The schema's own keys are `schema.fields[].is_key`. */
  keyColumnNames: string[];
  canEdit: boolean;
  localized: Record<string, string>;
  showDialog: ShowViewerDialog;
  /** Applies everything as ONE undo step. */
  applyEdits: (batch: TableEditBatch) => Promise<TableEditOutcome>;
  /** Opens the pack and table when needed, then scrolls to the row. */
  openTableRow: (target: TableRowTarget) => void;
  /** Scrolls the open table sideways to a column. */
  revealColumn: (col: number) => void;
  /** The feature whose `panel` is shown below the grid. */
  activePanelId: string | undefined;
  setActivePanelId: (featureId: string | undefined) => void;
}

/** What a menu, key press or paste acts on. */
export interface TableActionTarget {
  /** The clicked or focused cell. `col` is -1 on the row number. */
  row: number;
  col: number;
  /** Source rows of the selection in display order; the clicked row alone when it is outside the selection. */
  selectedRows: number[];
  /** Source cells of the selection, row by row in display order. Built on demand: it can be the whole table. */
  getSelectedCells: () => Array<{ row: number; col: number }>;
  /** The source row shown `offset` lines below `row`, for pasting downwards over a sorted or filtered table. */
  getRowBelow: (offset: number) => number | undefined;
  /** Columns on screen, left to right: hidden ones are left out. */
  visibleColumns: number[];
  value: TableCellValue | undefined;
}

export interface TableMenuItem {
  id: string;
  label: string;
  onSelect: () => void;
  disabled?: boolean;
  /** Where it goes in the menu (DESIGN.md "Context menus"): inspect, then edit. */
  group: "inspect" | "edit";
}

export interface TableFeature {
  id: string;
  /** Rows for which this is false are not shown. Combined with the filter box and the other features (AND). */
  rowFilter?: (row: number) => boolean;
  /** Drops the feature's row filter: called when a navigation has to show a row it may be hiding. */
  clearRowFilter?: () => void;
  /** Extra class names of a cell. Style them in `src/index.css` next to the other `pack-table-*` rules. */
  getCellClass?: (row: number, col: number) => string | undefined;
  getCellTooltip?: (row: number, col: number) => string | undefined;
  /** Dimmed text after the cell's value. Display only: sorting, copying and editing never see it. One feature has it. */
  getCellNote?: (row: number, col: number) => string | undefined;
  /** Editor of a column, for an editable table. Asked each time a cell is opened. */
  getCellEditor?: (col: number) => CellEditorSelectorResult | undefined;
  getMenuItems?: (target: TableActionTarget) => TableMenuItem[];
  /** True when the feature handled the key. Not called while a cell or another input is being edited. */
  onKeyDown?: (event: KeyboardEvent, target: TableActionTarget | undefined) => boolean;
  /** True when the feature handled the paste. Not called while a cell or another input is being edited. */
  onPaste?: (event: ClipboardEvent, target: TableActionTarget | undefined) => boolean;
  /** Controls in the row below the grid. */
  toolbar?: ReactNode;
  /** Display options in the panel of the "Options" button in that row. */
  options?: ReactNode;
  /** Shown below the grid while `activePanelId` is this feature's id. */
  panel?: ReactNode;
  /** Modals and other elements that position themselves. */
  overlay?: ReactNode;
}
