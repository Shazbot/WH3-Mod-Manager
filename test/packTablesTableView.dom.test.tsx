import { configureStore } from "@reduxjs/toolkit";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { Provider } from "react-redux";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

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

// jsdom has no canvas. A glyph half as wide as the text is high lets column widths follow the text size.
const textMeasure = {
  font: "",
  measureText: (text: string) => ({ width: text.length * (parseFloat(textMeasure.font.split(" ")[1]) / 2) }),
};
vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(textMeasure as never);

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

const defaultTable = { schema, rows: [...row("a", 30), ...row("b", 9), ...row("c", 20)] };

const openTable = async (table = defaultTable, firstValue = "30", isModder = true) => {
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
        isFeaturesForModdersEnabled: isModder,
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
  await screen.findAllByText(firstValue);
  return { ...view, store, setActive: (isActive: boolean) => view.rerender(element(isActive)) };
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

  /** A table of text columns, `true` marking a key, with a row per entry of `values`. */
  // A version of its own each time: the prepared-table cache goes by it, and these tables share a path.
  let textTableVersion = 100;
  const textTable = (columns: Array<[string, boolean?]>, values: string[][]) => ({
    schema: { version: ++textTableVersion, fields: columns.map(([name, isKey]) => field(name, "StringU8", !!isKey)) },
    rows: values.flatMap((cells) =>
      cells.map((value, index) => buildDefaultCellValue(columns[index][0], "StringU8", value, !!columns[index][1])),
    ),
  });
  const header = (name: string) =>
    screen
      .getByText((text) => text.replace("🔑 ", "") === name, { selector: ".ag-header-cell-text" })
      .closest(".ag-header-cell") as HTMLElement;
  /** Header names from left to right. */
  const shownColumns = () =>
    Array.from(document.querySelectorAll<HTMLElement>(".ag-header-cell[col-id]"))
      .filter((cell) => cell.getAttribute("col-id") !== "__rowIndex")
      .sort(
        (first, second) => Number(first.getAttribute("aria-colindex")) - Number(second.getAttribute("aria-colindex")),
      )
      .map((cell) => cell.querySelector(".ag-header-cell-text")!.textContent!.replace("🔑 ", ""));
  const pinnedColumns = () =>
    Array.from(document.querySelectorAll<HTMLElement>(".ag-header .ag-grid-pinned-left-cells .ag-header-cell-text"))
      .map((text) => text.textContent!.replace("🔑 ", ""))
      .filter((name) => name !== "");
  const openOptions = () => {
    const button = screen.getByRole("button", { name: "Options" });
    if (button.getAttribute("aria-expanded") !== "true") fireEvent.click(button);
  };
  const toggle = (name: string) => {
    openOptions();
    return screen.queryByRole("checkbox", { name }) as HTMLInputElement | null;
  };
  const chooseTextSize = (size: number) => {
    openOptions();
    fireEvent.change(screen.getByRole("combobox", { name: "Text size" }), { target: { value: String(size) } });
  };
  const rowHeight = () => document.querySelector<HTMLElement>('.ag-row[row-index="0"]')!.style.height;
  const widthOf = (name: string) => parseFloat(header(name).style.width);
  const captureClipboard = () => {
    const writeText = vi.fn(async (_text: string) => {});
    vi.stubGlobal("navigator", Object.assign(Object.create(navigator), { clipboard: { writeText } }));
    return writeText;
  };

  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("draws rows and columns to the chosen text size", async () => {
    const long = "x".repeat(20);
    const { store } = await openTable(textTable([["key", true], ["name"]], [["a", long]]), long);
    expect(rowHeight()).toBe("30px");
    // 20 glyphs of 7px and the cell's 24px.
    expect(widthOf("name")).toBe(164);

    chooseTextSize(18);
    await waitFor(() => expect(rowHeight()).toBe("34px"));
    expect(widthOf("name")).toBe(204);
    expect(store.getState().app.viewerTableTextSize).toBe(18);
    const grid = document.querySelector<HTMLElement>(".pack-tables-grid")!;
    expect(grid.style.getPropertyValue("--pack-table-font-size")).toBe("18px");

    chooseTextSize(12);
    await waitFor(() => expect(rowHeight()).toBe("28px"));
    expect(widthOf("name")).toBe(144);
  });

  it("uses shorter rows in a large table", async () => {
    await openTable(
      textTable(
        [["key", true]],
        Array.from({ length: 1000 }, (_value, index) => [`row_${index}`]),
      ),
      "row_0",
    );
    expect(rowHeight()).toBe("26px");
  });

  it("sizes columns to the 95th percentile of their rows, within limits", async () => {
    const outlier = "y".repeat(80);
    const huge = "z".repeat(90);
    const rows = Array.from({ length: 20 }, (_value, index) => [
      `k${index}`,
      index === 0 ? outlier : "short",
      huge,
      index === 0 ? outlier : "",
    ]);
    await openTable(textTable([["key", true], ["usually_short"], ["always_long"], ["mostly_empty"]], rows), "k0");

    expect(widthOf("usually short")).toBeLessThan(150);
    expect(widthOf("always long")).toBe(260);
    // Only as wide as its header needs: the longest word, or half the name, with the header's 40px.
    expect(widthOf("mostly empty")).toBeLessThan(100);
  });

  it("shows the whole value in the tooltip of a cell that is cut off", async () => {
    probe.feature = { id: "probe", getCellTooltip: () => "From the feature" };
    await openTable(textTable([["key", true], ["name"]], [["a", "a value too long for its cell"]]), "a");
    const cell = cellOf("a value too long for its cell");
    Object.defineProperty(cell, "scrollWidth", { configurable: true, value: 500 });
    Object.defineProperty(cell, "clientWidth", { configurable: true, value: 100 });

    fireEvent.mouseEnter(cell);

    const tooltip = await waitFor(() => document.querySelector<HTMLElement>(".ag-tooltip")!.textContent!, {
      timeout: 4000,
    });
    expect(tooltip).toBe("a value too long for its cell\nFrom the feature");
  });

  // The key is the last column of the schema, so that where it is shown differs from where it is stored.
  const movedKey = () =>
    textTable(
      [["cost"], ["note"], ["key", true]],
      [
        ["30", "n1", "a"],
        ["9", "n2", "b"],
      ],
    );

  it("shows the key first and pinned, and follows both toggles", async () => {
    const { store } = await openTable(movedKey());
    expect(shownColumns()).toEqual(["key", "cost", "note"]);
    expect(pinnedColumns()).toEqual(["key"]);

    fireEvent.click(toggle("Pin key column")!);
    await waitFor(() => expect(pinnedColumns()).toEqual([]));
    expect(shownColumns()).toEqual(["key", "cost", "note"]);

    fireEvent.click(toggle("Pin key column")!);
    await waitFor(() => expect(pinnedColumns()).toEqual(["key"]));

    fireEvent.click(toggle("Key column first")!);
    await waitFor(() => expect(shownColumns()).toEqual(["cost", "note", "key"]));
    expect(pinnedColumns()).toEqual([]);
    expect(toggle("Pin key column")!.disabled).toBe(true);
    // The choice is kept for when the key leads again.
    expect(store.getState().app.isViewerKeyColumnPinned).toBe(true);

    fireEvent.click(toggle("Key column first")!);
    await waitFor(() => expect(pinnedColumns()).toEqual(["key"]));
  });

  it("keeps the display options in a panel that closes on Escape and on a press outside", async () => {
    probe.feature = { id: "probe", options: "From the feature" };
    await openTable(movedKey());
    const button = screen.getByRole("button", { name: "Options" });
    const panel = () => screen.queryByRole("group", { name: "Options" });
    expect(panel()).toBeNull();
    expect(screen.queryByText("Key column first")).toBeNull();

    fireEvent.click(button);
    const text = panel()!.textContent!;
    for (const name of ["Key column first", "Pin key column", "From the feature", "Text size"])
      expect(text).toContain(name);
    fireEvent.pointerDown(toggle("Key column first")!);
    expect(panel()).not.toBeNull();

    fireEvent.keyDown(panel()!, { key: "Escape" });
    expect(panel()).toBeNull();
    expect(document.activeElement).toBe(button);

    fireEvent.click(button);
    fireEvent.pointerDown(cellOf("30"));
    expect(panel()).toBeNull();
  });

  it("moves several keys to the front in schema order and pins only the first", async () => {
    await openTable(textTable([["cost"], ["key", true], ["note"], ["variant", true]], [["30", "a", "n", "v"]]), "30");
    expect(shownColumns()).toEqual(["key", "variant", "cost", "note"]);
    expect(pinnedColumns()).toEqual(["key"]);
  });

  it("marks the columns that reference another table", async () => {
    dataFromBackend.referencedColums = { units_tables: ["unit"] };
    const reference = (name: string, isKey: boolean) => ({
      ...field(name, "StringU8", isKey),
      is_reference: ["other_tables", "key"],
    });
    const fields = [reference("unit", true), reference("caste", false), field("cost", "I32", false)];
    const rows = [
      buildDefaultCellValue("unit", "StringU8", "a", true),
      buildDefaultCellValue("caste", "StringU8", "b", false),
      buildDefaultCellValue("cost", "I32", "30", false),
    ];
    await openTable({ schema: { version: ++textTableVersion, fields } as unknown as DBVersion, rows });
    const headers = [...document.querySelectorAll(".pack-table-header .ag-header-cell-text")];
    expect(headers.map((header) => header.textContent).sort()).toEqual(["cost", "🔑 🔗 unit", "🔗 caste"].sort());
  });

  it("takes the referenced column for the key when the schema flags none", async () => {
    dataFromBackend.referencedColums = { units_tables: ["id"] };
    await openTable(textTable([["cost"], ["id"]], [["30", "a"]]), "30");
    expect(shownColumns()).toEqual(["id", "cost"]);
    expect(pinnedColumns()).toEqual(["id"]);
  });

  it("offers both key options in a table without a key, as they hold for every table", async () => {
    dataFromBackend.referencedColums = {};
    await openTable(textTable([["cost"], ["note"]], [["30", "n"]]), "30");
    expect(shownColumns()).toEqual(["cost", "note"]);
    expect(pinnedColumns()).toEqual([]);
    expect(toggle("Key column first")!.checked).toBe(true);
    expect(toggle("Pin key column")!.checked).toBe(true);
  });

  it("never hides a key column for holding only defaults", async () => {
    const names = ["value", ...Array.from({ length: 11 }, (_value, index) => `unused_${index}`)];
    await openTable(
      textTable([...names.map((name): [string] => [name]), ["key", true]], [["x", ...Array(12).fill("")]]),
      "x",
    );
    expect(shownColumns()).toEqual(["key", "value"]);
  });

  it("selects and copies along the order on screen", async () => {
    const writeText = captureClipboard();
    const targets: TableActionTarget[] = [];
    probe.feature = {
      id: "probe",
      getMenuItems: (target) => {
        targets.push(target);
        return [{ id: "probe", label: "Probe item", group: "edit", onSelect: () => {} }];
      },
    };
    await openTable(movedKey());

    // From the key to the column shown beside it, which the schema keeps two places away.
    await press(cellOf("a"));
    fireEvent.mouseOver(cellOf("30"), { buttons: 1 });
    await waitFor(() => expect(cellOf("30").className).toContain("pack-table-cell-selected"));
    expect(cellOf("n1").className).not.toContain("pack-table-cell-selected");
    fireEvent.keyDown(cellOf("a"), { key: "c", ctrlKey: true });
    await waitFor(() => expect(writeText).toHaveBeenLastCalledWith("a\t30"));

    fireEvent.contextMenu(cellOf("30"));
    await screen.findByText("Probe item");
    const target = targets.at(-1)!;
    expect(target.visibleColumns).toEqual([2, 0, 1]);
    expect(target.getSelectedCells()).toEqual([
      { row: 0, col: 2 },
      { row: 0, col: 0 },
    ]);

    // A whole row is copied in the schema's order, the table's own format.
    const rowHeader = cellOf("a").closest(".ag-row")!.querySelector('[col-id="__rowIndex"]') as HTMLElement;
    await press(rowHeader, {}, cellOf("n1"));
    fireEvent.keyDown(cellOf("a"), { key: "c", ctrlKey: true });
    await waitFor(() => expect(writeText).toHaveBeenLastCalledWith("30\tn1\ta"));
  });

  it("says once why a table cannot be edited", async () => {
    const { store } = await openTable(defaultTable, "30", false);
    const messages = () => store.getState().app.toasts.map((toast) => toast.messages[0]);

    fireEvent.keyDown(cellOf("a"), { key: "c", ctrlKey: true });
    expect(messages()).toEqual([]);

    fireEvent.doubleClick(cellOf("a"));
    await waitFor(() => expect(messages()).toEqual([expect.stringContaining("Features For Modders")]));
    fireEvent.keyDown(cellOf("30"), { key: "x" });
    expect(messages()).toHaveLength(1);
  });

  it("says why on typing, and nothing in a table that can be edited", async () => {
    const readOnly = await openTable(defaultTable, "30", false);
    fireEvent.keyDown(cellOf("a"), { key: "x" });
    await waitFor(() => expect(readOnly.store.getState().app.toasts).toHaveLength(1));
    readOnly.unmount();

    const { store } = await openTable();
    act(() => cellOf("a").focus());
    fireEvent.keyDown(cellOf("a"), { key: "F2" });
    await waitFor(() => expect(document.querySelector(".ag-cell-editor input, .ag-cell input")).not.toBeNull());
    expect(store.getState().app.toasts).toEqual([]);
  });

  it("selects a column by its header where it is shown", async () => {
    await openTable(movedKey());

    fireEvent.mouseDown(header("key"), { ctrlKey: true });

    await waitFor(() => expect(cellOf("a").className).toContain("pack-table-cell-selected"));
    expect(cellOf("b").className).toContain("pack-table-cell-selected");
    expect(cellOf("30").className).not.toContain("pack-table-cell-selected");
    expect(header("key").className).toContain("pack-table-header-selected");
  });
});
