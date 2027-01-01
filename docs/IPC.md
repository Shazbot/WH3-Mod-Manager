# Renderer ↔ backend IPC

The renderer keeps calling one object, `window.api`. Under Tauri it is built by a shim over generated Tauri commands; the
logic is Rust (`native/crates/whmm-backend`), and `native/crates/whmm-tauri` is the shell.

## Files

| Piece                                                                                    | File                                                                                             |
| ---------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------ |
| Type of `window.api` (`WhmmApi`)                                                         | `src/platform/apiContract.ts`                                                                    |
| One entry per member with its kind (`invoke`, `send`, `on`, `subscribe`, `custom`)       | `src/platform/apiMembers.ts`                                                                     |
| Implementation, no `@tauri-apps` imports so Vitest can drive it                          | `src/platform/tauriApi.ts` (`tauriAssetHost.ts` for the asset host)                              |
| Real Tauri calls, listeners, window controls; installs `window.api`                      | `src/platform/tauriShim.ts`                                                                      |
| Renderer entries (shim first, then `renderer*.ts`)                                       | `src/platform/entries/`                                                                          |
| Generated command types (do not edit)                                                    | `src/platform/tauriBindings.ts`                                                                  |
| Webview commands                                                                         | `native/crates/whmm-tauri/src/commands.rs`, `dialogs.rs`, `asset_host.rs`, `update.rs`, `lib.rs` |
| Permissions                                                                              | `native/crates/whmm-tauri/build.rs` (`WEBVIEW_COMMANDS`), `capabilities/*.json`                  |
| Backend events                                                                           | `native/crates/whmm-backend/src/events.rs`, `native/crates/whmm-tauri/src/sink.rs`               |
| Backend types the renderer imports (generated; listed in `whmm-backend/src/bindings.rs`) | `src/backend/bindings.ts`                                                                        |

## Windows

| Label        | Entry                                           | Root               | Opened by                    |
| ------------ | ----------------------------------------------- | ------------------ | ---------------------------- |
| `main`       | `entries/main.ts` → `rendererMain.ts`           | `appMain.tsx`      | start                        |
| `viewer`     | `entries/viewer.ts` → `rendererViewer.ts`       | `appViewer.tsx`    | `requestOpenModInViewer`     |
| `skills`     | `entries/skills.ts` → `rendererSkills.ts`       | `appSkills.tsx`    | `requestOpenSkillsWindow`    |
| `tech_trees` | `entries/techTrees.ts` → `rendererTechTrees.ts` | `appTechTrees.tsx` | `requestOpenTechTreesWindow` |

There can be several viewer windows: the shared `viewer` and `viewer-<n>`, each opened for one pack.
`requestOpenModInViewer(path, target)` picks one: `shared` (default), `new` (a window of its own; the one already opened
for that pack is focused), or `current` (the calling viewer window, else the shared one; for jumps that finish in the
calling page). Each viewer window has its own session (tabs, active tab, title, search). Flows, DB table tools, the main
window's search and the file watcher see the packs of all of them; closing a tab drops the pack's staged edits only if no
other viewer window has it open. `WindowTarget::Viewer` reaches every viewer window.

Each window has its own Redux store; settings every window needs are sent to each. The pack viewer also exists as a tab
of the main window. All windows are undecorated; `TopBar` draws the buttons and is the drag region.

## The three message paths

- **Command** (renderer → Rust): `commands.appXxx()` from `tauriBindings.ts` (`invoke`). A large JSON answer is returned
  as the response body (`MemberAnswer`) and not encoded twice.
- **Window channel** (Rust → one window or all): `EventSink::emit_window(WindowTarget, channel, json)`, delivered with
  `emit_to`. Members that only listen are listed in `WINDOW_CHANNEL_MEMBERS` (`tauriApi.ts`), mapping member to channel.
- **Backend event** (Rust → all windows): `EventSink::emit(name, json)`, one Tauri event `backend_event`
  `{name, payload}`. The shim fans it out; used for request-scoped progress (DB clone, compression) and
  `window.api.onBackendEvent`.

Callbacks of ported members get `placeholderIpcEvent` as first argument (the renderer never reads it).

