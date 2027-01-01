import React from "react";
import { configureStore } from "@reduxjs/toolkit";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { Provider } from "react-redux";
import { describe, expect, it, vi } from "vitest";

import appReducer, { setDeletedPackFilePaths, setUnsavedPacksData } from "../src/appSlice";
import PackTablesTreeView from "../src/components/viewer/PackTablesTreeView";
import initialState from "../src/initialAppState";
import type { PackedFile } from "../src/packFileTypes";

// jsdom has no layout engine. Keep the test viewport deterministic while retaining the important
// virtualization contract: only a bounded number of rows are handed to the DOM.
vi.mock("react-virtualized", () => {
  const AutoSizer = ({ children }: { children: (size: { height: number; width: number }) => React.ReactNode }) =>
    children({ height: 360, width: 640 });
  const List = React.forwardRef<
    { scrollToPosition: (scrollTop?: number) => void; scrollToRow: (index?: number) => void },
    {
      height: number;
      width: number;
      rowCount: number;
      rowHeight: number;
      overscanRowCount?: number;
      rowRenderer: (props: { index: number; key: string; parent: null; style: React.CSSProperties }) => React.ReactNode;
      onScroll?: (event: { scrollTop: number }) => void;
      scrollTop?: number;
    }
  >(({ height, width, rowCount, rowHeight, overscanRowCount = 0, rowRenderer, onScroll, scrollTop = 0 }, ref) => {
    const scrollElementRef = React.useRef<HTMLDivElement | null>(null);
    const [startIndex, setStartIndex] = React.useState(Math.floor(scrollTop / rowHeight));
    React.useImperativeHandle(ref, () => ({
      scrollToPosition: (nextScrollTop = 0) => {
        if (scrollElementRef.current) scrollElementRef.current.scrollTop = nextScrollTop;
        setStartIndex(Math.floor(nextScrollTop / rowHeight));
      },
      scrollToRow: (index = 0) => {
        setStartIndex(Math.max(0, Math.min(index, rowCount - 1)));
      },
    }));
    const visibleRows = Math.min(rowCount - startIndex, Math.ceil(height / rowHeight) + overscanRowCount * 2);
    return (
      <div
        data-testid="virtualized-list"
        ref={scrollElementRef}
        onScroll={(event) => {
          setStartIndex(Math.floor(event.currentTarget.scrollTop / rowHeight));
          onScroll?.({ scrollTop: event.currentTarget.scrollTop });
        }}
        style={{ height, width, overflowY: "auto" }}
      >
        {Array.from({ length: visibleRows }, (_, offset) => {
          const index = startIndex + offset;
          return rowRenderer({
            index,
            key: String(index),
            parent: null,
            style: { position: "relative", height: rowHeight, top: index * rowHeight },
          });
        })}
      </div>
    );
  });
  return { AutoSizer, List };
});

