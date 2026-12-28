import { configureStore } from "@reduxjs/toolkit";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { Provider } from "react-redux";
import { beforeEach, describe, expect, it, vi } from "vitest";

import appReducer from "../src/appSlice";
import initialState from "../src/initialAppState";
import LocalizationContext from "../src/localizationContext";
import PackTablesTableView from "../src/components/viewer/PackTablesTableView";
import { dataFromBackend } from "../src/components/viewer/packDataStore";
import type {
  TableActionTarget,
  TableFeature,
  TableFeatureContext,
} from "../src/components/viewer/tableFeatures/types";
import type { AmendedSchemaField, DBVersion, PackedFile } from "../src/packFileTypes";
import { buildDefaultCellValue, parseEditedCellValue } from "../src/utility/dbRowCells";

const probe = vi.hoisted(() => ({
  context: undefined as TableFeatureContext | undefined,
  feature: { id: "probe" } as TableFeature,
  setFeature: undefined as ((feature: TableFeature) => void) | undefined,
}));

vi.mock("../src/components/viewer/tableFeatures/useTableFeatures", async () => {
  const { useMemo, useState } = await import("react");
  return {
    useTableFeatures: (context: TableFeatureContext | undefined) => {
      probe.context = context;
      const [feature, setFeature] = useState(probe.feature);
      probe.setFeature = setFeature;
      return useMemo(() => [feature], [feature]);
    },
  };
});

// The grid listens for this kind of press where it is supported, as in every browser. jsdom does not declare it.
Object.defineProperty(HTMLElement.prototype, "onpointerdown", { value: null, writable: true, configurable: true });

const PACK = "K:\\mods\\my_mod.pack";
const FILE = "db\\units_tables\\data__";

const field = (name: string, field_type: "StringU8" | "OptionalStringU8" | "I32", is_key: boolean) => ({
  name,
  field_type,
  is_key,
  default_value: "",
  is_filename: false,
  is_reference: null,
  description: "",
  ca_order: 0,
  is_bitwise: 0,
  enum_values: {},
});
const schema: DBVersion = { version: 1, fields: [field("key", "StringU8", true), field("cost", "I32", false)] };

const row = (key: string, cost: number): AmendedSchemaField[] => [
  buildDefaultCellValue("key", "StringU8", key, true),
  buildDefaultCellValue("cost", "I32", String(cost), false),
];

const resolvedRows = (file: PackedFile): string[] => {
  const cells = (file.schemaFields as AmendedSchemaField[]).map((cell) => cell.resolvedKeyValue);
  return Array.from({ length: cells.length / 2 }, (_value, index) => `${cells[index * 2]}=${cells[index * 2 + 1]}`);
};

const saveDBTableEdits = vi.fn(async (_path: string, _file: PackedFile) => ({ success: true }));
const lastSaved = () => resolvedRows(saveDBTableEdits.mock.calls.at(-1)![1]);

const openTable = async (table = { schema, rows: [...row("a", 30), ...row("b", 9), ...row("c", 20)] }) => {
  window.api = { saveDBTableEdits } as unknown as NonNullable<Window["api"]>;
  const file: PackedFile = {
    name: FILE,
    file_size: 1,
    start_pos: 0,
    version: 1,
    tableSchema: table.schema,
    schemaFields: table.rows,
  };
  const store = configureStore({
    reducer: { app: appReducer },
    middleware: (getDefault) => getDefault({ serializableCheck: false, immutableCheck: false }),
    preloadedState: {
      app: {
        ...initialState,
        isFeaturesForModdersEnabled: true,
        currentDBTableSelection: { packPath: PACK, dbName: "units_tables", dbSubname: "data__" },
        packsData: {
          [PACK]: { packName: "my_mod.pack", packPath: PACK, tables: [FILE], packedFiles: { [FILE]: file } },
        },
      },
    } as never,
  });
  const showDialog = vi.fn();
  const onOpenTableRow = vi.fn();
  const element = (isActive: boolean) => (
    <Provider store={store}>
      <LocalizationContext.Provider value={{}}>
        <PackTablesTableView isActive={isActive} showDialog={showDialog} onOpenTableRow={onOpenTableRow} />
      </LocalizationContext.Provider>
    </Provider>
  );
  const view = render(element(true));
  await screen.findByText("30");
  return { ...view, setActive: (isActive: boolean) => view.rerender(element(isActive)) };
};

