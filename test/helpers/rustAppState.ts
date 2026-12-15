// Boots the Rust app state for the integration tests that drive game switches, folder dialogs and custom mod sources
// through the registered Electron listeners. Call it AFTER the test's `vi.resetModules()` (it imports the modules of the
// current registry), BEFORE `registerIpcMainListeners`, and register the app channels afterwards with
// `registerAppChannels` (the same `ipcMain` mock records them). `WHMM_TEST_STATE=1` switches the seam `app_test_boot` on;
// the app never sets it.
export interface RustAppStateOptions {
  userDataDir: string;
  /** Mirrored fields to start from (`appData` names). */
  fields: Record<string, unknown>;
  /** The main window `forwardBackendEvent` sends window events to. */
  mainWindow?: unknown;
}

export const bootRustAppState = async (options: RustAppStateOptions) => {
  process.env.WHMM_TEST_STATE = "1";
  const [{ createMainCommands }, { wireAppStateEvents }, { applyAppStateDeltaJson }, { windows }] = await Promise.all([
    import("../../src/backend/main"),
    import("../../src/appStateEvents"),
    import("../../src/appStateMirror"),
    import("../../src/mainWindows"),
  ]);
  wireAppStateEvents();
  if (options.mainWindow) windows.mainWindow = options.mainWindow as never;
  const snapshot = await createMainCommands().appTestBoot({
    userDataDir: options.userDataDir,
    fieldsJson: JSON.stringify(options.fields),
  });
  applyAppStateDeltaJson(snapshot);
};

/** Registers the Rust-backed channels on the test's `ipcMain` mock. */
export const registerAppChannelsForTest = async () => {
  const { registerAppChannels } = await import("../../src/appBridge");
  registerAppChannels();
};
