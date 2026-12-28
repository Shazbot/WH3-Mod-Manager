import { describe, expect, it } from "vitest";

import {
  buildNewRows,
  fitToColumn,
  getNewRowColumns,
  getTargetCells,
  parseBulkEditForm,
  parseClipboardTable,
  planBulkEdit,
  planPaste,
  type BulkEditForm,
} from "../src/components/viewer/tableFeatures/bulkEditOperations";
import type { TableActionTarget } from "../src/components/viewer/tableFeatures/types";
import type { AmendedSchemaField, DBField, DBVersion, SCHEMA_FIELD_TYPE } from "../src/packFileTypes";
import { buildDefaultCellValue } from "../src/utility/dbRowCells";

const makeSchema = (...types: SCHEMA_FIELD_TYPE[]): DBVersion => ({
  version: 1,
  fields: types.map(
    (field_type, index) => ({ name: `c${index}`, field_type, is_key: index === 0, default_value: "" }) as DBField,
  ),
});
const makeTable = (schema: DBVersion, rows: string[][]): AmendedSchemaField[][] =>
  rows.map((values) =>
    values.map((value, col) => buildDefaultCellValue(`c${col}`, schema.fields[col].field_type, value, false)),
  );
/** A float as the pack reader gives it: the 32-bit value, with three decimals of text. */
const readFloat = (value: number): AmendedSchemaField => ({
  ...buildDefaultCellValue("c0", "F32", value.toFixed(3), false),
  fields: [{ type: "F32", val: Math.fround(value) }],
});

const makeTarget = (
  displayedRows: number[],
  rows: number[],
  columns: number[],
  visibleColumns: number[],
): TableActionTarget => ({
  row: rows[0],
  col: columns[0],
  selectedRows: rows,
  getSelectedCells: () => rows.flatMap((row) => columns.map((col) => ({ row, col }))),
  getRowBelow: (offset) => displayedRows[displayedRows.indexOf(rows[0]) + offset],
  visibleColumns,
  value: undefined,
});

describe("parseClipboardTable", () => {
  it.each([
    ["one cell", "a", [["a"]]],
    [
      "LF without a trailing newline",
      "a\tb\nc\td",
      [
        ["a", "b"],
        ["c", "d"],
      ],
    ],
    [
      "CRLF with one trailing newline",
      "a\tb\r\nc\td\r\n",
      [
        ["a", "b"],
        ["c", "d"],
      ],
    ],
    ["only one trailing newline is dropped", "a\n\n", [["a"], [""]]],
    [
      "empty cells",
      "\t\n\t",
      [
        ["", ""],
        ["", ""],
      ],
    ],
    ["quoted tab, newline and quote", '"a\tb"\t"c\r\nd"\t"say ""hi"""\r\n', [["a\tb", "c\r\nd", 'say "hi"']]],
    ["a lone quote", '"a\tb"c\t5" gun', [['"a', 'b"c', '5" gun']]],
    ["quotes that are part of the value", '"name"\tx', [['"name"', "x"]]],
    ["text after a closing quote", '"a\nb" c', [['"a'], ['b" c']]],
    [
      "blocks of this grid, separated by an empty line",
      "a\tb\n\nc\td",
      [
        ["a", "b"],
        ["c", "d"],
      ],
    ],
    ["an empty cell inside one column", "a\n\nb", [["a"], [""], ["b"]]],
  ])("%s", (_name, text, expected) => {
    expect(parseClipboardTable(text)).toEqual(expected);
  });

  it("stays fast for a large block", () => {
    const text = Array.from({ length: 100_000 }, (_value, row) => `"${row}\tb\tc`).join("\n");
    const start = performance.now();
    expect(parseClipboardTable(text)).toHaveLength(100_000);
    expect(performance.now() - start).toBeLessThan(2000);
  });
});

