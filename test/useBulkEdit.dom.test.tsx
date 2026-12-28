import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import type { ClipboardEvent } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import type {
  TableActionTarget,
  TableFeature,
  TableFeatureContext,
} from "../src/components/viewer/tableFeatures/types";
import { useBulkEdit } from "../src/components/viewer/tableFeatures/useBulkEdit";
import type { AmendedSchemaField, DBField, DBVersion } from "../src/packFileTypes";
import { buildDefaultCellValue } from "../src/utility/dbRowCells";

const schema = {
  version: 1,
  fields: [
    { name: "key", field_type: "StringU8", is_key: true, default_value: "" },
    { name: "cost", field_type: "I32", is_key: false, default_value: "7" },
  ] as DBField[],
} as DBVersion;
const rows: AmendedSchemaField[][] = [
  [buildDefaultCellValue("key", "StringU8", "a", true), buildDefaultCellValue("cost", "I32", "10", false)],
  [buildDefaultCellValue("key", "StringU8", "b", true), buildDefaultCellValue("cost", "I32", "20", false)],
];

const applyEdits = vi.fn<TableFeatureContext["applyEdits"]>();
const showDialog = vi.fn();
const openTableRow = vi.fn();

const makeContext = (part: Partial<TableFeatureContext> = {}): TableFeatureContext =>
  ({
    packPath: "p",
    packedFilePath: "db\\units_tables\\x",
    schema,
    packFile: { name: "x" },
    prepared: {
      chunkedTable: rows,
      columnHeaders: ["key", "cost"],
      data: rows.map((row) => ({ "0": row[0].resolvedKeyValue, "1": row[1].resolvedKeyValue })),
    },
    canEdit: true,
    localized: {},
    showDialog,
    applyEdits,
    openTableRow,
    ...part,
  }) as unknown as TableFeatureContext;

const makeTarget = (selectedRows: number[], cols: number[]): TableActionTarget => ({
  row: selectedRows[0],
  col: cols[0],
  selectedRows,
  getSelectedCells: () => selectedRows.flatMap((row) => cols.map((col) => ({ row, col }))),
  getRowBelow: (offset) => (selectedRows[0] + offset < rows.length ? selectedRows[0] + offset : undefined),
  visibleColumns: [0, 1],
  value: undefined,
});

let feature: TableFeature;
const Host = ({ context }: { context: TableFeatureContext | undefined }) => {
  const result = useBulkEdit(context);
  feature = result;
  return <>{result.overlay}</>;
};

const paste = (text: string, target: TableActionTarget | undefined) => {
  let handled: boolean | undefined;
  act(() => {
    handled = feature.onPaste?.({ clipboardData: { getData: () => text } } as unknown as ClipboardEvent, target);
  });
  return handled;
};
const choose = (id: string, target: TableActionTarget) =>
  act(async () =>
    feature.getMenuItems!(target)
      .find((item) => item.id === id)!
      .onSelect(),
  );

