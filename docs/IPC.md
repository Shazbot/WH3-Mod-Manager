# Main ↔ renderer IPC

This is a map of how WHMM's windows talk to the Electron main process: the mechanics, the conventions, and every channel grouped by feature. Use it to find where a feature's messages live, and to add new ones in the established style.

Counts in this document come from the source as of 2026-10-26:

- `src/preload.ts`: 239 `window.api` methods, 99 `invoke` channels, 73 `send` channels, 67 event subscriptions.
- Main process: 180 handlers (107 `handle`, 73 `on`) and 66 channels it emits to windows.

## Processes and windows

| Window      | Renderer entry             | App root           | Opened by                                        |
| ----------- | -------------------------- | ------------------ | ------------------------------------------------ |
| Main window | `src/rendererMain.ts`      | `appMain.tsx`      | `src/index.ts` (`createWindow`)                  |
| Pack viewer | `src/rendererViewer.ts`    | `appViewer.tsx`    | `requestOpenModInViewer` → `ipcMainListeners.ts` |
| Skills      | `src/rendererSkills.ts`    | `appSkills.tsx`    | `requestOpenSkillsWindow`                        |
| Tech trees  | `src/rendererTechTrees.ts` | `appTechTrees.tsx` | `requestOpenTechTreesWindow`                     |

- All four windows load the same preload (`src/preload.ts`) and run with `nodeIntegration: true` and `contextIsolation: false`.
- The main process keeps them in `windows` (`ipcMainListeners.ts`): `mainWindow`, `viewerWindow`, `skillsWindow`, `techTreesWindow`.
- Each window has **its own Redux store**. They are separate instances of `src/store.ts`, so no state is shared. Settings that every window needs (language, modder prefix, start arguments, game) are sent to each window separately. For example, a language change sends `setCurrentLanguage` to the main, skills and viewer windows.
- The pack viewer also exists as a tab inside the main window. Pack data is sent either to the main window or to the viewer window (`sendPackViewData(..., "main" | "viewer")`).

## Where the code is

| Side                 | File                                                                                                                                                                                                            |
| -------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Renderer API         | `src/preload.ts`: the `api` object, assigned with `window.api = api` (the `contextBridge` call is commented out). Typed as `window.api?: api` in `src/index.d.ts`.                                              |
| Event → Redux wiring | `src/rendererMain.ts` (55 subscriptions), plus `rendererViewer.ts`, `rendererSkills.ts`, `rendererTechTrees.ts`. Components subscribe to their own feature events, e.g. `DBDuplication.tsx`.                    |
| Main handlers        | `src/ipcMainListeners.ts` (159 handlers, all inside `registerIpcMainListeners()`), `src/wh3AssetHostIpc.ts` (10), `src/gameLogIpc.ts` (5), `src/workshopModOptimizer/visualCheckIpc.ts` (6), `src/index.ts` (4) |

## The three message kinds

| Renderer                      | Main                                                                                       | Use                                                                                                                                                                    |
| ----------------------------- | ------------------------------------------------------------------------------------------ | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `ipcRenderer.invoke(ch, ...)` | `ipcMain.handle(ch, ...)`                                                                  | Request → response (a Promise). **Use this for new work.** Most newer handlers resolve to `{ success: boolean, error?: string, ... }` rather than throwing.            |
| `ipcRenderer.send(ch, ...)`   | `ipcMain.on(ch, ...)`                                                                      | Fire-and-forget. Older features answer later with an event, e.g. `requestSaves` → `savesPopulated`, `getPackData` → `setPacksData`, `readAppConfig` → `fromAppConfig`. |
| `ipcRenderer.on(ch, cb)`      | `webContents.send(ch, ...)`, or `event.sender.send(...)` to reply to the window that asked | Main → window events. The preload exposes each as `api.<name>(callback)`.                                                                                              |

**Progress and cancel.** Long-running work starts with `invoke`, which resolves when the work finishes. Progress goes back to the requesting window with `event.sender.send`, and a separate `send` channel cancels. Examples:

- `runGlobalSearch` + `setGlobalSearchProgress` / `setGlobalSearchResults` + `cancelGlobalSearch` (backed by the Rust `global_search` backend command since S2b: the handler resolves the targets, makes the vanilla caches current, calls the command with a request id and forwards its main-only `global_search_progress` / `global_search_results` events to the asking window as these two channels; see `docs/NATIVE.md`, "S2b")
- `startCompressionAnalysis` + `compressionAnalysisProgress` + `cancelCompressionAnalysis`
- `executeDBDuplication` + `setDBDuplicationProgress` + `cancelDBDuplication`
- `startGame` + `workshopModStagingProgress` + `cancelWorkshopModStaging`

**Listener cleanup.** Twelve preload subscriptions return an unsubscribe function: `onWorkshopOptimizerBackgroundStatus`, `onWorkshopOptimizerLastRun`, `onWorkshopOptimizerRunReport`, `onVisualAssetCheckState`, the subscriptions for `workshopModStagingProgress`, `compressionAnalysisProgress`, `vanillaDbCacheBuildProgress`, `buildingsDataRebuild`, `setGlobalSearchProgress`, `setGlobalSearchResults`, `wh3AssetHostDecisionRequest` and `wh3AssetHostReset`.

All other subscriptions add a listener every time they are called and return nothing. Call those once, at module scope in a `renderer*.ts` file, never from a React effect. For a subscription a component needs, follow the twelve above and return a remover.

**Calls that skip the preload.** Because Node access is on, `src/visuals/modelPreviewApi.ts` reaches `ipcRenderer` directly through `window.require("electron")`; a static `import "electron"` would make webpack try to bundle Electron. It invokes these nine channels, which have no `window.api` method: `exportVisualsModel`, `exportVisualsModelBatch`, `exportVisualsModelAnimations`, `getVisualsModelAnimationCatalog`, `releaseVisualsModelPreview`, `reportVisualsModelPreviewTiming`, `getUnitPainterFactionMaskBindings`, `exportUnitPainterTextures`, `openUnitPainterProject`. All are handled in `wh3AssetHostIpc.ts` (see `docs/WH3_ASSET_HOST.md`). `exportVisualsModel` and `exportVisualsModelBatch` take an optional trailing `ddsTextures` boolean (main forwards it only to hosts advertising `exportModel.ddsTextures`).

## Startup handshakes

Main window:

1. `rendererMain.ts` sends `sendApiExists`. `index.ts` answers with `setIsDev`, `setStartArgs`, `setIsAdmin`, `setCanCreateSymbolicLinks`, `setSkillsViewOptions` and `setAvailableLanguages`, then starts polling whether the game is running (`setIsWH3Running`).
2. The renderer sends `readAppConfig`. Main answers `fromAppConfig` (or `failedReadingConfig`), followed by `setCurrentLanguage` and the mod-list events.
3. When `fromAppConfig` arrives, the renderer applies it with `setFromConfig` and only then subscribes to store changes. From that point, every store change calls `saveConfig` (debounced 200 ms, plus once on `beforeunload`). It also calls `readMods` when the set of enabled mods changes.
   `readAppConfig` classifies `<userData>\config.json` (`src/appConfigFunctions.ts`, helpers in `src/config/appConfigIo.ts`): `missing` (ENOENT, or an empty file as an interrupted old write leaves; only then the exe-dir copy is tried), `unreadable` (any other read error), `invalid` (not JSON or not migratable) or `ok`. `missing` is the plain first-run flow. `invalid` copies the file byte-for-byte to `config_invalid_<yyyyMMdd-HHmmss>.json` beside it (never overwriting), sends an `addToast` warning naming the copy, then also takes the first-run flow. `unreadable` (or an invalid file whose copy failed) sends the first-run flow plus an `addToast` warning naming the file and the error, and blocks every `saveConfig` write for the rest of the session; restarting after the problem is fixed loads normally.
   `saveConfig` writes go through a queue (the file work itself runs in Rust when the addon is available, in Node otherwise: `docs/NATIVE.md`, "Config file I/O (C4)"): unique temp file, fsync, rename over the target, up to 3 retries (100/300/1000 ms), the save stays pending after a failed round (one `addToast` per failure streak), and `flushAppConfigWrites` (quit) runs one round only. Before the first write of a run, an `ok` userData config is copied once to `config_backup_pre_rust.json` (never overwritten).
4. `rendererMainMounted` is a diagnostic signal only. `index.ts` logs a warning if React has not mounted within 10 s.

Secondary windows send `viewerIsReady`, `skillsAreReady` or `techTreesAreReady` once mounted. Until then, main queues their data in `appData` (e.g. `queuedViewerData`) and delivers it on the ready signal, together with schema data (`setDBNameToDBVersions`) and current settings.

## Adding a channel

1. Add the handler inside `registerIpcMainListeners()` in `src/ipcMainListeners.ts`, or in the feature's own IPC module if it has one (`wh3AssetHostIpc.ts`, `visualCheckIpc.ts`). Prefer `ipcMain.handle`.
2. Add a typed method to `api` in `src/preload.ts`. The `window.api` type follows automatically from `export type api = typeof api`.
3. For main → window events, add an `api.<name>(callback)` method that returns a remover, and send with `windows.<window>?.webContents.send(...)` or `event.sender.send(...)`.
4. Validate arguments in the handler. The renderer is not trusted to send well-formed values; see the `sanitize*` helpers in `wh3AssetHostIpc.ts`.
5. Keep channel names unique across all handler files. Electron throws if a second `handle` registers the same channel. `wh3AssetHostIpc.ts` calls `ipcMain.removeHandler` first so the module can be loaded again safely.

6. **Rust-backed features add a backend command, not a channel.** The three `backend*` channels below carry every command; define the command in `native/crates/whmm-backend` and call it with `createBackendCommands(windowTransport(window.api))` (`docs/NATIVE.md`, "Backend commands (F1)").

## Channels by feature

Legend:

- **I** = `invoke`/`handle`, **S** = `send`/`on` (renderer → main), **E** = event (main → window)
- Unmarked handlers are in `src/ipcMainListeners.ts`; others are marked †`index.ts`, ‡`wh3AssetHostIpc.ts`, §`visualCheckIpc.ts`, ¶`appControl/server.ts`, ∥`gameLogIpc.ts`

### App shell, settings, folders, updates

- **I** `getUpdateData`†, `downloadAndInstallUpdate`†, `translate`, `translateAll`, `translateAllStatic`, `openDiagnosticPath`, `selectDirectory`, `getDataFolder`
- **S** `sendApiExists`†, `rendererMainMounted`†, `readAppConfig`, `saveConfig`, `requestLanguageChange`, `requestGameChange`, `selectContentFolder`, `selectWarhammer3Folder`, `openFolderInExplorer`, `openDirectoryInExplorer`, `putPathInClipboard`, `syncIsFeaturesForModdersEnabled`, `syncModdersPrefix`, `syncTreeDisplayModes`
- **E** `handleLog`, `addToast`, `setIsDev`, `setIsAdmin`, `setCanCreateSymbolicLinks`, `setStartArgs`, `fromAppConfig`, `failedReadingConfig`, `setAvailableLanguages`, `setCurrentLanguage`, `setCurrentGame`, `setCurrentGameNaive`, `setAppFolderPaths`, `requestGameFolderPaths`, `setContentFolder`, `setWarhammer3Folder`, `setIsFeaturesForModdersEnabled`, `setModdersPrefix`, `setRecentPackPaths`

Both game-switch paths send a `setCurrentGame` object with the destination game, presets, mod metadata, and all three saved load-order rule fields. Main installs those fields before scanning the destination, and the renderer replaces its rule preferences before it resolves load order. Startup without a config sends only the game.

Each switch request is numbered when it starts. A request that finds a later one has already activated a game stops: it does not activate, scan, send `setAppFolderPaths`/`requestGameFolderPaths` or `setCurrentGame`, and answers false. A later request that cannot activate (no folders, so `requestGameFolderPaths`) does not cancel an earlier one. After its scan a request sends `setAppFolderPaths` and publishes `setCurrentGame` only if it is still the last to activate (checked again where `setCurrentGame` is sent), in the order `modsPopulated`, `setAppFolderPaths`, `setCurrentGame`. A game whose folders are found during the switch is scanned twice, as before.

### Mod list, load order, data folder, merging