describe("fitToColumn", () => {
  it.each<[SCHEMA_FIELD_TYPE, string, string | undefined]>([
    ["I16", "32767", "32767"],
    ["I16", "32768", undefined],
    ["I16", "-32769", undefined],
    ["I32", "2147483648", undefined],
    ["I32", " 5.0 ", "5"],
    ["I32", "5.5", undefined],
    ["I32", "", undefined],
    ["I64", "9007199254740993", undefined],
    ["F32", "1e39", undefined],
    ["F64", "1e39", "1e39"],
    ["F32", "", undefined],
    ["F32", "abc", undefined],
    ["Boolean", "true", "true"],
    ["Boolean", "maybe", undefined],
    ["StringU8", "é".repeat(16383), "é".repeat(16383)],
    ["StringU8", "é".repeat(16384), undefined],
  ])("%s %s", (type, text, expected) => {
    expect(fitToColumn(type, text)).toBe(expected);
  });
});

describe("planPaste", () => {
  const schema = makeSchema("StringU8", "I32", "I32", "I16");
  const table = makeTable(schema, [
    ["a", "1", "2", "3"],
    ["b", "4", "5", "6"],
    ["c", "7", "8", "9"],
    ["d", "10", "11", "12"],
  ]);
  const paste = (text: string, target: TableActionTarget) =>
    planPaste(parseClipboardTable(text), target, target.getSelectedCells(), schema, table);
  const asText = (plan: ReturnType<typeof paste>) => plan.cells.map(({ row, col, value }) => `${row}:${col}=${value}`);

  it("follows the displayed rows and skips hidden columns", () => {
    const target = makeTarget([2, 0, 3, 1], [0], [1], [0, 1, 3]);
    expect(asText(paste("20\t21\n30\t31", target))).toEqual(["0:1=20", "0:3=21", "3:1=30", "3:3=31"]);
  });

  it("fills the selection with one copied cell, also when it has gaps", () => {
    const target = makeTarget([0, 1, 2, 3], [0, 2], [1, 3], [0, 1, 2, 3]);
    expect(asText(paste("50", target))).toEqual(["0:1=50", "0:3=50", "2:1=50", "2:3=50"]);
  });

  it("repeats a block over an exact multiple of it only", () => {
    const visible = [0, 1, 2, 3];
    expect(asText(paste("20\n30", makeTarget([0, 1, 2, 3], [0, 1, 2, 3], [1, 2], visible)))).toEqual([
      "0:1=20",
      "0:2=20",
      "1:1=30",
      "1:2=30",
      "2:1=20",
      "2:2=20",
      "3:1=30",
      "3:2=30",
    ]);
    expect(asText(paste("20\n30", makeTarget([0, 1, 2, 3], [0, 1, 2], [1], visible)))).toEqual(["0:1=20", "1:1=30"]);
    // Rows 0 and 2 are not next to each other on screen.
    expect(asText(paste("20\t30", makeTarget([0, 1, 2, 3], [0, 2], [1, 2], visible)))).toEqual(["0:1=20", "0:2=30"]);
  });

  it("reports dropped columns, rows past the end and values that do not fit", () => {
    const plan = paste("40000\tx\nno\ty\n5\tz", makeTarget([0, 1, 2, 3], [2], [3], [0, 1, 2, 3]));
    expect(plan.cells).toEqual([]);
    expect(plan).toMatchObject({ droppedColumns: 1, rejectedColumns: [3, 3], columns: [3], overflow: [["5", "z"]] });
    const added = buildNewRows(plan.overflow, plan.columns, schema);
    expect(added.rows.map((row) => row.map((cell) => cell.resolvedKeyValue))).toEqual([["", "0", "0", "5"]]);
  });

  it("pastes a part of a row in the order on screen", () => {
    // Column 0 is hidden and column 2 is the key, shown first.
    const target = makeTarget([0, 1, 2, 3], [0], [2, 1, 3], [2, 1, 3]);
    expect(asText(paste("20\t21\t22", target))).toEqual(["0:2=20", "0:1=21", "0:3=22"]);
  });

  it("reads a whole row in the schema's order while a key column is shown first", () => {
    const target = makeTarget([0, 1, 2, 3], [1], [2, 0, 1, 3], [2, 0, 1, 3]);
    expect(asText(paste("z\t20\t21\t22", target))).toEqual(["1:0=z", "1:1=20", "1:2=21", "1:3=22"]);
  });

  it("puts a whole copied row back into the hidden columns too", () => {
    const target = makeTarget([0, 1, 2, 3], [1], [0, 3], [0, 3]);
    expect(asText(paste("z\t20\t21\t22", target))).toEqual(["1:0=z", "1:1=20", "1:2=21", "1:3=22"]);
  });

  it("does not touch cells whose rounded value is pasted back", () => {
    const floats = makeSchema("F32");
    const cells = [[readFloat(0.12345)], [readFloat(0.5)]];
    const target = makeTarget([0, 1], [0, 1], [0], [0]);
    const plan = planPaste(parseClipboardTable("0.123\n0.25"), target, target.getSelectedCells(), floats, cells);
    expect(asText(plan)).toEqual(["1:0=0.25"]);
  });

  it("recognises a target whose corner is not selected", () => {
    const target = makeTarget([0, 1, 2, 3], [0], [1], [0, 1, 2, 3]);
    expect(getTargetCells(target)).toHaveLength(1);
    expect(getTargetCells({ ...target, selectedRows: [0, 3] })).toBeUndefined();
  });
});

