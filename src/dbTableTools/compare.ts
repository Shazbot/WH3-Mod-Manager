export interface CompareTableArgs {
  /** `units_tables` */
  table: string;
  /** `db\units_tables\my_mod` */
  filePath: string;
}

export interface ChangedRow {
  row: number;
  /** `vanilla` is the vanilla value in a form `parseEditedCellValue` accepts, floats at full precision. */
  cells: Array<{ col: number; vanilla: string }>;
}

/** Rows whose key another file also has, and that the file name does not decide in the open file's favour. */
export interface RowOverride {
  /** More than one when several packs have a file of this name. */
  packLabels: string[];
  filePath: string;
  /** False when the files have the same name: the name then does not tell which row the game takes. */
  isCertain: boolean;
  rows: number[];
}

/** Rows that are not listed are identical to vanilla, or not overridden. */
export interface CompareTableResult {
  /** False when the table has no key fields: rows cannot be matched and everything else is empty. */
  hasKeys: boolean;
  newRows: number[];
  changedRows: ChangedRow[];
  /** Rows without a vanilla row, when a vanilla file could not be compared completely: they may not be new. */
  unknownRows: number[];
  overrides: RowOverride[];
  /** Files whose rows could not (all) be compared. */
  skippedFiles: Array<{ packLabel: string; filePath: string }>;
}
