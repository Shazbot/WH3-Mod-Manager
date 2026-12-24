/**
 * The renderer and its types (type-only imports included) reach no main-process or Electron-only module.
 */
const base = require("./.dependency-cruiser.renderer.cjs");
module.exports = {
  forbidden: [
    ...base.forbidden,
    {
      name: "renderer-types-no-main",
      severity: "error",
      from: {},
      to: {
        path: "^node_modules/electron|^electron|^src/(preload|appData|mainWindows|index|appBridge|appStateBridge|appStateEvents|appStateSync|ipcMainListeners|gameLogIpc|steamWorker|packFileSerializer|packsDataLoader)\\.ts$|^src/native/|^src/backend/main\\.ts$|^src/utility/(workshopModStaging|compactPackIndex)\\.ts$|^src/vanilla(DbCache|LocCache|PackIndex)/(progress|main|store)\\.ts$",
      },
    },
  ],
  options: { ...base.options, tsPreCompilationDeps: true },
};
