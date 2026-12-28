import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { AllCommunityModule, ModuleRegistry, type ColDef } from "ag-grid-community";
import { AgGridReact } from "ag-grid-react";
import { useMemo } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { useReferencePicker } from "../src/components/viewer/tableFeatures/useReferencePicker";
import type { TableFeatureContext } from "../src/components/viewer/tableFeatures/types";
import type { ReferenceKeysResult } from "../src/dbTableTools/keys";

ModuleRegistry.registerModules([AllCommunityModule]);

const KEYS: ReferenceKeysResult = {
  keys: ["arrow", "axe", "bow", "mod_axe"],
  names: ["", "Great Axe", "", ""],
  packs: [{ label: "Axe mod", origin: "enabledMod" }],
  sources: { "3": 0 },
  complete: true,
};
const runDbTableTool = vi.fn(async (): Promise<ReferenceKeysResult> => KEYS);

const context = {
  packPath: "K:\\my.pack",
  packFile: {},
  canEdit: true,
  localized: {},
  schema: {
    fields: [
      { is_reference: ["weapons_tables", "key"] },
      { is_reference: null },
      { is_reference: ["ids_tables", "id"] },
    ],
  },
  prepared: { columns: [{ type: "text" }, { type: "text" }, { type: "numeric" }] },
} as unknown as TableFeatureContext;

const rows = [{ weapon: "bow", other: "x" }];
const values: string[] = [];

const Grid = () => {
  const { getCellEditor } = useReferencePicker(context);
  const columnDefs = useMemo<ColDef[]>(
    () => [
      { field: "weapon", editable: true, cellEditorSelector: () => getCellEditor?.(0) },
      { field: "other", editable: true, cellEditorSelector: () => getCellEditor?.(1) },
    ],
    [getCellEditor],
  );
  return (
    <div style={{ width: 600, height: 300 }}>
      <AgGridReact
        theme="legacy"
        rowData={rows.map((row) => ({ ...row }))}
        columnDefs={columnDefs}
        onCellValueChanged={(event) => values.push(event.newValue)}
      />
    </div>
  );
};

const cell = () => document.querySelector<HTMLElement>('.ag-cell[col-id="weapon"]')!;
const input = () => screen.queryByRole<HTMLInputElement>("combobox");
const optionTexts = () => screen.queryAllByRole("option").map((option) => option.textContent);

/** Opens the cell's editor with a key press, as the keyboard does. */
const openWith = async (key: string) => {
  render(<Grid />);
  await waitFor(() => expect(cell()).not.toBeNull());
  act(() => cell().focus());
  fireEvent.keyDown(cell(), { key });
  await waitFor(() => expect(input()).not.toBeNull());
  return input()!;
};