describe("pack table tree interactions", () => {
  const renderPackTree = (
    tables: string[],
    preferredTab: "db" | "files" = "db",
    extraProps: Record<string, unknown> = {},
  ) => {
    const packPath = "K:\\mods\\menu.pack";
    const store = configureStore({
      reducer: { app: appReducer },
      preloadedState: {
        app: {
          ...initialState,
          packsData: {
            [packPath]: {
              packName: "menu.pack",
              packPath,
              tables,
              packedFiles: {},
            },
          },
        },
      },
    });

    render(
      <Provider store={store}>
        <PackTablesTreeView
          packPath={packPath}
          preferredTab={preferredTab}
          tableFilter=""
          showDialog={vi.fn()}
          onOpenDBTable={vi.fn()}
          onOpenFlowFile={vi.fn()}
          onOpenPackedFile={vi.fn()}
          {...extraProps}
        />
      </Provider>,
    );

    return screen.getByTestId("pack-tables-tree");
  };

  it("expands a group label without selecting it and selects a table label", () => {
    const packPath = "K:\\mods\\example.pack";
    const store = configureStore({
      reducer: { app: appReducer },
      preloadedState: {
        app: {
          ...initialState,
          packsData: {
            [packPath]: {
              packName: "example.pack",
              packPath,
              tables: ["db\\units_tables\\first", "db\\units_tables\\second"],
              packedFiles: {},
            },
          },
        },
      },
    });

    render(
      <Provider store={store}>
        <PackTablesTreeView
          packPath={packPath}
          preferredTab="db"
          tableFilter=""
          showDialog={vi.fn()}
          onOpenDBTable={vi.fn()}
          onOpenFlowFile={vi.fn()}
          onOpenPackedFile={vi.fn()}
        />
      </Provider>,
    );

    const groupLabel = screen.getByText("units");
    const groupNode = groupLabel.closest("[role='treeitem']");
    expect(groupNode).toHaveAttribute("aria-selected", "false");
    const wasExpanded = groupNode?.getAttribute("aria-expanded");

    fireEvent.click(groupLabel);

    expect(groupNode).toHaveAttribute("aria-selected", "false");
    expect(groupNode?.getAttribute("aria-expanded")).not.toBe(wasExpanded);

    // Ensure the children are visible whichever default expansion state the library started with.
    if (!screen.queryByText("first")) fireEvent.click(groupLabel);
    const tableLabel = screen.getByText("first");
    fireEvent.click(tableLabel);

    expect(tableLabel.closest("[role='treeitem']")).toHaveAttribute("aria-selected", "true");
  });

  it("opens a file from anywhere on its row, not only from its name", async () => {
    const onOpenDBTable = vi.fn();
    renderPackTree(["db\\units_tables\\first"], "db", { onOpenDBTable });
    if (!screen.queryByText("first")) fireEvent.click(screen.getByText("units"));
    const row = screen.getByText("first").closest("[role='treeitem']")!;

    fireEvent.click(row);

    expect(row).toHaveAttribute("aria-selected", "true");
    await waitFor(() => expect(onOpenDBTable).toHaveBeenCalledTimes(1));

    fireEvent.doubleClick(row);

    expect(onOpenDBTable).toHaveBeenCalledTimes(2);
    expect(onOpenDBTable).toHaveBeenLastCalledWith(expect.anything(), { forceNewTab: true });
  });

  it("marks the node that opened the context menu", () => {
    renderPackTree(["scripts\\hello.lua"], "files");

    const folderLabel = screen.getByText("scripts");
    fireEvent.click(folderLabel);
    const fileLabel = screen.getByText("hello.lua");

    fireEvent.contextMenu(fileLabel);

    expect(fileLabel.closest("[role='treeitem']")).toHaveClass("bg-blue-700/60");
    expect(folderLabel.parentElement).not.toHaveClass("bg-blue-700/60");

    fireEvent.contextMenu(folderLabel);

    expect(folderLabel.parentElement).toHaveClass("bg-blue-700/60");
    expect(fileLabel.closest("[role='treeitem']")).not.toHaveClass("bg-blue-700/60");
  });

  it("expands a single-child folder chain from one click", () => {
    renderPackTree(["scripts\\nested\\hello.lua"], "files");

    fireEvent.click(screen.getByText("scripts"));

    expect(screen.getByText("nested")).toBeInTheDocument();
    expect(screen.getByText("hello.lua")).toBeInTheDocument();
  });

  it("shows folders before files at each tree level", () => {
    const tree = renderPackTree(
      ["root-file.lua", "folder\\z-file.lua", "folder\\a-folder\\nested.lua", "folder\\a-file.lua"],
      "files",
    );

    const labelsAtLevel = (level: string) =>
      Array.from(tree.querySelectorAll(`[role="treeitem"][aria-level="${level}"]`)).map((node) =>
        node.textContent?.trim(),
      );

    expect(labelsAtLevel("1")).toEqual(["folder", "root-file.lua"]);

    fireEvent.click(screen.getByText("folder"));

    expect(labelsAtLevel("2")).toEqual(["a-folder", "a-file.lua", "z-file.lua"]);
  });

  it("keeps the DOM bounded for a very large files tree", async () => {
    const files = Array.from({ length: 10_000 }, (_, index) => `file-${String(index).padStart(5, "0")}.lua`);
    renderPackTree(files, "files");

    expect(screen.getAllByRole("treeitem").length).toBeLessThan(40);
    expect(screen.getByText("file-00000.lua")).toBeInTheDocument();
    expect(screen.queryByText("file-09999.lua")).not.toBeInTheDocument();

    fireEvent.click(screen.getByText("file-00000.lua"));
    fireEvent.keyDown(screen.getByText("file-00000.lua").closest("[role='treeitem']")!, { key: "End" });

    await waitFor(() => expect(screen.getByText("file-09999.lua")).toBeInTheDocument());
  });

  it("keeps long tree labels on a single virtualized row", () => {
    renderPackTree(["script_workspace.code-workspace"], "files");

    // One line, ending in an ellipsis, with the whole name in the tooltip.
    const label = screen.getByText("script_workspace.code-workspace");
    expect(label).toHaveClass("truncate", "min-w-0");
    expect(label).toHaveAttribute("title", "script_workspace.code-workspace");
  });

  it("leaves the _tables ending off DB table groups only", () => {
    renderPackTree(["db\\units_tables\\data__"], "db");

    const group = screen.getByText("units");
    expect(group).toHaveAttribute("title", "units_tables");
    expect(screen.queryByText("units_tables")).not.toBeInTheDocument();
  });

  it("keeps the _tables ending in the file tree", () => {
    renderPackTree(["scripts\\my_tables\\list.lua"], "files");

    fireEvent.click(screen.getByText("scripts"));

    expect(screen.getByText("my_tables")).toBeInTheDocument();
  });

  it("keeps the indent inside the row's width, so that a long name can end in an ellipsis", () => {
    renderPackTree(["scripts\\nested\\hello.lua"], "files");
    fireEvent.click(screen.getByText("scripts"));

    const row = screen.getByText("hello.lua").closest("[role='treeitem']")!.parentElement!;
    expect(row.style.width).toBe("calc(100% - 40px)");
    expect(row.style.marginLeft).toBe("40px");
  });

  it("Ctrl-clicking a folder toggles each descendant leaf independently", () => {
    renderPackTree(["scripts\\first.lua", "scripts\\second.lua"], "files");
    fireEvent.click(screen.getByText("scripts"));
    fireEvent.click(screen.getByText("first.lua"));

    fireEvent.click(screen.getByText("scripts"), { ctrlKey: true });

    expect(screen.getByText("first.lua").closest("[role='treeitem']")).toHaveAttribute("aria-selected", "false");
    expect(screen.getByText("second.lua").closest("[role='treeitem']")).toHaveAttribute("aria-selected", "true");
  });

  it("keeps each hidden pack tree's scroll position in its own virtualized list", () => {
    const packA = "K:\\mods\\a.pack";
    const packB = "K:\\mods\\b.pack";
    const store = configureStore({
      reducer: { app: appReducer },
      preloadedState: {
        app: {
          ...initialState,
          packsData: {
            [packA]: { packName: "a.pack", packPath: packA, tables: ["a.lua"], packedFiles: {} },
            [packB]: { packName: "b.pack", packPath: packB, tables: ["b.lua"], packedFiles: {} },
          },
        },
      },
    });
    const treeProps = (packPath: string) => ({
      packPath,
      preferredTab: "files" as const,
      tableFilter: "",
      showDialog: vi.fn(),
      onOpenDBTable: vi.fn(),
      onOpenFlowFile: vi.fn(),
      onOpenPackedFile: vi.fn(),
    });
    const { rerender } = render(
      <Provider store={store}>
        <div data-testid="pack-a">
          <PackTablesTreeView {...treeProps(packA)} />
        </div>
        <div data-testid="pack-b" className="hidden">
          <PackTablesTreeView {...treeProps(packB)} />
        </div>
      </Provider>,
    );

    const listA = within(screen.getAllByTestId("pack-tree-scroll-files")[0]).getByTestId("virtualized-list");
    const listB = within(screen.getAllByTestId("pack-tree-scroll-files")[1]).getByTestId("virtualized-list");
    Object.defineProperty(listA, "scrollTop", { configurable: true, value: 123, writable: true });
    Object.defineProperty(listB, "scrollTop", { configurable: true, value: 47, writable: true });
    fireEvent.scroll(listA);
    fireEvent.scroll(listB);

    rerender(
      <Provider store={store}>
        <div data-testid="pack-a" className="hidden">
          <PackTablesTreeView {...treeProps(packA)} />
        </div>
        <div data-testid="pack-b">
          <PackTablesTreeView {...treeProps(packB)} />
        </div>
      </Provider>,
    );

    expect(listA).toHaveProperty("scrollTop", 123);
    expect(listB).toHaveProperty("scrollTop", 47);
  });

  it("keeps collapsed DB groups collapsed after deleting a file", async () => {
    const user = userEvent.setup();
    const packPath = "K:\\mods\\menu.pack";
    const deletePackedFiles = vi.fn().mockResolvedValue({
      success: true,
      removedPaths: ["db\\first_tables\\data__"],
    });
    window.api = { deletePackedFiles } as unknown as NonNullable<Window["api"]>;
    const store = configureStore({
      reducer: { app: appReducer },
      preloadedState: {
        app: {
          ...initialState,
          packsData: {
            [packPath]: {
              packName: "menu.pack",
              packPath,
              tables: ["db\\first_tables\\first", "db\\second_tables\\second"],
              packedFiles: {},
            },
          },
        },
      },
    });

    render(
      <Provider store={store}>
        <PackTablesTreeView
          packPath={packPath}
          preferredTab="db"
          tableFilter=""
          showDialog={vi.fn()}
          onOpenDBTable={vi.fn()}
          onOpenFlowFile={vi.fn()}
          onOpenPackedFile={vi.fn()}
        />
      </Provider>,
    );

    const secondGroupLabel = screen.getByText("second", { selector: '[title="second_tables"]' });
    const secondGroupNode = secondGroupLabel.closest("[role='treeitem']");
    expect(secondGroupNode).toHaveAttribute("aria-expanded", "true");
    fireEvent.click(secondGroupLabel);
    expect(secondGroupNode).toHaveAttribute("aria-expanded", "false");

    fireEvent.contextMenu(screen.getByText("first", { selector: '[title="first_tables/first"]' }));
    fireEvent.click(screen.getByRole("button", { name: "Delete file" }));
    await user.keyboard("{Enter}");

    await waitFor(() => expect(deletePackedFiles).toHaveBeenCalledWith(packPath, ["db\\first_tables\\first"]));
    store.dispatch(
      setDeletedPackFilePaths({
        packPath,
        deletedFilePaths: ["db\\first_tables\\first"],
      }),
    );

    await waitFor(() =>
      expect(screen.queryByText("first", { selector: '[title="first_tables"]' })).not.toBeInTheDocument(),
    );
    expect(
      screen.getByText("second", { selector: '[title="second_tables"]' }).closest("[role='treeitem']"),
    ).toHaveAttribute("aria-expanded", "false");
  });

  it("keeps an expanded file folder open after importing another file", async () => {
    const packPath = "K:\\mods\\menu.pack";
    const selectImportFiles = vi.fn().mockResolvedValue(["C:\\imports\\added.lua"]);
    const planPackImportFromDisk = vi.fn().mockResolvedValue({
      items: [{ diskPath: "C:\\imports\\added.lua", packedPath: "scripts\\added.lua" }],
      errors: [],
    });
    const applyPackImportFromDisk = vi.fn().mockResolvedValue({ success: true, importedCount: 1, errors: [] });
    window.api = {
      selectImportFiles,
      planPackImportFromDisk,
      applyPackImportFromDisk,
    } as unknown as NonNullable<Window["api"]>;
    const store = configureStore({
      reducer: { app: appReducer },
      preloadedState: {
        app: {
          ...initialState,
          packsData: {
            [packPath]: {
              packName: "menu.pack",
              packPath,
              tables: ["scripts\\hello.lua", "other\\base.lua"],
              packedFiles: {},
            },
          },
        },
      },
    });

    render(
      <Provider store={store}>
        <PackTablesTreeView
          packPath={packPath}
          preferredTab="files"
          tableFilter=""
          showDialog={vi.fn()}
          onOpenDBTable={vi.fn()}
          onOpenFlowFile={vi.fn()}
          onOpenPackedFile={vi.fn()}
        />
      </Provider>,
    );

    const scriptsLabel = screen.getByText("scripts");
    fireEvent.click(scriptsLabel);
    expect(scriptsLabel.closest("[role='treeitem']")).toHaveAttribute("aria-expanded", "true");

    fireEvent.contextMenu(scriptsLabel);
    fireEvent.click(screen.getByRole("button", { name: "Import" }));
    fireEvent.click(screen.getByRole("button", { name: /Import Files/ }));

    await waitFor(() => expect(applyPackImportFromDisk).toHaveBeenCalled());
    store.dispatch(
      setUnsavedPacksData({
        packPath,
        unsavedFileData: [{ name: "scripts\\added.lua" } as PackedFile],
      }),
    );

    await waitFor(() => expect(screen.getByText("added.lua")).toBeInTheDocument());
    expect(screen.getByText("scripts").closest("[role='treeitem']")).toHaveAttribute("aria-expanded", "true");
  });

  it("hides the empty DB tab and offers both creation actions in Files", () => {
    const tree = renderPackTree(["variantmeshes\\variantmeshdefinitions\\unit.variantmeshdefinition"], "db");

    expect(screen.queryByRole("button", { name: "DB Tables" })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Files" })).toBeInTheDocument();

    fireEvent.contextMenu(tree);

    expect(screen.getByRole("button", { name: "Add" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Add New Table" })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Add" }));
    expect(screen.getByRole("button", { name: "Add New Table" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Add New Flow" })).toBeInTheDocument();
  });

  it("hides the empty Files tab and offers both creation actions in DB Tables", () => {
    const tree = renderPackTree(["db\\units_tables\\data__"], "files");

    expect(screen.getByRole("button", { name: "DB Tables" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Files" })).not.toBeInTheDocument();

    fireEvent.contextMenu(tree);

    fireEvent.click(screen.getByRole("button", { name: "Add" }));
    expect(screen.getByRole("button", { name: "Add New Table" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Add New Flow" })).toBeInTheDocument();
  });

  it("hides both tabs and offers both creation actions on an empty pack", () => {
    const tree = renderPackTree([]);

    expect(screen.queryByRole("button", { name: "DB Tables" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Files" })).not.toBeInTheDocument();

    fireEvent.contextMenu(tree);

    fireEvent.click(screen.getByRole("button", { name: "Add" }));
    expect(screen.getByRole("button", { name: "Add New Table" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Add New Flow" })).toBeInTheDocument();
  });

  it("adds a new folder below the right-clicked folder", () => {
    renderPackTree(["scripts\\hello.lua"], "files");

    fireEvent.contextMenu(screen.getByText("scripts"));
    fireEvent.click(screen.getByRole("button", { name: "Add" }));
    fireEvent.click(screen.getByRole("button", { name: "Add New Folder" }));
    fireEvent.change(screen.getByRole("textbox", { name: "Folder name" }), {
      target: { value: "generated" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Create" }));

    expect(screen.getByText("generated")).toBeInTheDocument();
    expect(screen.getByText("generated").closest("[role='treeitem']")).toHaveAttribute("aria-level", "2");
  });

  it("adds a new folder at the pack root when the tree background is right-clicked", () => {
    const tree = renderPackTree([], "files");

    fireEvent.contextMenu(tree);
    fireEvent.click(screen.getByRole("button", { name: "Add" }));
    fireEvent.click(screen.getByRole("button", { name: "Add New Folder" }));
    fireEvent.change(screen.getByRole("textbox", { name: "Folder name" }), {
      target: { value: "generated" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Create" }));

    expect(screen.getByText("generated").closest("[role='treeitem']")).toHaveAttribute("aria-level", "1");
  });

  it("opens a newly created flow and reports a failed flow save", async () => {
    const saveNodeFlow = vi
      .fn()
      .mockResolvedValueOnce({ success: true, filePath: "whmmflows\\new_flow.json" })
      .mockResolvedValueOnce({ success: false, error: "disk full" });
    const onOpenFlowFile = vi.fn();
    const showDialog = vi.fn();
    window.api = { saveNodeFlow } as unknown as NonNullable<Window["api"]>;

    const tree = renderPackTree([], "files", { onOpenFlowFile, showDialog });
    fireEvent.contextMenu(tree);
    fireEvent.click(screen.getByRole("button", { name: "Add" }));
    fireEvent.click(screen.getByRole("button", { name: "Add New Flow" }));
    fireEvent.change(screen.getByPlaceholderText("Enter flow name..."), { target: { value: "new_flow.json" } });
    fireEvent.click(screen.getByRole("button", { name: "Create" }));

    await waitFor(() => expect(saveNodeFlow).toHaveBeenCalled());
    expect(onOpenFlowFile).toHaveBeenCalledWith({
      flowFile: "whmmflows\\new_flow.json",
      packPath: "K:\\mods\\menu.pack",
    });

    fireEvent.contextMenu(tree);
    fireEvent.click(screen.getByRole("button", { name: "Add" }));
    fireEvent.click(screen.getByRole("button", { name: "Add New Flow" }));
    fireEvent.change(screen.getByPlaceholderText("Enter flow name..."), { target: { value: "broken.json" } });
    fireEvent.click(screen.getByRole("button", { name: "Create" }));

    await waitFor(() =>
      expect(showDialog).toHaveBeenCalledWith(expect.stringContaining("disk full"), expect.anything()),
    );
  });

  it("offers active packs and a selectable mod catalog when copying a table", async () => {
    const copyInto = vi.fn();
    window.api = {
      getViewerPackCatalog: vi.fn().mockResolvedValue({
        success: true,
        packs: [
          {
            path: "K:\\mods\\menu.pack",
            name: "menu.pack",
            humanName: "Menu",
            isEnabled: true,
            isInData: false,
          },
          {
            path: "K:\\mods\\catalog.pack",
            name: "catalog.pack",
            humanName: "Catalog",
            isEnabled: false,
            isInData: false,
          },
          {
            path: "K:\\mods\\enabled.pack",
            name: "enabled.pack",
            humanName: "Enabled",
            isEnabled: true,
            isInData: false,
          },
        ],
      }),
    } as unknown as NonNullable<Window["api"]>;

    const tree = renderPackTree(["db\\units_tables\\data__"], "db", {
      otherOpenPacks: [{ packPath: "K:\\mods\\active.pack", label: "Active" }],
      onCopyInto: copyInto,
    });
    const tableLabel = screen.getByText("data__");

    fireEvent.contextMenu(tableLabel);
    fireEvent.click(screen.getByRole("button", { name: "Copy into" }));

    expect(screen.getByRole("button", { name: "Select Pack..." })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Active" })).toBeInTheDocument();
    expect(screen.getByRole("checkbox", { name: /open pack and copied file/i })).toBeChecked();

    fireEvent.click(screen.getByRole("button", { name: "Active" }));
    expect(copyInto).toHaveBeenCalledWith(
      {
        packPath: "K:\\mods\\menu.pack",
        filePath: "db\\units_tables\\data__",
        kind: "db",
        dbSelection: {
          packPath: "K:\\mods\\menu.pack",
          dbFolder: "db",
          dbName: "units_tables",
          dbSubname: "data__",
        },
      },
      "K:\\mods\\active.pack",
      true,
    );

    // The picker is loaded lazily and splits enabled mods from the complete mod-manager catalog.
    fireEvent.contextMenu(tableLabel);
    fireEvent.click(screen.getByRole("button", { name: "Copy into" }));
    fireEvent.click(screen.getByRole("button", { name: "Select Pack..." }));
    const enabledPicker = await waitFor(() => screen.getByRole("combobox", { name: "Enabled mods" }));
    const allModsPicker = screen.getByRole("combobox", { name: "All mods" });
    expect(enabledPicker).toHaveTextContent("Enabled (enabled.pack)");
    expect(allModsPicker).toHaveTextContent("Catalog (catalog.pack)");
    expect(screen.getByRole("option", { name: "Catalog (catalog.pack)" })).toHaveAttribute(
      "title",
      "K:\\mods\\catalog.pack",
    );
    fireEvent.change(enabledPicker, { target: { value: "K:\\mods\\enabled.pack" } });
    expect(copyInto).toHaveBeenLastCalledWith(expect.anything(), "K:\\mods\\enabled.pack", true);

    fireEvent.contextMenu(tableLabel);
    fireEvent.click(screen.getByRole("button", { name: "Copy into" }));
    fireEvent.click(screen.getByRole("button", { name: "Select Pack..." }));
    const reopenedAllModsPicker = await waitFor(() => screen.getByRole("combobox", { name: "All mods" }));
    fireEvent.change(reopenedAllModsPicker, { target: { value: "K:\\mods\\catalog.pack" } });
    expect(copyInto).toHaveBeenLastCalledWith(expect.anything(), "K:\\mods\\catalog.pack", true);

    expect(tree).toBeInTheDocument();
  });

  it("keeps the tree context menu content-sized so Copy into can open beside it", () => {
    const tree = renderPackTree(["db\\units_tables\\data__"], "db", {
      otherOpenPacks: [{ packPath: "K:\\mods\\active.pack", label: "Active" }],
      onCopyInto: vi.fn(),
    });

    fireEvent.contextMenu(screen.getByText("data__"));

    expect(screen.getByTestId("pack-tables-context-menu")).toHaveClass("w-max");
    expect(screen.getByRole("button", { name: "Copy into" })).toBeInTheDocument();
    expect(tree).toBeInTheDocument();
  });

  it("groups tree context actions into the requested submenu order", () => {
    const tree = renderPackTree(["scripts\\hello.lua"], "files", {
      otherOpenPacks: [{ packPath: "K:\\mods\\active.pack", label: "Active" }],
      onCopyInto: vi.fn(),
    });

    fireEvent.click(screen.getByText("scripts"));
    fireEvent.contextMenu(screen.getByText("hello.lua"));

    const contextMenu = screen.getByTestId("pack-tables-context-menu");
    const topLevelLabels = Array.from(contextMenu.children).map((child) => {
      const button = child.tagName === "BUTTON" ? child : child.querySelector("button");
      return button?.textContent?.replace("▶", "").trim() || "separator";
    });
    expect(topLevelLabels).toEqual([
      "Copy into",
      "Add",
      "separator",
      "Copy path",
      "separator",
      "Rename file…",
      "Move file…",
      "Delete file",
      "separator",
      "Import",
      "Export",
    ]);

    fireEvent.click(screen.getByRole("button", { name: "Add" }));
    expect(screen.getByRole("button", { name: "Add New Flow" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Import" }));
    expect(screen.getByRole("button", { name: "Import Files…" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Import Folders…" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Export" }));
    expect(screen.getByRole("button", { name: "Export Selection…" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Export Whole Pack…" })).toBeInTheDocument();
    expect(tree).toBeInTheDocument();
  });

  it("copies the selected packed-file path", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });
    const tree = renderPackTree(["scripts\\hello.lua"], "files");

    fireEvent.click(screen.getByText("scripts"));
    fireEvent.contextMenu(screen.getByText("hello.lua"));
    fireEvent.click(screen.getByRole("button", { name: "Copy path" }));

    await waitFor(() => expect(writeText).toHaveBeenCalledWith("scripts\\hello.lua"));
    expect(screen.queryByTestId("pack-tables-context-menu")).not.toBeInTheDocument();
    expect(tree).toBeInTheDocument();
  });

  it("copies the clicked folder path instead of its descendant file paths", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });
    const tree = renderPackTree(["scripts\\hello.lua"], "files");

    fireEvent.contextMenu(screen.getByText("scripts"));
    fireEvent.click(screen.getByRole("button", { name: "Copy path" }));

    await waitFor(() => expect(writeText).toHaveBeenCalledWith("scripts"));
    expect(tree).toBeInTheDocument();
  });

  it("offers the same copy action for a packed file", () => {
    const copyInto = vi.fn();
    const tree = renderPackTree(["scripts\\hello.lua"], "files", {
      otherOpenPacks: [{ packPath: "K:\\mods\\active.pack", label: "Active" }],
      onCopyInto: copyInto,
    });

    fireEvent.click(screen.getByText("scripts"));
    fireEvent.contextMenu(screen.getByText("hello.lua"));
    fireEvent.click(screen.getByRole("button", { name: "Copy into" }));
    fireEvent.click(screen.getByRole("button", { name: "Active" }));

    expect(copyInto).toHaveBeenCalledWith(
      {
        packPath: "K:\\mods\\menu.pack",
        filePath: "scripts\\hello.lua",
        kind: "file",
      },
      "K:\\mods\\active.pack",
      true,
    );
    expect(tree).toBeInTheDocument();
  });

  it("offers delete, rename, and move for a selected folder with plural labels", () => {
    renderPackTree(["scripts\\hello.lua", "scripts\\goodbye.lua"], "files");

    fireEvent.contextMenu(screen.getByText("scripts"));

    expect(screen.getByRole("button", { name: "Delete 2 files" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Rename 2 files…" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Move 2 files…" })).toBeInTheDocument();
  });

  it("expands a DB table group for pack actions", () => {
    renderPackTree(["db\\units_tables\\first", "db\\units_tables\\second"], "db");

    fireEvent.contextMenu(screen.getByText("units"));

    expect(screen.getByRole("button", { name: "Delete 2 files" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Rename 2 files…" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Move 2 files…" })).toBeInTheDocument();
  });

  it("hides delete, rename, and move for vanilla packs", () => {
    const packPath = "K:\\data.pack";
    const store = configureStore({
      reducer: { app: appReducer },
      preloadedState: {
        app: {
          ...initialState,
          packsData: {
            [packPath]: {
              packName: "data.pack",
              packPath,
              tables: ["scripts\\hello.lua"],
              packedFiles: {},
            },
          },
        },
      },
    });

    render(
      <Provider store={store}>
        <PackTablesTreeView
          packPath={packPath}
          preferredTab="files"
          tableFilter=""
          showDialog={vi.fn()}
          onOpenDBTable={vi.fn()}
          onOpenFlowFile={vi.fn()}
          onOpenPackedFile={vi.fn()}
        />
      </Provider>,
    );

    fireEvent.contextMenu(screen.getByText("scripts"));
    expect(screen.queryByRole("button", { name: /Delete/ })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Rename/ })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Move/ })).not.toBeInTheDocument();
  });

  it("shows the DB pack Files tab and loads every vanilla folder child at once", async () => {
    const packPath = "K:\\game\\data\\db.pack";
    const getVanillaPackFileTree = vi
      .fn()
      .mockResolvedValueOnce({ success: true, children: [{ path: "animation", isBranch: true }] })
      .mockResolvedValueOnce({
        success: true,
        children: [
          { path: "animation\\campaign", isBranch: true },
          { path: "animation\\campaign\\dragon.anim", isBranch: false },
          { path: "animation\\campaign\\phoenix.anim", isBranch: false },
        ],
      });
    const previousApi = window.api;
    window.api = { getVanillaPackFileTree } as unknown as NonNullable<Window["api"]>;

    const store = configureStore({
      reducer: { app: appReducer },
      preloadedState: {
        app: {
          ...initialState,
          currentGame: "wh3" as const,
          packsData: {
            [packPath]: {
              packName: "db.pack",
              packPath,
              tables: ["db\\units_tables\\data__"],
              packedFiles: {},
            },
          },
        },
      },
    });

    const view = render(
      <Provider store={store}>
        <PackTablesTreeView
          packPath={packPath}
          preferredTab="files"
          tableFilter=""
          showDialog={vi.fn()}
          onOpenDBTable={vi.fn()}
          onOpenFlowFile={vi.fn()}
          onOpenPackedFile={vi.fn()}
        />
      </Provider>,
    );

    try {
      expect(screen.getByRole("button", { name: "Files" })).toBeInTheDocument();
      await waitFor(() => expect(getVanillaPackFileTree).toHaveBeenCalledWith(packPath, ""));
      expect(await screen.findByText("animation")).toBeInTheDocument();

      fireEvent.click(screen.getByText("animation"));

      await waitFor(() => expect(getVanillaPackFileTree).toHaveBeenCalledWith(packPath, "animation"));
      expect(await screen.findByText("campaign")).toBeInTheDocument();
      const campaignNode = screen.getByText("campaign").closest('[role="treeitem"]');
      if (campaignNode?.getAttribute("aria-expanded") !== "true") fireEvent.click(screen.getByText("campaign"));
      expect(await screen.findByText("dragon.anim")).toBeInTheDocument();
      expect(await screen.findByText("phoenix.anim")).toBeInTheDocument();
      expect(screen.queryByText(/Load more files/)).not.toBeInTheDocument();
    } finally {
      view.unmount();
      window.api = previousApi;
    }
  });

  it("searches unloaded vanilla files through the index cache", async () => {
    const packPath = "K:\\game\\data\\db.pack";
    const getVanillaPackFileTree = vi.fn().mockResolvedValue({ success: true, children: [] });
    const searchVanillaPackFiles = vi.fn().mockResolvedValue({
      success: true,
      filePaths: ["audio\\wwise\\dragon.anim"],
      folderPaths: [],
      truncated: false,
    });
    const previousApi = window.api;
    window.api = { getVanillaPackFileTree, searchVanillaPackFiles } as unknown as NonNullable<Window["api"]>;

    const store = configureStore({
      reducer: { app: appReducer },
      preloadedState: {
        app: {
          ...initialState,
          currentGame: "wh3" as const,
          packsData: {
            [packPath]: {
              packName: "db.pack",
              packPath,
              tables: ["db\\units_tables\\data__"],
              packedFiles: {},
            },
          },
        },
      },
    });

    const view = render(
      <Provider store={store}>
        <PackTablesTreeView
          packPath={packPath}
          preferredTab="files"
          tableFilter="dragon"
          showDialog={vi.fn()}
          onOpenDBTable={vi.fn()}
          onOpenFlowFile={vi.fn()}
          onOpenPackedFile={vi.fn()}
        />
      </Provider>,
    );

    try {
      await waitFor(() => expect(searchVanillaPackFiles).toHaveBeenCalledWith(packPath, "dragon"));
      await waitFor(() => expect(screen.getByText("dragon.anim")).toBeInTheDocument());
      expect(screen.getByText("audio")).toBeInTheDocument();
      expect(screen.getByText("wwise")).toBeInTheDocument();
    } finally {
      view.unmount();
      window.api = previousApi;
    }
  });
});
