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
| Main handlers        | `src/ipcMainListeners.ts` (159 handlers, all inside `registerIpcMainListeners()`), `src/wh3AssetHostIpcNative.ts` (11), `src/gameLogIpc.ts` (5), `src/workshopModOptimizer/visualCheckIpc.ts` (6), `src/index.ts` (4) |

## The three message kinds

| Renderer                      | Main                                                                                       | Use                                                                                                                                                                    |
| ----------------------------- | ------------------------------------------------------------------------------------------ | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `ipcRenderer.invoke(ch, ...)` | `ipcMain.handle(ch, ...)`                                                                  | Request → response (a Promise). **Use this for new work.** Most newer handlers resolve to `{ success: boolean, error?: string, ... }` rather than throwing.            |
| `ipcRenderer.send(ch, ...)`   | `ipcMain.on(ch, ...)`                                                                      | Fire-and-forget. Older features answer later with an event, e.g. `requestSaves` → `savesPopulated`, `getPackData` → `setPacksData`, `readAppConfig` → `fromAppConfig`. |
| `ipcRenderer.on(ch, cb)`      | `webContents.send(ch, ...)`, or `event.sender.send(...)` to reply to the window that asked | Main → window events. The preload exposes each as `api.<name>(callback)`.                                                                                              |

**Progress and cancel.** Long-running work starts with `invoke`, which resolves when the work finishes. Progress goes back to the requesting window with `event.sender.send`, and a separate `send` channel cancels. Examples:

- `runGlobalSearch` + `setGlobalSearchProgress` / `setGlobalSearchResults` + `cancelGlobalSearch` (Rust resolves targets, prepares current vanilla caches, and routes progress and results to the requesting window)
- `startCompressionAnalysis` + `compressionAnalysisProgress` + `cancelCompressionAnalysis`
- `executeDBDuplication` + `setDBDuplicationProgress` + `cancelDBDuplication`
- `startGame` + `workshopModStagingProgress` + `cancelWorkshopModStaging`

**Listener cleanup.** Thirteen preload subscriptions return an unsubscribe function: `onWorkshopOptimizerBackgroundStatus`, `onWorkshopOptimizerLastRun`, `onWorkshopOptimizerRunReport`, `onVisualAssetCheckState`, the subscriptions for `workshopModStagingProgress`, `compressionAnalysisProgress`, `vanillaDbCacheBuildProgress`, `buildingsDataRebuild`, `setGlobalSearchProgress`, `setGlobalSearchResults`, `wh3AssetHostDecisionRequest`, `wh3AssetHostDecisionCancelled` and `wh3AssetHostReset`.

All other subscriptions add a listener every time they are called and return nothing. Call those once, at module scope in a `renderer*.ts` file, never from a React effect. For a subscription a component needs, follow the twelve above and return a remover.

**Model preview and Unit Painter.** `src/visuals/modelPreviewApi.ts` uses nine `window.api` members, one per channel: `exportVisualsModel`, `exportVisualsModelBatch`, `exportVisualsModelAnimations`, `getVisualsModelAnimationCatalog`, `releaseVisualsModelPreview`, `reportVisualsModelPreviewTiming`, `getUnitPainterFactionMaskBindings`, `exportUnitPainterTextures`, `openUnitPainterProject`. The eight host and painter channels are registered by `wh3AssetHostIpcNative.ts`, which `index.ts` calls at startup. `getUnitPainterFactionMaskBindings` is registered by `ipcMainListeners.ts` and forwards to the Rust helper through `src/backend/visualsSession.ts`. Unit Painter open/export payloads keep their existing result shapes, and typed-array views cross the native boundary as exact byte attachments. `exportVisualsModel` and `exportVisualsModelBatch` take an optional trailing `ddsTextures` boolean (main forwards it only to hosts advertising `exportModel.ddsTextures`).

## Startup handshakes

Main window:

1. `rendererMain.ts` sends `sendApiExists`. Rust (`app_send_api_exists`, `docs/NATIVE.md` "App state, events and log file (T1a)") answers with `handleLog`, `setIsDev`, `setStartArgs`, `setIsAdmin` and `setCanCreateSymbolicLinks` as window events to the main window, then starts polling whether the game is running (`setIsWH3Running`). The handshake also includes `setSkillsViewOptions`. In the Tauri build the shim waits for its listener registrations before sending. The main page also sends `sendMainPageReady` once it is mounted and has its first state (`src/appControl/mainPageReady.ts`); only Tauri on Linux uses it (launcher start, web process crash handling).
2. The renderer sends `readAppConfig`. Rust (`app_read_config`, `docs/NATIVE.md` "Config, game and folders (T1b)") answers `fromAppConfig` (or `failedReadingConfig`), then the folders, `setCurrentLanguage` and the mod-list events (the scan still runs in TypeScript through an app hook until 1c).
3. When `fromAppConfig` arrives, the renderer applies it with `setFromConfig` and only then subscribes to store changes. From that point, every store change calls `saveConfig` (debounced 200 ms, plus once on `beforeunload`). It also calls `readMods` when the set of enabled mods changes.
   Reading `<userData>\config.json` (Rust, `app/config_store.rs`, `app/config.rs`) classifies it: `missing` (not found, or an empty file as an interrupted old write leaves; only then the exe-dir copy is tried), `unreadable` (any other read error), `invalid` (not JSON or not migratable) or `ok`. `missing` is the plain first-run flow. `invalid` copies the file byte-for-byte to `config_invalid_<yyyyMMdd-HHmmss>.json` beside it (never overwriting), sends an `addToast` warning naming the copy, then also takes the first-run flow. `unreadable` (or an invalid file whose copy failed) sends the first-run flow plus an `addToast` warning naming the file and the error, and blocks every `saveConfig` write for the rest of the session; restarting after the problem is fixed loads normally.
   `saveConfig` writes go through a queue in Rust: unique temp file, fsync, rename over the target, up to 3 retries (100/300/1000 ms), the save stays pending after a failed round (one `addToast` per failure streak), and the `app_flush_config_writes` command (quit) runs one round only. Before the first write of a run, an `ok` userData config is copied once to `config_backup_pre_rust.json` (never overwritten). In Electron the renderer's payload is applied by the synchronous napi `NativeBackend.appSaveConfigSync`, so the handlers that run after it in the same IPC burst see the new state.
4. `rendererMainMounted` is a diagnostic signal only (`app_renderer_main_mounted`). Rust logs the mount time, and a warning if React has not mounted within 10 s.

Secondary windows send `viewerIsReady`, `skillsAreReady` or `techTreesAreReady` once mounted. Until then, main queues the viewer's data in `appData` (e.g. `queuedViewerData`); the skills tree is queued in Rust (T8). It is delivered on the ready signal, together with current settings (and, for the viewer, the schema data `setDBNameToDBVersions`).

## Adding a channel

1. Add the handler inside `registerIpcMainListeners()` in `src/ipcMainListeners.ts`, or in the feature's own IPC module if it has one (`wh3AssetHostIpcNative.ts`, `visualCheckIpc.ts`). Prefer `ipcMain.handle`.
2. Add a typed method to `api` in `src/preload.ts`. The `window.api` type follows automatically from `export type api = typeof api`.
3. For main → window events, add an `api.<name>(callback)` method that returns a remover, and send with `windows.<window>?.webContents.send(...)` or `event.sender.send(...)`.
4. Validate arguments in the handler. The renderer is not trusted to send well-formed values;
5. Keep channel names unique across all handler files. Electron throws if a second `handle` registers the same channel. `wh3AssetHostIpcNative.ts` calls `ipcMain.removeHandler` first so registering again is safe.

