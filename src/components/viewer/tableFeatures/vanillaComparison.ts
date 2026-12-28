/** The answer of the `compareTable` tool, arranged for the grid's per-cell questions. */
import type { CompareTableResult, RowOverride } from "../../../dbTableTools/compare";
import type { AmendedSchemaField, SCHEMA_FIELD_TYPE } from "../../../packFileTypes";

export type ComparisonFilter = "all" | "changed" | "identical" | "overridden" | "sameName";

export interface ComparisonView {
  newRows: ReadonlySet<number>;
  /** The vanilla values of a row's differing cells, by column. */
  changedRows: ReadonlyMap<number, ReadonlyMap<number, string>>;
  unknownRows: ReadonlySet<number>;
  overrides: ReadonlyMap<number, RowOverride>;
  /** Rows inserted since the answer was made. Every filter shows them until the next answer covers them. */
  pendingRows: ReadonlySet<number>;
  counts: Record<ComparisonFilter, number>;
}

const isSameRow = (a: AmendedSchemaField[], b: AmendedSchemaField[]): boolean =>
  a.some((cell, index) => cell === b[index]);

/**
 * Where the rows of `before` are in `after`, -1 for a deleted one. Undefined when the row count is the same: an edit
 * either changes cells in place or inserts or deletes rows, and the cell objects of rows it leaves alone are kept.
 */
export const mapMovedRows = (before: AmendedSchemaField[][], after: AmendedSchemaField[][]): number[] | undefined => {
  if (before.length === after.length) return undefined;
  const isInsertion = after.length > before.length;
  const positions: number[] = new Array(before.length).fill(-1);
  let row = 0;
  let position = 0;
  while (row < before.length && position < after.length) {
    if (isSameRow(before[row], after[position])) {
      positions[row] = position;
      row++;
      position++;
    } else if (isInsertion) {
      position++;
    } else {
      row++;
    }
  }
  return positions;
};

export const buildComparisonView = (
  result: CompareTableResult,
  rowCount: number,
  movedRows?: number[],
): ComparisonView => {
  const toCurrent = (row: number): number => (movedRows ? (movedRows[row] ?? -1) : row);
  const currentRows = (rows: number[]): Set<number> =>
    new Set(movedRows ? rows.map(toCurrent).filter((row) => row >= 0) : rows);

  const newRows = currentRows(result.newRows);
  const unknownRows = currentRows(result.unknownRows);
  const changedRows = new Map<number, ReadonlyMap<number, string>>();
  for (const { row, cells } of result.changedRows) {
    const position = toCurrent(row);
    if (position >= 0) changedRows.set(position, new Map(cells.map(({ col, vanilla }) => [col, vanilla])));
  }
  const overrides = new Map<number, RowOverride>();
  let overriddenCount = 0;
  for (const override of result.overrides) {
    for (const row of currentRows(override.rows)) {
      overrides.set(row, override);
      if (override.isCertain) overriddenCount++;
    }
  }
  const pendingRows = new Set<number>();
  if (movedRows) {
    const known = new Set(movedRows);
    for (let row = 0; row < rowCount; row++) if (!known.has(row)) pendingRows.add(row);
  }

  const changed = newRows.size + changedRows.size;
  return {
    newRows,
    changedRows,
    unknownRows,
    overrides,
    pendingRows,
    counts: {
      all: rowCount,
      changed,
      identical: rowCount - changed - unknownRows.size - pendingRows.size,
      overridden: overriddenCount,
      sameName: overrides.size - overriddenCount,
    },
  };
};

export const passesComparisonFilter = (view: ComparisonView, filter: ComparisonFilter, row: number): boolean => {
  if (view.pendingRows.has(row)) return true;
  switch (filter) {
    case "all":
      return true;
    case "changed":
      return view.newRows.has(row) || view.changedRows.has(row);
    case "identical":
      return !view.newRows.has(row) && !view.changedRows.has(row) && !view.unknownRows.has(row);
    case "overridden":
      return view.overrides.get(row)?.isCertain === true;
    case "sameName":
      return view.overrides.get(row)?.isCertain === false;
  }
};

/**
 * The text that puts a vanilla value back into a cell. The grid skips an edit whose text is the cell's current one,
 * and a float cell's text is rounded: 0.1251 reads "0.125". A vanilla 0.125 therefore has to be spelled differently.
 */
export const getRevertText = (vanilla: string, currentText: string | undefined, type: SCHEMA_FIELD_TYPE): string => {
  if (vanilla !== currentText || (type !== "F32" && type !== "F64")) return vanilla;
  return vanilla.includes(".") ? `${vanilla}0` : `${vanilla}.0`;
};
