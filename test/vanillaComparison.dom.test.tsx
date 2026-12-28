import { configureStore } from "@reduxjs/toolkit";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { Fragment, type ReactNode } from "react";
import { Provider } from "react-redux";
import { beforeEach, describe, expect, it, vi } from "vitest";

import appReducer, { setUnsavedPacksData } from "../src/appSlice";
import initialState from "../src/initialAppState";
import type { CompareTableResult } from "../src/dbTableTools/compare";
import type { AmendedSchemaField, DBVersion, PackedFile } from "../src/packFileTypes";
import { buildDefaultCellValue, parseEditedCellValue } from "../src/utility/dbRowCells";
import type {
  TableActionTarget,
  TableFeature,
  TableFeatureContext,
} from "../src/components/viewer/tableFeatures/types";
import { useVanillaComparison } from "../src/components/viewer/tableFeatures/useVanillaComparison";
import { getRevertText } from "../src/components/viewer/tableFeatures/vanillaComparison";

const schema = {
  version: 1,
  fields: [
    { name: "key", field_type: "StringU8", is_key: true },
    { name: "speed", field_type: "F32", is_key: false },
  ],
} as unknown as DBVersion;

const row = (key: string, speed: string): AmendedSchemaField[] => [
  buildDefaultCellValue("key", "StringU8", key, true),
  buildDefaultCellValue("speed", "F32", speed, false),
];

const answer = (parts: Partial<CompareTableResult>): CompareTableResult => ({
  hasKeys: true,
  newRows: [],
  changedRows: [],
  unknownRows: [],
  overrides: [],
  skippedFiles: [],
  ...parts,
});

const applyEdits = vi.fn(async () => ({ success: true, rejected: [] }));

const contextOf = (rows: AmendedSchemaField[][], parts: Partial<TableFeatureContext> = {}): TableFeatureContext =>
  ({
    packPath: "K:\\mods\\my_mod.pack",
    packedFilePath: "db\\units_tables\\mod",
    selection: { packPath: "K:\\mods\\my_mod.pack", dbName: "units_tables", dbSubname: "mod" },
    schema,
    packFile: { name: "db\\units_tables\\mod", schemaFields: rows.flat() } as unknown as PackedFile,
    prepared: { chunkedTable: rows },
    keyColumnNames: [],
    canEdit: true,
    localized: {},
    showDialog: vi.fn(),
    applyEdits,
    ...parts,
  }) as unknown as TableFeatureContext;

/** Requests in call order; each is answered by the test. */
let requests: Array<{
  filePath: string;
  resolve: (result: CompareTableResult) => void;
  reject: (error: Error) => void;
}>;
let feature: TableFeature;

const Probe = ({ context }: { context: TableFeatureContext }): ReactNode => {
  const current = useVanillaComparison(context);
  feature = current;
  return <Fragment>{current.toolbar}</Fragment>;
};

const setup = (context: TableFeatureContext) => {
  const store = configureStore({
    reducer: { app: appReducer },
    middleware: (getDefault) => getDefault({ serializableCheck: false, immutableCheck: false }),
    preloadedState: { app: initialState } as never,
  });
  const ui = (next: TableFeatureContext) => (
    <Provider store={store}>
      <Probe context={next} />
    </Provider>
  );
  const view = render(ui(context));
  return { store, show: (next: TableFeatureContext) => view.rerender(ui(next)) };
};

const toggle = () => screen.getByRole("button", { name: "Compare with vanilla" });
const respond = async (index: number, result: CompareTableResult) => {
  await waitFor(() => expect(requests.length).toBe(index + 1));
  await act(async () => requests[index].resolve(result));
};
const shownRows = (count: number) =>
  Array.from({ length: count }, (_value, index) => index).filter((index) => feature.rowFilter?.(index) ?? true);

