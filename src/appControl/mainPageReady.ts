type ConfigReadStore = {
  getState: () => { app: { hasConfigBeenRead: boolean } };
  subscribe: (listener: () => void) => () => void;
};

/**
 * Calls `report` once, when the main page has its first state (the config was read, or reading it failed). With or
 * without a game folder: app control readiness (`registerAppControlHandler`) waits for the mod list, this does not.
 */
export const reportMainPageReady = (store: ConfigReadStore, report: () => void) => {
  if (store.getState().app.hasConfigBeenRead) {
    report();
    return;
  }
  const unsubscribe = store.subscribe(() => {
    if (!store.getState().app.hasConfigBeenRead) return;
    unsubscribe();
    report();
  });
};
