// No Electron import: modules that change `appData` call this without loading the control server.
let listener: (() => void) | undefined;

export const setAppControlStateListener = (next: (() => void) | undefined) => {
  listener = next;
};

/** Call after changing anything the control server reports (game, game folder, enabled mods, running flag, control switch). */
export const notifyAppControlStateChanged = () => listener?.();
