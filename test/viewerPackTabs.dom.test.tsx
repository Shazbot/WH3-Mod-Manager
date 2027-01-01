import React from "react";
import { configureStore } from "@reduxjs/toolkit";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { Provider } from "react-redux";
import { afterEach, describe, expect, it, vi } from "vitest";

import appReducer, {
  requestOpenPackTab,
  selectDBTable,
  selectFlowFile,
  setPacksData,
  setUnsavedPacksData,
} from "../src/appSlice";
import initialState from "../src/initialAppState";
import LocalizationContext from "../src/localizationContext";
import ModsViewer from "../src/components/viewer/ModsViewer";
import type { GoToReferenceRequest } from "../src/components/viewer/PackTablesTableView";
import type { PackedFile } from "../src/packFileTypes";

vi.mock("../src/components/viewer/PackTablesTreeView", () => {
  const MockPackTablesTreeView = React.forwardRef<any, any>((props, ref) => {
    React.useImperativeHandle(ref, () => ({ openNewFlowDialog: vi.fn() }), []);
    return (
      <div data-testid={`tree-${props.packPath}`}>
        <span data-testid={`tree-filter-${props.packPath}`}>{props.tableFilter}</span>
        <button
          type="button"
          data-testid={`open-table-${props.packPath}`}
          onClick={() =>
            props.onOpenDBTable({
              packPath: props.packPath,
              dbName: "units_tables",
              dbSubname: "data__",
            })
          }
        >
          Open table {props.packPath}
        </button>
        <button
          type="button"
          data-testid={`open-new-table-${props.packPath}`}
          onClick={() =>
            props.onOpenDBTable(
              {
                packPath: props.packPath,
                dbName: "new_units_tables",
                dbSubname: "data__",
              },
              { forceNewTab: true },
            )
          }
        >
          Open new table {props.packPath}
        </button>
        <button
          type="button"
          data-testid={`open-third-table-${props.packPath}`}
          onClick={() =>
            props.onOpenDBTable(
              {
                packPath: props.packPath,
                dbName: "third_units_tables",
                dbSubname: "data__",
              },
              { forceNewTab: true },
            )
          }
        >
          Open third table {props.packPath}
        </button>
        {props.onCopyInto && props.otherOpenPacks?.[0] && (
          <>
            <button
              type="button"
              data-testid={`copy-file-${props.packPath}`}
              onClick={() =>
                props.onCopyInto(
                  {
                    packPath: props.packPath,
                    filePath: "scripts\\same.lua",
                    kind: "file",
                  },
                  props.otherOpenPacks[0].packPath,
                  true,
                )
              }
            >
              Copy file {props.packPath}
            </button>
            <button
              type="button"
              data-testid={`copy-table-${props.packPath}`}
              onClick={() =>
                props.onCopyInto(
                  {
                    packPath: props.packPath,
                    filePath: "db\\units_tables\\data__",
                    kind: "db",
                    dbSelection: {
                      packPath: props.packPath,
                      dbName: "units_tables",
                      dbSubname: "data__",
                    },
                  },
                  props.otherOpenPacks[0].packPath,
                  true,
                )
              }
            >
              Copy table {props.packPath}
            </button>
          </>
        )}
      </div>
    );
  });
  MockPackTablesTreeView.displayName = "MockPackTablesTreeView";
  return { default: MockPackTablesTreeView };
});

vi.mock("../src/components/viewer/PackTablesTableView", () => ({
  default: (props: {
    isActive: boolean;
    onOpenTableRow: (row: { packPath: string; filePath: string; rowIndex: number }) => void;
    onGoToReference: (request: GoToReferenceRequest) => void;
  }) =>
    props.isActive ? (
      <div data-testid="table-view">
        table
        <button
          type="button"
          onClick={() =>
            props.onOpenTableRow({
              packPath: "A:\\mods\\result.pack",
              filePath: "db\\units_tables\\data__",
              rowIndex: 3,
            })
          }
        >
          Open result row
        </button>
        <button
          type="button"
          onClick={() =>
            props.onGoToReference({
              sourcePackPath: "A:\\mods\\source.pack",
              sourceDBFolder: "db",
              sourceDBSubname: "data__",
              targetTableName: "land_units_tables",
              targetColumnName: "key",
              value: "a",
            })
          }
        >
          Go to vanilla reference
        </button>
      </div>
    ) : null,
}));

vi.mock("../src/components/viewer/PackFileView", () => ({
  default: () => <div data-testid="file-view">file</div>,
}));

vi.mock("../src/components/NodeEditor", () => ({
  default: () => <div data-testid="node-editor">flow</div>,
}));

vi.mock("../src/components/viewer/DBDuplication", () => ({
  default: () => <div data-testid="db-duplication">duplication</div>,
}));

const file = (name: string): PackedFile => ({ name, file_size: 1, start_pos: -1 });

const pack = (packPath: string, packName: string): PackViewData => ({
  packName,
  packPath,
  tables: ["db\\units_tables\\data__"],
  packedFiles: {},
});

const defaultInnerHeight = window.innerHeight;

afterEach(() => {
  Object.defineProperty(window, "innerHeight", { configurable: true, value: defaultInnerHeight });
});