describe("useBulkEdit", () => {
  beforeEach(() => {
    applyEdits.mockReset().mockResolvedValue({ success: true, rejected: [] });
    showDialog.mockReset();
    openTableRow.mockReset();
  });

  it("does nothing in a table that cannot be edited", () => {
    render(<Host context={makeContext({ canEdit: false })} />);
    expect(feature.onPaste).toBeUndefined();
    expect(feature.getMenuItems).toBeUndefined();
  });

  it("previews and applies an operation as one batch", async () => {
    render(<Host context={makeContext()} />);
    await choose("bulkEdit.edit", makeTarget([0, 1], [0, 1]));

    fireEvent.change(screen.getByRole("combobox", { name: "Operation" }), { target: { value: "divide" } });
    fireEvent.change(screen.getByRole("textbox", { name: "Number" }), { target: { value: "0" } });
    expect(screen.getByRole("alert")).toHaveTextContent("Cannot divide by zero.");
    expect(screen.getByRole("button", { name: "Apply" })).toBeDisabled();

    fireEvent.change(screen.getByRole("textbox", { name: "Number" }), { target: { value: "4" } });
    const preview = screen.getByTestId("bulk-edit-preview");
    await waitFor(() => expect(preview).toHaveTextContent("2 of 4 selected cells will change"));
    expect(preview).toHaveTextContent("type of column: 2");
    expect(preview).toHaveTextContent("10→3");

    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "Apply" }));
    });
    expect(applyEdits).toHaveBeenCalledTimes(1);
    expect(applyEdits).toHaveBeenCalledWith({
      cells: [
        { row: 0, col: 1, value: "3" },
        { row: 1, col: 1, value: "5" },
      ],
    });
    expect(screen.queryByTestId("bulk-edit-preview")).not.toBeInTheDocument();
  });

  it("closes the dialog when the table changed under it", async () => {
    const { rerender } = render(<Host context={makeContext()} />);
    await choose("bulkEdit.edit", makeTarget([0, 1], [1]));
    expect(screen.getByTestId("bulk-edit-preview")).toBeInTheDocument();
    rerender(<Host context={makeContext()} />);
    expect(screen.queryByTestId("bulk-edit-preview")).not.toBeInTheDocument();
  });

  it("does not bring the dialog back when the same table is shown again", async () => {
    const context = makeContext();
    const { rerender } = render(<Host context={context} />);
    await choose("bulkEdit.edit", makeTarget([0, 1], [1]));
    rerender(<Host context={undefined} />);
    expect(screen.queryByTestId("bulk-edit-preview")).not.toBeInTheDocument();
    rerender(<Host context={context} />);
    expect(screen.queryByTestId("bulk-edit-preview")).not.toBeInTheDocument();
  });

  it("asks before adding the rows that run past the end, then applies everything at once", async () => {
    render(<Host context={makeContext()} />);
    expect(paste("30\textra\nbad\textra\n50\textra", makeTarget([1], [1]))).toBe(true);
    expect(applyEdits).not.toHaveBeenCalled();
    expect(screen.getByText(/^2 copied row/)).toBeInTheDocument();

    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "Add rows" }));
    });
    expect(applyEdits).toHaveBeenCalledTimes(1);
    const batch = applyEdits.mock.calls[0][0];
    expect(batch.cells).toEqual([{ row: 1, col: 1, value: "30" }]);
    expect(batch.insertRows!.rows.map((row) => row.map((cell) => cell.resolvedKeyValue))).toEqual([
      ["", "7"],
      ["", "50"],
    ]);
    const message = showDialog.mock.calls[0][0] as string;
    expect(message).toContain("1 value(s) did not fit their column");
    expect(message).toContain("Columns: cost");
    expect(message).toContain("1 copied column(s)");
  });

  it("offers a place to paste when the menu may not read the clipboard", async () => {
    vi.stubGlobal("navigator", { clipboard: { readText: () => Promise.reject(new Error("denied")) } });
    render(<Host context={makeContext()} />);
    await choose("bulkEdit.pasteRows", makeTarget([0], [0]));
    vi.unstubAllGlobals();

    await act(async () => {
      fireEvent.paste(screen.getByRole("textbox"), { clipboardData: { getData: () => "k\t5\r\n" } });
    });
    const batch = applyEdits.mock.calls[0][0];
    expect(batch.insertRows!.rows.map((row) => row.map((cell) => cell.resolvedKeyValue))).toEqual([["k", "5"]]);
    expect(openTableRow).toHaveBeenCalledWith(expect.objectContaining({ rowIndex: 2 }));
  });

  it("refuses a selection it was not given completely", () => {
    render(<Host context={makeContext()} />);
    expect(paste("9", { ...makeTarget([0], [0]), selectedRows: [0, 1] })).toBe(true);
    expect(applyEdits).not.toHaveBeenCalled();
    expect(showDialog).toHaveBeenCalledTimes(1);
  });
});