describe("comparison with vanilla", () => {
  beforeEach(() => {
    // The toggle is remembered between grids; every test starts with it off.
    requests = [];
    applyEdits.mockClear();
    window.api = {
      runDbTableTool: (_tool: string, _packPath: string, args: { filePath: string }) =>
        new Promise((resolve, reject) => requests.push({ filePath: args.filePath, resolve, reject })),
    } as unknown as NonNullable<Window["api"]>;
  });

  const turnOff = () => fireEvent.click(toggle());

  it("asks only when it is on, and marks, explains and filters the rows", async () => {
    setup(contextOf([row("a", "1"), row("b", "2"), row("c", "3"), row("d", "4")]));
    expect(feature.getCellClass).toBeUndefined();
    expect(requests).toEqual([]);

    fireEvent.click(toggle());
    await respond(
      0,
      answer({
        newRows: [1],
        changedRows: [{ row: 0, cells: [{ col: 1, vanilla: "7.5" }] }],
        overrides: [
          { packLabels: ["db.pack"], filePath: "db\\units_tables\\data__", isCertain: true, rows: [0] },
          { packLabels: ["other.pack"], filePath: "db\\units_tables\\mod", isCertain: false, rows: [3] },
        ],
      }),
    );
    expect(feature.getCellClass!(0, 0)).toBe("pack-table-cell-overridden pack-table-cell-override-key");
    expect(feature.getCellClass!(0, 1)).toBe("pack-table-cell-changed pack-table-cell-overridden");
    expect(feature.getCellClass!(1, 1)).toBe("pack-table-cell-new");
    expect(feature.getCellClass!(2, 1)).toBeUndefined();
    expect(feature.getCellTooltip!(0, 1)).toMatch(/7\.5\n.*db\\units_tables\\data__.*db\.pack/);
    expect(feature.getCellTooltip!(3, 0)).toMatch(/other\.pack.*not certain/);

    const filter = screen.getByRole("combobox");
    fireEvent.change(filter, { target: { value: "changed" } });
    expect(shownRows(4)).toEqual([0, 1]);
    fireEvent.change(filter, { target: { value: "identical" } });
    expect(shownRows(4)).toEqual([2, 3]);
    fireEvent.change(filter, { target: { value: "overridden" } });
    expect(shownRows(4)).toEqual([0]);
    act(() => feature.clearRowFilter!());
    expect(shownRows(4)).toEqual([0, 1, 2, 3]);
    turnOff();
  });

  it("keeps edited and inserted rows shown until the refreshed answer, and drops stale answers", async () => {
    const [a, b, c] = [row("a", "1"), row("b", "2"), row("c", "3")];
    const { show, store } = setup(contextOf([a, b, c]));
    fireEvent.click(toggle());
    await respond(0, answer({ changedRows: [{ row: 2, cells: [{ col: 1, vanilla: "9" }] }] }));
    fireEvent.change(screen.getByRole("combobox"), { target: { value: "changed" } });
    expect(shownRows(3)).toEqual([2]);

    // A row inserted at the top moves the changed row to 3 and is shown itself.
    const inserted = contextOf([row("n", "0"), a, b, c]);
    show(inserted);
    expect(shownRows(4)).toEqual([0, 3]);
    expect(feature.getCellClass!(3, 1)).toBe("pack-table-cell-changed");
    await waitFor(() => expect(requests.length).toBe(2));

    // The edit reaches the backend only now: the request that ran before it does not count.
    act(
      () => void store.dispatch(setUnsavedPacksData({ packPath: "p", unsavedFileData: [inserted.packFile] } as never)),
    );
    await act(async () => requests[1].resolve(answer({})));
    expect(shownRows(4)).toEqual([0, 3]);
    await respond(2, answer({ newRows: [0] }));
    expect(shownRows(4)).toEqual([0]);
    turnOff();
  });

  it("stays on for the next table and shows its error", async () => {
    const { show } = setup(contextOf([row("a", "1")]));
    fireEvent.click(toggle());
    await waitFor(() => expect(requests.length).toBe(1));
    show(contextOf([row("z", "1")], { packedFilePath: "db\\units_tables\\next" }));
    await waitFor(() => expect(requests.length).toBe(2));
    expect(requests[1].filePath).toBe("db\\units_tables\\next");
    await act(async () => requests[0].resolve(answer({ newRows: [0] })));
    expect(feature.getCellClass).toBeUndefined();
    await act(async () => requests[1].reject(new Error("broken pack")));
    expect(screen.getByRole("alert").textContent).toContain("broken pack");
    turnOff();
  });

  it("is not available for a vanilla pack", () => {
    setup(contextOf([row("a", "1")], { packPath: "K:\\data\\db.pack", canEdit: false }));
    expect((toggle() as HTMLButtonElement).disabled).toBe(true);
    expect(requests).toEqual([]);
  });

  it("reverts the changed cells of the selection in one edit", async () => {
    setup(contextOf([row("a", "1"), row("b", "0.125"), row("c", "3")]));
    fireEvent.click(toggle());
    await respond(
      0,
      answer({
        changedRows: [
          { row: 0, cells: [{ col: 1, vanilla: "4" }] },
          { row: 1, cells: [{ col: 1, vanilla: "0.125" }] },
        ],
      }),
    );
    const target = {
      row: 0,
      col: 1,
      selectedRows: [0, 1, 2],
      getSelectedCells: () => [0, 1, 2].map((index) => ({ row: index, col: 1 })),
    } as unknown as TableActionTarget;
    const items = feature.getMenuItems!(target);
    expect(items.map((item) => item.label)).toEqual(["Revert cells to vanilla", "Revert rows to vanilla"]);
    await act(async () => items[0].onSelect());
    expect(applyEdits.mock.calls).toEqual([
      // The second cell is shown as 0.125 too, rounded: the same text would not be taken as an edit.
      [
        {
          cells: [
            { row: 0, col: 1, value: "4" },
            { row: 1, col: 1, value: "0.1250" },
          ],
        },
      ],
    ]);
    expect(feature.getMenuItems!({ ...target, selectedRows: [2] })).toEqual([]);
    turnOff();
  });

  it("spells a vanilla float so that it differs from the rounded text but not in value", () => {
    for (const vanilla of ["0.125", "2", "-3"]) {
      const text = getRevertText(vanilla, vanilla, "F32");
      expect(text).not.toBe(vanilla);
      expect(parseEditedCellValue("F32", text)?.value).toBe(Number(vanilla));
    }
  });
});