describe("new rows", () => {
  it("maps whole rows to the schema and others to the visible columns", () => {
    const schema = makeSchema("StringU8", "Boolean", "I32");
    const whole = parseClipboardTable("k\ttrue\t5");
    expect(getNewRowColumns(whole, [0, 2], schema)).toEqual([0, 1, 2]);
    const part = parseClipboardTable("k\tbad\nl\t6");
    const plan = buildNewRows(part, getNewRowColumns(part, [0, 2], schema), schema);
    expect(plan.rows.map((row) => row.map((cell) => cell.resolvedKeyValue))).toEqual([
      ["k", "0", "0"],
      ["l", "0", "6"],
    ]);
    expect(plan.rejectedColumns).toEqual([2]);
    // With the key in column 2 shown first, the copied block starts there.
    expect(getNewRowColumns(parseClipboardTable("5\tk"), [2, 0], schema)).toEqual([2, 0]);
  });
});

describe("bulk edit", () => {
  const form = (part: Partial<BulkEditForm>): BulkEditForm => ({
    kind: "set",
    text: "",
    replacement: "",
    isRegex: false,
    isCaseSensitive: true,
    decimals: "",
    min: "",
    max: "",
    ...part,
  });
  const run = (part: Partial<BulkEditForm>, schema: DBVersion, table: AmendedSchemaField[][]) => {
    const parsed = parseBulkEditForm(form(part));
    if ("error" in parsed) throw new Error(parsed.error.code);
    const cells = table.flatMap((cellsOfRow, row) => cellsOfRow.map((_cell, col) => ({ row, col })));
    return planBulkEdit(parsed.operation, cells, schema, table, true);
  };
  const one = (part: Partial<BulkEditForm>, type: SCHEMA_FIELD_TYPE, value: string) => {
    const schema = makeSchema(type);
    return run(part, schema, makeTable(schema, [[value]])).edits[0]?.value;
  };

  it("calculates without float noise", () => {
    expect(one({ kind: "add", text: "0.2" }, "F64", "0.1")).toBe("0.3");
    const schema = makeSchema("F32");
    expect(run({ kind: "add", text: "0.2" }, schema, [[readFloat(0.1)]]).edits[0].value).toBe("0.3");
    expect(run({ kind: "multiply", text: "1.1" }, schema, [[readFloat(0.3)]]).edits[0].value).toBe("0.33");
    // From the stored value, not from the three decimals on screen.
    expect(run({ kind: "multiply", text: "10" }, schema, [[readFloat(0.12345)]]).edits[0].value).toBe("1.2345");
    expect(run({ kind: "multiply", text: "1" }, schema, [[readFloat(0.12345)]]).unchanged).toBe(1);
  });

  it("rounds integers to the nearest and floats to the chosen decimals", () => {
    expect(one({ kind: "multiply", text: "1.1" }, "I32", "25")).toBe("28");
    expect(one({ kind: "divide", text: "2" }, "I32", "-5")).toBe("-3");
    expect(one({ kind: "divide", text: "4" }, "I32", "-1")).toBe("0");
    expect(one({ kind: "add", text: "1", decimals: "2" }, "F32", "1.675")).toBe("2.68");
  });

  it("clamps, and never leaves the limits by rounding", () => {
    expect(one({ kind: "multiply", text: "10", max: "99.5" }, "I32", "30")).toBe("99");
    expect(one({ kind: "subtract", text: "10", min: "0.5" }, "I32", "3")).toBe("1");
  });

  it("skips results that do not fit the column", () => {
    const schema = makeSchema("I16", "I32", "F32");
    const plan = run({ kind: "multiply", text: "1e9" }, schema, makeTable(schema, [["100", "100", "1e35"]]));
    expect(plan).toMatchObject({ changed: 0, invalidValue: 3, edits: [] });
  });

  it("changes only the columns an operation works on", () => {
    const schema = makeSchema("StringU8", "I32", "Boolean", "ColourRGB", "OptionalStringU8");
    const table = makeTable(schema, [["a", "1", "1", "5", ""]]);
    expect(run({ kind: "add", text: "1" }, schema, table)).toMatchObject({
      wrongType: 4,
      edits: [{ row: 0, col: 1, value: "2" }],
    });
    expect(run({ kind: "suffix", text: "_x" }, schema, table)).toMatchObject({
      wrongType: 3,
      edits: [
        { col: 0, value: "a_x" },
        { col: 4, value: "_x" },
      ],
    });
    // The checkbox is on already.
    expect(run({ text: "1" }, schema, table)).toMatchObject({ changed: 3, unchanged: 2, invalidValue: 0 });
    expect(run({ text: "hello" }, schema, table)).toMatchObject({ changed: 2, invalidValue: 3 });
  });

  it("finds and replaces plain text and regular expressions", () => {
    const replace = (part: Partial<BulkEditForm>, value: string) =>
      one({ kind: "replace", ...part }, "StringU8", value);
    expect(replace({ text: "a.b", replacement: "$1$&" }, "a.b axb")).toBe("$1$& axb");
    expect(replace({ text: "EMP", replacement: "dwf" }, "wh_emp")).toBeUndefined();
    expect(replace({ text: "EMP", replacement: "dwf", isCaseSensitive: false }, "wh_emp_Emp")).toBe("wh_dwf_dwf");
    expect(replace({ text: "(\\w+)_(\\d)", replacement: "$2_$1", isRegex: true }, "unit_7")).toBe("7_unit");
  });

  it("previews 100k float cells quickly", () => {
    const schema = makeSchema("F32");
    const table = Array.from({ length: 100_000 }, (_value, row) => [readFloat(row / 7)]);
    const start = performance.now();
    expect(run({ kind: "multiply", text: "1.1" }, schema, table).changed).toBeGreaterThan(99_000);
    expect(performance.now() - start).toBeLessThan(2000);
  });

  it("reports bad input", () => {
    const code = (part: Partial<BulkEditForm>) => {
      const parsed = parseBulkEditForm(form(part));
      return "error" in parsed ? parsed.error.code : undefined;
    };
    expect(code({ kind: "divide", text: "0.0" })).toBe("divideByZero");
    expect(code({ kind: "add", text: "abc" })).toBe("notANumber");
    expect(code({ kind: "add", text: "1", min: "5", max: "1" })).toBe("minAboveMax");
    expect(code({ kind: "replace", text: "(", isRegex: true })).toBe("invalidRegex");
    expect(code({ kind: "replace", text: "(" })).toBeUndefined();
    expect(code({ kind: "prefix" })).toBe("incomplete");
  });
});
