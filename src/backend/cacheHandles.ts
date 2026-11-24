// Main process only (see `renderer-no-main-backend` in .dependency-cruiser.renderer.cjs).
//
// The Rust backend keeps the vanilla DB cache (`WDBC`) and loc cache (`WLCC`) files open in its reader registry.
// Windows refuses to rename a file over one that has an open handle, so whoever publishes a rebuilt cache (or removes
// a corrupt one) must have the backend drop its handle first (`vanilla_cache_close`). This module holds the one
// backend of the process, set by `getMainBackend`, so the stores can do that without importing Electron.
import type { NativeBackendHandle } from "../native/loader";

let activeBackend: Pick<NativeBackendHandle, "command"> | undefined;

/** Called when the process's backend is created. Until then no reader exists, so nothing needs releasing. */
export const setCacheHandleBackend = (backend: Pick<NativeBackendHandle, "command"> | undefined): void => {
  activeBackend = backend;
};

/** Makes the backend close its reader of `cachePath`. Never throws: without a backend there is nothing open. */
export const releaseBackendCacheHandle = async (cachePath: string): Promise<void> => {
  if (!activeBackend) return;
  try {
    await activeBackend.command("vanilla_cache_close", JSON.stringify({ path: cachePath }), null);
  } catch (error) {
    console.warn(`could not release the backend's handle on ${cachePath}:`, error);
  }
};
