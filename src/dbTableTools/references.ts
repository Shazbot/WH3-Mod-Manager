import type { PackOrigin } from "./types";

export interface FindReferencesArgs {
  /** The referenced table (`units_tables`) and column. */
  table: string;
  column: string;
  /** The key as `resolvedKeyValue`. */
  value: string;
}

export interface ReferenceMatch {
  packPath: string;
  packLabel: string;
  origin: PackOrigin;
  filePath: string;
  rowIndex: number;
  columnName: string;
  /** The primary key of the matching row, its fields separated by ` | `; empty when the table has none. */
  rowKey: string;
}

export interface ReferencingTable {
  table: string;
  /** Can be more than `matches` holds: the backend caps how many it lists. */
  total: number;
  matches: ReferenceMatch[];
}

export interface FindReferencesResult {
  /** The tables with at least one match, by name. */
  tables: ReferencingTable[];
  /** Every match, listed or not. */
  total: number;
  /** Files that could not be read completely, so a match in them may be missing. */
  incompleteFiles: number;
}