- **I** `compareModsByteForByte`, `updateCustomModSources`, `getCustomModFolderStatuses`, `copyModsToNewCustomFolder`, `syncWorkshopModsToCustomFolder`
- **S** `readMods`, `getAllModData`, `getCustomizableMods`, `exportModsToClipboard`, `exportModNamesToClipboard`, `openPack`, `copyModToData`, `copyToData`, `copyToDataAsSymbolicLink`, `cleanData`, `cleanSymbolicLinksInData`, `deletePack`, `makePackBackup`, `fakeUpdatePack`
- **E** `modsPopulated`, `addMod`, `removeMod`, `setModData`, `setPackHeaderData`, `setModLoadOrderRules`, `setCurrentlyReadingMod`, `setLastModThatWasRead`, `setDataModLastChangedLocal`, `setOutdatedPackFiles`, `setOverwrittenDataPackedFiles`, `setCustomizableMods`, `importModsFromUsedMods`

Only the newest `getAllMods` run sends `modsPopulated`, `setPackHeaderData` and `setModLoadOrderRules`, and `getAllMods` resolves once the newest run has finished. `addMod`, `removeMod` and their toasts come from the live watcher set of the current game (and from the background check once the watchers are ready); events of another game's or a closed set are ignored, and a handler that started stops once the game or the data, content or custom folders change. `workshopUpdateCheck` messages of a scan are dropped after a switch to another game and still sent while a newer scan of the same game runs.

With the native addon enabled, `runModScan` sends the surviving mod paths to one main-only `pack_headers_scan` command. The watcher and launch fallback use that same command for individual headers; fresh compatibility file stamps come from one `pack_signature_stat` batch. `getCustomizableMods` sends its full sorted path set to the main-only `customizable_mods_scan` command, which validates both file stamps and requested table scope. `readMods` skips only entries whose real file stamps still match. These routes keep the existing renderer event names and payloads. Addon-off mode continues through the TypeScript cache implementation.

**Checked user-mod deletes** (`src/utility/userModDelete.ts`; `deletePack`, `unsubscribeToMod`, `forceResubscribeMods` and its queue, `cancelWorkshopRepairAndResubscribeMods`, `cleanData`, `cleanSymbolicLinksInData`, the data-link removal in `onPackDeleted`, and the `whmm_uploads_<id>` folder of `updateMod`). The renderer's `Mod` is only an identifier: `deletePack` and `updateMod` send `path`, `unsubscribeToMod`/`forceResubscribeMods` send `workshopId`. Main looks the mod up in `appData.allMods` (its own scan result) and uses its own path; an unknown mod, a mod of another game (its folder is not under the current game's roots) or an entry whose size/mtime no longer matches the file (`deletePack`) is refused with a `handleLog` line and a warning toast. Paths are compared lexically against the current game's configured roots (case-insensitive on Windows, `\\?\` and trailing separators ignored, exact parent match, roots never `realpath`ed); only the final entry is `lstat`ed and a link is removed as a link, never followed. `deletePack` removes only a `*.pack` file or link directly in `data` or `data\modding`. Unsubscribe and force resubscribe make the Steam call for any resolved mod but delete only `<contentFolder>\<numeric id>` (a non-numeric folder is left alone and logged); the resubscribe queue (`appData.modsToResubscribeTo`) holds `{workshopId, game}` and is re-resolved when replayed. `cleanData` and `cleanSymbolicLinksInData` unlink only a `*.pack` file or link directly in `data` (the latter also `data\modding`). `onPackDeleted` removes the data link of a deleted content pack only when the link points at that pack. `updateMod` requires a numeric Workshop id and builds the upload folder beside the pack main lists. The checks and removals themselves run in Rust (`mod_files.rs`, `docs/NATIVE.md` "Checked deletes (C5)") when the addon is loaded and in the Node code otherwise; main still chooses the mod and does the Steam calls, toasts and logs, and `removeDataLinkPointingAt` stays synchronous Node. `updateMod` clears the upload folder through the same command (only a folder named `whmm_uploads_<digits>`).

**Mod file actions** (`src/utility/modFileActionsNative.ts`, `mod_file_actions.rs`; see NATIVE.md "S11-1: mod file actions"). With the addon on, the file calls of `copyToData` (`mod_files_copy_many`, 4 at a time), `copyToDataAsSymbolicLink` (`mod_files_symlink`), `copyModToData` and `makePackBackup` (`mod_files_copy`, `mod_files_create_directory`), the `updateMod` upload folder (`mod_files_create_directory`, two `mod_files_hard_link`), `copyModsToNewCustomFolder` / `syncWorkshopModsToCustomFolder` (`mod_files_copy`) and the stat calls of `getCustomModFolderStatuses`, `validateCustomModFolders` and the thumbnail check (`mod_files_stat_kinds`) run in Rust; the six commands are main-only. S11-2 adds `mod_files_replace` (atomic same-volume rename over the destination) and `mod_files_remove_file` (one regular file; folders and links refused), both main-only, for the `fakeUpdatePack` move and cleanup; its backup and size steps use `mod_files_create_directory`, `mod_files_copy` and `mod_files_stat_kinds` (see NATIVE.md "S11-2"). Replies, toasts and log texts are unchanged except: `copyModToData`, `makePackBackup`, `fakeUpdatePack` and the `updateMod` thumbnail refuse a path main's own list (`appData.allMods`) does not hold (log plus warning toast `<operation> refused for <name>: <reason>`); `copyModToData` and a failed `updateMod` hard link now report like `copyToData` (`Copy to Data failed: ...` / `Upload folder failed: ...` log, one `... failed for 1 file(s).` toast) instead of an uncaught throw or an unhandled rejection. `copyModToData` is async now. `copyModsToNewCustomFolder` keeps its unchecked paths.

### Steam Workshop

- **I** `getSteamCollectionName`
- **S** `subscribeToMods`, `unsubscribeToMod`, `updateMod`, `uploadMod`, `forceModDownload`, `forceDownloadMods`, `forceResubscribeMods`, `repairOutdatedWorkshopMods`, `cancelWorkshopRepairAndResubscribeMods`, `openInSteam`, `createSteamCollection`, `importSteamCollection`
- **E** `subscribedToMods`, `workshopUpdateCheck`, `importSteamCollectionResponse`

Steam subscription timestamps are read by main while building Workshop mods. When the addon is loaded, main uses the Rust `steam_workshop_read_subscriptions` backend command; Steam path resolution and logging stay in main, and the Node VDF/filesystem reader remains the addon-off path. Legacy Workshop conversion keeps HTTP name lookup, in-flight dedupe, scanning, and watcher triggers in TypeScript, while Rust handles checked link/copy creation through `legacy_workshop_materialize`. Both file-operation commands are main-only and excluded from generic renderer `backendCommand`; this adds no renderer IPC channel.

