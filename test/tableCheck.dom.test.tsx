import React from "react";
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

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

import { useTableCheck } from "../src/components/viewer/tableFeatures/useTableCheck";
import type { TableFeatureContext } from "../src/components/viewer/tableFeatures/types";
import type { CheckTablesResult } from "../src/dbTableTools/check";

const PACK = "C:\\mods\\my_mod.pack";
const FILE = "db\\units_tables\\my_mod";

const result: CheckTablesResult = {
  problems: [
    {
      kind: "brokenReference",
      severity: "error",
      filePath: FILE,
      rowIndex: 1,
      columnName: "caste",
      value: "$&gone",
      rowKey: "b",
      reference: ["unit_castes_tables", "caste"],
    },
    {
      kind: "duplicateKey",
      severity: "warning",
      filePath: "db\\other_tables\\my_mod",
      rowIndex: 4,
      columnName: "key",
      value: "x",
      rowKey: "x",
      otherRow: { filePath: "db\\other_tables\\a", rowIndex: 0 },
    },
  ],
  counts: [
    { kind: "brokenReference", severity: "error", count: 1 },
    { kind: "duplicateKey", severity: "warning", count: 7 },
  ],
  checkedFiles: 2,
  checkedRows: 9,
  uncheckedColumns: [],
  localisationChecked: true,
};

const makeContext = (rows: string[][], filePath = FILE) =>
  ({
    packPath: PACK,
    packedFilePath: filePath,
    schema: { version: 1, fields: [{ name: "key" }, { name: "caste" }] },
    packFile: { name: filePath },
    prepared: {
      data: rows.map((_row, index) => ({ __rowId: String(index) })),
      chunkedTable: rows.map((row) => row.map((resolvedKeyValue) => ({ resolvedKeyValue }))),
    },
    localized: {},
  }) as unknown as TableFeatureContext;

const openTableRow = vi.fn();
const runDbTableTool = vi.fn();

/** Shows the cells the way the grid asks for them, plus toolbar and panel. */
const Host = ({ base }: { base: TableFeatureContext | undefined }) => {
  const [activePanelId, setActivePanelId] = React.useState<string | undefined>();
  const context = React.useMemo(
    () => base && { ...base, activePanelId, setActivePanelId, openTableRow },
    [activePanelId, base],
  );
  const feature = useTableCheck(context);
  return (
    <>
      <span data-testid="cell" className={feature.getCellClass?.(1, 1)} title={feature.getCellTooltip?.(1, 1)} />
      {feature.toolbar}
      {activePanelId === feature.id && feature.panel}
    </>
  );
};

const rows = [
  ["a", "infantry"],
  ["b", "$&gone"],
];
const cell = () => screen.getByTestId("cell");

beforeEach(() => {
  openTableRow.mockReset();
  runDbTableTool.mockReset().mockResolvedValue(result);
  (window as unknown as { api: unknown }).api = { runDbTableTool };
});

describe("table check", () => {
  it("checks on demand only, lists and marks the problems, and keeps the list when another table opens", async () => {
    const { rerender } = render(<Host base={makeContext(rows)} />);
    expect(runDbTableTool).not.toHaveBeenCalled();
    await userEvent.click(screen.getByText("Check table"));
    expect(runDbTableTool).toHaveBeenCalledWith("checkTables", PACK, { filePath: FILE });

    const panel = screen.getByTestId("table-check-panel");
    const broken = await within(panel).findByText(/“\$&gone” does not exist in unit_castes_tables/);
    expect(within(panel).getByText(/Same key as row 1 of other_tables\\a/)).toBeTruthy();
    expect(within(panel).getByText("The list shows 2 of 8 problems.")).toBeTruthy();
    expect(within(panel).getByText("row 2 · caste")).toBeTruthy();
    expect(cell().className).toBe("pack-table-cell-problem-error");
    expect(cell().title).toContain("unit_castes_tables");

    await userEvent.click(broken);
    expect(openTableRow).toHaveBeenCalledWith({ packPath: PACK, filePath: FILE, rowIndex: 1, columnName: "caste" });

    await userEvent.click(within(panel).getByRole("button", { name: /Duplicate key/ }));
    expect(within(panel).queryByText(/does not exist in/)).toBeNull();

    rerender(<Host base={undefined} />);
    rerender(<Host base={makeContext(rows, "db\\other_tables\\my_mod")} />);
    expect(screen.getByText(/Same key as row 1 of/)).toBeTruthy();
    expect(screen.queryByText(/may be out of date/)).toBeNull();
    expect(cell().className).toBe("");
  });

  it("marks the results stale after an edit and drops the cell marks once rows moved", async () => {
    const { rerender } = render(<Host base={makeContext(rows)} />);
    await userEvent.click(screen.getByText("Check whole pack"));
    expect(runDbTableTool).toHaveBeenCalledWith("checkTables", PACK, {});
    await waitFor(() => expect(cell().className).not.toBe(""));

    rerender(<Host base={makeContext([["a2", "infantry"], rows[1]])} />);
    expect(screen.getByText(/may be out of date/)).toBeTruthy();
    expect(cell().className).not.toBe("");
    rerender(
      <Host
        base={makeContext([
          ["a2", "infantry"],
          ["b", "fixed"],
        ])}
      />,
    );
    expect(cell().className).toBe("");
    rerender(<Host base={makeContext([["new", ""], ...rows])} />);
    rerender(<Host base={makeContext(rows)} />);
    expect(cell().className).toBe("");
    expect(runDbTableTool).toHaveBeenCalledTimes(1);

    await userEvent.click(screen.getByText("Check again"));
    await waitFor(() => expect(cell().className).not.toBe(""));
    expect(screen.queryByText(/may be out of date/)).toBeNull();
  });

  it("shows a failed and an empty check, and ignores the answer of a closed one", async () => {
    runDbTableTool.mockRejectedValueOnce(new Error("disk gone"));
    render(<Host base={makeContext(rows)} />);
    await userEvent.click(screen.getByText("Check table"));
    expect(await screen.findByText("The check failed: disk gone")).toBeTruthy();

    runDbTableTool.mockResolvedValueOnce({ ...result, problems: [], counts: [] });
    await userEvent.click(screen.getByText("Check again"));
    expect(await screen.findByText("No problems found.")).toBeTruthy();

    let answer: (value: CheckTablesResult) => void = () => undefined;
    runDbTableTool.mockReturnValueOnce(new Promise((resolve) => (answer = resolve)));
    await userEvent.click(screen.getByText("Check again"));
    expect(screen.getByText("Checking…")).toBeTruthy();
    await userEvent.click(screen.getByRole("button", { name: "Close the check results" }));
    await React.act(async () => answer(result));
    expect(cell().className).toBe("");
    expect(screen.queryByText("Show results")).toBeNull();
  });
});