describe("the reference picker", () => {
  beforeEach(() => {
    values.length = 0;
    runDbTableTool.mockReset().mockResolvedValue(KEYS);
    window.api = { runDbTableTool } as unknown as NonNullable<Window["api"]>;
  });

  it("selects the current value and lists the keys from there on", async () => {
    const element = await openWith("F2");
    expect(element.value).toBe("bow");
    expect(document.activeElement).toBe(element);
    await waitFor(() => expect(optionTexts()).toEqual(["bow", "mod_axeAxe mod"]));
    expect(runDbTableTool).toHaveBeenCalledWith("referenceKeys", "K:\\my.pack", {
      table: "weapons_tables",
      column: "key",
    });
  });

  it("starts with the typed character and takes free text on Enter, with a warning", async () => {
    const element = await openWith("a");
    expect(element.value).toBe("a");
    await waitFor(() => expect(optionTexts()).toEqual(["arrow", "axeGreat Axe", "mod_axeAxe mod"]));
    fireEvent.change(element, { target: { value: "axe" } });
    expect(screen.queryByText("Not found in weapons_tables")).toBeNull();
    fireEvent.change(element, { target: { value: "" } });
    expect(screen.queryByText("Not found in weapons_tables")).toBeNull();
    fireEvent.change(element, { target: { value: "axxe" } });
    expect(screen.getByText("Not found in weapons_tables")).toBeTruthy();
    fireEvent.keyDown(element, { key: "Enter" });
    await waitFor(() => expect(input()).toBeNull());
    expect(values).toEqual(["axxe"]);
  });

  it("takes the character that opened the cell when Enter follows at once", async () => {
    fireEvent.keyDown(await openWith("a"), { key: "Enter" });
    await waitFor(() => expect(values).toEqual(["a"]));
  });

  it("takes the highlighted key, and the typed text again after moving back up", async () => {
    const element = await openWith("a");
    await waitFor(() => expect(optionTexts()).toHaveLength(3));
    fireEvent.keyDown(element, { key: "ArrowDown" });
    fireEvent.keyDown(element, { key: "ArrowDown" });
    expect(screen.getByRole("option", { selected: true }).textContent).toBe("axeGreat Axe");
    fireEvent.keyDown(element, { key: "ArrowUp" });
    fireEvent.keyDown(element, { key: "ArrowUp" });
    expect(screen.queryByRole("option", { selected: true })).toBeNull();
    fireEvent.keyDown(element, { key: "ArrowDown" });
    fireEvent.keyDown(element, { key: "Enter" });
    await waitFor(() => expect(values).toEqual(["arrow"]));
  });

  it("accepts with Tab and moves to the next cell", async () => {
    const element = await openWith("a");
    await waitFor(() => expect(optionTexts()).toHaveLength(3));
    fireEvent.keyDown(element, { key: "ArrowDown" });
    fireEvent.keyDown(element, { key: "Tab" });
    await waitFor(() => expect(values).toEqual(["arrow"]));
    await waitFor(() => expect(document.activeElement?.closest(".ag-cell")?.getAttribute("col-id")).toBe("other"));
    expect(input()).toBeNull();
  });

  it("changes nothing on Escape", async () => {
    const element = await openWith("a");
    await waitFor(() => expect(optionTexts()).toHaveLength(3));
    fireEvent.keyDown(element, { key: "ArrowDown" });
    fireEvent.keyDown(element, { key: "Escape" });
    await waitFor(() => expect(input()).toBeNull());
    expect(values).toEqual([]);
    expect(cell().textContent).toBe("bow");
  });

  it("commits a clicked key without losing the focus to the list", async () => {
    const element = await openWith("a");
    const option = await screen.findByText("Great Axe");
    expect(fireEvent.mouseDown(option)).toBe(false);
    expect(document.activeElement).toBe(element);
    fireEvent.click(option);
    await waitFor(() => expect(values).toEqual(["axe"]));
    expect(input()).toBeNull();
  });

  it("stays a text field when the keys cannot be loaded, and does not call anything missing", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    runDbTableTool.mockRejectedValue(new Error("no"));
    const element = await openWith("q");
    await screen.findByText("Could not load the keys of weapons_tables");
    expect(screen.queryByText("Not found in weapons_tables")).toBeNull();
    fireEvent.keyDown(element, { key: "Enter" });
    await waitFor(() => expect(values).toEqual(["q"]));
  });

  it("does not warn when some of the table could not be read", async () => {
    runDbTableTool.mockResolvedValue({ ...KEYS, complete: false });
    await openWith("q");
    await waitFor(() => expect(screen.queryByText("Loading keys...")).toBeNull());
    expect(screen.queryByText("Not found in weapons_tables")).toBeNull();
  });

  it("offers an editor for text reference columns of an editable table only", () => {
    const seen: boolean[][] = [];
    const Probe = ({ canEdit }: { canEdit: boolean }) => {
      const { getCellEditor } = useReferencePicker(canEdit ? context : { ...context, canEdit });
      seen.push([0, 1, 2].map((col) => !!getCellEditor?.(col)));
      return null;
    };
    render(<Probe canEdit />);
    render(<Probe canEdit={false} />);
    expect(seen).toEqual([
      [true, false, false],
      [false, false, false],
    ]);
  });
});