Background Steam calls keep the existing main-process child events and renderer messages. On Windows x64, `src/steamWorker.ts` uses the `whmm-steam.exe` sidecar when its executable and adjacent `steam_api64.dll` are available; its JSONL stdout is adapted to the existing `message` event. Set `WHMM_STEAM_WORKER=node` to force the legacy Node worker. Missing artifacts and unsupported platforms use that worker too; a failed sidecar spawn is reported without retrying the operation in Node. Workshop HTTP operations remain in TypeScript.

### Game launch, Workshop staging, optimizer, visual asset check

- **I** `getWorkshopModStagingInfo`, `clearWorkshopModStaging`, `getWorkshopOptimizerCacheInfo`, `getWorkshopOptimizerBackgroundStatus`, `clearWorkshopOptimizerCache`, `getWorkshopOptimizerRunReport`, `openWorkshopOptimizerReport`, `startVisualAssetCheck`§, `getVisualAssetCheckState`§, `openVisualAssetCheckReport`§, `showVisualAssetCheckReportInFolder`§, `saveVisualAssetCheckReport`§
- **S** `startGame`, `terminateGame`, `cancelWorkshopModStaging`, `skipWorkshopModOptimization`, `updateWorkshopOptimizerBackground`, `cancelWorkshopOptimizerBackground`, `runWorkshopOptimizerBackgroundNow`, `cancelVisualAssetCheck`§
- **E** `setIsWH3Running`, `workshopModStagingProgress`, `workshopOptimizerBackgroundStatus`, `workshopOptimizerLastRun`, `workshopOptimizerRunReport`, `visualAssetCheckState`

Workshop staging keeps these channels and its TypeScript orchestration unchanged. When the Rust addon is loaded, main dispatches staging filesystem work through main-only backend commands; those commands are blocked from generic renderer `backendCommand`, so this adds no renderer IPC channel. See `docs/NATIVE.md`, “Workshop staging I/O (S6-3)”.

### CLI/MCP control pipe

- **S** `appControlReady`¶, `appControlResponse`¶
- **E** `appControlRequest`

`src/appControl/server.ts` listens on a per-user local pipe for the headless CLI and MCP (`docs/HEADLESS.md`, "Control the running app"). Main answers `status` and `stopGame` itself and forwards `listMods`, `setMods` and `launch` to the main window as `appControlRequest`. `stopGame` kills the game with `terminateGameProcess` (`src/utility/gameProcess.ts`, shared with the `terminateGame` channel), then waits for the process to go, for the running-game poll to report the exit, and for `cleanupWorkshopStagingAfterGameExit`. A launch with `restart` over a running game first forwards the launch with `validateOnly: true`, then stops the game and waits 1.5 s before the real launch. `src/appControl/rendererHandler.ts` applies them through the normal reducers (`selectPreset`, `disableAllMods`, `setAreModsEnabled`, and `setLeadingModLoadOrder` for an explicit order) and launches by sending `startGame` with the same arguments as the Play button, then replies with `appControlResponse`. The window sends `appControlReady` once the mod list is populated and the config is read; main treats the window as not ready again after a reload or crash. The `startGame` handler reports how each run ended through `src/appControl/launchOutcome.ts`, which the pipe waits on before answering a launch. On Linux `launchGame` (`src/utility/gameLaunch.ts`) tries the next launcher candidate (steam, flatpak, snap, protontricks) only when a command cannot be started at all (a `spawn` throw or `error` event such as ENOENT/EACCES); a launcher that started and exited non-zero within 1.5 s is a launch error with no further candidate, since it may already have handed the game to Steam. For Attila, Rome 2 and Shogun 2 the handler writes `steam_appid.txt` through `writeSteamAppIdFile`; a write failure shows a warning toast (and a `handleLog` line) naming the file and the error, and the launch continues. `startGame` first calls `checkGameNotRunning` (`src/utility/gameLaunch.ts`): if the running-game poll flag (`appData.isWH3Running`) is set or the process list (`findGameProcessIds`) sees the game, it logs and toasts a warning, reports `{ started: false }` through `launchOutcome` and returns before anything is written or staged. A failing process list falls back to the flag. The headless restart is unaffected: its `validateOnly` pass never reaches `startGame`, and `stopGame` waits for both the process to be gone and the poll flag to clear before the real launch. The mod list is built by `buildModListText` and written by `writeModListFile` (`src/utility/gameLaunch.ts`): `used_mods.txt` as utf8 (utf16le without BOM for Shogun 2), and if that write throws, `my_mods.txt` as utf8 for every game; extra `add_working_directory`/`mod` lines come from `buildExtraWorkingDirectoryLine`/`buildExtraModLine`. Byte goldens for every game are in `test/fixtures/launchIo/` (`WHMM_WRITE_LAUNCH_IO_GOLDENS=1` regenerates them).

The launch option pack (`<userData>/tempPacks/!!!!out.pack`: units as generals, skip intro movies, script logging, auto-start, LuaSocket loader, Mixer startpos) is written by `writeStartGamePack` (in Rust, `launch_write_option_pack`, when the addon is loaded; see `docs/NATIVE.md` "Launch option pack (C6a)"), which returns whether it wrote anything, through `writeLaunchOptionPack` (`src/launchOptionPack.ts`). The pack and its `mod` entry are added to the launch only when it was written, so a stale pack from an earlier launch is never loaded; with nothing to write the old file is left alone. A missing old file is normal. Only a lock error on it (`EBUSY`, `EPERM`, `EACCES`: the previous game still closing) is retried, up to 10 times 500 ms apart, with one "Game still closing" toast; only exhausted lock retries call `terminateCurrentGame`. Any other failure goes through `reportGameLaunchError` and the launch continues without the option pack. A native write failure keeps the Node errno `code` the retry check reads. Its output bytes are pinned by `test/optionPackGoldens.node.test.ts` and `test/fixtures/optionPack/` (addon on and off).