6. **Every channel also needs a Tauri side (`docs/NATIVE.md`, "Tauri shell (T0)").** The preload `api` member is automatically part of the type the Tauri shim must satisfy, so `src/platform/apiMembers.ts` (checked by `test/tauriApi.node.test.ts` and its `Record<keyof WhmmApi, ...>` type) needs an entry for it. New members start as `invoke`/`send`/`on`/`subscribe` placeholders (an invoke rejects with "<name> is not available in the Tauri build yet", a send warns once, a subscription registers nothing). When the channel's feature group is ported, add a `#[tauri::command]` for the member in `native/crates/whmm-tauri/src/commands.rs` (list it in `build.rs` `WEBVIEW_COMMANDS`, the `specta_builder()` list and `capabilities/main.json`), regenerate `src/platform/tauriBindings.ts`, and move the member from the table into `implemented` in `src/platform/tauriShim.ts`. Event-style members listen with `listen`; callbacks Electron calls with an `IpcRendererEvent` get `placeholderIpcEvent` first. Do not expose F1 `backendCommand` to the webviews.
7. **Rust-backed features add a backend command, not a channel.** The three `backend*` channels below carry every command; define the command in `native/crates/whmm-backend` and call it with `createBackendCommands(windowTransport(window.api))` (`docs/NATIVE.md`, "Backend commands (F1)").

## Channels by feature

Legend:

- **I** = `invoke`/`handle`, **S** = `send`/`on` (renderer → main), **E** = event (main → window)
- Unmarked handlers are in `src/ipcMainListeners.ts`; others are marked †`index.ts`, ‡`wh3AssetHostIpcNative.ts`, §`visualCheckIpc.ts`, ¶`appControl/server.ts` (glue), ∥`gameLogIpc.ts`

### App shell, settings, folders, updates

- **I** `getUpdateData`†, `downloadAndInstallUpdate`†, `openDiagnosticPath`, `selectDirectory`, `getDataFolder`
- **S** `sendApiExists`, `rendererMainMounted`, `readAppConfig`, `saveConfig`, `requestLanguageChange`, `requestGameChange`, `selectContentFolder`, `selectWarhammer3Folder`, `openFolderInExplorer`, `openDirectoryInExplorer`, `putPathInClipboard`, `syncIsFeaturesForModdersEnabled`, `syncModdersPrefix`, `syncTreeDisplayModes`
- **E** `handleLog`, `addToast`, `setIsDev`, `setIsAdmin`, `setCanCreateSymbolicLinks`, `setStartArgs`, `fromAppConfig`, `failedReadingConfig`, `setCurrentLanguage`, `setCurrentGame`, `setCurrentGameNaive`, `setAppFolderPaths`, `requestGameFolderPaths`, `setContentFolder`, `setWarhammer3Folder`, `setIsFeaturesForModdersEnabled`, `setModdersPrefix`, `setRecentPackPaths`

Renderer translations load from the bundled locale files and use the app’s current language, with English fallback. The locale picker uses the same bundle list in both shells. Electron's main process keeps its own translator for native messages. The Tauri shim forwards the file reveal, open, and copy-path actions to dedicated shell commands. Its browser file objects have no native path.

With the addon loaded, `getUpdateData` and `downloadAndInstallUpdate` run one Rust updater in both shells (`app_update_check`, `app_update_prepare`, `app_update_apply`, `app_update_cancel`; see `NATIVE.md`, "App updater (T10a)"). The shell only asks the question and exits. The WH3 mod scan reads patch metadata in the background through `github_wh3_patch_history` and emits `setDataModLastChangedLocal` only if WH3 is still current. The Node patch history lookup remains available in addon-off mode.

Both game-switch paths send a `setCurrentGame` object with the destination game, presets, mod metadata, and all three saved load-order rule fields. Main installs those fields before scanning the destination, and the renderer replaces its rule preferences before it resolves load order. Startup without a config sends only the game.

Each switch request is numbered when it starts. A request that finds a later one has already activated a game stops: it does not activate, scan, send `setAppFolderPaths`/`requestGameFolderPaths` or `setCurrentGame`, and answers false. A later request that cannot activate (no folders, so `requestGameFolderPaths`) does not cancel an earlier one. After its scan a request sends `setAppFolderPaths` and publishes `setCurrentGame` only if it is still the last to activate (checked again where `setCurrentGame` is sent), in the order `modsPopulated`, `setAppFolderPaths`, `setCurrentGame`. A game whose folders are found during the switch is scanned twice, as before. Visuals, hover and Unit Viewer sessions reset on a switch only when the game or its resolved data folder differs from the last recorded pair (S18).

### Mod list, load order, data folder, merging

- **I** `compareModsByteForByte`, `updateCustomModSources`, `getCustomModFolderStatuses`, `copyModsToNewCustomFolder`, `syncWorkshopModsToCustomFolder`
- **S** `readMods`, `getAllModData`, `getCustomizableMods`, `exportModsToClipboard`, `exportModNamesToClipboard`, `openPack`, `copyModToData`, `copyToData`, `copyToDataAsSymbolicLink`, `cleanData`, `cleanSymbolicLinksInData`, `deletePack`, `makePackBackup`, `fakeUpdatePack`
- **E** `modsPopulated`, `addMod`, `removeMod`, `setModData`, `setPackHeaderData`, `setModLoadOrderRules`, `setCurrentlyReadingMod`, `setLastModThatWasRead`, `setDataModLastChangedLocal`, `setOutdatedPackFiles`, `setOverwrittenDataPackedFiles`, `setCustomizableMods`, `importModsFromUsedMods`

Since T1d-1 the mod folder watchers behind `addMod` and `removeMod` are Rust (`app/watchers.rs`, `docs/NATIVE.md` "Mod folder watchers (T1d-1)"); `viewerPackChangedOnDisk` is sent by the `packChangedViewer` hook handler. The saves and game log watchers still use the Rust `watch_start` command through `src/utility/watchNative.ts` (chokidar with `WHMM_NATIVE=off`); the main process closes them at quit. Only the newest `getAllMods` run (Rust, `app/scan.rs`) sends `modsPopulated`, `setPackHeaderData` and `setModLoadOrderRules`, and `getAllMods` (`app_scan_mods`) resolves once the newest run has finished. `addMod`, `removeMod` and their toasts come from the live watcher set of the current game (and from the background check once the watchers are ready); events of another game's or a closed set are ignored, and a handler that started stops once the game or the data, content or custom folders change. `workshopUpdateCheck` messages of a scan are dropped after a switch to another game and still sent while a newer scan of the same game runs.

