export const VIEWER_TABLE_TEXT_SIZE_MIN = 12;
export const VIEWER_TABLE_TEXT_SIZE_MAX = 18;
export const VIEWER_TABLE_TEXT_SIZE_DEFAULT = 14;

/** A whole pixel size in range, whatever an old or hand-edited config holds. */
export const clampViewerTableTextSize = (value: unknown): number => {
  if (typeof value !== "number" || !Number.isFinite(value)) return VIEWER_TABLE_TEXT_SIZE_DEFAULT;
  return Math.min(VIEWER_TABLE_TEXT_SIZE_MAX, Math.max(VIEWER_TABLE_TEXT_SIZE_MIN, Math.round(value)));
};

/**
 * Keeps one window's copy of the DB viewer table options in step with the backend, as the Skills view options are.
 *
 * Nothing is sent before the backend has sent its values, so a window that has only the defaults cannot overwrite the
 * saved ones.
 */
export const createViewerTableOptionsSync = (send: (options: ViewerTableOptions) => void) => {
  let lastKnown: ViewerTableOptions | undefined;

  return {
    /** Call with what the backend sent, before putting it in the store. */
    receive(options: ViewerTableOptions) {
      lastKnown = options;
    },
    /** Call on every store change. */
    sync(state: ViewerTableOptions) {
      if (!lastKnown) return;
      if (
        lastKnown.isViewerKeyColumnFirst === state.isViewerKeyColumnFirst &&
        lastKnown.isViewerKeyColumnPinned === state.isViewerKeyColumnPinned &&
        lastKnown.isViewerShowingNames === state.isViewerShowingNames &&
        lastKnown.viewerTableTextSize === state.viewerTableTextSize
      ) {
        return;
      }
      lastKnown = {
        isViewerKeyColumnFirst: state.isViewerKeyColumnFirst,
        isViewerKeyColumnPinned: state.isViewerKeyColumnPinned,
        isViewerShowingNames: state.isViewerShowingNames,
        viewerTableTextSize: state.viewerTableTextSize,
      };
      send(lastKnown);
    },
  };
};