`startGame` writes the mod-list file (`used_mods.txt`, or `my_mods.txt` when that write fails; the launch argument names the one written) with `writeModListFile` and, for Attila, Rome 2 and Shogun 2, `steam_appid.txt` with `writeSteamAppIdFile` (both in `src/utility/gameLaunch.ts`, now `async`). Main sends ordered working-directory lines, mod names, and extra entries to `launch_write_structured_mod_list` for assembly and writing when the addon is loaded. Rust also writes `steam_appid.txt` through `launch_write_steam_appid`. Addon-off launches assemble and write both files in TypeScript. The game itself is started by `launchGame` (Rust `launch_start_process` when the addon is loaded, Node `spawn` otherwise; same early-exit rule). The running-game checks (`findGameProcessIds`, `isWindowsProcessRunning`, `terminateGameProcess` in `src/utility/gameProcess.ts`) run the same `tasklist`/`ps`/`taskkill`/`pkill` commands from Rust the same way. See `docs/NATIVE.md` "Launch I/O (C7)".

When the addon is available, launch data overwrites use main-only commands for exact-target preflight (`launch_overwrite_preflight`), row edits and encoding (`launch_encode_overwrite_rows`), and output directory setup and file cleanup (`launch_overwrite_output`). The launch handler orders those steps, reports warnings, and publishes replacement packs through the existing copy-pack writer. The main-only `launch_stage_modding_packs` command copies enabled modding-folder packs into data in launch order, restores their timestamps, and reports the first destination that is newer than its source. Main displays the existing warning and aborts the launch at that point.

`startGame` carries the saved `workshopOptimizerOptions` and current rigid compression setting with the launch settings. `updateWorkshopOptimizerBackground` refreshes the current enabled-mod snapshot and options. Timed background passes are disabled; the background optimizer runs only when explicitly requested through `runWorkshopOptimizerBackgroundNow`, while launch optimization continues to create cached results as needed.

### Save games

- **I** `getListOfPacksInSave`
- **S** `requestSaves`, `getPacksInSave`
- **E** `savesPopulated`, `packsInSave`

### Compatibility checks

- **I** `exportCompatReport`
- **S** `getCompatData` (since S1b-3a one `compat_check` backend command; progress comes from the main-only `compat_progress` event, mapped to `setPackCollisionsCheckProgress`; a failure ends with an empty `setPackCollisions` plus a toast; see `docs/NATIVE.md`)
- **E** `setPackCollisionsCheckProgress`, `setPackCollisions`

### Pack viewer: reading

- **I** `reloadPackForViewer`, `getVanillaPackFileTree`, `searchVanillaPackFiles`, `getPackFilesList`, `getViewerPackCatalog`, `readFileFromPack`, `getDBNameToDBVersions`, `getDefaultTableVersions`
- **S** `requestOpenModInViewer`, `viewerIsReady`, `viewerClosedPack`, `setViewerActivePack`, `getPackData`, `getPackDataWithLocs`
- **E** `openModInViewer`, `viewerPackChangedOnDisk`, `setPacksData`, `setPacksDataRead`, `setDBNameToDBVersions`, `vanillaDbCacheBuildProgress`

Native disk views travel as JSON text inside `setPacksData` and in the `packData` field of `reloadPackForViewer`. Preload decodes them into the existing `PackViewData` contract, including table preamble bytes and the optional `readOnly` and `parseError` fields.

The vanilla tree, file search and exact-file routing use the Rust ensured WVPI through `src/vanillaPackIndex/main.ts` and the `vanilla_pack_index_*` commands. A stale or unavailable index keeps the previous empty tree/search or source-pack fallback response. The viewer's lookup (`openVanillaViewerIndex`) uses the same adapter with `retryFailedSave: false`; Rust confirms and opens the index before path queries.

The vanilla DB cache (WDBC) and localisation cache (WLCC) are written only by Rust when the addon is loaded (S9-4). Main-process code calls the main-only commands `vanilla_db_cache_ensure`, `vanilla_loc_cache_ensure` and `vanilla_caches_discard_corrupt` through `src/vanillaCacheNative.ts`, and they are blocked from the generic renderer `backendCommand`. `vanilla_db_cache_ensure` emits the main-only event `vanilla_db_cache_build_progress` (`kind` absent, build id `<game>-<n>`, phases indexing 5, parsing 20, encoding 65, validating 85, writing 92, complete 100), which main maps to the existing `vanillaDbCacheBuildProgress` push; the loc ensure emits nothing. A game switch (`closeVanillaDbCacheReaders`) moves the shared generation and cancels the in-flight ensure requests. No renderer IPC channel is added or changed.

With the addon, WVFC is written by the main-only `vanilla_pack_files_cache_ensure` command through `src/vanillaCacheNative.ts`; the command is blocked from generic renderer `backendCommand`. It emits main-only `vanilla_pack_files_cache_progress` events during index reads and publication; no renderer channel is added. A game switch moves the shared vanilla-cache generation and cancels an in-flight ensure.

### Pack viewer: editing, saving, import and export

- **I** `createNewPack`, `copyPackedFileToPack`, `getPackRowsForSave`, `renamePackedFiles`, `deletePackedFiles`, `renamePackedFilesInPack`, `saveDBTableEdits`, `saveTextPackedFileEdits`, `savePackWithUnsavedFiles`, `savePackAsWithUnsavedFiles`, `selectImportFiles`, `selectImportFolders`, `planPackImportFromDisk`, `applyPackImportFromDisk`, `exportPackedFilesToDirectory`, `writeTextFilesToDirectory`

`createNewPack` and the flow save operation `saveFlowToPack` publish through the atomic Rust pack writer. A flow overwrite commits its selected entry under the pack save gate, then rebases the matching staged text edit while retaining unrelated staging; the existing `{alreadyExists, packPath, flowName}` collision response is preserved.

`exportPackedFilesToDirectory` keeps staged values ahead of disk entries and exports selected disk payloads/tables through the Rust pack reader in bounded batches. Its existing output path validation and per-file skip and write-error result shapes stay in the IPC handler.

- **E** `applySavedPackData`, `setUnsavedPacksData`, `setDeletedPackFilePaths`

### DB duplication and references

- **I** `executeDBDuplication`, `buildDBIndirectReferences`, `buildDBReferenceTree`
- **S** `cancelDBDuplication`
- **E** `setDBDuplicationProgress`

`executeDBDuplication` runs the whole clone in one Rust command, `db_clone_execute` (S4d-16b). `src/DBClone.ts` only prepares the inputs and calls `createMainCommands().dbCloneExecute(args, requestId)`; `src/backend/dbClone.ts` (main-only, no Electron imports) builds the arguments, rebuilds the result and filters the progress events. Arguments: the pack, game, schema path, data folder, DB pack name, the vanilla pack index argument `vanillaPackIndex` (captured and ensured through `src/vanillaPackIndex/main.ts`; Rust checks the returned identity), the vanilla English loc cache path (`getVanillaLocCache([local_en.pack])`, prepared before the command starts), the selected names and nodes, the tree as a flat pre-order list, the rename values as `[name, value]` pairs, the save options and the `ddMMyy_HHmmss` timestamp. The game is read once, so a game switch during the run cannot mix games.

