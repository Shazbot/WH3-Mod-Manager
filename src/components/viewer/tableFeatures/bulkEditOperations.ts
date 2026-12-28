/** Reading copied cells, placing them in a table, and changing many cells at once. No UI in here. */
import type { AmendedSchemaField, DBVersion, SCHEMA_FIELD_TYPE } from "../../../packFileTypes";
import { buildDefaultRowSchemaFields, parseEditedCellValue } from "../../../utility/dbRowCells";
import type { TableActionTarget, TableCellEdit } from "./types";

type Cells = AmendedSchemaField[][];

/** Text cells carry their length in 16 signed bits. */
const MAX_TEXT_BYTES = 32767;

const INTEGER_LIMITS: Partial<Record<SCHEMA_FIELD_TYPE, [min: number, max: number]>> = {
  I16: [-32768, 32767],
  I32: [-2147483648, 2147483647],
  ColourRGB: [-2147483648, 2147483647],
  // Cells hold a JS number, so larger values would be stored as a different number.
  I64: [Number.MIN_SAFE_INTEGER, Number.MAX_SAFE_INTEGER],
};

const isTextType = (type: SCHEMA_FIELD_TYPE): boolean =>
  type === "StringU8" || type === "OptionalStringU8" || type === "StringU16";

/** The text to store when `text` is valid for the column, otherwise undefined. */
export const fitToColumn = (type: SCHEMA_FIELD_TYPE, text: string): string | undefined => {
  const limits = INTEGER_LIMITS[type];
  if (limits) {
    // Spreadsheets and float columns write whole numbers as "5.0".
    const digits = text.trim().replace(/\.0+$/, "");
    if (!/^-?\d+$/.test(digits)) return undefined;
    const value = Number(digits);
    return value >= limits[0] && value <= limits[1] ? digits : undefined;
  }
  if (type === "F32" || type === "F64") {
    const digits = text.trim();
    const value = type === "F32" ? Math.fround(Number(digits)) : Number(digits);
    return digits !== "" && Number.isFinite(value) ? digits : undefined;
  }
  if (isTextType(type)) {
    // A UTF-16 unit takes at most 3 bytes, so ordinary values are not encoded just to be measured.
    if (type !== "StringU16" && text.length * 3 > MAX_TEXT_BYTES) {
      return new TextEncoder().encode(text).length <= MAX_TEXT_BYTES ? text : undefined;
    }
    return text;
  }
  return parseEditedCellValue(type, text) ? text : undefined;
};

/** A cell's value as the grid shows and copies it. */
const cellText = (cell: AmendedSchemaField): string => {
  if (cell.type === "Boolean") return cell.resolvedKeyValue === "0" ? "false" : "true";
  if (cell.type === "OptionalStringU8" && cell.resolvedKeyValue === "0") return "";
  return cell.resolvedKeyValue;
};

/** The stored number: a float's `resolvedKeyValue` is cut to three decimals when the table is read. */
const storedNumber = (cell: AmendedSchemaField): number => {
  const stored = cell.fields?.[0]?.val;
  return typeof stored === "number" ? stored : Number(cell.resolvedKeyValue);
};

/** The fewest digits that still give the same 32-bit float: 0.1 rather than 0.10000000149011612. */
const shortestF32 = (value: number): number => {
  const stored = Math.fround(value);
  for (let digits = 6; digits < 9; digits++) {
    const short = Number(stored.toPrecision(digits));
    if (Math.fround(short) === stored) return short;
  }
  return Number(stored.toPrecision(9));
};

const isSameValue = (cell: AmendedSchemaField, type: SCHEMA_FIELD_TYPE, text: string): boolean => {
  if (type === "Boolean") return parseEditedCellValue(type, text)?.resolvedKeyValue === cell.resolvedKeyValue;
  if (isTextType(type)) return text === cellText(cell);
  if (text === cell.resolvedKeyValue) return true;
  const value = Number(text);
  return (type === "F32" ? Math.fround(value) : value) === storedNumber(cell);
};

/** Typed or pasted numbers also match the rounded number on screen, so copying a cell onto itself keeps its precision. */
const isSameAsShown = (cell: AmendedSchemaField, type: SCHEMA_FIELD_TYPE, text: string): boolean =>
  isSameValue(cell, type, text) ||
  ((type === "F32" || type === "F64") && Number(text) === Number(cell.resolvedKeyValue));

// --- Clipboard text ---------------------------------------------------------------------------------------------

export const blockWidth = (block: string[][]): number =>
  block.reduce((width, cells) => Math.max(width, cells.length), 0);

