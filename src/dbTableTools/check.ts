export interface CheckTablesArgs {
  /** Only this file; every table of the pack when absent. */
  filePath?: string;
}

export type TableProblemKind =
  | "brokenReference"
  | "duplicateKey"
  | "emptyKey"
  | "missingLocalisation"
  | "unreadableTable";

export type TableProblemSeverity = "error" | "warning";

export interface TableProblem {
  kind: TableProblemKind;
  severity: TableProblemSeverity;
  filePath: string;
  /** Absent for a problem of the whole file. */
  rowIndex?: number;
  /** The cell to show, and its value. A problem that is not about one cell names the row's first key column. */
  columnName?: string;
  value: string;
  /** The values of the row's key fields. */
  rowKey: string;
  /** `brokenReference`: the table (`units_tables`) and column that lack the value. */
  reference?: [table: string, column: string];
  /** `duplicateKey`: a row with the same key. */
  otherRow?: { filePath: string; rowIndex: number };
  /** `missingLocalisation`: the loc key without a text. */
  locKey?: string;
  /** `unreadableTable`: the reason. */
  detail?: string;
}

export interface CheckTablesResult {
  /** Errors first, then in file and row order. Capped per kind and severity. */
  problems: TableProblem[];
  /** True numbers, whatever the list was cut to. */
  counts: Array<{ kind: TableProblemKind; severity: TableProblemSeverity; count: number }>;
  checkedFiles: number;
  checkedRows: number;
  /** Reference columns (`units_tables.key`) that could not be checked: the referenced table could not be read. */
  uncheckedColumns: string[];
  /** False when there was no localisation cache to look texts up in. */
  localisationChecked: boolean;
}