For a pack destination Rust writes the pack (a replace save, or an append that keeps the existing bytes) and the result carries `outputPackPath`. For a memory destination the result carries `generatedFiles` (DB files in group order, then the loc file, with per-cell bytes), and main rebuilds the `PackedFile[]` for the Buildings and Ancillaries tabs with the same shape as before. The renderer contract and the `executeDBDuplication`, `setDBDuplicationProgress` and `cancelDBDuplication` channels did not change.

Progress: the command emits `db_clone_progress` (`{requestId, stage, message?, current?, total?}`, main-only: it is not forwarded to windows) for the non-terminal stages. Main filters by request id, forwards each as a `DBDuplicationProgress` without throttling, and after the command settles (and a turn of the event loop, so events emitted before the return are delivered first) unsubscribes and sends the one terminal update (`done`, `error` or `canceled`) from the result, so no late event can follow it. A result without a message (unreadable selected pack, no data folder, no loc pack) sends no terminal update. "Preparing clone" comes from Rust; main only sends it itself when the run is cancelled before the command starts. Cancel: the handler keeps its `isCanceled` flag and, while the command runs, forwards `getMainBackend().cancel(requestId)` every 100 ms, because a cancel that arrives before the backend has registered the id is lost. A cancel seen during preparation (loc cache, vanilla index) returns the canceled result without starting the command. A thrown command error becomes the `error` stage and `describeDBCloneSaveError`.

The smaller incremental `db_clone_*` commands were retired in S4d-17, and `db_clone_forward_rows` and `db_clone_reverse_refs` in S4d-18b (their lookups remain as plain Rust functions that the commands below call in process).

`buildDBReferenceTree` and `buildDBIndirectReferences` (`src/DBClone.ts`) are thin adapters over `db_clone_tree` and `db_clone_indirect_refs`; the channels, the preload methods and the renderer contract did not change: the result is the nested `IViewerTreeNodeWithData` (or undefined), with `children: []` on every node and `isIndirectRef` absent, true or false exactly as before. `src/backend/dbClone.ts` builds the arguments and flattens `existingTree` into a flat pre-order list (no recursion, trees can be thousands of levels deep), and rebuilds the nested tree from the flat result. The game is read once at the start of the call. An ignored table or a missing data folder returns undefined (or `[]`) before any vanilla index is requested. The vanilla pack index argument comes from `resolveMainVanillaPackIndex` on a request captured synchronously before the call is queued (`src/vanillaPackIndex/main.ts`, shared with `executeDBDuplication`); it carries the captured identity, and the path only when Rust confirms the file. Without a confirmed path Rust routes to the data folder's db pack. Builds of the reference tree stay serialized: identical requests share one build and different ones wait for it. The nested result still goes to the renderer through Electron's structured clone, which has its own depth limit, as before. Without the addon (`WHMM_NATIVE=off`) the calls reject with the addon error; there is no TypeScript fallback.

### Search

- **I** `runGlobalSearch`
- **S** `searchInsidePacks`, `cancelGlobalSearch`
- **E** `setPackSearchResults`, `setGlobalSearchProgress`, `setGlobalSearchResults`

### Pack compression

- **I** `startCompressionAnalysis`, `compressPack`
- **S** `cancelCompressionAnalysis`
- **E** `compressionAnalysisProgress`

### Skills and tech trees

- **I** `prefetchSkillsForSubtype` and `getSkillsEditorData` (since S3b-1 they answer the backend's **JSON text**, never parsed in main; the preload wrappers parse it, so `window.api` still returns the objects), `saveSkillsPack`, `saveSkillsChanges`, `getTechnologyNodeSets`, `getTechnologyTree`, `getTechnologyModelKey`, `getTechnologyCatalog` (since S3b-2 the three technology reads answer the backend's **JSON text**, never parsed in main, and the preload wrappers parse it; the tree no longer carries `allTechnologies` / `allTechnologyIcons` / `allEffects`, `getTechnologyCatalog` answers them once per model), `saveTechnologyPack`, `saveTechnologyChanges`
- The four saves generate files in main and atomically replace the destination through Rust. Successful Technology writes invalidate the Technology model.
- **S** `requestOpenSkillsWindow`, `skillsAreReady`, `requestSkillsData`, `getSkillsForSubtype`, `setSkillsSelection`, `createNewSkillTree`, `setSkillsViewOptions`, `requestOpenTechTreesWindow`, `techTreesAreReady`
- **E** `setSkillsData` (the payload is the JSON text of the tree since S3b-1; `window.api.setSkillsData` parses it in the preload, `appData.queuedSkillsData` holds the text), `setSkillsViewOptions`

The skills model lives in the Rust backend (`skills_*` commands, `docs/NATIVE.md` S3b-1); main keeps only a handle (`appData.skillsData`: the backend signature, the icon asset generation, the default tree). `appData.lastSkillsDataSignature` is the main-side key (mods, game and language) that decides whether the handle is current. Icon bytes are still read in main: after a build from the load plan, and after every tree, editor or ancillary-tooltip query from the backend's pending-icons queue, before the result reaches a window. `effectRange` of an ability is `null` for "unlimited" (JSON has no `Infinity`).

The technology model lives in the Rust backend too (`tech_*` commands, `docs/NATIVE.md` S3b-2); main keeps a handle `{key, signature, iconGeneration}` (`technologyHandle`, key = game, language, English option, data folder and enabled mods) and drops it whenever the English option or language changes and after a save, so the next request rebuilds. The renderer fetches the catalog once per model (`src/components/techTrees/technologyCatalog.ts`, keyed by `getTechnologyModelKey` = `<signature>:<iconGeneration>`, which it asks for next to every tree; also cleared after a save and when the tab closes). The two save handlers read the model over `tech_query` (row records, effect scopes, tabs, groups, used unique indexes and the original texts); the random `unique_index` allocation and every write stay in TypeScript.

### Buildings, ancillaries, campaign map