/**
 * Splits tab-separated text into rows of cells. Spreadsheets quote a cell only when it holds a tab, a line break or
 * a doubled quote, and this grid never quotes, so quotes around anything else belong to the value.
 */
export const parseClipboardTable = (text: string): string[][] => {
  const rows: string[][] = [];
  let row: string[] = [];
  let position = 0;

  while (position <= text.length) {
    let cell: string | undefined;
    let end = position;

    if (text[position] === '"') {
      let close = text.indexOf('"', position + 1);
      while (close !== -1 && text[close + 1] === '"') close = text.indexOf('"', close + 2);
      const next = text[close + 1];
      if (close !== -1 && (next === undefined || next === "\t" || next === "\n" || next === "\r")) {
        const quoted = text.slice(position + 1, close);
        if (/[\t\r\n]|""/.test(quoted)) {
          cell = quoted.replaceAll('""', '"');
          end = close + 1;
        }
      }
    }
    if (cell === undefined) {
      while (end < text.length && text[end] !== "\t" && text[end] !== "\n" && text[end] !== "\r") end++;
      cell = text.slice(position, end);
    }
    row.push(cell);

    if (text[end] === "\t") {
      position = end + 1;
      continue;
    }
    rows.push(row);
    row = [];
    if (end >= text.length) break;
    position = end + (text[end] === "\r" && text[end + 1] === "\n" ? 2 : 1);
    // The line break that ends the last row does not start another one.
    if (position === text.length) break;
  }

  // The grid puts an empty line between separately selected blocks. An empty row would have tabs.
  const width = blockWidth(rows);
  return width === 1 ? rows : rows.filter((cells) => cells.length > 1 || cells[0] !== "");
};

// --- Pasting ----------------------------------------------------------------------------------------------------

export interface PastePlan {
  /** Only cells that change, with values that fit. */
  cells: TableCellEdit[];
  /** Copied rows below the last row of the table. */
  overflow: string[][];
  /** The columns `overflow` is written to, left to right. */
  columns: number[];
  /** Copied columns right of the last column of the table. */
  droppedColumns: number;
  /** The column of every cell left alone because the value does not fit it. */
  rejectedColumns: number[];
}

const inSchemaOrder = (columns: number[]): number[] => [...columns].sort((first, second) => first - second);

/**
 * Undefined when the selection is several blocks whose top left corner is not selected: the target then holds that
 * corner instead of the selected cells.
 */
export const getTargetCells = (target: TableActionTarget): Array<{ row: number; col: number }> | undefined => {
  const cells = target.getSelectedCells();
  if (cells.length === 0 || (target.col !== -1 && cells.length === 1 && target.selectedRows.length > 1)) {
    return undefined;
  }
  return cells;
};

export const planPaste = (
  block: string[][],
  target: TableActionTarget,
  selected: Array<{ row: number; col: number }>,
  schema: DBVersion,
  table: Cells,
): PastePlan => {
  const plan: PastePlan = { cells: [], overflow: [], columns: [], droppedColumns: 0, rejectedColumns: [] };
  const put = (row: number, col: number, text: string) => {
    const field = schema.fields[col];
    const cell = table[row]?.[col];
    const fitted = field && fitToColumn(field.field_type, text);
    if (!cell || fitted === undefined) plan.rejectedColumns.push(col);
    else if (!isSameAsShown(cell, field.field_type, fitted)) plan.cells.push({ row, col, value: fitted });
  };

  const height = block.length;
  const width = blockWidth(block);
  if (height === 1 && width === 1) {
    for (const { row, col } of selected) put(row, col, block[0][0]);
    return plan;
  }

  // Copying and selecting follow the schema's order, also while the pinned key column is drawn first.
  const visible = inSchemaOrder(target.visibleColumns);
  const rows = [...new Set(selected.map((cell) => cell.row))];
  const selectedColumns = inSchemaOrder([...new Set(selected.map((cell) => cell.col))]);
  const firstVisible = visible.indexOf(selectedColumns[0]);

  // Whole rows are copied with their hidden columns, so they go back into all of them.
  const available =
    width === schema.fields.length && firstVisible === 0
      ? schema.fields.map((_field, col) => col)
      : visible.slice(firstVisible);

  const isOneBlock =
    selected.length === rows.length * selectedColumns.length &&
    selectedColumns.every((col, index) => col === visible[firstVisible + index]) &&
    rows.every((row, index) => row === target.getRowBelow(index));
  const repeats = isOneBlock && rows.length % height === 0 && selectedColumns.length % width === 0;
  const pasteHeight = repeats ? rows.length : height;
  const pasteWidth = repeats ? selectedColumns.length : width;

  plan.columns = available.slice(0, pasteWidth);
  plan.droppedColumns = pasteWidth - plan.columns.length;
  for (let rowOffset = 0; rowOffset < pasteHeight; rowOffset++) {
    const values = block[rowOffset % height];
    const row = target.getRowBelow(rowOffset);
    if (row === undefined) {
      plan.overflow.push(values);
      continue;
    }
    plan.columns.forEach((col, colOffset) => {
      const text = values[colOffset % width];
      if (text !== undefined) put(row, col, text);
    });
  }
  return plan;
};

