import { newRowsByTable, type BuildingsEditState } from "./buildingsData/edits";
import { newRowsByTable as ancillaryNewRowsByTable, type AncillariesEditState } from "./ancillariesData/edits";

/** Converts renderer drafts to the immutable pending-row overlay understood by the Rust feature engines. */
export const toBuildingsPendingRows = (pendingEdits?: BuildingsEditState) => {
  if (!pendingEdits) return undefined;
  return Object.fromEntries(
    Object.entries(newRowsByTable(pendingEdits)).map(([table, rows]) => [
      table,
      rows.map((row) => ({ id: row.id, values: row.values, origin: row.origin })),
    ]),
  );
};

export const toAncillariesPendingRows = (pendingEdits?: AncillariesEditState) => {
  if (!pendingEdits) return undefined;
  return Object.fromEntries(
    Object.entries(ancillaryNewRowsByTable(pendingEdits)).map(([table, rows]) => [
      table,
      rows.map((row) => ({ id: row.id, values: row.values, origin: row.origin })),
    ]),
  );
};