const cellOf = (value: string) => screen.getByText(value).closest(".ag-cell") as HTMLElement;
/** The grid reports a press to the view a moment later. */
const press = async (cell: HTMLElement, options: { ctrlKey?: boolean } = {}, selected = cell) => {
  fireEvent(cell, new MouseEvent("pointerdown", { bubbles: true, cancelable: true, button: 0, ...options }));
  await waitFor(() => expect(selected.className).toContain("pack-table-cell-selected"));
};
/** Ascending by cost: b (9), c (20), a (30): by number, not as text. */
const sortByCost = async () => {
  fireEvent.click(screen.getByText("cost", { selector: ".ag-header-cell-text" }));
  await waitFor(() => expect(cellOf("9").closest(".ag-row")?.getAttribute("row-index")).toBe("0"));
};

describe("DB table grid", () => {
  beforeEach(() => {
    saveDBTableEdits.mockClear();
    dataFromBackend.referencedColums = { units_tables: ["key"] };
    dataFromBackend.DBFieldsReferencedBy = {};
    probe.feature = { id: "probe" };
  });

  it("writes an edit to the row it was made in while the table is sorted", async () => {
    const { unmount } = await openTable();
    await sortByCost();

    act(() => cellOf("9").focus());
    fireEvent.keyDown(cellOf("9"), { key: "F2" });
    const input = await waitFor(() => {
      const element = document.querySelector<HTMLInputElement>(".ag-cell-editor input, .ag-cell input");
      expect(element).not.toBeNull();
      return element!;
    });
    fireEvent.input(input, { target: { value: "99" } });
    fireEvent.keyDown(input, { key: "Enter" });

    await waitFor(() => expect(saveDBTableEdits).toHaveBeenCalled());
    expect(lastSaved()).toEqual(["a=30", "b=99", "c=20"]);

    // AG Grid writes into the row object, which the prepared-table cache must not hand out again. This store never
    // receives the edit, so a table prepared anew shows the file as it was.
    unmount();
    await openTable();
    expect(cellOf("9")).toBeTruthy();
  });

  it("gives features source rows while the table is sorted", async () => {
    const targets: TableActionTarget[] = [];
    probe.feature = {
      id: "probe",
      getMenuItems: (target) => {
        targets.push(target);
        return [{ id: "probe", label: "Probe item", group: "edit", onSelect: () => {} }];
      },
    };
    await openTable();
    await sortByCost();

    fireEvent.contextMenu(cellOf("9"));
    await screen.findByText("Probe item");
    const target = targets.at(-1)!;
    expect([target.row, target.col, target.value]).toEqual([1, 1, "9"]);
    expect([target.getRowBelow(1), target.getRowBelow(2), target.getRowBelow(3)]).toEqual([2, 0, undefined]);
  });

  it("keeps a feature's panel while the pane shows something else, and ignores undo there", async () => {
    probe.feature = { id: "probe", panel: <div>Probe panel</div> };
    const { setActive } = await openTable();
    act(() => probe.context!.setActivePanelId("probe"));
    await act(async () => {
      await probe.context!.applyEdits({ cells: [{ row: 0, col: 1, value: "31" }] });
    });
    expect(screen.getByText("Probe panel")).toBeTruthy();

    setActive(false);
    expect(screen.queryByText("Probe panel")).toBeNull();
    expect(probe.context).toBeUndefined();
    fireEvent.keyDown(window, { key: "z", ctrlKey: true });
    expect(saveDBTableEdits).toHaveBeenCalledTimes(1);

    setActive(true);
    await screen.findByText("Probe panel");
    expect(probe.context?.packedFilePath).toBe(FILE);
  });

  it("gives a paste every selected cell when separate blocks are selected", async () => {
    let target: TableActionTarget | undefined;
    probe.feature = {
      id: "probe",
      onPaste: (_event, pasteTarget) => {
        target = pasteTarget;
        return true;
      },
    };
    await openTable();
    // The top left corner of the two together, a's key, is not selected.
    await press(cellOf("30"));
    await press(cellOf("c"), { ctrlKey: true });
    fireEvent.paste(cellOf("c"), { clipboardData: { getData: () => "x" } });
    expect(target?.getSelectedCells()).toEqual([
      { row: 0, col: 1 },
      { row: 2, col: 0 },
    ]);
    expect(target?.selectedRows).toEqual([0, 2]);
  });

  it("leaves hidden columns out of a copied part of a row, and keeps them in a whole row", async () => {
    const writeText = vi.fn(async (_text: string) => {});
    vi.stubGlobal("navigator", Object.assign(Object.create(navigator), { clipboard: { writeText } }));
    // Wide enough for the grid to hide the columns that hold only defaults: all but the key, "cost" and "last".
    const names = ["cost", ...Array.from({ length: 11 }, (_value, index) => `unused_${index}`), "last"];
    const values = names.map((name) => ({ cost: 30, last: 77 })[name] ?? 0);
    await openTable({
      schema: {
        version: 1,
        fields: [
          field("key", "StringU8", true),
          ...names.map((name) => ({ ...field(name, "I32", false), default_value: "0" })),
        ],
      },
      rows: [
        buildDefaultCellValue("key", "StringU8", "a", true),
        ...names.map((name, index) => buildDefaultCellValue(name, "I32", String(values[index]), false)),
      ],
    });
    expect(screen.queryByText("unused_0", { selector: ".ag-header-cell-text" })).toBeNull();

    await press(cellOf("30"));
    fireEvent.mouseOver(cellOf("77"), { buttons: 1 });
    await waitFor(() => expect(cellOf("77").className).toContain("pack-table-cell-selected"));
    fireEvent.keyDown(cellOf("77"), { key: "c", ctrlKey: true });
    await waitFor(() => expect(writeText).toHaveBeenLastCalledWith("30\t77"));

    const rowHeader = cellOf("30").closest(".ag-row")!.querySelector('[col-id="__rowIndex"]') as HTMLElement;
    await press(rowHeader, {}, cellOf("a"));
    fireEvent.keyDown(cellOf("30"), { key: "c", ctrlKey: true });
    await waitFor(() => expect(writeText).toHaveBeenLastCalledWith(["a", ...values].join("\t")));
    vi.unstubAllGlobals();
  });

  it("can empty an optional cell that holds the text 0", async () => {
    await openTable({
      schema: { version: 1, fields: [field("key", "StringU8", true), field("icon", "OptionalStringU8", false)] },
      rows: [
        buildDefaultCellValue("key", "StringU8", "30", true),
        {
          ...buildDefaultCellValue("icon", "OptionalStringU8", "x", false),
          ...{ resolvedKeyValue: "0", fields: parseEditedCellValue("OptionalStringU8", "0")!.fields },
        },
      ],
    });
    await act(async () => {
      await probe.context!.applyEdits({ cells: [{ row: 0, col: 1, value: "0" }] });
    });
    expect(saveDBTableEdits).not.toHaveBeenCalled();
    await act(async () => {
      await probe.context!.applyEdits({ cells: [{ row: 0, col: 1, value: "" }] });
    });
    const saved = saveDBTableEdits.mock.calls[0][1].schemaFields as AmendedSchemaField[];
    expect(saved[1].fields).toEqual([{ type: "Int8", val: 0 }]);
  });

  it("shows the notes of a feature once they arrive", async () => {
    let note: string | undefined;
    probe.feature = { id: "probe", getCellNote: (_row, col) => (col === 0 ? note : undefined) };
    await openTable();
    expect(cellOf("a").textContent).toBe("a");

    note = "Name of a";
    act(() => probe.setFeature!({ id: "probe", getCellNote: (_row, col) => (col === 0 ? note : undefined) }));
    await waitFor(() => expect(cellOf("a").textContent).toBe("aName of a"));
  });

  it("applies a batch as one undo step and reports what does not fit", async () => {
    await openTable();
    let outcome: Awaited<ReturnType<TableFeatureContext["applyEdits"]>> | undefined;
    await act(async () => {
      outcome = await probe.context!.applyEdits({
        cells: [
          { row: 0, col: 1, value: "31" },
          { row: 2, col: 1, value: "not a number" },
          { row: 2, col: 0, value: "z" },
        ],
        insertRows: { at: 1, rows: [row("new", 5)] },
      });
    });
    expect(outcome).toEqual({ success: true, rejected: [{ row: 2, col: 1, value: "not a number" }] });
    expect(lastSaved()).toEqual(["a=31", "new=5", "b=9", "z=20"]);

    fireEvent.click(screen.getByText("Undo"));
    await waitFor(() => expect(saveDBTableEdits).toHaveBeenCalledTimes(2));
    expect(lastSaved()).toEqual(["a=30", "b=9", "c=20"]);
  });
});
