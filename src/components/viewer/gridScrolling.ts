/** AG Grid 36 uses one viewport for both axes, including pinned columns. */
export const getGridViewport = (gridRoot: HTMLElement): HTMLElement | null =>
  gridRoot.querySelector<HTMLElement>(".ag-grid-viewport");

export const scrollGridBy = (gridRoot: HTMLElement, deltaX: number, deltaY: number): boolean => {
  const viewport = getGridViewport(gridRoot);
  if (!viewport) return false;

  const previousLeft = viewport.scrollLeft;
  const previousTop = viewport.scrollTop;
  viewport.scrollLeft = Math.min(
    Math.max(0, viewport.scrollWidth - viewport.clientWidth),
    Math.max(0, previousLeft + deltaX),
  );
  viewport.scrollTop = Math.min(
    Math.max(0, viewport.scrollHeight - viewport.clientHeight),
    Math.max(0, previousTop + deltaY),
  );
  // AG Grid synchronises its scrollbar controls from the viewport's native scroll event.
  return viewport.scrollLeft !== previousLeft || viewport.scrollTop !== previousTop;
};

/**
 * Tells the stylesheet how far an open cell editor can reach: from the pinned columns, or the grid's edge for a cell that
 * is pinned itself, to the right edge of the grid. See `.ag-cell-edit-wrapper` in index.css.
 */
export const updateCellEditorSpace = (
  gridRoot: HTMLElement,
  cell: HTMLElement | null = gridRoot.querySelector<HTMLElement>(".ag-cell-inline-editing"),
): void => {
  const viewport = getGridViewport(gridRoot);
  if (!viewport || !cell) return;

  const cellRect = cell.getBoundingClientRect();
  const viewportLeft = viewport.getBoundingClientRect().left;
  const pinnedCells = cell.closest(".ag-row")?.querySelector(".ag-grid-pinned-left-cells");
  const left = pinnedCells && !pinnedCells.contains(cell) ? pinnedCells.getBoundingClientRect().right : viewportLeft;
  const right = viewportLeft + viewport.clientWidth;
  gridRoot.style.setProperty("--pack-table-editor-space-left", `${Math.max(0, cellRect.left - left)}px`);
  gridRoot.style.setProperty("--pack-table-editor-space-right", `${Math.max(cellRect.width, right - cellRect.left)}px`);
  gridRoot.style.setProperty("--pack-table-editor-cell-width", `${cellRect.width}px`);
};