describe("multiple pack viewer tabs", () => {
  it("navigates table history with the mouse back and forward buttons", async () => {
    const packPath = "A:\\mods\\history.pack";
    window.api = { getPackData: vi.fn(), setViewerActivePack: vi.fn() } as unknown as NonNullable<Window["api"]>;
    const store = configureStore({
      reducer: { app: appReducer },
      preloadedState: {
        app: {
          ...initialState,
          packsData: { [packPath]: pack(packPath, "History") },
        },
      },
    });

    render(
      <Provider store={store}>
        <LocalizationContext.Provider value={{ filter: "Filter" }}>
          <ModsViewer />
        </LocalizationContext.Provider>
      </Provider>,
    );

    store.dispatch(requestOpenPackTab(packPath));
    await waitFor(() => expect(screen.getByRole("button", { name: "History" })).toBeInTheDocument());

    store.dispatch(selectDBTable({ packPath, dbName: "first_units_tables", dbSubname: "data__" }));
    await waitFor(() =>
      expect(screen.getByRole("button", { name: /^first_units_tables\/data__/ })).toBeInTheDocument(),
    );

    store.dispatch(selectDBTable({ packPath, dbName: "second_units_tables", dbSubname: "data__" }));
    await waitFor(() =>
      expect(screen.getByRole("button", { name: /^second_units_tables\/data__/ })).toBeInTheDocument(),
    );

    const root = screen.getByTestId("mods-viewer-root");
    expect(fireEvent.mouseDown(root, { button: 3 })).toBe(false);
    await waitFor(() =>
      expect(screen.getByRole("button", { name: /^first_units_tables\/data__/ })).toBeInTheDocument(),
    );

    expect(fireEvent.mouseDown(root, { button: 4 })).toBe(false);
    await waitFor(() =>
      expect(screen.getByRole("button", { name: /^second_units_tables\/data__/ })).toBeInTheDocument(),
    );
  });

  it("clears the visible and applied DB table filter together", async () => {
    const packPath = "A:\\mods\\filter.pack";
    window.api = { getPackData: vi.fn(), setViewerActivePack: vi.fn() } as unknown as NonNullable<Window["api"]>;
    const store = configureStore({
      reducer: { app: appReducer },
      preloadedState: {
        app: {
          ...initialState,
          packsData: { [packPath]: pack(packPath, "Filter") },
        },
      },
    });

    render(
      <Provider store={store}>
        <LocalizationContext.Provider value={{ filter: "Filter" }}>
          <ModsViewer />
        </LocalizationContext.Provider>
      </Provider>,
    );

    store.dispatch(requestOpenPackTab(packPath));
    const filterInput = await screen.findByPlaceholderText("Filter");
    fireEvent.change(filterInput, { target: { value: "units" } });
    await waitFor(() => expect(screen.getByTestId(`tree-filter-${packPath}`)).toHaveTextContent("units"));

    fireEvent.click(filterInput.parentElement?.querySelector("button") as HTMLButtonElement);
    expect(filterInput).toHaveValue("");
    await waitFor(() => expect(screen.getByTestId(`tree-filter-${packPath}`)).toHaveTextContent(""));
  });

  it("switches to the previous table's tab when history crosses a viewer tab", async () => {
    const user = userEvent.setup();
    const packPath = "A:\\mods\\history-tabs.pack";
    window.api = { getPackData: vi.fn(), setViewerActivePack: vi.fn() } as unknown as NonNullable<Window["api"]>;
    const store = configureStore({
      reducer: { app: appReducer },
      preloadedState: {
        app: {
          ...initialState,
          packsData: { [packPath]: pack(packPath, "History Tabs") },
        },
      },
    });

    render(
      <Provider store={store}>
        <LocalizationContext.Provider value={{ filter: "Filter" }}>
          <ModsViewer />
        </LocalizationContext.Provider>
      </Provider>,
    );

    store.dispatch(requestOpenPackTab(packPath));
    await waitFor(() => expect(screen.getByTestId(`open-table-${packPath}`)).toBeInTheDocument());
    await user.click(screen.getByTestId(`open-table-${packPath}`));
    await waitFor(() => expect(screen.getByRole("button", { name: /^units_tables\/data__/ })).toBeInTheDocument());

    await user.click(screen.getByTestId(`open-new-table-${packPath}`));
    await waitFor(() => expect(screen.getByRole("button", { name: /^new_units_tables\/data__/ })).toBeInTheDocument());

    expect(fireEvent.mouseDown(screen.getByTestId("mods-viewer-root"), { button: 3 })).toBe(false);
    await waitFor(() => expect(screen.getByRole("button", { name: /^units_tables\/data__/ })).toBeInTheDocument());
    expect(screen.getByRole("button", { name: /^units_tables\/data__/ }).parentElement).toHaveClass("bg-gray-700");
  });

  it("keeps flow tabs in the history so back returns to the table shown before them", async () => {
    const packPath = "A:\\mods\\history-flow.pack";
    window.api = { getPackData: vi.fn(), setViewerActivePack: vi.fn() } as unknown as NonNullable<Window["api"]>;
    const store = configureStore({
      reducer: { app: appReducer },
      preloadedState: {
        app: {
          ...initialState,
          packsData: { [packPath]: pack(packPath, "History Flow") },
        },
      },
    });

    render(
      <Provider store={store}>
        <LocalizationContext.Provider value={{ filter: "Filter" }}>
          <ModsViewer />
        </LocalizationContext.Provider>
      </Provider>,
    );

    store.dispatch(requestOpenPackTab(packPath));
    await waitFor(() => expect(screen.getByRole("button", { name: "History Flow" })).toBeInTheDocument());

    store.dispatch(selectDBTable({ packPath, dbName: "first_units_tables", dbSubname: "data__" }));
    await waitFor(() =>
      expect(screen.getByRole("button", { name: /^first_units_tables\/data__/ })).toBeInTheDocument(),
    );

    store.dispatch(selectDBTable({ packPath, dbName: "second_units_tables", dbSubname: "data__" }));
    await waitFor(() =>
      expect(screen.getByRole("button", { name: /^second_units_tables\/data__/ })).toBeInTheDocument(),
    );

    store.dispatch(selectFlowFile({ flowFile: "whmmflows\\history.json", packPath }));
    await waitFor(() => expect(screen.getByTestId("node-editor")).toBeInTheDocument());

    // One step back is the table the flow replaced, not the one before that.
    const root = screen.getByTestId("mods-viewer-root");
    expect(fireEvent.mouseDown(root, { button: 3 })).toBe(false);
    await waitFor(() =>
      expect(screen.getByRole("button", { name: /^second_units_tables\/data__/ })).toBeInTheDocument(),
    );
    expect(screen.queryByTestId("node-editor")).not.toBeInTheDocument();

    // And the flow is somewhere forward can reach.
    expect(fireEvent.mouseDown(root, { button: 4 })).toBe(false);
    await waitFor(() => expect(screen.getByTestId("node-editor")).toBeInTheDocument());
  });

  it("keeps a forward entry reachable after the tab it was recorded in is closed", async () => {
    const user = userEvent.setup();
    const packPath = "A:\\mods\\history-close.pack";
    window.api = { getPackData: vi.fn(), setViewerActivePack: vi.fn() } as unknown as NonNullable<Window["api"]>;
    const store = configureStore({
      reducer: { app: appReducer },
      preloadedState: {
        app: {
          ...initialState,
          packsData: { [packPath]: pack(packPath, "History Close") },
        },
      },
    });

    render(
      <Provider store={store}>
        <LocalizationContext.Provider value={{ filter: "Filter" }}>
          <ModsViewer />
        </LocalizationContext.Provider>
      </Provider>,
    );

    store.dispatch(requestOpenPackTab(packPath));
    await waitFor(() => expect(screen.getByTestId(`open-table-${packPath}`)).toBeInTheDocument());
    await user.click(screen.getByTestId(`open-table-${packPath}`));
    await waitFor(() => expect(screen.getByRole("button", { name: /^units_tables\/data__/ })).toBeInTheDocument());
    await user.click(screen.getByTestId(`open-new-table-${packPath}`));
    await waitFor(() => expect(screen.getByRole("button", { name: /^new_units_tables\/data__/ })).toBeInTheDocument());
    await user.click(screen.getByTestId(`open-third-table-${packPath}`));
    await waitFor(() =>
      expect(screen.getByRole("button", { name: /^third_units_tables\/data__/ })).toBeInTheDocument(),
    );

    const root = screen.getByTestId("mods-viewer-root");
    expect(fireEvent.mouseDown(root, { button: 3 })).toBe(false);
    await waitFor(() =>
      expect(screen.getByRole("button", { name: /^new_units_tables\/data__/ }).parentElement).toHaveClass(
        "bg-gray-700",
      ),
    );

    // Closing the tab the pointer sits on drops the view to the tab on its left, so the pointer has
    // to follow it there - parked on the entry ahead of it, forward could never reach that entry.
    await user.click(screen.getByRole("button", { name: /^Close new_units_tables\/data__/ }));
    await waitFor(() =>
      expect(screen.getByRole("button", { name: /^units_tables\/data__/ }).parentElement).toHaveClass("bg-gray-700"),
    );

    expect(fireEvent.mouseDown(root, { button: 4 })).toBe(false);
    await waitFor(() =>
      expect(screen.getByRole("button", { name: /^third_units_tables\/data__/ }).parentElement).toHaveClass(
        "bg-gray-700",
      ),
    );
  });

  it("preserves file tabs per pack, activates existing packs, and closes clean packs", async () => {
    const user = userEvent.setup();
    const packA = "A:\\mods\\a.pack";
    const packB = "B:\\mods\\b.pack";
    const getPackData = vi.fn();
    const savePackWithUnsavedFiles = vi.fn().mockResolvedValue({ success: true, savedPath: packB });
    const viewerClosedPack = vi.fn();
    window.api = {
      getPackData,
      savePackWithUnsavedFiles,
      savePackAsWithUnsavedFiles: vi.fn(),
      getDataFolder: vi.fn().mockResolvedValue("C:\\data"),
      viewerClosedPack,
      setViewerActivePack: vi.fn(),
    } as unknown as NonNullable<Window["api"]>;

    const store = configureStore({
      reducer: { app: appReducer },
      preloadedState: {
        app: {
          ...initialState,
          packsData: { [packA]: pack(packA, "A"), [packB]: pack(packB, "B") },
        },
      },
    });

    render(
      <Provider store={store}>
        <LocalizationContext.Provider value={{ filter: "Filter" }}>
          <ModsViewer />
        </LocalizationContext.Provider>
      </Provider>,
    );

    store.dispatch(requestOpenPackTab(packA));
    await waitFor(() => expect(screen.getByRole("button", { name: "A" })).toBeInTheDocument());
    fireEvent.click(screen.getByTestId(`open-table-${packA}`));
    await waitFor(() => expect(screen.getByText(/units_tables\/data__/)).toBeInTheDocument());

    store.dispatch(requestOpenPackTab(packB));
    await waitFor(() => expect(screen.getByRole("button", { name: "B" })).toBeInTheDocument());
    expect(screen.queryByText(/units_tables\/data__/)).not.toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "A" }));
    expect(screen.getByText(/units_tables\/data__/)).toBeInTheDocument();

    const getPackDataCallsBeforeReopen = getPackData.mock.calls.length;
    store.dispatch(requestOpenPackTab(packA));
    await waitFor(() => expect(screen.getByRole("button", { name: "A" })).toBeInTheDocument());
    expect(getPackData).toHaveBeenCalledTimes(getPackDataCallsBeforeReopen);

    await user.click(screen.getByRole("button", { name: "B" }));
    store.dispatch(setUnsavedPacksData({ packPath: packB, unsavedFileData: [file("db\\units_tables\\data__")] }));
    await waitFor(() => expect(screen.getByRole("button", { name: "Save Pack" })).toBeInTheDocument());
    await user.click(screen.getByRole("button", { name: "Save Pack" }));
    expect(savePackWithUnsavedFiles).toHaveBeenCalledWith(packB);

    await user.click(screen.getByRole("button", { name: "Close A" }));
    await waitFor(() => expect(store.getState().app.packsData[packA]).toBeUndefined());
    expect(viewerClosedPack).toHaveBeenCalledWith(packA);
    expect(screen.getByRole("button", { name: "B" })).toBeInTheDocument();
  });

  it("shows the pack selection state after the last pack is closed", async () => {
    const user = userEvent.setup();
    const packPath = "A:\\mods\\last-pack.pack";
    window.api = {
      viewerClosedPack: vi.fn(),
      setViewerActivePack: vi.fn(),
    } as unknown as NonNullable<Window["api"]>;
    const store = configureStore({
      reducer: { app: appReducer },
      preloadedState: {
        app: {
          ...initialState,
          packsData: { [packPath]: pack(packPath, "Last Pack") },
        },
      },
    });

    render(
      <Provider store={store}>
        <LocalizationContext.Provider value={{ filter: "Filter" }}>
          <ModsViewer />
        </LocalizationContext.Provider>
      </Provider>,
    );

    store.dispatch(requestOpenPackTab(packPath));
    await waitFor(() => expect(screen.getByRole("button", { name: "Last Pack" })).toBeInTheDocument());

    await user.click(screen.getByRole("button", { name: "Close Last Pack" }));

    await waitFor(() => expect(screen.getByText("Select a pack to view")).toBeInTheDocument());
    expect(screen.queryByText("Loading pack…")).not.toBeInTheDocument();
  });

  it("waits for confirmation before purging a dirty pack", async () => {
    const user = userEvent.setup();
    const packPath = "A:\\mods\\dirty.pack";
    const viewerClosedPack = vi.fn();
    window.api = {
      viewerClosedPack,
      setViewerActivePack: vi.fn(),
    } as unknown as NonNullable<Window["api"]>;
    const store = configureStore({
      reducer: { app: appReducer },
      preloadedState: {
        app: {
          ...initialState,
          packsData: { [packPath]: pack(packPath, "Dirty") },
          unsavedPacksData: { [packPath]: [file("whmmflows\\dirty.json")] },
        },
      },
    });

    render(
      <Provider store={store}>
        <LocalizationContext.Provider value={{ filter: "Filter" }}>
          <ModsViewer />
        </LocalizationContext.Provider>
      </Provider>,
    );
    store.dispatch(requestOpenPackTab(packPath));
    await waitFor(() => expect(screen.getByRole("button", { name: "Close Dirty" })).toBeInTheDocument());

    await user.click(screen.getByRole("button", { name: "Close Dirty" }));
    expect(screen.getByText("whmmflows\\dirty.json")).toBeInTheDocument();
    expect(store.getState().app.packsData[packPath]).toBeDefined();
    expect(viewerClosedPack).not.toHaveBeenCalled();

    await user.click(screen.getByRole("button", { name: "Discard and Close" }));
    await waitFor(() => expect(store.getState().app.packsData[packPath]).toBeUndefined());
    expect(viewerClosedPack).toHaveBeenCalledWith(packPath);
  });

  const openDirtyPacks = async (packPaths: string[]) => {
    let attemptClose: (() => void) | undefined;
    const api = {
      viewerClosedPack: vi.fn(),
      setViewerActivePack: vi.fn(),
      getDataFolder: vi.fn(async () => "K:\\data"),
      closeWindow: vi.fn(),
      guardWindowClose: vi.fn((onCloseAttempt: () => void) => {
        attemptClose = onCloseAttempt;
        return () => (attemptClose = undefined);
      }),
      savePackWithUnsavedFiles: vi.fn(async (_path: string): Promise<{ success: boolean; error?: string }> => ({
        success: true,
      })),
      savePackAsWithUnsavedFiles: vi.fn(async (_path: string) => ({ success: true, savedPath: "" })),
    };
    window.api = api as unknown as NonNullable<Window["api"]>;
    const store = configureStore({
      reducer: { app: appReducer },
      preloadedState: {
        app: {
          ...initialState,
          packsData: Object.fromEntries(packPaths.map((path) => [path, pack(path, path.split(/[\\/]/).pop()!)])),
          unsavedPacksData: Object.fromEntries(
            packPaths.map((path) => [path, [file(`whmmflows\\${path.length}.json`)]]),
          ),
        },
      },
    });
    render(
      <Provider store={store}>
        <LocalizationContext.Provider value={{ filter: "Filter" }}>
          <ModsViewer />
        </LocalizationContext.Provider>
      </Provider>,
    );
    for (const packPath of packPaths) store.dispatch(requestOpenPackTab(packPath));
    await waitFor(() =>
      expect(screen.getAllByRole("button", { name: /^Close .*pack$/ })).toHaveLength(packPaths.length),
    );
    return { api, store, closeWindow: () => act(() => attemptClose?.()), isGuarded: () => !!attemptClose };
  };

  it("saves a dirty pack before its tab closes, and keeps the tab when that fails or is cancelled", async () => {
    const user = userEvent.setup();
    const packPath = "A:\\mods\\dirty.pack";
    const { api, store } = await openDirtyPacks([packPath]);
    const isOpen = () => store.getState().app.packsData[packPath] != undefined;

    await user.click(screen.getByRole("button", { name: "Close dirty.pack" }));
    await user.click(screen.getByRole("button", { name: "Cancel" }));
    expect(screen.queryByText("Save and Close")).toBeNull();
    expect(isOpen()).toBe(true);

    api.savePackWithUnsavedFiles.mockResolvedValueOnce({ success: false, error: "disk full" });
    await user.click(screen.getByRole("button", { name: "Close dirty.pack" }));
    await user.click(screen.getByRole("button", { name: "Save and Close" }));
    expect(await screen.findByText(/disk full/)).toBeInTheDocument();
    expect(isOpen()).toBe(true);
    expect(api.viewerClosedPack).not.toHaveBeenCalled();
    await user.click(screen.getByRole("button", { name: /^OK$/i }));

    await user.click(screen.getByRole("button", { name: "Close dirty.pack" }));
    await user.click(screen.getByRole("button", { name: "Save and Close" }));
    await waitFor(() => expect(isOpen()).toBe(false));
    expect(api.savePackWithUnsavedFiles).toHaveBeenLastCalledWith(packPath);
    expect(api.closeWindow).not.toHaveBeenCalled();
  });

  it("asks before the window closes over unsaved changes, and saves every pack", async () => {
    const user = userEvent.setup();
    const paths = ["A:\\mods\\first.pack", "A:\\mods\\second.pack", "memory://new.pack"];
    const { api, closeWindow } = await openDirtyPacks(paths);

    closeWindow();
    await user.click(await screen.findByRole("button", { name: "Cancel" }));
    expect(api.closeWindow).not.toHaveBeenCalled();

    closeWindow();
    await user.click(await screen.findByRole("button", { name: "Save and Close" }));
    await waitFor(() => expect(screen.getByDisplayValue("K:\\data")).toBeInTheDocument());
    expect(api.savePackWithUnsavedFiles.mock.calls).toEqual([[paths[0]], [paths[1]]]);
    expect(api.closeWindow).not.toHaveBeenCalled();

    // The pack without a file still has to get a name and a folder.
    await user.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(api.closeWindow).toHaveBeenCalledOnce());
    expect(api.savePackAsWithUnsavedFiles.mock.calls[0][0]).toBe(paths[2]);
    expect(api.viewerClosedPack.mock.calls).toEqual(paths.map((path) => [path]));
  });

  it("discards on request when the window closes, and guards it only while there are changes", async () => {
    const user = userEvent.setup();
    const packPath = "A:\\mods\\dirty.pack";
    const { api, store, closeWindow, isGuarded } = await openDirtyPacks([packPath]);
    expect(isGuarded()).toBe(true);

    closeWindow();
    await user.click(await screen.findByRole("button", { name: "Discard and Close" }));
    expect(api.viewerClosedPack).toHaveBeenCalledWith(packPath);
    expect(api.closeWindow).toHaveBeenCalledOnce();
    expect(api.savePackWithUnsavedFiles).not.toHaveBeenCalled();

    act(() => void store.dispatch(setUnsavedPacksData({ packPath, unsavedFileData: [] })));
    expect(isGuarded()).toBe(false);
  });

  it("handles consecutive open requests as separate pack tabs", async () => {
    window.api = { setViewerActivePack: vi.fn() } as unknown as NonNullable<Window["api"]>;
    const packA = "A:\\mods\\consecutive-a.pack";
    const packB = "B:\\mods\\consecutive-b.pack";
    const store = configureStore({
      reducer: { app: appReducer },
      preloadedState: {
        app: {
          ...initialState,
          packsData: { [packA]: pack(packA, "Consecutive A"), [packB]: pack(packB, "Consecutive B") },
        },
      },
    });

    render(
      <Provider store={store}>
        <LocalizationContext.Provider value={{ filter: "Filter" }}>
          <ModsViewer />
        </LocalizationContext.Provider>
      </Provider>,
    );
    store.dispatch(requestOpenPackTab(packA));
    store.dispatch(requestOpenPackTab(packB));

    await waitFor(() => {
      expect(screen.getByRole("button", { name: "Consecutive A" })).toBeInTheDocument();
      expect(screen.getByRole("button", { name: "Consecutive B" })).toBeInTheDocument();
    });
  });

  it("opens the default main units table only once", async () => {
    const user = userEvent.setup();
    const packPath = "A:\\mods\\default-table.pack";
    const getPackData = vi.fn();
    window.api = { getPackData, setViewerActivePack: vi.fn() } as unknown as NonNullable<Window["api"]>;
    const store = configureStore({
      reducer: { app: appReducer },
      preloadedState: {
        app: {
          ...initialState,
          packsData: {
            [packPath]: {
              ...pack(packPath, "Default Table"),
              tables: ["db\\main_units_tables\\data__"],
            },
          },
        },
      },
    });

    render(
      <Provider store={store}>
        <LocalizationContext.Provider value={{ filter: "Filter" }}>
          <ModsViewer />
        </LocalizationContext.Provider>
      </Provider>,
    );

    store.dispatch(requestOpenPackTab(packPath));

    await waitFor(() => expect(screen.getAllByText(/main_units_tables\/data__/)).toHaveLength(1));
    expect(getPackData).toHaveBeenCalledTimes(1);

    await new Promise((resolve) => setTimeout(resolve, 400));
    await user.click(screen.getByRole("button", { name: /^Close main_units_tables\/data__/ }));
    await waitFor(() => expect(screen.getByText("No files open")).toBeInTheDocument());
    expect(screen.queryByRole("button", { name: /^Close main_units_tables\/data__/ })).not.toBeInTheDocument();
    expect(getPackData).toHaveBeenCalledTimes(1);
  });

  it("opens a result's table, not the default one, in a pack that was not open", async () => {
    const user = userEvent.setup();
    const sourcePath = "A:\\mods\\source.pack";
    const resultPath = "A:\\mods\\result.pack";
    const requestOpenModInViewer = vi.fn();
    window.api = {
      getPackData: vi.fn(),
      setViewerActivePack: vi.fn(),
      requestOpenModInViewer,
    } as unknown as NonNullable<Window["api"]>;
    const store = configureStore({
      reducer: { app: appReducer },
      preloadedState: { app: { ...initialState, packsData: { [sourcePath]: pack(sourcePath, "Source") } } },
    });
    render(
      <Provider store={store}>
        <LocalizationContext.Provider value={{ filter: "Filter" }}>
          <ModsViewer />
        </LocalizationContext.Provider>
      </Provider>,
    );
    store.dispatch(requestOpenPackTab(sourcePath));
    await user.click(await screen.findByTestId(`open-table-${sourcePath}`));
    await user.click(await screen.findByText("Open result row"));
    expect(requestOpenModInViewer).toHaveBeenCalledWith(resultPath, "current");

    // As the backend answers: the pack's tab first, then its content.
    store.dispatch(requestOpenPackTab(resultPath));
    await waitFor(() => expect(screen.queryByTestId("table-view")).toBeNull());
    store.dispatch(
      setPacksData([
        {
          ...pack(resultPath, "Result"),
          tables: ["db\\main_units_tables\\data__", "db\\units_tables\\data__"],
        },
      ]),
    );
    await screen.findByTestId("table-view");
    await new Promise((resolve) => setTimeout(resolve, 100));
    expect(screen.queryByText(/main_units_tables\/data__/)).toBeNull();
    expect(store.getState().app.currentDBTableSelection).toMatchObject({
      packPath: resultPath,
      dbName: "units_tables",
    });
  });

  it("opens only the referenced table in a vanilla pack that was not open", async () => {
    const user = userEvent.setup();
    const sourcePath = "A:\\mods\\source.pack";
    const vanillaPath = "A:\\mods\\db.pack";
    const requestOpenModInViewer = vi.fn();
    window.api = {
      getPackData: vi.fn(),
      setViewerActivePack: vi.fn(),
      requestOpenModInViewer,
    } as unknown as NonNullable<Window["api"]>;
    const store = configureStore({
      reducer: { app: appReducer },
      preloadedState: { app: { ...initialState, packsData: { [sourcePath]: pack(sourcePath, "Source") } } },
    });
    render(
      <Provider store={store}>
        <LocalizationContext.Provider value={{ filter: "Filter" }}>
          <ModsViewer />
        </LocalizationContext.Provider>
      </Provider>,
    );
    store.dispatch(requestOpenPackTab(sourcePath));
    await user.click(await screen.findByTestId(`open-table-${sourcePath}`));
    await user.click(await screen.findByText("Go to vanilla reference"));
    expect(requestOpenModInViewer).toHaveBeenCalledWith("db.pack", "current");

    // As the backend answers: the pack's tab first, then its content.
    store.dispatch(requestOpenPackTab(vanillaPath));
    await waitFor(() => expect(screen.queryByTestId("table-view")).toBeNull());
    store.dispatch(
      setPacksData([
        {
          ...pack(vanillaPath, "db.pack"),
          tables: ["db\\main_units_tables\\data__", "db\\land_units_tables\\data__"],
        },
      ]),
    );
    await screen.findByTestId("table-view");
    await new Promise((resolve) => setTimeout(resolve, 100));
    expect(screen.queryByText(/main_units_tables\/data__/)).toBeNull();
    expect(store.getState().app.currentDBTableSelection).toMatchObject({
      packPath: vanillaPath,
      dbName: "land_units_tables",
    });
  });

  it("offers copy path and only the save actions that apply in a tab's context menu", async () => {
    const user = userEvent.setup();
    const writeText = vi.spyOn(navigator.clipboard, "writeText").mockResolvedValue();
    const savePackWithUnsavedFiles = vi.fn(async () => ({ success: true, savedPath: "" }));
    const savePackAsWithUnsavedFiles = vi.fn(async () => ({ success: true, savedPath: "" }));
    window.api = {
      getPackData: vi.fn(),
      setViewerActivePack: vi.fn(),
      getDataFolder: vi.fn(async () => "K:\\data"),
      savePackWithUnsavedFiles,
      savePackAsWithUnsavedFiles,
    } as unknown as NonNullable<Window["api"]>;
    const dirtyPath = "A:\\mods\\dirty.pack";
    const cleanPath = "A:\\mods\\clean.pack";
    const memoryPath = "memory://new.pack";
    const store = configureStore({
      reducer: { app: appReducer },
      preloadedState: {
        app: {
          ...initialState,
          packsData: {
            [dirtyPath]: pack(dirtyPath, "Dirty"),
            [cleanPath]: pack(cleanPath, "Clean"),
            [memoryPath]: pack(memoryPath, "Memory"),
          },
        },
      },
    });
    render(
      <Provider store={store}>
        <LocalizationContext.Provider value={{ filter: "Filter" }}>
          <ModsViewer />
        </LocalizationContext.Provider>
      </Provider>,
    );
    for (const packPath of [dirtyPath, memoryPath, cleanPath]) store.dispatch(requestOpenPackTab(packPath));
    store.dispatch(setUnsavedPacksData({ packPath: dirtyPath, unsavedFileData: [file("db\\units_tables\\data__")] }));
    const packTab = (name: RegExp) => screen.findByRole("button", { name });
    const openMenu = async (name: RegExp) => {
      fireEvent.contextMenu(await packTab(name));
      return screen.queryAllByRole("menuitem").map((item) => item.textContent);
    };

    // The clean pack is the active one: the menu is about the tab that was clicked.
    expect(await openMenu(/^(• )?Dirty$/)).toEqual(["Copy path", "Save Pack", "Save As"]);
    await user.click(screen.getByRole("menuitem", { name: "Save Pack" }));
    expect(savePackWithUnsavedFiles).toHaveBeenCalledWith(dirtyPath);
    expect(screen.queryByRole("menu")).toBeNull();

    await openMenu(/^(• )?Dirty$/);
    await user.click(screen.getByRole("menuitem", { name: "Save As" }));
    await waitFor(() => expect(screen.getByDisplayValue("K:\\data")).toBeInTheDocument());
    await user.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(savePackAsWithUnsavedFiles).toHaveBeenCalled());
    expect((savePackAsWithUnsavedFiles.mock.calls as unknown[][])[0][0]).toBe(dirtyPath);

    expect(await openMenu(/^Memory$/)).toEqual([]);
    expect(await openMenu(/^Clean$/)).toEqual(["Copy path", "Save As"]);
    await user.click(screen.getByRole("menuitem", { name: "Copy path" }));
    expect(writeText).toHaveBeenLastCalledWith(cleanPath);

    await user.click(screen.getByTestId(`open-table-${cleanPath}`));
    expect(await openMenu(/^units_tables\/data__/)).toEqual(["Copy path"]);
    await user.click(screen.getByRole("menuitem", { name: "Copy path" }));
    expect(writeText).toHaveBeenLastCalledWith("db\\units_tables\\data__");

    await openMenu(/^Clean$/);
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("menu")).toBeNull();
  });

  it("offers no save actions until a pack tab is open", async () => {
    const user = userEvent.setup();
    const packPath = "A:\\mods\\savegate.pack";
    window.api = {
      getPackData: vi.fn(),
      savePackWithUnsavedFiles: vi.fn(),
      savePackAsWithUnsavedFiles: vi.fn(),
      getDataFolder: vi.fn().mockResolvedValue("C:\\data"),
      viewerClosedPack: vi.fn(),
      setViewerActivePack: vi.fn(),
    } as unknown as NonNullable<Window["api"]>;

    const store = configureStore({
      reducer: { app: appReducer },
      preloadedState: { app: { ...initialState, packsData: { [packPath]: pack(packPath, "SaveGate") } } },
    });

    render(
      <Provider store={store}>
        <LocalizationContext.Provider value={{ filter: "Filter" }}>
          <ModsViewer />
        </LocalizationContext.Provider>
      </Provider>,
    );

    // Nothing is open, so the Redux fallback pack path must not be offered up for saving.
    expect(screen.queryByRole("button", { name: "Save As" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Save Pack" })).not.toBeInTheDocument();

    store.dispatch(requestOpenPackTab(packPath));
    await waitFor(() => expect(screen.getByRole("button", { name: "Save As" })).toBeInTheDocument());

    await user.click(screen.getByRole("button", { name: "Close SaveGate" }));
    await waitFor(() => expect(screen.queryByRole("button", { name: "Save As" })).not.toBeInTheDocument());
  });

  it("starts the sidebar at 260px in a narrow window and keeps it resizable", () => {
    window.api = { getDataFolder: vi.fn().mockResolvedValue("C:\\data") } as unknown as NonNullable<Window["api"]>;
    const store = configureStore({ reducer: { app: appReducer } });

    render(
      <Provider store={store}>
        <LocalizationContext.Provider value={{}}>
          <ModsViewer />
        </LocalizationContext.Provider>
      </Provider>,
    );

    // 17% of jsdom's 1024px window is under the smallest width the sidebar starts at.
    const sidebar = screen.getByTestId("mods-viewer-root").querySelector<HTMLElement>('[style*="max-width: 100%"]')!;
    expect(sidebar.style.width).toBe("260px");
  });

  it("groups new pack and new flow under the File menu", async () => {
    const user = userEvent.setup();
    window.api = { setViewerActivePack: vi.fn() } as unknown as NonNullable<Window["api"]>;
    const packPath = "A:\\mods\\file-menu.pack";
    const store = configureStore({
      reducer: { app: appReducer },
      preloadedState: {
        app: {
          ...initialState,
          isFeaturesForModdersEnabled: true,
          packsData: { [packPath]: pack(packPath, "File Menu") },
        },
      },
    });

    render(
      <Provider store={store}>
        <LocalizationContext.Provider value={{ filter: "Filter" }}>
          <ModsViewer />
        </LocalizationContext.Provider>
      </Provider>,
    );

    const fileButton = screen.getByRole("button", { name: "File" });
    expect(screen.queryByRole("button", { name: "New Pack" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Add New Flow" })).not.toBeInTheDocument();

    await user.click(fileButton);
    expect(fileButton).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("menuitem", { name: "New Pack" })).toBeInTheDocument();
    expect(screen.getByRole("menuitem", { name: "Open Pack" })).toBeInTheDocument();
    expect(screen.getByRole("menuitem", { name: "Add New Flow" })).toBeInTheDocument();

    await user.click(screen.getByRole("menuitem", { name: "Add New Flow" }));
    expect(screen.queryByRole("menu")).not.toBeInTheDocument();

    await user.click(fileButton);
    await user.click(screen.getByRole("menuitem", { name: "New Pack" }));
    expect(screen.getByText("Create New Pack")).toBeInTheDocument();
  });

  it("opens the DB pack from the File menu and disables it once open", async () => {
    const user = userEvent.setup();
    const requestOpenModInViewer = vi.fn();
    const dbPackPath = "C:\\game\\data\\db.pack";
    window.api = {
      requestOpenModInViewer,
      setViewerActivePack: vi.fn(),
    } as unknown as NonNullable<Window["api"]>;

    const store = configureStore({
      reducer: { app: appReducer },
      preloadedState: {
        app: {
          ...initialState,
          isFeaturesForModdersEnabled: true,
          packsData: { [dbPackPath]: pack(dbPackPath, "db.pack") },
        },
      },
    });

    render(
      <Provider store={store}>
        <LocalizationContext.Provider value={{ filter: "Filter" }}>
          <ModsViewer />
        </LocalizationContext.Provider>
      </Provider>,
    );

    await user.click(screen.getByRole("button", { name: "File" }));
    const openDBPack = screen.getByRole("menuitem", { name: "open db.pack" });
    expect(openDBPack).not.toBeDisabled();
    await user.click(openDBPack);
    expect(requestOpenModInViewer).toHaveBeenCalledWith("db.pack");

    store.dispatch(requestOpenPackTab(dbPackPath));
    await waitFor(() => expect(screen.getByRole("button", { name: "db.pack" })).toBeInTheDocument());
    await user.click(screen.getByRole("button", { name: "File" }));
    expect(screen.getByRole("menuitem", { name: "open db.pack" })).toBeDisabled();
  });

  it("opens recent packs on hover, shows up to twenty non-vanilla packs, and opens the selected pack", async () => {
    const user = userEvent.setup();
    const requestOpenModInViewer = vi.fn();
    const recentPackPaths = Array.from({ length: 20 }, (_, index) => `/mods/pack-${index}.pack`);
    window.api = {
      requestOpenModInViewer,
      setViewerActivePack: vi.fn(),
    } as unknown as NonNullable<Window["api"]>;

    const store = configureStore({
      reducer: { app: appReducer },
      preloadedState: {
        app: {
          ...initialState,
          isFeaturesForModdersEnabled: true,
          recentPackPaths: [...recentPackPaths, "/game/data/db.pack"],
        },
      },
    });

    render(
      <Provider store={store}>
        <LocalizationContext.Provider value={{ filter: "Filter" }}>
          <ModsViewer />
        </LocalizationContext.Provider>
      </Provider>,
    );

    await user.click(screen.getByRole("button", { name: "File" }));
    const openRecent = screen.getByRole("menuitem", { name: "Open Recent" });
    expect(screen.queryByRole("menu", { name: "Open Recent" })).not.toBeInTheDocument();
    await user.hover(openRecent);

    expect(screen.getAllByTestId(/^recent-pack-/)).toHaveLength(20);
    expect(screen.queryByText("db.pack", { exact: true })).not.toBeInTheDocument();

    await user.hover(screen.getByRole("menuitem", { name: "New Pack" }));
    expect(screen.queryByRole("menu", { name: "Open Recent" })).not.toBeInTheDocument();

    await user.hover(openRecent);
    fireEvent.click(screen.getByRole("menuitem", { name: "pack-19.pack" }));
    expect(requestOpenModInViewer).toHaveBeenCalledWith("/mods/pack-19.pack");
    expect(screen.queryByRole("menu", { name: "Open Recent" })).not.toBeInTheDocument();
  });

  it("reserves the recent menu border and padding when limiting rows to the viewer height", async () => {
    const user = userEvent.setup();
    // Twenty 36 px rows would fit in the remaining 720 px after the bottom margin, but the menu's
    // borders and vertical padding also need 10 px, so only nineteen rows actually fit.
    Object.defineProperty(window, "innerHeight", { configurable: true, value: 728 });
    window.api = { setViewerActivePack: vi.fn() } as unknown as NonNullable<Window["api"]>;

    const store = configureStore({
      reducer: { app: appReducer },
      preloadedState: {
        app: {
          ...initialState,
          isFeaturesForModdersEnabled: true,
          recentPackPaths: Array.from({ length: 20 }, (_, index) => `/mods/pack-${index}.pack`),
        },
      },
    });

    render(
      <Provider store={store}>
        <LocalizationContext.Provider value={{ filter: "Filter" }}>
          <ModsViewer />
        </LocalizationContext.Provider>
      </Provider>,
    );

    await user.click(screen.getByRole("button", { name: "File" }));
    await user.click(screen.getByRole("menuitem", { name: "Open Recent" }));

    expect(screen.getAllByTestId(/^recent-pack-/)).toHaveLength(19);
  });

  it("asks before overwriting an existing destination file during copy", async () => {
    const user = userEvent.setup();
    const packA = "A:\\mods\\copy-source.pack";
    const packB = "B:\\mods\\copy-target.pack";
    const copyPackedFileToPack = vi
      .fn()
      .mockResolvedValueOnce({
        success: false,
        overwriteRequired: true,
        targetPackPath: packB,
        filePath: "scripts\\same.lua",
      })
      .mockResolvedValueOnce({ success: true, targetPackPath: packB, filePath: "scripts\\same.lua" });
    window.api = {
      copyPackedFileToPack,
      getPackData: vi.fn(),
      setViewerActivePack: vi.fn(),
    } as unknown as NonNullable<Window["api"]>;

    const store = configureStore({
      reducer: { app: appReducer },
      preloadedState: {
        app: {
          ...initialState,
          packsData: { [packA]: pack(packA, "Copy Source"), [packB]: pack(packB, "Copy Target") },
        },
      },
    });

    render(
      <Provider store={store}>
        <LocalizationContext.Provider value={{ filter: "Filter" }}>
          <ModsViewer />
        </LocalizationContext.Provider>
      </Provider>,
    );

    store.dispatch(requestOpenPackTab(packA));
    store.dispatch(requestOpenPackTab(packB));
    await waitFor(() => {
      expect(screen.getByRole("button", { name: "Copy Source" })).toBeInTheDocument();
      expect(screen.getByRole("button", { name: "Copy Target" })).toBeInTheDocument();
    });
    await user.click(screen.getByRole("button", { name: "Copy Source" }));
    await user.click(screen.getByTestId(`copy-file-${packA}`));

    await waitFor(() => expect(screen.getByText("File Already Exists")).toBeInTheDocument());
    expect(screen.getByText("scripts\\same.lua")).toBeInTheDocument();
    expect(copyPackedFileToPack).toHaveBeenCalledWith(packA, "scripts\\same.lua", packB, false);

    await user.click(screen.getByRole("button", { name: "Overwrite" }));
    await waitFor(() => expect(copyPackedFileToPack).toHaveBeenCalledWith(packA, "scripts\\same.lua", packB, true));
    expect(screen.queryByText("File Already Exists")).not.toBeInTheDocument();
  });

  it("opens a copy's destination pack as a tab of the same window", async () => {
    const user = userEvent.setup();
    const packA = "A:\\mods\\copy-source.pack";
    const packB = "B:\\mods\\copy-target.pack";
    const resultPath = "B:\\mods\\copy-written.pack";
    const copyPackedFileToPack = vi
      .fn()
      .mockResolvedValue({ success: true, targetPackPath: resultPath, filePath: "scripts\\same.lua" });
    const requestOpenModInViewer = vi.fn();
    window.api = {
      copyPackedFileToPack,
      requestOpenModInViewer,
      getPackData: vi.fn(),
      setViewerActivePack: vi.fn(),
    } as unknown as NonNullable<Window["api"]>;
    const store = configureStore({
      reducer: { app: appReducer },
      preloadedState: {
        app: {
          ...initialState,
          packsData: { [packA]: pack(packA, "Copy Source"), [packB]: pack(packB, "Copy Target") },
        },
      },
    });

    render(
      <Provider store={store}>
        <LocalizationContext.Provider value={{ filter: "Filter" }}>
          <ModsViewer />
        </LocalizationContext.Provider>
      </Provider>,
    );

    store.dispatch(requestOpenPackTab(packA));
    store.dispatch(requestOpenPackTab(packB));
    await waitFor(() => expect(screen.getByRole("button", { name: "Copy Target" })).toBeInTheDocument());
    await user.click(screen.getByRole("button", { name: "Copy Source" }));
    await user.click(screen.getByTestId(`copy-file-${packA}`));

    await waitFor(() => expect(requestOpenModInViewer).toHaveBeenCalledWith(resultPath, "current"));
  });

  it("offers a new table name when copying into a pack that already has the table", async () => {
    const user = userEvent.setup();
    const packA = "A:\\mods\\table-copy-source.pack";
    const packB = "B:\\mods\\table-copy-target.pack";
    const copyPackedFileToPack = vi.fn().mockResolvedValue({
      success: true,
      targetPackPath: packB,
      filePath: "db\\copied_units_tables\\data__",
    });
    window.api = {
      copyPackedFileToPack,
      getPackData: vi.fn(),
      setViewerActivePack: vi.fn(),
    } as unknown as NonNullable<Window["api"]>;

    const store = configureStore({
      reducer: { app: appReducer },
      preloadedState: {
        app: {
          ...initialState,
          packsData: { [packA]: pack(packA, "Table Copy Source"), [packB]: pack(packB, "Table Copy Target") },
        },
      },
    });

    render(
      <Provider store={store}>
        <LocalizationContext.Provider value={{ filter: "Filter" }}>
          <ModsViewer />
        </LocalizationContext.Provider>
      </Provider>,
    );

    store.dispatch(requestOpenPackTab(packA));
    store.dispatch(requestOpenPackTab(packB));
    await waitFor(() => expect(screen.getByRole("button", { name: "Table Copy Source" })).toBeInTheDocument());
    await user.click(screen.getByRole("button", { name: "Table Copy Source" }));
    await user.click(screen.getByTestId(`copy-table-${packA}`));

    expect(await screen.findByText("Table Already Exists")).toBeInTheDocument();
    const nameInput = screen.getByRole("textbox", { name: "New table name" });
    expect(nameInput).toHaveValue("units_tables");
    await user.clear(nameInput);
    await user.type(nameInput, "copied_units_tables");
    await user.click(screen.getByRole("button", { name: "Copy with New Name" }));

    await waitFor(() =>
      expect(copyPackedFileToPack).toHaveBeenCalledWith(
        packA,
        "db\\units_tables\\data__",
        packB,
        false,
        "db\\copied_units_tables\\data__",
      ),
    );
  });
});
