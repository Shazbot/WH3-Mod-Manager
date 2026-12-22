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
  // The bundled schema files (Electron passes its own folder as a platform fact; the seam reads this).
  process.env.WHMM_SCHEMA_DIR ??= `${process.cwd()}/schema`;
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

/**
 * Copies the app state a test wrote to `appData` (game, language, the English option, the game folders and the vanilla pack
 * names) into the Rust app state, booting it on first use: since T3a the feature captures, the index requests and the cache
 * ensures read their game and folders from Rust, not from the TypeScript mirror. Call it after the test set `appData`
 * (again after it changed it), with the folder `app.getPath("userData")` answers.
 */
export const syncRustAppState = async (userDataDir: string) => {
  // Without the addon there is no Rust state (the feature code throws the native-addon error on its own).
  if (!(await import("../../src/native/loader")).getNativeBinding()) return;
  process.env.WHMM_TEST_STATE = "1";
  process.env.WHMM_SCHEMA_DIR ??= `${process.cwd()}/schema`;
  const [{ createMainCommands }, { default: appData }] = await Promise.all([
    import("../../src/backend/main"),
    import("../../src/appData"),
  ]);
  await createMainCommands().appTestBoot({
    userDataDir,
    fieldsJson: JSON.stringify({
      currentGame: appData.currentGame,
      currentLanguage: appData.currentLanguage ?? null,
      isUsingEnglishLocalizations: !!appData.isUsingEnglishLocalizations,
      gamesToGameFolderPaths: appData.gamesToGameFolderPaths,
      skillTreesDisplayMode: appData.skillTreesDisplayMode,
      allVanillaPackNames: [...appData.allVanillaPackNames],
      moddersPrefix: appData.moddersPrefix,
    }),
  });
};