export interface NewRowsPlan {
  rows: Cells;
  droppedColumns: number;
  /** The column of every cell that kept its default because the value does not fit it. */
  rejectedColumns: number[];
}

/** Complete rows from copied ones; columns without a copied value get the schema's default. */
export const buildNewRows = (block: string[][], columns: number[], schema: DBVersion): NewRowsPlan => {
  const rejectedColumns: number[] = [];
  const rows = block.map((values) => {
    const row = buildDefaultRowSchemaFields(schema);
    columns.forEach((col, index) => {
      const text = values[index];
      if (text === undefined) return;
      const type = schema.fields[col].field_type;
      const fitted = fitToColumn(type, text);
      const parsed = fitted === undefined ? undefined : parseEditedCellValue(type, fitted);
      if (!parsed) {
        rejectedColumns.push(col);
        return;
      }
      row[col] = { ...row[col], fields: parsed.fields, resolvedKeyValue: parsed.resolvedKeyValue };
    });
    return row;
  });
  return { rows, rejectedColumns, droppedColumns: Math.max(0, blockWidth(block) - columns.length) };
};

/** Where the cells of copied rows go: every column when the count matches the schema, else those on screen. */
export const getNewRowColumns = (block: string[][], visibleColumns: number[], schema: DBVersion): number[] =>
  blockWidth(block) === schema.fields.length ? schema.fields.map((_field, col) => col) : inSchemaOrder(visibleColumns);

// --- Editing the selection --------------------------------------------------------------------------------------

export type BulkEditKind = "set" | "add" | "subtract" | "multiply" | "divide" | "replace" | "prefix" | "suffix";

/** The dialog's inputs as typed. */
export interface BulkEditForm {
  kind: BulkEditKind;
  /** The new value, the number to calculate with, the text to find, or the prefix or suffix. */
  text: string;
  replacement: string;
  isRegex: boolean;
  isCaseSensitive: boolean;
  /** Decimals kept in float columns; empty keeps all of them. */
  decimals: string;
  min: string;
  max: string;
}

type BulkEditOperation =
  | { kind: "set"; text: string }
  | { kind: "text"; change: (text: string) => string }
  | { kind: "number"; calculate: (value: number) => number; decimals?: number; min: number; max: number };

export type BulkEditFormError =
  | { code: "incomplete" | "notANumber" | "divideByZero" | "minAboveMax" }
  | { code: "invalidRegex"; message: string };

const parseNumber = (text: string): number | undefined => {
  const value = text.trim() === "" ? NaN : Number(text);
  return Number.isFinite(value) ? value : undefined;
};

export const parseBulkEditForm = (
  form: BulkEditForm,
): { operation: BulkEditOperation } | { error: BulkEditFormError } => {
  const { kind, text } = form;
  if (kind === "set") return { operation: { kind, text } };
  if (text === "") return { error: { code: "incomplete" } };
  if (kind === "prefix") return { operation: { kind: "text", change: (current) => text + current } };
  if (kind === "suffix") return { operation: { kind: "text", change: (current) => current + text } };

  if (kind === "replace") {
    const { replacement } = form;
    const source = form.isRegex ? text : text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    let pattern: RegExp;
    try {
      pattern = new RegExp(source, form.isCaseSensitive ? "g" : "gi");
    } catch (error) {
      return { error: { code: "invalidRegex", message: error instanceof Error ? error.message : String(error) } };
    }
    // "$1" and the like only mean something in a regular expression's replacement.
    const change = form.isRegex
      ? (current: string) => current.replace(pattern, replacement)
      : (current: string) => current.replace(pattern, () => replacement);
    return { operation: { kind: "text", change } };
  }

  const operand = parseNumber(text);
  const min = form.min.trim() === "" ? -Infinity : parseNumber(form.min);
  const max = form.max.trim() === "" ? Infinity : parseNumber(form.max);
  if (operand === undefined || min === undefined || max === undefined) return { error: { code: "notANumber" } };
  if (kind === "divide" && operand === 0) return { error: { code: "divideByZero" } };
  if (min > max) return { error: { code: "minAboveMax" } };

  const calculate = {
    add: (value: number) => value + operand,
    subtract: (value: number) => value - operand,
    multiply: (value: number) => value * operand,
    divide: (value: number) => value / operand,
  }[kind];
  const decimals = form.decimals === "" ? undefined : Number(form.decimals);
  return { operation: { kind: "number", calculate, decimals, min, max } };
};

