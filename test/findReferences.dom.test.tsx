import React from "react";
import { act, fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

// Render every row of the windowed list so the assertions can see the results.
vi.mock("react-virtualized", () => ({
  AutoSizer: ({ children }: { children: (size: { width: number; height: number }) => React.ReactNode }) =>
    children({ width: 900, height: 600 }),
  List: ({ rowCount, rowRenderer }: { rowCount: number; rowRenderer: (props: never) => React.ReactNode }) => (
    <div>
      {Array.from({ length: rowCount }, (_unused, index) =>
        rowRenderer({ index, key: String(index), style: {} } as never),
      )}
    </div>
  ),
}));

import type {
  TableActionTarget,
  TableFeature,
  TableFeatureContext,
} from "../src/components/viewer/tableFeatures/types";
import { useFindReferences } from "../src/components/viewer/tableFeatures/useFindReferences";
import type { FindReferencesResult, ReferenceMatch } from "../src/dbTableTools/references";

const field = (name: string, reference: string[] | null = null) => ({ name, is_key: false, is_reference: reference });

/** `key` is referenced by other tables, `group` references `groups_tables`, `note` is neither. */
const contextOf = (rows: string[][], overrides: Partial<TableFeatureContext> = {}) =>
  ({
    packPath: "K:\\mods\\my.pack",
    selection: { packPath: "K:\\mods\\my.pack", dbName: "units_tables", dbSubname: "data__" },
    schema: { version: 1, fields: [field("note"), field("key"), field("group", ["groups_tables", "id"])] },
    prepared: {
      data: rows.map((row) => Object.fromEntries(row.map((value, col) => [String(col), value]))),
      // An empty optional cell resolves to "0".
      chunkedTable: rows.map((row) => row.map((value) => ({ resolvedKeyValue: value || "0" }))),
    },
    keyColumnNames: ["key"],
    localized: {},
    openTableRow: vi.fn(),
    setActivePanelId: vi.fn(),
    ...overrides,
  }) as unknown as TableFeatureContext;

const target = (col: number, row = 0) => ({ row, col }) as TableActionTarget;

const match = (rowKey: string, rowIndex: number): ReferenceMatch => ({
  packPath: "K:\\data\\db.pack",
  packLabel: "db.pack",
  origin: "vanilla",
  filePath: "db\\links_tables\\data__",
  rowIndex,
  columnName: "unit",
  rowKey,
});
const answer = (...matches: ReferenceMatch[]): FindReferencesResult => ({
  tables: matches.length ? [{ table: "links_tables", total: matches.length, matches }] : [],
  total: matches.length,
  incompleteFiles: 0,
});

let feature: TableFeature;
const Probe = ({ context }: { context: TableFeatureContext | undefined }) => {
  const current = useFindReferences(context);
  React.useEffect(() => {
    feature = current;
  });
  return <>{current.panel}</>;
};

const runDbTableTool = vi.fn();
const labels = (col: number, row = 0) => feature.getMenuItems!(target(col, row)).map((item) => item.label);
const select = async (index: number, col: number, row = 0) => {
  await act(async () => feature.getMenuItems!(target(col, row))[index].onSelect());
};

describe("find references", () => {
  beforeEach(() => {
    runDbTableTool.mockReset();
    window.api = { runDbTableTool } as unknown as NonNullable<Window["api"]>;
  });

  it("offers the key of the cell or row and the key the cell points at", () => {
    render(
      <Probe
        context={contextOf([
          ["text", "a$&b", "g1"],
          ["text", "", ""],
        ])}
      />,
    );
    expect(labels(1)).toEqual(["Find references to a$&b"]);
    expect(labels(0)).toEqual(["Find references to a$&b"]);
    expect(labels(-1)).toEqual(["Find references to a$&b"]);
    expect(labels(2)).toEqual(["Find references to g1 (groups)", "Find references to a$&b"]);
    expect(labels(2, 1)).toEqual([]);
  });

  it("searches the current cell with Shift+F12 only", async () => {
    runDbTableTool.mockResolvedValue(answer());
    render(<Probe context={contextOf([["text", "a", "g1"]])} />);
    const press = (shiftKey: boolean) => feature.onKeyDown!({ key: "F12", shiftKey } as React.KeyboardEvent, target(2));
    expect(press(false)).toBe(false);
    await act(async () => {
      expect(press(true)).toBe(true);
    });
    expect(runDbTableTool.mock.calls).toEqual([
      ["findReferences", "K:\\mods\\my.pack", { table: "groups_tables", column: "id", value: "g1" }],
    ]);
    expect(screen.getByText("No references found.")).toBeTruthy();
  });

  it("keeps the results while another table opens, and opens them through the new context", async () => {
    runDbTableTool.mockResolvedValue(answer(match("first", 4), match("second", 9)));
    const { rerender } = render(<Probe context={contextOf([["text", "a", "g1"]])} />);
    await select(0, 1);
    rerender(<Probe context={undefined} />);
    expect(screen.getByText("first")).toBeTruthy();

    const next = contextOf([]);
    rerender(<Probe context={next} />);
    fireEvent.click(screen.getByText("second"));
    expect(next.openTableRow).toHaveBeenCalledWith({
      packPath: "K:\\data\\db.pack",
      filePath: "db\\links_tables\\data__",
      rowIndex: 9,
      columnName: "unit",
    });

    fireEvent.click(screen.getByText("links_tables"));
    expect(screen.queryByText("second")).toBeNull();
    fireEvent.click(screen.getByLabelText("Close references"));
    expect(next.setActivePanelId).toHaveBeenCalledWith(undefined);
  });

  it("drops the answer of an older search", async () => {
    const answers: Array<(result: FindReferencesResult) => void> = [];
    runDbTableTool.mockImplementation(() => new Promise((resolve) => answers.push(resolve)));
    render(<Probe context={contextOf([["text", "a", "g1"]])} />);
    await select(0, 1);
    await select(0, 2);
    await act(async () => answers[1](answer(match("newer", 1))));
    await act(async () => answers[0](answer(match("older", 1))));
    expect(screen.getByText("newer")).toBeTruthy();
    expect(screen.queryByText("older")).toBeNull();
  });

  it("says when the list was cut and shows a failure", async () => {
    runDbTableTool.mockResolvedValueOnce({ ...answer(match("first", 0)), total: 3000 });
    render(<Probe context={contextOf([["text", "a", "g1"]])} />);
    await select(0, 1);
    expect(screen.getByText("Only the first 1 are listed")).toBeTruthy();

    runDbTableTool.mockRejectedValueOnce(new Error("schema missing"));
    await select(0, 1);
    expect(screen.getByRole("alert").textContent).toContain("schema missing");
  });
});