- **I** `getBuildingsCatalog(enabledMods, pendingEdits?)`, `getBuildingsRegionView(enabledMods, query, pendingEdits?)`, `getBuildingsCaiRows(enabledMods, chainKey, pendingEdits?)`, `getAncillariesCatalog(enabledMods, pendingEdits?)`, `getAncillariesDetail(enabledMods, key, pendingEdits?)`, `getEsfMap`, `exportRegionOwnership`, `importRegionOwnership`, `exportCampaignSave`
- **E** `buildingsDataRebuild`

The Buildings model lives in the Rust backend too (`buildings_*` commands, `docs/NATIVE.md` S3d-2), with the same handle `{key, signature, iconGeneration}` in main (the Buildings handle also keeps `diplomacyIconUrls` for the campaign map; dropped by `setCurrentGame`, rebuilt once on `BUILDINGS_MODEL_MISSING/STALE`; a rebuild is wrapped in the `buildingsDataRebuild` event). `getBuildingsCatalog(enabledMods, pendingEdits?)` answers the **JSON text** of `{success, catalog}` (the backend's catalog with main's `dbPackPath`, `tableSchemas` and `moddersPrefix` spliced in; parsed in the preload, failures stay `{success:false, error}` objects) and, with `pendingEdits`, includes the pending rows. `getBuildingsRegionView(enabledMods, query, pendingEdits?)` answers the object `{success, view, rowIssues}` and **no longer carries the catalog** (the renderer asks for the catalog on load, on a mod change, after a clear and when the settled (250 ms) pending rows change); `rowIssues` is present exactly when `pendingEdits` was passed. `getBuildingsCaiRows` answers `{success, rowsByTable, superChain}`. `pendingEdits` is converted in main with `newRowsByTable` into the backend's `pendingRows` (loc rows under `__loc__`). The campaign map (`getEsfMap`, `importRegionOwnership` for saves) uses the same Buildings model in the backend: see below.

The Ancillaries model lives in the Rust backend (`ancillaries_*` commands, `docs/NATIVE.md` S3d-1); main keeps a handle `{key, signature, iconGeneration}` (key = game, language, data folder and enabled mods; dropped by `setCurrentGame`, rebuilt once on `ANCILLARIES_MODEL_MISSING/STALE`). Two answers, no longer one: `getAncillariesCatalog(enabledMods, pendingEdits?)` answers the **JSON text** of `{success, catalog}` (the backend's catalog with main's `dbPackPath`, `tableSchemas` and `moddersPrefix` spliced in; parsed in the preload, failures stay `{success:false, error}` objects) and, with `pendingEdits`, already includes the pending rows (new ancillaries, effects, types, loc); `getAncillariesDetail(enabledMods, key, pendingEdits?)` answers the object `{success, detail, rowIssues}` and **no longer carries the catalog** (the renderer asks for the catalog on load, when the settled pending rows change and after a clear, and never on a detail click). `detail.abilityTooltips` is still added by main (skills command on `detail.effects[].effectKey`, failures tolerated). `pendingEdits` is converted in main with `ancillariesNewRowsByTable` into the backend's `pendingRows`; `rowIssues` is present exactly when `pendingEdits` was passed.