/** Drops the noise of binary fractions: 0.1 + 0.2 is 0.3. */
const withoutNoise = (value: number): number => (Number.isInteger(value) ? value : Number(value.toPrecision(15)));

/** To the nearest, halves away from zero as spreadsheets do. */
const roundTo = (value: number, decimals: number): number => {
  const scale = 10 ** decimals;
  const scaled = withoutNoise(Math.abs(value) * scale);
  if (scaled >= Number.MAX_SAFE_INTEGER) return value;
  return (Math.sign(value) * Math.round(scaled)) / scale;
};

const calculateCell = (
  cell: AmendedSchemaField,
  type: SCHEMA_FIELD_TYPE,
  operation: Extract<BulkEditOperation, { kind: "number" }>,
): string | undefined => {
  const stored = storedNumber(cell);
  const current = type === "F32" ? shortestF32(stored) : stored;
  const result = operation.calculate(current);
  const isInteger = INTEGER_LIMITS[type] !== undefined;
  const decimals = isInteger ? 0 : operation.decimals;
  const rounded = decimals === undefined ? result : roundTo(result, decimals);

  // The nearest integer to a limit such as 2.5 can lie outside it.
  const min = isInteger ? Math.ceil(operation.min) : operation.min;
  const max = isInteger ? Math.floor(operation.max) : operation.max;
  if (min > max) return undefined;
  const clamped = Math.min(Math.max(rounded, min), max);

  // `+ 0` turns -0 into 0.
  if (clamped === current) return String(clamped + 0);
  return String((type === "F32" ? shortestF32(clamped) : withoutNoise(clamped)) + 0);
};

export interface BulkEditExample {
  row: number;
  col: number;
  before: string;
  after: string;
}

export interface BulkEditPlan {
  changed: number;
  unchanged: number;
  /** Cells of a type the operation does not work on. */
  wrongType: number;
  /** Cells whose new value does not fit the column, a number out of range for example. */
  invalidValue: number;
  examples: BulkEditExample[];
  /** Left empty unless asked for: the preview only needs the counts. */
  edits: TableCellEdit[];
}

const MAX_EXAMPLES = 5;

export const planBulkEdit = (
  operation: BulkEditOperation,
  selected: Array<{ row: number; col: number }>,
  schema: DBVersion,
  table: Cells,
  collectEdits: boolean,
): BulkEditPlan => {
  const plan: BulkEditPlan = { changed: 0, unchanged: 0, wrongType: 0, invalidValue: 0, examples: [], edits: [] };

  for (const { row, col } of selected) {
    const type = schema.fields[col]?.field_type;
    const cell = table[row]?.[col];
    if (!type || !cell) continue;

    let next: string | undefined;
    if (operation.kind === "set") {
      next = operation.text;
    } else if (operation.kind === "text") {
      if (!isTextType(type)) {
        plan.wrongType++;
        continue;
      }
      next = operation.change(cellText(cell));
    } else {
      // Arithmetic on a packed colour would mix its channels.
      if (isTextType(type) || type === "Boolean" || type === "ColourRGB") {
        plan.wrongType++;
        continue;
      }
      next = calculateCell(cell, type, operation);
    }

    const fitted = next === undefined ? undefined : fitToColumn(type, next);
    if (fitted === undefined) {
      plan.invalidValue++;
      continue;
    }
    const isSame = operation.kind === "set" ? isSameAsShown : isSameValue;
    if (isSame(cell, type, fitted)) {
      plan.unchanged++;
      continue;
    }

    plan.changed++;
    if (plan.examples.length < MAX_EXAMPLES) {
      const isFloat = type === "F32" || type === "F64";
      const stored = isFloat ? storedNumber(cell) : 0;
      const before = isFloat ? String(type === "F32" ? shortestF32(stored) : stored) : cellText(cell);
      const after = type === "Boolean" ? String(parseEditedCellValue(type, fitted)?.value) : fitted;
      plan.examples.push({ row, col, before, after });
    }
    if (collectEdits) plan.edits.push({ row, col, value: fitted });
  }
  return plan;
};