The Rust scan (`app/scan.rs`) sends the surviving mod paths to `pack_headers_scan` in one batch. The watcher and launch fallback use that same command for individual headers; fresh compatibility file stamps come from one `pack_signature_stat` batch. Since T1d-3, `getCustomizableMods` and `readMods` use the shared Rust app orchestration in both shells: Rust owns the customizable map and sends `setCustomizableMods`; it also sends the `setPacksDataRead`, `setOverwrittenDataPackedFiles`, `setOutdatedPackFiles`, `setCurrentlyReadingMod` and `setLastModThatWasRead` events. The overwritten and outdated maps are shown in the main window's sidebar. Electron keeps a `readMods` adapter that fills `appData.packsData` for unported readers through T4/T5; other `appendPacksData` paths also invoke Rust before filling that cache. Neither path repeats Rust's analyses. The `skipCollisionCheck=false` compatibility collision accumulation stays in Electron because it uses `compatData` and full packs. Tauri does not yet expose the compatibility screen or its `setPackCollisions` result.

**Checked user-mod deletes** (`src/utility/userModDelete.ts`; `deletePack`, `unsubscribeToMod`, `forceResubscribeMods` and its queue, `cancelWorkshopRepairAndResubscribeMods`, `cleanData`, `cleanSymbolicLinksInData`, the data-link removal in `onPackDeleted`, and the `whmm_uploads_<id>` folder of `updateMod`). The renderer's `Mod` is only an identifier: `deletePack` and `updateMod` send `path`, `unsubscribeToMod`/`forceResubscribeMods` send `workshopId`. Main looks the mod up in `appData.allMods` (its own scan result) and uses its own path; an unknown mod, a mod of another game (its folder is not under the current game's roots) or an entry whose size/mtime no longer matches the file (`deletePack`) is refused with a `handleLog` line and a warning toast. Paths are compared lexically against the current game's configured roots (case-insensitive on Windows, `\\?\` and trailing separators ignored, exact parent match, roots never `realpath`ed); only the final entry is `lstat`ed and a link is removed as a link, never followed. `deletePack` removes only a `*.pack` file or link directly in `data` or `data\modding`. Unsubscribe and force resubscribe make the Steam call for any resolved mod but delete only `<contentFolder>\<numeric id>` (a non-numeric folder is left alone and logged); the resubscribe queue (`appData.modsToResubscribeTo`) holds `{workshopId, game}` and is re-resolved when replayed. `cleanData` and `cleanSymbolicLinksInData` unlink only a `*.pack` file or link directly in `data` (the latter also `data\modding`). `onPackDeleted` removes the data link of a deleted content pack only when the link points at that pack. `updateMod` requires a numeric Workshop id and builds the upload folder beside the pack main lists. The checks and removals themselves run in Rust (`mod_files.rs`, `docs/NATIVE.md` "Checked deletes (C5)") when the addon is loaded and in the Node code otherwise; main still chooses the mod and does the Steam calls, toasts and logs, and `removeDataLinkPointingAt` stays synchronous (the sync addon export since S11-3, Node with the addon off). `updateMod` clears the upload folder through the same command (only a folder named `whmm_uploads_<digits>`).