`getEsfMap(enabledMods, campaignName?)` (S3e, `docs/NATIVE.md`) ensures the Buildings handle (`runBuildingsCall`, rebuilt once on `BUILDINGS_MODEL_MISSING/STALE`) and answers the **JSON text** of `{success, map}` from the backend's `esf_map` command (parsed in the preload; failures stay `{success:false, error}` objects, with the TypeScript messages such as "No campaign startpos.esf was found ..."). The `map` is the same `EsfMapPayload` as before: decorated by the backend over the Buildings model (factions with flag URLs by the handle's `iconGeneration`, climates, provinces, settlement types), the two background layers as `whmm://map-cache/<sha256>/background[-text].png` URLs (the files are written by the backend into `<userData>/esf-map-images/`; main only serves them) and `diplomacyIconUrls` (main's, from the Buildings handle) last. `importRegionOwnership` for a save asks the backend for the slot template resources of the current Buildings model (`buildings_slot_template_resources`).

`importRegionOwnership` opens JSON, `.save` or `.esf` files. A JSON file returns `{ success, text, filePath }` (parsed in the renderer). A `.save`/`.esf` is read in a forked worker (webpack entry `campaignSaveWorker`, `src/esfMap/campaignSave.ts`) and returns the same plus `campaignKey` (the save's campaign, or null) and `warnings` (fields the extractor could not decode); `text` is extended map JSON. `importRegionOwnership(saveName?)` with a save file name skips the dialog and reads that file from the game saves folder (names with path parts or not ending in `.save` are rejected). The renderer switches campaign first when `campaignKey` differs from the loaded map, then applies the import. The renderer keeps the returned `filePath` of a save import as the source for `exportCampaignSave`.

`exportCampaignSave(sourcePath, { ownership, actions })` shows a save dialog (default `<source>_edited.save` in the game saves folder, never the source file itself) and writes a copy of the source save with the map panel's edits applied, in a forked worker (webpack entry `campaignSaveWriteWorker`, `writeCampaignSave` in `src/esfMap/campaignSave.ts`, writer `tools/esf/src/edit/applyCampaignEdits.ts`). Returns `{ success, savedPath, applied, skipped }`; `skipped` lists edits the writer cannot represent (ownership, diplomacy, adding/removing characters or units, empty building slots, rank/subtype, confederation). The worker re-extracts its own output and fails if anything but the applied edits differs.

### Flows (node graph)

- **I** `executeNode`, `executeNodeGraph`, `saveNodeFlow`, `listNativePatchFlowTemplates`, `inspectOnnxFlowPack`, `getFlowFilesFromPack`, `getFlowPackCatalog`, `selectFlowPackFile`, `selectFlowPackSavePath`, `saveFlowToPack`
  - `listNativePatchFlowTemplates` calls the main-only `native_patches_list_flow_templates` command with the selected pack and current game when the addon is loaded. It returns sorted descriptors and per-entry errors. Addon-off uses the TypeScript listing.
  - `inspectOnnxFlowPack` uses the main-only Rust command `flows_inspect_onnx_pack` when the addon is loaded. It keeps the existing response shape and uses the TypeScript inspector with `WHMM_NATIVE=off`.
  - `executeNodeGraph` (the editor's manual run) runs on the Rust flow engine (`flows_execute_graph`, main-only, see `docs/NATIVE.md` S7) whenever the addon is loaded: there is no per-graph routing. With `WHMM_NATIVE=off` it runs on the deprecated TypeScript executor. A native error is returned as the failed result (`error` is the message), never retried on TypeScript; a graph with a node type the engine does not know is such an error (`The Rust flow engine does not run these node types: <list>`, code `UNSUPPORTED_NODE_TYPES`; `docs/FLOWS.md` "Differences between the engines"), and a missing ONNX Runtime library fails the ONNX node. The Rust result carries no per-node `data` (the renderer reads only `success`, `error`, `warnings` and the totals). The request carries the current game and bundled schema path; Rust derives schema versions and reference maps, and loads default table versions only for nodes that need them. It also carries `modLoadOrder` (the enabled mods' paths in load order, for Pack File Operations), `nativePatchPacks` (the packs a selected template pack is looked up in, for Native Patch and ONNX) and `onnxRuntimePath`; a node result may carry `failedReplacementSave`. Launch requests always materialize default versions because they remain part of the v17 cache key. A save that asks to open its file (`openInWindows`, `openInViewer`) comes back as `opens` on the run result and main opens it (`flowsNative.openSavedFile`). `executeNode` has no renderer caller and stays TypeScript.
  - The addon-on viewer schema payload for `setDBNameToDBVersions` comes from `schema_db_versions`. `default_table_versions` derives the vanilla defaults in Rust after schema load. The renderer payloads keep their existing fields.
  - The launch's flow section is `flows_run_launch` (main-only, called from the `startGame` handler through `runLaunchFlows`; progress arrives as the `flows_launch_progress` event, which main turns into the "Using cached flow output..." / "Processing flows..." toasts). `flows_invalidate_launch_cache` drops one game's cache entry after a pack write. `flows_covered_node_types` lists the node types the engine runs (used by tests). All five flow commands (`flows_execute_graph`, `flows_covered_node_types`, `flows_inspect_onnx_pack`, `flows_run_launch`, `flows_invalidate_launch_cache`) plus `flows_onnx_probe` are main-only. With `WHMM_NATIVE=off` the `startGame` handler runs the TypeScript launch code.
  - The WH3 launch requests terminal native patch contributions by handle with source and size metadata. Prepare and launch results and skip events carry player-facing notices separately from diagnostics. Electron passes both helper resource candidates and the launch backend selects the path. Main-only commands `native_patches_prepare` and `native_patches_launch` consume the contributions handle and plan handle respectively. `native_patches_discard` releases an unused handle. The `native_patches_skipped` and `native_patches_attempt` events go to the main process with the command request ID.

See `docs/FLOWS.md`.

### Unit viewer, visuals, WH3AssetHost

- **I** `getVisualsUnitsData` (answers with the JSON text of `{success, sessionId, units}` since S3a; the preload wrapper parses it, failures stay `{success:false, error}` objects), `getVisualsUnitParts` and `getUnitViewerCatalog` (since S3c both answer the JSON text of `{success, ...}`, `getUnitViewerCatalog` with `sessionId` after `success`; the preload wrapper parses it and `window.api` keeps its shapes; failures stay `{success:false, error}` objects), `getUnitViewerDetails` (an object `{success, unit, icons}`: the unit comes from `unit_viewer_details`, the icon URLs from the session asset cache), `getUnitViewerAnimationBinClips`, `getUnitViewerSkeletonAnim`, `getUnitViewerVariantMeshCatalog`, `getVisualsVariantMeshCatalog`, `prewarmUnitViewerAssets`, `readVariantMeshDefinition`, `searchVisualsFiles`, `openInAssetEditor`, `extractVisualsFilesToDirectory`, `startWh3AssetHost`‡, `stopWh3AssetHost`‡, `respondWh3AssetHostDecision`‡
- The eight direct calls listed under "Calls that skip the preload" (all ‡)
- **E** `wh3AssetHostDecisionRequest`, `wh3AssetHostReset`

### Game log

Modder-only Game Log tab (`src/components/gameLog/`). Tail logic is in `src/gameLogTail.ts` (polls file size every 250 ms; the game holds the log open on Windows), pure parsing in `src/gameLog/parse.ts`, file listing (including each script log's frontend/campaign/battle environment, read from its head) in `src/utility/logPaths.ts`. The listing (`src/components/gameLog/useGameLogListing.ts`) runs whenever the Game Log tab is enabled in the rail, so the rail icon can show the live log's error count badge. Main only accepts `script_log_*.txt` / `lua_mod_log.txt` directly inside the current game folder.

With the Rust addon loaded, tail byte reads use the direct N-API `gameLogReadTail` task and background error-count scans use the typed main-process backend command. The generic JSON `game_log_read_tail` remains registered for a Tauri host. The main process keeps polling, size/reset decisions, path validation, tail ownership, and the error-count cache; TypeScript remains the fallback when the addon is unavailable. These file-path operations are unavailable through the generic renderer `backendCommand` transport.

- **I** `gameLogList`∥ (also starts the list watcher; returns cached error counts and starts the background error scan, `src/gameLogErrorCounts.ts`), `gameLogOpen`∥ (returns the whole file, then tails it; a valid open replaces the previous tail before reading, and a superseded open returns `Game log open was cancelled.`), `gameLogClose`∥ (stops the tail and cancels any pending open), `gameLogStopWatching`∥ (stops the list watcher; called when no renderer consumer needs the listing), `gameLogSearch`∥ (all logs; max 200 matches per file, 2000 total)
- **E** `gameLogAppend` `{path, lines, isReset}` (`isReset` after truncation: replace, don't append), `gameLogListChanged` (debounced; a log was added, removed or grew), `gameLogErrorCounts` `{[path]: count}` (one per log as the background scan counts it)

### Backend commands (F1)

Generic transport for the Rust backend; nothing in the renderer uses it yet. Handlers are in `src/backend/main.ts` (registered by `registerIpcMainListeners`, the addon is only loaded on first use).

- **I** `backendCommand(name, argsJson, requestId?)`: resolves with the result JSON string, rejects with an Error whose message ends in the `{ code, message }` JSON (`toBackendCommandError` in `src/backend/client.ts` parses it). `name` must be a registered command, `argsJson` a string, `requestId` an optional string of at most 200 characters.
- **S** `backendCancel(requestId)`
- **E** `backendEvent(name, payloadJson)` to every open window; the preload's `onBackendEvent(cb)` returns a remover.