**Progress and cancel.** Long work is one command that resolves at the end; progress arrives as channel messages or
backend events tagged with a request id, and a separate command cancels (`app_cancel_desktop_search`,
`app_db_clone_cancel`, `app_cancel_compression_analysis`, `app_cancel_workshop_staging`). A new run of compat check or
search replaces the old one (search: per window).

**Listeners.** A subscription that returns a remover may be used from an effect. The others add a listener on every call:
register them once, at module scope in a `renderer*.ts`.

## Startup

1. `rendererMain.ts` calls `sendApiExists`. The shim waits until its listeners are registered (Tauri registers them
   asynchronously), then `app_send_api_exists` answers with `handleLog`, `setIsDev`, `setStartArgs`, `setIsAdmin`,
   `setCanCreateSymbolicLinks` and starts the running-game poll. `sendMainPageReady` follows once the page is mounted
   (Linux uses it for the launcher's start-up check).
2. `readAppConfig` → `app_read_config` answers `fromAppConfig` or `failedReadingConfig`, then folders, language and mods.
   `config.json` in the user data folder is classified in `app/config_store.rs`/`whmm-platform/src/config.rs`: `missing` (first run; an
   empty file counts), `unreadable` (saving is blocked for the session, so nothing is overwritten), `invalid` (copied to
   `config_invalid_<time>.json`, then first run) or `ok`. Writes are temp file + rename, queued, retried.
3. After `setFromConfig` the renderer subscribes to the store and calls `saveConfig` on changes (debounced) and
   `readMods` when the enabled set changes.
4. Secondary windows announce `viewerIsReady`, `skillsAreReady`, `techTreesAreReady`; queued data is sent then.

### Options a secondary window edits

The Skills view options (`setSkillsViewOptions`) and the DB viewer table options (`setViewerTableOptions`: key column
first, pin key column, show names, table text size) live in the backend state. A window sends a change to the backend, which sends
it to the window and to the main window; the main window saves it in `config.json`. The backend sends the values to the
main window at `app_send_api_exists` and to the window when it says it is ready (`app_viewer_ready` for a viewer window, also
after a page reload). Neither renderer sends its own values before it has received them
(`utility/viewerTableOptions.ts`), so defaults never overwrite saved ones.

## Adding a member or command

1. Add the member to `WhmmApi` (`apiContract.ts`) and an entry to `API_MEMBER_KINDS` (`apiMembers.ts`); the types and
   `test/tauriApi.node.test.ts` keep the two equal.
2. Write `#[tauri::command] #[specta::specta]` in `whmm-tauri`; keep the logic in `whmm-backend`.
3. Register it in `specta_builder()` (`lib.rs`), `WEBVIEW_COMMANDS` (`build.rs`) and a capability file (`allow-<name-with-dashes>`;
   `main.json` for all windows, `asset-host.json`, `mod-actions.json`, `update.json` for main only). Tests in `lib.rs`
   check that the lists agree.
4. Regenerate: `cd native && WHMM_UPDATE_BINDINGS=1 cargo test -p whmm-tauri tauri_bindings` (backend types:
   `-p whmm-backend bindings`).
5. Implement the member in the `implemented` table of `tauriApi.ts`. For a window channel, add it to
   `WINDOW_CHANNEL_MEMBERS` and call `emit_window` in Rust.

Validate arguments in Rust: the webview is not trusted. Commands that must stay main-only are simply not registered.

## Calling the backend by name (tests only)

The shell calls typed methods (`Backend::app()`). Many backend functions have the shape
`async fn(CommandContext, Args) -> Result<Res, CommandError>`, and tests can also call these by name with JSON:
`Backend::call` and `call_with_buffers`, over the table in `commands.rs` and each module's `commands()`. The table, the
calls and the functions only they reach are built with `cfg(any(test, feature = "test-harness"))`. The feature is
enabled through dev-dependencies only (`whmm-backend` on itself for `tests/`, `whmm-automation` for its client test);
no build or packaging step turns it on. A function the app needs must not be behind it: a normal build then fails.

## Where each feature lives

Rust paths are below `native/crates/whmm-backend/src/`.

| Feature (`window.api` examples)                                                                        | Rust                                                                                                                             |
| ------------------------------------------------------------------------------------------------------ | -------------------------------------------------------------------------------------------------------------------------------- |
| App shell, settings, folders (`readAppConfig`, `saveConfig`, `requestGameChange`, `getInstalledGames`) | `app/config_store.rs`, `app/folders.rs`, `app/game.rs`; config rules and the game table in `whmm-platform/src/{config,games}.rs` |
| Updates (`getUpdateData`, `downloadAndInstallUpdate`)                                                  | `app/update/`, `whmm-tauri/src/update.rs`                                                                                        |
| Mod list, rules, watchers (`readMods`, `getCustomizableMods`)                                          | `app/scan.rs`, `app/mods.rs`, `app/readmods.rs`, `app/watchers.rs`, `app/load_order_rules.rs`                                    |
| Mod file actions and deletes (`copyToData`, `cleanData`, `deletePack`)                                 | `app/mod_actions.rs`, `mod_files.rs`, `mod_file_actions.rs`                                                                      |
| Steam Workshop (`subscribeToMods`, `uploadMod`, collections)                                           | `app/workshop.rs`, `app/workshop_upload.rs`, `steam_worker.rs` (the `whmm-steam` sidecar)                                        |
| Launch, staging, optimizer, visual check (`startGame`, `terminateGame`)                                | `app/launch*.rs`, `workshop_staging/`, `workshop_optimizer/`                                                                     |
| CLI/MCP control pipe                                                                                   | `app_control/` (see [HEADLESS.md](HEADLESS.md))                                                                                  |
| Saves                                                                                                  | `app/saves.rs`                                                                                                                   |
| Compatibility, search, compression                                                                     | `app/compatibility.rs`, `app/global_search.rs`, `app/compression.rs`                                                             |
| Pack viewer: read, edit, save, import, export                                                          | `pack_view.rs`, `packs/`, `pack_import_plan.rs`, `rpfm_tsv.rs`                                                                   |
| DB table tools: vanilla comparison, references, key picker, names, table check (`runDbTableTool`)      | `app/db_tools.rs`, `db_tools/`; renderer: `dbTableTools/`, `components/viewer/tableFeatures/`                                    |
| DB duplication                                                                                         | `db_clone/`                                                                                                                      |
| Skills and tech trees                                                                                  | `app/feature/`, `skills.rs`, `tech.rs`, `app/skills_save.rs`, `app/tech_save.rs`                                                 |
| Buildings, ancillaries, campaign map and saves                                                         | `buildings.rs`, `ancillaries.rs`, `esf_map.rs`, `campaign_load.rs`, `campaign_save.rs`                                           |
| Flows ([FLOWS.md](FLOWS.md))                                                                           | `app/manual_flow.rs`, `flows.rs`                                                                                                 |
| Unit viewer, visuals, asset host                                                                       | `unit_viewer.rs`, `visuals_session/`, `asset_host_manager/`, `app/asset_host.rs`                                                 |
| Game log tab                                                                                           | `app/game_logs.rs`, `game_log_list.rs`; script error mod labels: `pack_headers.rs`                                               |
| Opening paths and links                                                                                | `shell_open.rs`                                                                                                                  |
| Game shortcuts (`createGameShortcut`, `requestShortcutGame`)                                           | `app/shortcuts.rs`, `app/game.rs`                                                                                                |

Campaign map Landmarks view: `getBuildingsLandmarks(enabledMods, {campaign, culture?, subculture?, faction?, includeSettlementsAndPorts})` answers `{iconUrl?, regions: [{region, tiles, levels}], counts}`, the levels of the chains only that one region offers (from the Buildings model, enabled mods only, no pending rows). Each entry of `levels` (by level key) has `isSpecific`: the level needs exactly the picked faction, or with no faction the picked subculture. The renderer filters and counts by it for "Only specific to this faction/subculture". `counts` (`{cultures, subcultures, factions}`, by key) holds `{own, total}` for every value, whatever the query picks: the campaign's landmark chains that need exactly it, and all that show with it picked. The model keeps the last campaign's; the filter dropdowns show them. The renderer is in `components/esfMap/`.

Unit Viewer: `getUnitViewerDetails(sessionId, unitKey)` answers one unit of the built model; `getUnitViewerModVariants(sessionId, unitKey)` answers `{vanilla, mods: [{path, alone, step}], icons}` (the unit from vanilla, from vanilla plus each mod, and from the mods applied so far, in application order). The second loads the unit tables on first use ([CACHES.md](CACHES.md)).

"Visualize by mod": `getUnitViewerLookChanges(sessionId)` answers `{units: {unitKey: [modPath]}}`, the existing units whose look the mods change and the mods responsible. `getUnitViewerLookSides(sessionId, unitKey, modPaths)` answers `{vanilla, final, mods}`: each side's `variantMeshPath`, `visualParts` and `sessionId`, an asset session over that side's packs (`mods` are `modPaths` alone; `missing` when the unit does not exist with that mod alone). Side sessions belong to the catalog session: they don't count towards its cap of two and are dropped with it.

## Behaviour worth knowing

- **Game store.** `appFolderPaths.store` is `"steam"` or `"epic"` (missing means Steam). An Epic game has an empty
  `contentFolder` and no Workshop: the backend makes no Steam sidecar calls for it, and the renderer hides the Steam
  actions. See [NATIVE.md](NATIVE.md#epic-games-store).
- **Game switch.** Each request is numbered; one that finds a later one already activated a game stops. Feature handles,
  icons and viewer work of the previous game are reset. A switch to another game whose folders are missing on disk
  looks for it again; when it is nowhere, `requestGameFolderPaths` sends `{ game, folderPaths }` and nothing switches.
  Picks for a game other than the current one answer with the same event, not `setContentFolder`/`setWarhammer3Folder`.
- **Game shortcuts.** `--game <id>` (or `=<id>`) starts with that game. The first config read applies it over the saved
  `currentGame` (after recording what is on disk for change detection); a reload ignores it. When its folders are nowhere
  the saved game stays and `requestGameFolderPaths` follows `fromAppConfig`; a first run tries it before the other games.
  A second launch only focuses the window and, with `--game`, sends `requestShortcutGame` to the main page, which calls
  `requestGameChange` like the switcher. Until `sendMainPageReady` (and again while the page reloads) the latest request
  waits in the backend. `createGameShortcut(game, "desktop" | "menu")` builds every path itself and returns the file's.
- **Checked deletes.** The renderer's `Mod` is only an identifier: Rust looks it up in its own list, compares paths
  lexically against the game's configured folders (never resolving links) and refuses anything else (`mod_files.rs`).
- **Pack staging.** DB, LOC and text edits are staged in one Rust overlay. Every change is reported to all windows as
  `packStagingChanged` (names, sizes, revisions, never contents); each page applies it in `applyStaging` (`tauriApi.ts`).
  Saves are atomic; a locked target is retried as `<name>_modified.pack`.
- **Thumbnails.** The data and custom folder watchers also see `.png`/`.jpg` files and send `setModThumbnails`
  (`{path, imgPath, imgVersion}[]`, `imgVersion` the image's mtime in ms) for listed mods whose thumbnail changed or whose
  image was touched. Images in `whmm_backups` and `whmm_uploads_<id>` are ignored; Workshop images are not watched. Images are
  refreshed in one batch after they pause, and at the latest ten such pauses after the first one.
- **DB table tools.** All of them go through one command, `app_db_table_tool(request_json)`, with
  `{packPath, request: {tool, args}}`; the types are in `src/dbTableTools/`. A request reads the open pack, the other open
  packs, the enabled mods and vanilla (`PackOrigin`), staged edits included, and keeps nothing afterwards.
  `runDbTableTool` first waits for the pack's staged edits to reach Rust, without holding back later ones. A new tool is a
  `DbTool` variant plus its entry in `DbTableTools`; no new command. In the grid each tool is a hook that returns a
  `TableFeature` (`tableFeatures/types.ts`: menu items, keys, cell classes and notes, row filter, panel). Its rows are
  always indexes into the file, never positions in the sorted or filtered grid.
- **Viewer files changed on disk** send `viewerPackChangedOnDisk`, except for the app's own writes. A failed read sends
  `viewerPackLoadFailed` so the viewer shows the error.
- **Closing the viewer with staged edits** asks first: while a pack tab has any, the page holds `guardWindowClose`, and
  `closeWindow` closes without asking. Every close listener in the shim checks the guard, as Tauri destroys the window after
  any listener that does not prevent it. Closing the main window destroys every viewer window without asking.
- **Flows** run only on the Rust engine; an unsupported node type is refused (`UNSUPPORTED_NODE_TYPES`).
- **Workshop downloads.** After a subscribe or forced download, Rust asks Steam again until the content folder has a pack.
