import { configureStore } from "@reduxjs/toolkit";
import { act, fireEvent, render, renderHook, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import React from "react";
import { Provider } from "react-redux";

import appReducer from "../src/appSlice";
import initialState from "../src/initialAppState";
import type { TableActionTarget, TableFeatureContext } from "../src/components/viewer/tableFeatures/types";
import { useRowTools } from "../src/components/viewer/tableFeatures/useRowTools";
import type { AmendedSchemaField } from "../src/packFileTypes";
import { buildDefaultCellValue } from "../src/utility/dbRowCells";

const makeContext = (keys: string[], overrides: Partial<TableFeatureContext> = {}): TableFeatureContext => {
  const chunkedTable = keys.map((key) => [
    buildDefaultCellValue("cost", "I32", "1", false),
    buildDefaultCellValue("key", "StringU8", key, true),
  ]) as AmendedSchemaField[][];
  return {
    packPath: "K:\\a.pack",
    packedFilePath: "db\\units_tables\\a",
    selection: { packPath: "K:\\a.pack", dbName: "units_tables", dbSubname: "a" },
    schema: {
      version: 1,
      fields: [
        { name: "cost", is_key: false },
        { name: "key", is_key: true },
      ],
      localised_fields: [{ name: "name" }],
    },
    packFile: { name: "db\\units_tables\\a" },
    prepared: {
      chunkedTable,
      data: keys.map((_key, row) => ({ __rowId: String(row) })),
      columns: [{ type: "numeric" }, { type: "text" }],
      columnHeaders: ["cost", "key"],
      lowerCaseColumnValues: [keys.map(() => "1"), keys.map((key) => key.toLowerCase())],
    },
    keyColumnNames: [],
    canEdit: true,
    localized: {},
    applyEdits: vi.fn(async () => ({ success: true, rejected: [] })),
    ...overrides,
  } as unknown as TableFeatureContext;
};

const target = (selectedRows: number[]) => ({ row: selectedRows[0], col: 0, selectedRows }) as TableActionTarget;
const runDbTableTool = vi.fn();

const renderTools = (context: TableFeatureContext) => {
  const store = configureStore({
    reducer: { app: appReducer },
    middleware: (getDefault) => getDefault({ serializableCheck: false, immutableCheck: false }),
    preloadedState: { app: initialState },
  });
  const wrapper = ({ children }: { children: React.ReactNode }) => <Provider store={store}>{children}</Provider>;
  const hook = renderHook((props: TableFeatureContext | undefined) => useRowTools(props), {
    initialProps: context as TableFeatureContext | undefined,
    wrapper,
  });
  const controls = () => (
    <>
      {hook.result.current.toolbar}
      {hook.result.current.options}
    </>
  );
  const toolbar = render(controls());
  const flush = async (ms: number) => {
    await act(async () => {
      await vi.advanceTimersByTimeAsync(ms);
    });
    toolbar.rerender(controls());
  };
  return { ...hook, flush, store };
};

describe("useRowTools", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    runDbTableTool.mockReset();
    window.api = { runDbTableTool } as unknown as NonNullable<Window["api"]>;
  });
  afterEach(() => vi.useRealTimers());

  it("inserts independent copies below the last selected row, once while the first is being stored", async () => {
    let store = () => {};
    const applyEdits = vi.fn(
      () => new Promise<never>((resolve) => (store = () => resolve({ success: true, rejected: [] } as never))),
    );
    const context = makeContext(["a", "b", "c"], { applyEdits });
    const { result } = renderTools(context);

    result.current.getMenuItems!(target([2, 0]))[0].onSelect();
    const press = { ctrlKey: true, key: "d" } as React.KeyboardEvent;
    expect(result.current.onKeyDown!(press, target([1]))).toBe(true);
    expect(applyEdits).toHaveBeenCalledTimes(1);
    const { at, rows } = (
      applyEdits.mock.calls as unknown as [[{ insertRows: { at: number; rows: unknown[][] } }]]
    )[0][0].insertRows;
    expect(at).toBe(1);
    expect(rows).toEqual([context.prepared.chunkedTable[2], context.prepared.chunkedTable[0]]);
    expect(rows[0][0]).not.toBe(context.prepared.chunkedTable[2][0]);

    await act(async () => store());
    result.current.onKeyDown!(press, target([1]));
    expect(applyEdits).toHaveBeenCalledTimes(2);
  });

  it("does not duplicate in a read-only table", () => {
    const { result } = renderTools(makeContext(["a"], { canEdit: false }));
    expect(result.current.getMenuItems!(target([0]))).toEqual([]);
    expect(result.current.onKeyDown!({ ctrlKey: true, key: "d" } as React.KeyboardEvent, target([0]))).toBe(false);
  });

  it("filters after a pause and shows the count until the filter is dropped", async () => {
    const { result, flush } = renderTools(makeContext(["spear", "sword", "spearman"]));
    expect(result.current.rowFilter).toBeUndefined();
    fireEvent.change(screen.getByPlaceholderText("Filter all columns"), { target: { value: "key:SPEAR" } });
    expect(result.current.rowFilter).toBeUndefined();
    await flush(300);
    expect([0, 1, 2].filter(result.current.rowFilter!)).toEqual([0, 2]);
    expect(screen.getByText("2 of 3 rows")).toBeTruthy();

    act(() => result.current.clearRowFilter!());
    await flush(300);
    expect(result.current.rowFilter).toBeUndefined();
    expect(screen.queryByText(/of 3 rows/)).toBeNull();
  });

  it("drops the filter for another table and keeps the names toggle while no table is shown", async () => {
    runDbTableTool.mockResolvedValue({ names: { "0": "Spears" }, hasVanillaTexts: true });
    const context = makeContext(["spear", "sword"]);
    const { result, flush, rerender } = renderTools(context);
    fireEvent.click(screen.getByText("Show names"));
    fireEvent.change(screen.getByPlaceholderText("Filter all columns"), { target: { value: "sword" } });
    await flush(300);

    rerender(undefined);
    expect(result.current.getCellNote).toBeUndefined();
    await flush(300);
    rerender(context);
    await flush(600);
    expect(result.current.rowFilter!(0)).toBe(false);
    expect(result.current.getCellNote!(0, 1)).toBe("Spears");

    rerender(makeContext(["spear", "sword"], { packedFilePath: "db\\units_tables\\b" }));
    expect(result.current.rowFilter).toBeUndefined();
    await flush(300);
    expect(result.current.rowFilter).toBeUndefined();
    expect((screen.getByPlaceholderText("Filter all columns") as HTMLInputElement).value).toBe("");
    expect(result.current.getCellNote!(0, 1)).toBe("Spears");
  });

  it("shows names after the key, and none on a row that moved until they are read again", async () => {
    const long = "x".repeat(80);
    runDbTableTool.mockResolvedValue({
      names: { "0": "[[col:red]]Spears[[/col]]\\nof war", "1": long },
      hasVanillaTexts: true,
    });
    const { result, flush, rerender, store } = renderTools(makeContext(["a", "b"]));
    await flush(1000);
    expect(runDbTableTool).not.toHaveBeenCalled();

    fireEvent.click(screen.getByText("Show names"));
    // Kept with the other table options, so that it holds for the next session.
    expect(store.getState().app.isViewerShowingNames).toBe(true);
    await flush(0);
    expect(result.current.getCellNote!(0, 1)).toBe("Spears of war");
    expect(result.current.getCellNote!(0, 0)).toBeUndefined();
    expect(result.current.getCellTooltip!(0, 1)).toBeUndefined();
    expect(result.current.getCellNote!(1, 1)).toHaveLength(60);
    expect(result.current.getCellTooltip!(1, 1)).toBe(long);

    // A row was inserted between them.
    rerender(makeContext(["a", "new", "b"]));
    expect(result.current.getCellNote!(0, 1)).toBe("Spears of war");
    expect(result.current.getCellNote!(1, 1)).toBeUndefined();
    expect(runDbTableTool).toHaveBeenCalledTimes(1);
    runDbTableTool.mockResolvedValue({ names: { "2": "Third" }, hasVanillaTexts: true });
    await flush(600);
    expect(runDbTableTool).toHaveBeenCalledTimes(2);
    expect(result.current.getCellNote!(2, 1)).toBe("Third");
  });

  it("drops an answer for a table that is no longer open", async () => {
    let answer = (_value: unknown) => {};
    runDbTableTool.mockImplementationOnce(() => new Promise((resolve) => (answer = resolve)));
    const { result, flush, rerender } = renderTools(makeContext(["a"]));
    fireEvent.click(screen.getByText("Show names"));
    await flush(0);
    runDbTableTool.mockRejectedValue(new Error("no such file"));
    rerender(makeContext(["a"], { packedFilePath: "db\\units_tables\\b" }));
    await act(async () => answer({ names: { "0": "Wrong" }, hasVanillaTexts: true }));
    expect(result.current.getCellNote).toBeUndefined();
    await flush(0);
    expect(screen.getByText("Could not load the names: no such file")).toBeTruthy();
  });

  it("can be switched on in a table without localised fields, and says that it has none", async () => {
    const context = makeContext(["a"]);
    const { flush, store } = renderTools({ ...context, schema: { ...context.schema, localised_fields: [] } });
    expect(screen.getByText("This table has no localised names")).toBeTruthy();
    fireEvent.click(screen.getByRole("checkbox", { name: /Show names/ }));
    await flush(1000);
    expect(store.getState().app.isViewerShowingNames).toBe(true);
    expect((screen.getByRole("checkbox", { name: /Show names/ }) as HTMLInputElement).checked).toBe(true);
    expect(runDbTableTool).not.toHaveBeenCalled();
  });
});
