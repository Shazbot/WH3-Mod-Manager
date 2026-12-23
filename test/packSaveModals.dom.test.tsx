import React from "react";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import AncillariesSaveModal from "../src/components/ancillaries/AncillariesSaveModal";
import BuildingsSaveModal from "../src/components/buildings/BuildingsSaveModal";

const PACK = "C:\\mods\\a.pack";
const taken = vi.hoisted(() => ({ names: [] as string[] }));

vi.mock("../src/hooks", () => ({
  useAppSelector: (selector: (state: { app: unknown }) => unknown) =>
    // This window has not heard of the staged file: the warning must not depend on that.
    selector({ app: { currentPreset: { mods: [{ name: "a.pack", path: PACK }] }, unsavedPacksData: {} } }),
  useAppDispatch: () => vi.fn(),
}));

vi.mock("../src/buildingsData/edits", async (original) => ({
  ...(await original<object>()),
  newRowsByTable: () => ({}),
}));
vi.mock("../src/ancillariesData/edits", async (original) => ({
  ...(await original<object>()),
  newRowsByTable: () => ({}),
}));
vi.mock("../src/buildingsData/save", async (original) => ({
  ...(await original<object>()),
  buildBuildingsFileName: (_prefix: string, existing: string[]) => {
    taken.names = [...existing];
    return "new";
  },
  buildPackedFilesFromNewRows: ({ fileName }: { fileName: string }) => ({
    files: [{ name: `db\\t\\${fileName}` }],
    skippedTables: [],
  }),
}));
vi.mock("../src/ancillariesData/save", async (original) => ({
  ...(await original<object>()),
  buildAncillariesFileName: (_prefix: string, existing: string[]) => {
    taken.names = [...existing];
    return "new";
  },
  buildPackedFilesFromNewRows: ({ fileName }: { fileName: string }) => ({
    files: [{ name: `db\\t\\${fileName}` }],
    skippedTables: [],
  }),
}));

describe.each([
  ["buildings", BuildingsSaveModal as React.ComponentType<any>, "!!!me_buildings"],
  ["ancillaries", AncillariesSaveModal as React.ComponentType<any>, "!!!me_ancillaries"],
])("the %s save", (_name, Modal, base) => {
  it("names its file around those staged in the target pack, whatever this window has heard of", async () => {
    const saveDBTableEdits = vi.fn(async () => ({ success: true }));
    window.api = {
      getDataFolder: async () => "C:\\game\\data",
      getPackFilesList: async () => [],
      getPackRowsForSave: async () => ({ fileNames: [`db\\t\\${base}`], rowsByTable: {} }),
      saveDBTableEdits,
      savePackWithUnsavedFiles: async () => ({ success: true }),
    } as never;
    render(
      <Modal state={{ order: ["row"] }} tableSchemas={{}} moddersPrefix="me" onClose={vi.fn()} onSaved={vi.fn()} />,
    );
    fireEvent.click(screen.getAllByRole("radio")[0]);
    fireEvent.click(screen.getByRole("checkbox"));
    fireEvent.click(screen.getByRole("button", { name: /^save/i }));

    await waitFor(() => expect(saveDBTableEdits).toHaveBeenCalled());
    expect((saveDBTableEdits.mock.calls[0] as unknown[])[0]).toBe(PACK);
    expect(taken.names).toContain(`db\\t\\${base}`);
  });
});
