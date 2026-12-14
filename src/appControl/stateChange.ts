// No Electron import: modules that change `appData` call this without loading the control server.
let listener: (() => void) | undefined;
const extraListeners = new Set<() => void>();

export const setAppControlStateListener = (next: (() => void) | undefined) => {
  listener = next;
};

/** Other parts that want to know the same moments (the game poll's current game, until the game moves to Rust). */
export const addAppStateChangeListener = (next: () => void): (() => void) => {
  extraListeners.add(next);
  return () => {
    extraListeners.delete(next);
  };
};

/** Call after changing anything the control server reports (game, game folder, enabled mods, running flag, control switch). */
export const notifyAppControlStateChanged = () => {
  listener?.();
  for (const extra of [...extraListeners]) extra();
};