**Mod file actions** (`app/mod_actions.rs`, see NATIVE.md "Mod file actions (T9e)"). Since T9e the copy, link, clean, delete, backup, fake update and custom folder members are Rust app members in both shells; the S11 details below still describe the file primitives and the members that stayed in TypeScript. (`src/utility/modFileActionsNative.ts`, `mod_file_actions.rs`; see NATIVE.md "S11-1: mod file actions"). With the addon on, the file calls of `copyToData` (`mod_files_copy_many`, 4 at a time), `copyToDataAsSymbolicLink` (`mod_files_symlink`), `copyModToData` and `makePackBackup` (`mod_files_copy`, `mod_files_create_directory`), the `updateMod` upload folder (`mod_files_create_directory`, two `mod_files_hard_link`), `copyModsToNewCustomFolder` / `syncWorkshopModsToCustomFolder` (`mod_files_copy`) and the stat calls of `getCustomModFolderStatuses`, `validateCustomModFolders` and the thumbnail check (`mod_files_stat_kinds`) run in Rust; the six commands are main-only. S11-2 adds `mod_files_replace` (atomic same-volume rename over the destination) and `mod_files_remove_file` (one regular file; folders and links refused), both main-only, for the `fakeUpdatePack` move and cleanup; S11-3 adds `mod_files_free_bytes` (main-only; bytes the caller can use on a path's volume, behind `defaultGetFreeBytes`) and the synchronous addon export `removeDataLinkPointingAt(dataFolderUnits, deletedPackPathUnits)` (not a backend command: it must stay sync for `onPackDeleted`, see NATIVE.md "S11-3"); `getSavesFolderPath` is async; its backup and size steps use `mod_files_create_directory`, `mod_files_copy` and `mod_files_stat_kinds` (see NATIVE.md "S11-2"). Replies, toasts and log texts are unchanged except: `copyModToData`, `makePackBackup`, `fakeUpdatePack` and the `updateMod` thumbnail refuse a path main's own list (`appData.allMods`) does not hold (log plus warning toast `<operation> refused for <name>: <reason>`); `copyModToData` and a failed `updateMod` hard link now report like `copyToData` (`Copy to Data failed: ...` / `Upload folder failed: ...` log, one `... failed for 1 file(s).` toast) instead of an uncaught throw or an unhandled rejection. `copyModToData` is async now. `copyModsToNewCustomFolder` uses the listed source paths in both modes. It checks destination conflicts for listed mods only and reports unlisted paths alongside other per-file failures.

### Steam Workshop

- **I** `getSteamCollectionName`
- **S** `subscribeToMods`, `unsubscribeToMod`, `updateMod`, `uploadMod`, `forceModDownload`, `forceDownloadMods`, `forceResubscribeMods`, `repairOutdatedWorkshopMods`, `cancelWorkshopRepairAndResubscribeMods`, `openInSteam`, `createSteamCollection`, `importSteamCollection`
- **E** `subscribedToMods`, `workshopUpdateCheck`, `importSteamCollectionResponse`

Steam subscription timestamps are read by main while building Workshop mods. When the addon is loaded, main uses the Rust `steam_workshop_read_subscriptions` backend command; Steam path resolution and logging stay in main, and the Node VDF/filesystem reader remains the addon-off path. With the addon loaded, legacy Workshop conversion uses `steam_legacy_pack_name` to resolve the pack name and `legacy_workshop_materialize` for checked link or copy creation. Main owns in-flight deduplication, scanning, and watcher triggers.

`getSteamCollectionName` and `importSteamCollection` accept Steam Community shared-file links. Main extracts the numeric collection ID and uses the Rust `steam_collection_lookup` command when the addon is loaded. It keeps all import options and sends `importSteamCollectionResponse` only when the collection has a title and valid item IDs. The title lookup returns an empty string on failure. Both Workshop HTTP commands are main-only and keep Node implementations for addon-off mode.

Tauri validates collection links with the same parser and calls the shared Rust lookup through `app_steam_collection_lookup`. The shim delivers the import response to listeners in the requesting webview, with the original import options. The metadata refresh uses `app_fetch_mod_data` and receives the existing main-window `setModData` batch.

The other Steam Workshop sends also work in Tauri, with the same member names, events and toasts. The shim maps them to `app_workshop_subscribe`, `app_workshop_unsubscribe`, `app_workshop_download` (both force downloads), `app_workshop_force_resubscribe`, `app_workshop_repair`, `app_workshop_cancel_repair` and `app_workshop_publish` (`uploadMod` and `updateMod`), run by Rust on the sidecar (`docs/NATIVE.md` "Workshop and Steam in Tauri (T7)"). `openInSteam` uses `app_open_in_steam`, and `createSteamCollection` copies the script with `app_copy_text`.

Background Steam calls keep the existing main-process child events and renderer messages. On Windows x64 and Linux x64, `src/steamWorker.ts` uses the `whmm-steam` sidecar when its executable and the adjacent Steam API library (`steam_api64.dll`, `libsteam_api.so`) are available. With the addon loaded, the main-only `steam_worker_run` command spawns it, and its `steam_worker_message` and `steam_worker_protocol_error` events (main-only) become the child's `message` events and protocol-failure log. Its result becomes `exit`, and `kill` cancels the request. With the addon off, the sidecar is spawned from Node and its JSONL stdout is adapted the same way. Set `WHMM_STEAM_WORKER=node` to force the legacy Node worker. Missing artifacts and unsupported platforms use that worker too. A failed sidecar spawn is reported without retrying the operation in Node.

Workshop optimizer and visual-check runs use main-only backend commands. Rust owns background scheduling, joins and preemption, host work, cache operations, custom-folder selection, optimizer log formatting, and report persistence. Scheduler and visual-check game paths, user-data paths, enabled mods, vanilla pack names, schema and vanilla-cache generation are sampled from Rust app state. Rust also owns visual-check running state, cancellation and throttled progress. Electron and Tauri adapt the same renderer IPC; each shell handles native report open, reveal and save actions. Optimizer status and reports use the existing renderer IPC channels, and the shell relays optimizer logs to the console. With the backend unavailable, a visual check reports `HOST_MISSING`. On systems other than Windows a visual check ends with code `WINDOWS_ONLY`, and the asset host start and `asset_editor_open` answer with the `windowsOnlyFeature` text in the app's language.

Visuals and Unit Painter keep the existing renderer IPC shapes in both runtimes. The Electron adapter (`src/wh3AssetHostIpcNative.ts`) forwards the renderer's values with an ordinal from `appAssetHostOrdinal`; Rust (`app/asset_host.rs`) samples the game, pack paths, vanilla cache path and output root for each operation. Painter open/export use `asset_host_painter_open` and `asset_host_painter_export`; a save-path request is answered through the Electron dialog and `asset_host_painter_save_path_respond` while Rust holds the operation queue slot. Rust sends the decision and reset channels to the main window; `wh3AssetHostDecisionCancelled {requestId}` closes only the matching pending decision modal. A decision request with no ready main renderer is answered `cancelExport`. `whmm://model-preview/...` URLs are served by the Rust asset resolver. App shutdown queues manager teardown and synchronously kills the last announced host PID if the process exits before async teardown finishes. With the addon off each channel answers with the native-addon error. The Tauri adapter is `src/platform/tauriAssetHost.ts` over `whmm-tauri/src/asset_host.rs` (main window only): the same ordinals and Rust operations, painter bytes in one binary frame, dialogs through the Tauri dialog plugin; app exit stops the host.

`forceDownloadMods` and `subscribeToMods` also hand their IDs to `waitForModDownloads` (`src/steamDownloadWait.ts`), which asks Steam again every 3.5 s until each item's content folder has a pack. There is one wait per game, keeping that game's folder and app ID, and it stops once it is empty. With the addon and the sidecar, the main-only `steam_download_wait_start` and `steam_download_wait_add` commands run it and report through main-only `steam_download_wait_update` events. Otherwise a main-process timer does the same. Neither one asks Steam with an empty list or while its previous download request is still running. Quit cancels the waits.

### Game launch, Workshop staging, optimizer, visual asset check

- **I** `getWorkshopModStagingInfo`, `clearWorkshopModStaging`, `getWorkshopOptimizerCacheInfo`, `getWorkshopOptimizerBackgroundStatus`, `clearWorkshopOptimizerCache`, `getWorkshopOptimizerRunReport`, `openWorkshopOptimizerReport`, `startVisualAssetCheck`§, `getVisualAssetCheckState`§, `openVisualAssetCheckReport`§, `showVisualAssetCheckReportInFolder`§, `saveVisualAssetCheckReport`§
- **S** `startGame`, `terminateGame`, `cancelWorkshopModStaging`, `skipWorkshopModOptimization`, `updateWorkshopOptimizerBackground`, `cancelWorkshopOptimizerBackground`, `runWorkshopOptimizerBackgroundNow`, `cancelVisualAssetCheck`§
- **E** `setIsWH3Running`, `workshopModStagingProgress`, `workshopOptimizerBackgroundStatus`, `workshopOptimizerLastRun`, `workshopOptimizerRunReport`, `visualAssetCheckState`

Rust owns staging manifest reuse, execution checkpoints and the optimizer join. The foreground optimizer uses the main-only staging command and its request-scoped progress and cancellation tokens. Electron and Tauri call the shared `start_game` orchestrator; each shell assigns the staging run ID and adapts progress, cancel and skip IPC. Quit cancels launch work and waits up to five seconds for its outcome before the shell exits. See [S21 and T6c](NATIVE.md#s21-workshop-staging-and-pack-compression).

The S23 optimizer bridge sends `workshop_optimizer_background_context` for static options and `workshop_optimizer_background_update` for scheduling changes. Rust samples current game, user-data path, WVFC generation, enabled mods, vanilla pack names, and game paths from app state when it opens a session. The `workshop_optimizer_background_*` control commands handle manual runs, cancellation, stale marking, and game and launch state transitions.

Main relays `workshop_optimizer_background_status` and `workshop_optimizer_run_report` through the renderer channels listed above. It logs `workshop_optimizer_log` through the existing console methods. Launch calls `workshop_optimizer_select_custom_folders` and `workshop_optimizer_launch_report`, and the report getter parses the validated JSON from `workshop_optimizer_run_report_load`. These backend events stay on the main-process event stream.

### Game launch (Rust `start_game`)

- **S** `startGame`¶ (the preload returns the run id synchronously), `terminateGame`, `cancelWorkshopModStaging`, `skipWorkshopModOptimization`
- **E** `workshopModStagingProgress`, `workshopOptimizerLastRun`

Electron's `startGame` sends `app_start_game {requestJson}` to Rust's `AppApi::start_game` in `native/crates/whmm-backend/src/app/launch.rs`. The adapter assigns the run ID, takes over the foreground optimizer when eligible, and passes `assetHostPath`, `compressionCsvPath`, `utcOffsetMinutes`, `senderId` and `externalStagingRun` to Rust. Rust resolves the launch ONNX Runtime. Electron applies the result's `stagingCleanup` and `lastOptimizerRunText` and runs the post-launch cache resets.

The existing `terminateGame` renderer channel is handled by Electron through Rust's `app_terminate_game`. Config load sends the staging cleanup preference and game path to `app_check_workshop_staging_cleanup`; Rust owns the pending cleanup state and performs cleanup after the detected game exit.

Only the requesting sender may cancel or skip launch staging through `app_cancel_workshop_staging` and `app_skip_workshop_optimization`. The request carries `runId`, `senderId` and, on window destruction, `senderDestroyed`. Launch progress goes to the main window. On `before-quit`, the main process calls `app_cancel_launch` and waits up to 5 seconds for the launch to end. Close-on-play sends `app_exit_requested` from Rust, which Electron handles with `app.exit()`.

Rust writes the launch option pack, trims Mixer startpos when requested, prepares overwrite packs and copies modding-folder packs before running launch flows. It then writes the mod list (`used_mods.txt`, with `my_mods.txt` as a fallback). For Attila, Rome II and Shogun 2 it also writes `steam_appid.txt` and warns if that write fails. On Linux it tries steam, flatpak, snap and protontricks. A candidate that starts and then exits nonzero ends the launch attempt.

`startGame` carries the saved `workshopOptimizerOptions` and current rigid compression setting with the launch settings. `updateWorkshopOptimizerBackground` refreshes the current enabled-mod snapshot and options. Timed background passes are disabled; the background optimizer runs only when explicitly requested through `runWorkshopOptimizerBackgroundNow`, while launch optimization continues to create cached results as needed.

### CLI/MCP control pipe

- **S** `appControlReady`¶, `appControlResponse`¶
- **E** `appControlRequest`

The Rust `app_control_serve` command (Electron) or `AppApi::app_control_serve` (Tauri) listens on a per-user local pipe for the headless CLI and MCP (`docs/HEADLESS.md`, "Control the running app"); the host is Rust, `src/appControl/server.ts` is Electron glue (starts and cancels the serve, passes `appControlReady`/`appControlResponse` and the page's reset events on; not started with the addon off). The pipe commands are main-only. The snapshot comes from the Rust app state, the request to the renderer is `emit_window(Main, "appControlRequest")`, log lines go to the Rust log writer and post-exit cleanup runs directly in Rust (see NATIVE.md, "App control host (T2c)"). In the Tauri build the shim sends `appControlReady` as the `app_control_ready` webview command and the answer as the `app_control_response` command (JSON text). The server answers `status` and `stopGame` itself and forwards `listMods`, `setMods` and `launch` to the main window as `appControlRequest`. `stopGame` uses Rust's `app_terminate_game`, then waits for the process to exit and the Rust running-game poll to report the transition; the poll performs pending staging cleanup. A launch with `restart` over a running game first forwards the launch with `validateOnly: true`, then stops the game and waits 1.5 s before the real launch. `src/appControl/rendererHandler.ts` applies them through the normal reducers (`selectPreset`, `disableAllMods`, `setAreModsEnabled`, and `setLeadingModLoadOrder` for an explicit order) and launches by sending `startGame` with the same arguments as the Play button, then replies with `appControlResponse`. The window sends `appControlReady` once the mod list is populated and the config is read; Rust treats the window as not ready again after a reload or crash. On Electron, Rust's `start_game` reports the launch outcome directly to the control hub. The hub waits for it before replying to the CLI or MCP caller.

### Save games

- **I** `getListOfPacksInSave`
- **S** `requestSaves`, `getPacksInSave`
- **E** `savesPopulated`, `packsInSave`

All of it is Rust (`app/saves.rs`; the Electron handlers in `appBridge.ts` forward to `app_request_saves`, `app_send_packs_in_save` and `app_packs_in_save`, the Tauri shim calls `app_request_saves`, `app_get_packs_in_save` and `app_get_list_of_packs_in_save`). `savesPopulated` also comes from the saves watcher (`watch_run`, depth 0, `.save` files). It is set up again whenever a scan runs for a game other than the watched one (a game switch that clears the packs forgets the watched game), so it always follows the current game; a replaced watcher's events are ignored.

### Compatibility checks

- **I** `exportCompatReport`
- **S** `getCompatData`
- **E** `setPackCollisionsCheckProgress`, `setPackCollisions`

Both shells use `app_check_compatibility`. Rust captures the mod order and vanilla inputs, prepares the DB cache, and emits progress and the result to the main window. A replacement cancels the previous check. A failure reports a warning and sends an empty result so the panel can settle.

### Pack viewer: reading

- **I** `reloadPackForViewer`, `getVanillaPackFileTree`, `searchVanillaPackFiles`, `getPackFilesList`, `getViewerPackCatalog`, `readFileFromPack`, `getDBNameToDBVersions`, `getDefaultTableVersions`
- **S** `requestOpenModInViewer`, `viewerIsReady`, `viewerClosedPack`, `setViewerActivePack`, `getPackData`, `getPackDataWithLocs`
- **E** `openModInViewer`, `viewerPackChangedOnDisk`, `setPacksData`, `setPacksDataRead`, `setDBNameToDBVersions`, `vanillaDbCacheBuildProgress`

Both shells request disk pack file lists through the Rust app member `app_viewer_pack_files`. It selects the current game from Rust app state and uses the existing pack reader registry. Electron still resolves its legacy in-memory packs before calling the disk member.

`getDBNameToDBVersions` reads the current game's schema versions through the shared Rust `schema_db_versions` service in both shells. `writeTextFilesToDirectory` uses the shared `app_write_text_files` service in both shells; Rust applies the existing export relative-path checks, writes UTF-8 files, and returns the legacy `{ success, writtenFiles?, error? }` result. Electron keeps its TypeScript fallback when the native addon is unavailable.

Native disk views travel as JSON text inside `setPacksData` and in the `packData` field of `reloadPackForViewer`. Preload decodes them into the existing `PackViewData` contract, including table preamble bytes and the optional `readOnly` and `parseError` fields.

The vanilla tree, file search and exact-file routing use the Rust ensured WVPI through `src/vanillaPackIndex/main.ts` and the `vanilla_pack_index_*` commands. A stale or unavailable index keeps the previous empty tree/search or source-pack fallback response. The viewer's lookup (`openVanillaViewerIndex`) uses the same adapter with `retryFailedSave: false`; Rust confirms and opens the index before path queries.

The vanilla DB cache (WDBC) and localisation cache (WLCC) are written only by Rust when the addon is loaded (S9-4). Main-process code calls the main-only commands `app_vanilla_db_cache_ensure`, `app_vanilla_loc_cache_ensure`, `app_vanilla_index_resolve` (T3a; they run `vanilla_db_cache_ensure` and `vanilla_loc_cache_ensure` with the game, folders and user data folder of the Rust app state) and `vanilla_caches_discard_corrupt` through `src/vanillaCacheNative.ts`, `src/vanillaPackIndex/main.ts`, and they are blocked from the generic renderer `backendCommand`; the synchronous napi calls `appCaptureIndexRequest`, `appConfirmedIndexNumber`, `appCacheGeneration` and `appInvalidateCacheGeneration` take the one state read. `vanilla_db_cache_ensure` emits the main-only event `vanilla_db_cache_build_progress` (`kind` absent, build id `<game>-<n>`, phases indexing 5, parsing 20, encoding 65, validating 85, writing 92, complete 100) and the index build `vanilla_pack_index_build_progress` (`kind: "packIndex"`); Rust sends both to every window itself as the existing `vanillaDbCacheBuildProgress` push (`BackendEvent::window_mirror`); the loc ensure emits nothing. A game switch moves the shared generation and cancels the ensures in flight in Rust (`set_current_game`), and `closeVanillaDbCacheReaders` does it again for the TS readers. No renderer IPC channel is added or changed.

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

The DB Clone app host captures the game, schema, data folder and vanilla pack catalogue before it resolves the index. Electron captures before a queued tree build and Tauri captures on invoke. The engine receives the validated index identity and falls back to the game's DB pack when the index is unavailable. Execution prepares the English vanilla localization cache and runs `db_clone_execute`.

The transport flattens the existing tree into pre-order and rebuilds the nested result on return. A pack destination returns the written path. A memory destination returns generated DB and localization files for the renderer to stage. `app_db_clone_execute` runs the engine's `db_clone_execute` under its own command context (`Backend::call_in`), so the request id, cancel token and progress are the outer command's and the id is registered once. The shells filter `db_clone_progress` by request ID and forward a single terminal update when the result carries a message. Cancel targets that request. Electron requires the addon for these commands.

### Search

- **I** `runGlobalSearch`
- **S** `searchInsidePacks`, `cancelGlobalSearch`
- **E** `setPackSearchResults`, `setGlobalSearchProgress`, `setGlobalSearchResults`

`app_run_desktop_search` resolves sources and prepares the vanilla caches in Rust. Each window receives its own progress and result batches. A replacement cancels and drains its predecessor in the same window. Closing the viewer or changing games cancels the associated work.

### Pack compression

- **I** `startCompressionAnalysis`, `compressPack`
- **S** `cancelCompressionAnalysis`
- **E** `compressionAnalysisProgress`

Desktop analysis and writes run through `app_compression_analysis` and `app_compress_pack`. Rust checks the current game, configured folders and eligible pack paths. Both shells forward progress for the active request in the requesting window. The existing compression engine also serves Workshop staging. Electron addon-off requests return the native-binding error.

### Skills and tech trees

- **I** `prefetchSkillsForSubtype` and `getSkillsEditorData` (since S3b-1 they answer the backend's **JSON text**, never parsed in main; the preload wrappers parse it, so `window.api` still returns the objects), `saveSkillsPack`, `saveSkillsChanges`, `getTechnologyNodeSets`, `getTechnologyTree`, `getTechnologyModelKey`, `getTechnologyCatalog` (since S3b-2 the three technology reads answer the backend's **JSON text**, never parsed in main, and the preload wrappers parse it; the tree no longer carries `allTechnologies` / `allTechnologyIcons` / `allEffects`, `getTechnologyCatalog` answers them once per model), `saveTechnologyPack`, `saveTechnologyChanges`
- The four saves build their packs in Rust (`app_save_skills_pack`, `app_save_skills_changes`, `app_save_technology_pack`, `app_save_technology_changes`) and atomically replace the destination. A successful Technology save invalidates the Technology model.
- **S** `requestOpenSkillsWindow`, `skillsAreReady`, `requestSkillsData`, `getSkillsForSubtype`, `setSkillsSelection`, `createNewSkillTree`, `setSkillsViewOptions`, `requestOpenTechTreesWindow`, `techTreesAreReady`
- **E** `setSkillsData` (the payload is the JSON text of the tree; Rust sends and queues it, `window.api.setSkillsData` parses it), `setSkillsViewOptions`

Skills and Technology are Rust's in both shells (T8, `docs/NATIVE.md` "Skills and Technology (T8)"): models, handles, icon bytes, the hover-prefetch queue, the tree queued for the windows and the saves. Electron's handlers sort the mods and send one command each; the Tauri shim calls the matching webview commands. `effectRange` of an ability is `null` for "unlimited" (JSON has no `Infinity`). The renderer fetches the technology catalog once per model (`src/components/techTrees/technologyCatalog.ts`, keyed by `getTechnologyModelKey` = `<signature>:<iconGeneration>`, asked for next to every tree; also cleared after a save and when the tab closes).

### Buildings, ancillaries, campaign map

- **I** `getBuildingsCatalog(enabledMods, pendingEdits?)`, `getBuildingsRegionView(enabledMods, query, pendingEdits?)`, `getBuildingsCaiRows(enabledMods, chainKey, pendingEdits?)`, `getAncillariesCatalog(enabledMods, pendingEdits?)`, `getAncillariesDetail(enabledMods, key, pendingEdits?)`, `getEsfMap`, `exportRegionOwnership`, `importRegionOwnership`, `exportCampaignSave`
- **E** `buildingsDataRebuild`

Each catalog, region view, CAI rows, ancillary detail and map member is one command (`app_get_buildings_catalog`, `app_get_buildings_region_view`, `app_get_buildings_cai_rows`, `app_get_ancillaries_catalog`, `app_get_ancillaries_detail`, `app_get_esf_map`): a main-only backend command that answers JSON text for Electron, a webview command for Tauri (`MemberAnswer`: the JSON text is the `application/json` response body, so the shim gets the parsed value). The three dialog members show the picker in the shell, then call the file services `app_map_dialog_game_path`, `app_write_region_ownership`, `app_read_region_ownership_file`, `app_read_region_ownership_save`, `app_prepare_campaign_save_export` and `app_write_campaign_save` (Tauri: `app_export_region_ownership`, `app_import_region_ownership`, `app_export_campaign_save` in `whmm-tauri/src/dialogs.rs`; `WHMM_TEST_DIALOG_ANSWERS` answers them in tests). `app_esf_cancel_all` cancels running campaign save requests on quit. The backend command `table_schemas` returns the table schemas the catalogs embed. Mods are sorted by the shell (`toSortedModArgs`) before every call.

Buildings and Ancillaries use Rust feature handles in both shells (T3d). Rust owns model builds, index confirmation, retry after a stale or missing model, catalog schema selection, icon generation, and game-switch resets. `getBuildingsCatalog` and `getAncillariesCatalog` forward large catalog answers as JSON text, including `dbPackPath`, `tableSchemas` and `moddersPrefix`. Both shells project pending edits with `src/featurePendingRows.ts` before invoking Rust. Localisation rows use the `__loc__` key. Ancillary details carry the Skills ability tooltips in both shells.

`getBuildingsRegionView` returns `{success, view, rowIssues}` and `getBuildingsCaiRows` returns `{success, rowsByTable, superChain}`. `getAncillariesDetail` returns `{success, detail, rowIssues}`. Region views and ancillary details include row issues when pending edits were supplied. Both shells subscribe to `buildingsDataRebuild` for progress when Rust needs a full Buildings rebuild.

`getEsfMap(enabledMods, campaignName?)` forwards the JSON text of `{success, map}`. Rust takes one Buildings capture for the map request and decorates the map with the associated Buildings model and diplomacy icons. The background layers use `whmm://map-cache/<sha256>/background[-text].png` URLs. The Rust asset resolver serves the files in the app's `esf-map-images` cache.

`exportRegionOwnership`, `importRegionOwnership` and `exportCampaignSave` use the shell's parented file pickers and shared Rust file services. Region ownership imports accept JSON, `.save` or `.esf`. A named `.save` import skips the picker and resolves the filename in the active game's saves folder. Save imports return the campaign key, decoding warnings and extended map JSON. Exports append the extension when needed and reject the source save as a destination. Rust cancels reads after 60 seconds and writes after 120 seconds. The writer validates its output and publishes through a temporary file and rename.

### Flows (node graph)

- **I** `executeNodeGraph`, `saveNodeFlow`, `listNativePatchFlowTemplates`, `inspectOnnxFlowPack`, `getFlowFilesFromPack`, `getFlowPackCatalog`, `selectFlowPackFile`, `selectFlowPackSavePath`, `saveFlowToPack`
  - `app_manual_flow_pack` lists and saves flows, lists native-patch templates, and reads the flow pack catalogue from the current mod list and viewer staging. Both shells sort the catalogue with the same renderer-safe comparator.
  - `app_inspect_manual_flow_onnx` supplies the current schema and native runtime before calling `flows_inspect_onnx_pack`.
  - `executeNodeGraph` always runs through the shared `app_execute_manual_flow` host and Rust flow engine. A native error is returned as the failed result (`error` is the message), and an unsupported graph is refused with `UNSUPPORTED_NODE_TYPES`; the renderer never falls back to TypeScript. The Rust result carries no per-node `data` (the renderer reads only `success`, `error`, `warnings` and the totals). The request carries the current game and bundled schema path; Rust derives schema versions and reference maps and loads default table versions only for nodes that need them. It also carries `modLoadOrder` (enabled mod paths in load order), `nativePatchPacks` (template lookup sources), and ONNX resource context. A save that asks to open its file (`openInWindows`, `openInViewer`) comes back as `opens` on the run result and main opens it (`flowsNative.openSavedFile`).
  - The addon-on viewer schema payload for `setDBNameToDBVersions` comes from `schema_db_versions`. `default_table_versions` derives the vanilla defaults in Rust after schema load. The renderer payloads keep their existing fields.
  - The Rust launch host runs flows and sends the cached or processing toast. `flows_invalidate_launch_cache` drops one game's cache entry after a pack write. `flows_covered_node_types` lists the node types the engine runs for tests. The flow commands are main-only.
  - For WH3, the Rust launch host passes terminal Native Patch contributions to the planner, resolves the helper and forwards player notices. See [Native patches](NATIVE_PATCHES.md#helper-protocol-in-rust-s8-2).

See `docs/FLOWS.md`.

### Unit viewer, visuals, WH3AssetHost

- **I** `getVisualsUnitsData`, `getVisualsUnitParts`, `getUnitViewerCatalog`, `getUnitViewerVariantMeshCatalog`, `getVisualsVariantMeshCatalog`, `searchVisualsFiles` (since T3c each is one main-only command `app_get_visuals_units_data`, `app_get_visuals_unit_parts`, `app_get_unit_viewer_catalog`, `app_get_unit_viewer_variant_mesh_catalog`, `app_get_visuals_variant_mesh_catalog`, `app_search_visuals_files` that answers the member's final JSON text as its wire result; main forwards it unparsed and the preload parses it; failures are `{success:false, error}`), `getUnitViewerDetails` (`{success, unit, icons}`), `getUnitViewerAnimationBinClips`, `getUnitViewerSkeletonAnim`, `prewarmUnitViewerAssets`, `readVariantMeshDefinition`, `openInAssetEditor`, `extractVisualsFilesToDirectory` (objects; `app_get_unit_viewer_details`, `app_get_unit_viewer_animation_bin_clips`, `app_get_unit_viewer_skeleton_anim`, `app_prewarm_unit_viewer_assets`, `app_read_variant_mesh_definition`, `app_open_in_asset_editor`, `app_extract_visuals_files_to_directory`; main sorts the mods with `sortByNameAndLoadOrder` and sends `ModArg`s; a call that cannot run answers the failure shape, `openInAssetEditor` rejects), `startWh3AssetHost`‡, `stopWh3AssetHost`‡, `respondWh3AssetHostDecision`‡
- `exportVisualsModel`‡, `exportVisualsModelBatch`‡, `exportVisualsModelAnimations`‡, `getVisualsModelAnimationCatalog`‡, `releaseVisualsModelPreview`‡, `reportVisualsModelPreviewTiming`‡, `exportUnitPainterTextures`‡, `openUnitPainterProject`‡, `getUnitPainterFactionMaskBindings`
- **E** `wh3AssetHostDecisionRequest`, `wh3AssetHostDecisionCancelled`, `wh3AssetHostReset`

Since T3c the Visuals and Unit Viewer members above are Rust's end to end (`docs/NATIVE.md` "Unit Viewer and Visuals members, handle host and resets (T3c)"): the handlers of `ipcMainListeners.ts` are one command each; the Visuals session id, the Unit Viewer handle, its sessions (`UvHelperSession`, at most two, with the mods they were built for) and the `Unit Viewer session expired` strings live in Rust, and the Tauri build has the same members as webview commands (`app_get_*`, `app_search_visuals_files`, ...). The protocol URL parsing and headers are Rust's since T3b (`protocol.handle` forwards every `whmm://` URL to the buffer command `app_asset_serve {url}`; `app_icons_register` is what the Skills and Technology adapter `registerIconAssets` calls; the registry is cleared by Rust on a game switch). A game switch resets the icon registry, the Unit Viewer handle, and (only when the game or its resolved data folder changes) the Visuals, hover and Unit Viewer helper sessions in Rust, before the `closeHandles` and `resetSessions` hooks; a same-folder reselect keeps open sessions and URLs. `openInAssetEditor` runs `app_open_in_asset_editor` (the Rust pipe client of S19); with the addon off it rejects with the native-addon error.

### Game log

Modder-only Game Log tab (`src/components/gameLog/`). The tab is served by Rust (`whmm-backend/src/app/game_logs.rs`, T2b): the tail polls the file size every 250 ms (the game holds the log open on Windows), the log list watcher, the error-count cache and the search all live there; `src/gameLogIpc.ts` is only the Electron adapter (five `ipcMain` handlers over the `app_game_log_*` backend commands, and the stop on window close and quit). Pure parsing in `src/gameLog/parse.ts`, file listing (including each script log's frontend/campaign/battle environment, read from its head) in the Rust `game_log_list` command (adapter `src/utility/gameLogFilesNative.ts`), plus `game_log_find_latest_script` and `game_log_is_file_name`. `planPackImportFromDisk` calls the main-only `pack_import_plan` command, `applyPackImportFromDisk` converts RPFM TSVs with `rpfm_tsv_convert`, and the launch builds `whmm_modding` packs with `modding_folder_packs_create` (all through the native addon, so they are unavailable with it off). The listing (`src/components/gameLog/useGameLogListing.ts`) runs whenever the Game Log tab is enabled in the rail, so the rail icon can show the live log's error count badge. Main only accepts `script_log_*.txt` / `lua_mod_log.txt` directly inside the current game folder.

Both shells run the same Rust: Electron through the addon (`app_game_log_list`, `app_game_log_open`, `app_game_log_close`, `app_game_log_stop_watching`, `app_game_log_search`, `app_game_logs_stop`), Tauri through the five webview commands of the same names and the shim members `gameLogList`... `onGameLogListChanged`. The addon is required (no TypeScript twin; with it off the handlers answer `{ success: false, error }`). The file-path operations are unavailable through the generic renderer `backendCommand` transport.

- **I** `gameLogList`∥ (also starts the list watcher; returns cached error counts and starts the background error scan), `gameLogOpen`∥ (returns the whole file, then tails it; a valid open replaces the previous tail before reading, and a superseded open returns `Game log open was cancelled.`), `gameLogClose`∥ (stops the tail and cancels any pending open), `gameLogStopWatching`∥ (stops the list watcher; called when no renderer consumer needs the listing), `gameLogSearch`∥ (all logs; max 200 matches per file, 2000 total)
  `gameLogAppend`, `gameLogErrorCounts` and `gameLogListChanged` are sent by Rust to the main window (`emit_window(Main, ...)`); the list watcher polls the game folder every 1000 ms (`watch_run`, depth 0, `.txt`) and the 300 ms debounce is in Rust too. The open tail, the list watcher and the pending debounce stop when the main window closes, on quit and on a game switch.

- **E** `gameLogAppend` `{path, lines, isReset}` (`isReset` after truncation: replace, don't append), `gameLogListChanged` (debounced; a log was added, removed or grew), `gameLogErrorCounts` `{[path]: count}` (one per log as the background scan counts it)

### Backend commands (F1)

Generic transport for the Rust backend; nothing in the renderer uses it yet. Handlers are in `src/backend/main.ts` (registered by `registerIpcMainListeners`, the addon is only loaded on first use).

- **I** `backendCommand(name, argsJson, requestId?)`: resolves with the result JSON string, rejects with an Error whose message ends in the `{ code, message }` JSON (`toBackendCommandError` in `src/backend/client.ts` parses it). `name` must be a registered command, `argsJson` a string, `requestId` an optional string of at most 200 characters. The renderer allow-list `RENDERER_COMMANDS` (`src/backend/main.ts`) is empty by default and any name not in it is refused with `UNKNOWN_COMMAND`: every backend command is main-only, and a new renderer use must add the command to `RENDERER_COMMANDS` with a test. Main-process code (`createMainCommands`, `getMainBackend()`) does not go through this guard.
- **S** `backendCancel(requestId)`
- **E** `backendEvent(name, payloadJson)` to every open window; the preload's `onBackendEvent(cb)` returns a remover.

### Shell opens (S19)

No channel changed. Every open of a path, folder reveal or URL goes through the main-only `shell_open {kind: "path"|"reveal"|"url", target}` command (`{ok, error?}`), wrapped by `src/backend/shellOpen.ts`: `openPathNative` (resolves `""` or the error string, never rejects), `showItemInFolderNative` (fire and forget, logs `Failed to show item in folder:` on failure) and `openExternalNative` (rejects on failure). These replace Electron's `shell` at the sites behind `openFolderInExplorer`, `openDirectoryInExplorer`, `openDiagnosticPath`, `openInSteam` (also its internal post-update call), `openPack`, `openWorkshopOptimizerReport`, `openVisualAssetCheckReport`, `showVisualAssetCheckReportInFolder`, the main window's `setWindowOpenHandler` (a failed open is logged, the window is still denied), the flow save and Dump to TSV opens, and `flowsNative.openSavedFile`. `shell_open` accepts only absolute paths and `http`/`https` URLs (or `steam://openurl/` followed by an http(s) URL); other URLs are refused with an error.

T2a: `openDiagnosticPath` resolves its path in Rust (`app_diagnostic_path`, main-only; the handler then copies or opens it) and `compareModsByteForByte` is the main-only `app_compare_files` command. No renderer channel changed. The Tauri build serves the dialog, clipboard and `openInSteam` members of `window.api` through webview commands (`docs/NATIVE.md` "Dialogs, clipboard and shell helpers (T2a)").

Viewer window/tab lifecycle is tracked in the Rust app session. `viewer_ready` marks a renderer ready and returns the tabs for replay after reload; `viewer_open_pack` activates a tab; `viewer_close_pack` removes a confirmed-closed tab; window destruction resets the session. Electron mirrors these transitions through the addon. Tauri opens or focuses the standalone 1280×900 `viewer/index.html` window, replays `openModInViewer` after listener registration, and sets its native title from the active pack.

`getPackData` and `getPackDataWithLocs` use the Rust `pack_view` operation in both shells. Tauri returns raw JSON through the webview IPC response body and the shim delivers that result to local `setPacksData` listeners in the existing event shape, avoiding a second large payload copy through a native event.

Tauri DB/LOC and text edit saves stage operations in the same Rust overlay. Every change of it (stage, discard, save, close) is reported by Rust to all windows as `packStagingChanged` (names, sizes, revisions and, after a save, what was written; never contents). Each page applies the reports and its own changes in one place (`applyStaging` in `tauriApi.ts`), which calls the `setUnsavedPacksData`, `setDeletedPackFilePaths` and `applySavedPackData` listeners. Staged DB/LOC files a page did not stage itself are read with `app_viewer_staged_view`; other staged files carry no content, so readers use `readFileFromPack`. `getPackData` delivers the staged files before the pack. `savePackWithUnsavedFiles` writes that overlay through Rust's atomic pack writer, retries a locked target to `<name>_modified.pack`, and clears the UI staging snapshot only after success. Reload invalidates the reader, reads the replacement view, and discards edits only after a successful non-null read. Text and image packed-file reads use Rust; DDS previews are converted to PNG with the shared feature decoder, while supported browser image formats pass through unchanged.

`createNewPack` and `savePackAsWithUnsavedFiles` use Rust's atomic empty-pack and staged-pack writers in Tauri. Save As reports overwrite confirmation with `alreadyExists` and `savedPath`, supports copying unchanged disk packs and memory packs with staged files, and keeps staging if the write fails.

Tauri `exportPackedFilesToDirectory` writes raw files from the Rust overlay and converts parsed DB/LOC entries to the existing legacy RPFM TSV layout. Export-all includes staged additions, filters staged deletions, and reports unsupported or unparsed entries individually.

The vanilla DB viewer tree and search use Rust's WVPI. Each request captures and resolves the current game/data-folder/manifest identity through the shared T3 confirmation path; an unavailable or stale capture returns an empty result so the viewer falls back to `db.pack`. Tree results exclude parsed viewer tables and the `db`/`unusedtables` branches; search excludes viewer tables and caps results at 1,000, matching Electron.

Tauri `getDefaultTableVersions` uses the shared Rust cache keyed by the current vanilla DB pack's size and modification time. Preview reads from the vanilla DB pack resolve their exact source pack through the same captured and confirmed WVPI; a missing index or winner falls back to the requested DB pack.

For `memory://` packs, `getPackFilesList` returns names from the Rust staged overlay. Copy and staged rename therefore use the same source reads and destination checks as disk packs; memory pack data that has never been staged in Rust is not in this inventory.

Tauri disk imports use the shared Rust RPFM TSV converter with the active game schema before staging DB/LOC bytes; ordinary imports retain their source bytes and failures are reported per file. Successful app-owned pack writes invalidate Rust analysis/customizable state and record the written file identity. The Rust watcher sends `viewerPackChangedOnDisk` directly to the viewer for external changes when shell hooks are disabled; a matching app-write event is consumed without marking the tab stale, while a later different file identity still sends the event. Electron continues through its existing `packChangedViewer` hook.

Watcher identity keys resolve existing paths through symlinks before comparing an event with open viewer tabs. Rust sends the stale event using the viewer's open alias and consumes matching self-write stamps across aliases; it also invalidates the alias-specific analysis/customizable records.

`renamePackedFiles` uses the shared `pack_bulk_rename` command when the Electron addon is enabled and the same command from Tauri. Rust makes a timestamped backup, preserves raw packed payloads and untouched filename hashes, then atomically replaces the pack. Entries whose filename hash would become stale are rejected before writing. Existing staged edits retain their original source stamp, so their next save reports the intervening pack change.
