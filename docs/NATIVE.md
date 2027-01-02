# The Rust app

WHMM is a Tauri v2 app (Windows x64, Linux x64; macOS is not built) over a Rust backend, with the React renderer in `src/`.
There is no Electron and no Node addon; the last commit with them is tagged `last-electron`. The porting notes are in the
git history of this file.

Also: [IPC.md](IPC.md), [CACHES.md](CACHES.md), [FLOWS.md](FLOWS.md), [HEADLESS.md](HEADLESS.md), [WH3_ASSET_HOST.md](WH3_ASSET_HOST.md), [NATIVE_PATCHES.md](NATIVE_PATCHES.md).

## Crates (`native/crates`)

| Crate                         | Contents                                                                                                                                                    |
| ----------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `whmm-core`                   | Pack reader and writer, DB/LOC codecs, compression, vanilla cache formats, XML and Lua checks                                                               |
| `whmm-esf`                    | ESF codec, Mixer faction removal, campaign save reading and editing                                                                                         |
| `whmm-compat`                 | Mod compatibility check                                                                                                                                     |
| `whmm-search`                 | Global search                                                                                                                                               |
| `whmm-features`               | Feature builders (Skills, Technology, Buildings, Ancillaries, Unit Viewer, Visuals, campaign map) and their caches                                          |
| `whmm-flows`                  | Flow engine                                                                                                                                                 |
| `whmm-native-patches`         | Native patch planning and helper protocol                                                                                                                   |
| `whmm-platform`               | What the headless tools share with the app: file identity, config and game tables, Steam install roots, control pipe endpoint. `whmm-backend` re-exports it |
| `whmm-backend`                | The app: state, commands, launch, updater, asset host, watchers. Uses `whmm-automation` for the reference walk of the low-detail assets                     |
| `whmm-tauri`                  | The shell (binary `wh3mm`): windows, webview commands, dialogs, asset protocol                                                                              |
| `whmm-steam`                  | Sidecar process that owns the Steamworks calls                                                                                                              |
| `whmm-launcher`               | `wh3mm` of the Linux package                                                                                                                                |
| `whmm-automation`, `whmm-cli` | Headless pack tools and MCP server ([HEADLESS.md](HEADLESS.md)). Neither builds `whmm-backend` (a dev-dependency of `whmm-automation` only)                 |

`rust-toolchain.toml` pins the toolchain; `.cargo/config.toml` links the MSVC CRT statically. `whmm-core`, `whmm-esf`,
`whmm-compat`, `whmm-search`, `whmm-features` and `whmm-flows` are `#![forbid(unsafe_code)]`. Feature-level contracts are in
the module docs of the code. The Buildings and Ancillaries queries take pending (unsaved) table rows from the renderer and
apply them to a copy; the built model itself is never changed.

`whmm-tauri` and `whmm-cli` use mimalloc (`#[global_allocator]` in their `main.rs`; libraries do not). It keeps freed memory,
so the backend schedules a collect about 2 s after a heavy job (`Backend::spawn_heavy`, `CollectAfter`; hook set by
`set_allocator_collect`), and `whmm-cli mcp` collects after each job. New heavy jobs should use them.

## Build and run

For a checkout on a Windows drive use Windows Node, Yarn and the MSVC Rust toolchain; run Cargo from `native/`.

| Command                                | Does                                                                                                                                                    |
| -------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `yarn start` (`yarn tauri:dev`)        | Builds the Steam sidecar, stages the runtime files beside the debug exe, serves the renderer on port 3100 and runs the app; rebuilds after Rust changes |
| `yarn build:renderer:tauri`            | Renderer only, into `dist-tauri/renderer` (`vite.config.mjs`); `yarn serve:renderer:tauri` is the dev server                                            |
| `yarn tauri:build` (`yarn build`)      | Release `native/target/release/wh3mm(.exe)` with its runtime files and `schema/`, no zip. A plain `cargo build` binary loads the dev server             |
| `yarn package:tauri` (`yarn package`)  | The release zip (below)                                                                                                                                 |
| `yarn build:cli`, `yarn build:cli:dev` | `whmm-cli`                                                                                                                                              |
| `yarn build:steam-worker[:dev]`        | The sidecar into `native/whmm-steam-pkg/`, checked against the vendored Steamworks library                                                              |
| `yarn tauri:smoke [exe]`               | Runs a built exe once on temp data (`WHMM_TAURI_SMOKE`): the main window must mount and answer; exit 0 if so                                            |

**Linux.** Ubuntu 22.04 or newer with `libwebkit2gtk-4.1-dev libjavascriptcoregtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev libsoup-3.0-dev`.
Use a checkout on the Linux file system with its own `node_modules` and `native/target`, never one shared with Windows.

**User data.** `WHMM_USER_DATA` overrides everything. Release builds use the folder the Electron releases used
(`%APPDATA%\wh3mm`, `$XDG_CONFIG_HOME/wh3mm`); development builds use `%LOCALAPPDATA%\wh3mm-tauri-dev`
(`$XDG_DATA_HOME/wh3mm-tauri-dev`), never the real one. The WebView2 profile is `<userData>\webview2`.

Other variables: `WHMM_SCHEMA_DIR` (schema folder, needed to run a bare debug exe), `WH3_ASSET_HOST_PATH` (development),
`WHMM_TEST_DIALOG_ANSWERS` (scripted dialog answers).

## Tests

- `yarn test:rust`, `yarn check:rust`, `yarn lint:rust` (or `-p <crate>`); `yarn test` for Vitest (renderer, scripts).
- `cargo test -p whmm-steam --features test-fake` runs the sidecar protocol against a fake; it never initializes Steam.
- Flow tests load ONNX Runtime from `node_modules/onnxruntime-node`, or `WHMM_ONNXRUNTIME_PATH`.
- Goldens recorded from the former TypeScript backend are frozen under `test/fixtures`; their writers are gone, so
  changing one is a deliberate, reviewed edit.
- The `test-harness` feature of `whmm-backend` is for tests only ([IPC.md](IPC.md)): `cargo tree -p whmm-tauri -e
  features,no-dev` (and `-p whmm-cli`) must not show it.
- Generated bindings: `WHMM_UPDATE_BINDINGS=1 cargo test -p whmm-tauri tauri_bindings` and `-p whmm-backend bindings`.
- `scripts/headless-parity.mjs` checks `whmm-cli` against recorded answers ([HEADLESS.md](HEADLESS.md)). Its
  `response_limit` cases need a short temporary folder path.
- CI (`.github/workflows/native.yml`) runs the Rust tests and the Tauri Vitest suites and builds both zips. For a pushed `v<version>` tag it also makes a draft release ("Release checklist").

## Shell

- Windows `main`, `viewer` (and `viewer-<n>`, opened for one pack: default size, not remembered), `skills`,
  `tech_trees` are undecorated; `TopBar` draws the buttons. Native file drop is off so
  HTML5 drag and drop works; popups are denied and HTTP(S) links open in the system browser.
- CSP is in `tauri.conf.json` (the Linux asset origin in `tauri.linux.conf.json`). The Tauri CLI finds both itself. Never
  pass `--config .../tauri.conf.json`: it is merged last and puts the Windows CSP back, which blocks every image on Linux.
- Assets are served by the `whmm` protocol, `http://whmm.localhost/<host>/<path>` (Linux `whmm://localhost/...`).
  On Windows the map images are fetched in ranges (`src/utility/fetchInRanges.ts`).
- Unsaved DB/LOC and text edits are one staging overlay in the backend ([IPC.md](IPC.md)).
- A web view process failure is logged (`web_process.rs`, Windows; `webview2-com` must stay on the release wry uses).

## Game shortcuts

`app/shortcuts.rs` writes them; the argument and the switch are in [IPC.md](IPC.md#behaviour-worth-knowing). Creating one
again replaces it, which repairs it after the app's folder moved. Icons are the switcher's pictures (embedded from
`src/assets/game_icons`), written to `shortcut_icons/` in the user data folder.

- **Windows:** `WH3 Mod Manager - <game>.lnk` on the desktop or in the user's Start menu (`Programs`), both asked for as
  known folders (the Desktop may be in OneDrive), made with `IShellLinkW`. The icon is the PNG in an `.ico` container.
  Nothing is pinned to the taskbar: Windows has no supported way for an app to do it.
- **Linux:** `wh3mm-<id>.desktop` (mode 0755) in `$XDG_DATA_HOME/applications` or the desktop folder of
  `user-dirs.dirs`. `Exec` runs the launcher (`WHMM_LAUNCHER`), not `wh3mm-app`. Some desktops show no desktop icons or
  ask the user to trust the file first.

## Steam sidecar

`whmm-steam` owns every Steamworks call; the backend starts it (`steam_worker.rs`) from `resources/` with the vendored
`steam_api64.dll` / `libsteam_api.so` beside it. Stdout is newline-delimited `{"msg": ...}`. A live check is manual: with
Steam logged in, subscribed ids and the state of a known item.

## Epic Games Store

Windows only. `app/epic.rs` finds and judges installs; `app/launch_epic.rs` starts them.

- **Discovery.** Steam is looked for first. Otherwise `%ProgramData%\Epic\UnrealEngineLauncher\LauncherInstalled.dat`
  (then `EpicGamesLauncher\Data\Manifests\*.item`) is read; an install needs the game's executable and
  `data\manifest.txt`. Pharaoh and Dynasties share `Pharaoh.exe`, so a folder is assigned only when its name or display
  name tells them apart. A folder picked by hand is Epic when it has `.egstore` and is not below `steamapps\common`.
- **State.** `gameFolderPaths.<game>.store` is `"epic"`, `contentFolder` is empty. Folders count as configured through one
  rule (`epic::folders_are_configured`, `areGameFoldersConfigured` in `src/gameFolderPaths.ts`). `<game>\mods`, up to two
  folders deep, is the implicit mod source `epicMods`.
- **No Steam.** No sidecar calls, `appmanifest_*.acf` or `steam_appid.txt`. The last game update is the time of
  `data\manifest.txt`. Native patches are not applied (a log line and toast say so).
- **Launch.** The game only runs with arguments from the Epic Games launcher. After the mod list is written the backend
  stops a running `Launcher.exe` of this install, opens
  `com.epicgames.launcher://apps/<AppName>?action=launch&silent=true`, waits up to 90 s for a new process inside the game
  folder whose command line has `-AUTH_PASSWORD=`, stops it, and starts the game with the save and mod-list arguments
  followed by that command line's arguments, byte for byte. The app name comes from `.egstore\*.mancpn` (the largest
  manifest is the base game), else from the launcher's data. These arguments are credentials: they are only held in
  `Secret`, whose `Debug` is redacted, and are never logged.

## Tauri package for Windows

`yarn package:tauri` (`scripts/package-tauri.cjs`) type-checks, checks the bundled hosts, builds the sidecar, the app and
`whmm-cli` and writes `out/make/zip/win32/x64/wh3mm-win32-x64-<version>.zip`, files at its root. It overwrites a zip of the
same version.

- **Contents** (`manifest()`; repository files are listed in `scripts/tauri-runtime-files.cjs`, also used by the development
  staging): `wh3mm.exe`, `onnxruntime.dll`, `whmm-cli.exe`, `LICENSE`, `licenses/THIRD-PARTY-NOTICES.txt`, `schema/`, and under
  `resources/`: `WH3AssetHost/`, `luaSocket/`, `mimalloc/`, `WH3NativePatchHelper.exe`, `whmm-steam.exe`, `steam_api64.dll`,
  `MicrosoftEdgeWebview2Setup.exe`, `scripts/out/vanilla-pack-compression-by-extension.csv`.
- **WebView2 bootstrapper.** Downloaded from Microsoft's permanent link into `%LOCALAPPDATA%\whmm-build-cache\webview2`; the file
  changes, so each use requires a valid Authenticode signature of "Microsoft Corporation".
- **Guards.** A missing or empty input, a non-x64 binary (the bootstrapper alone is x86), differing versions, a `whmm-cli` that
  does not start, or an app that is a debug or `devUrl` build or has the updater's test endpoint stops the build. The zip is
  read back and compared with the manifest byte for byte.
- **Third-party notices** (`scripts/third-party-notices.cjs`): Rust crates, renderer npm packages, styles, ONNX Runtime, the zstd decoder of a launch patch. A
  component without a licence text stops the build unless listed in `REVIEWED`. WH3AssetHost.exe has its own, `tools/WH3AssetHost/THIRD-PARTY-NOTICES.txt`.

## Tauri package for Linux

`yarn package:tauri` on Linux x64 (`scripts/package-tauri-linux.cjs`) writes `out/make/zip/linux/x64/wh3mm-linux-x64-<version>.zip`, a self-contained folder with WebKitGTK 4.1 and GTK. Build it on Ubuntu 22.04, the oldest target: the script refuses any program that needs a glibc newer than 2.35. It needs the Linux build packages of `tauri build`, `patchelf`, `update-mime-database` (`shared-mime-info`), the GTK data packages (`adwaita-icon-theme`, `hicolor-icon-theme`) and the SVG image loader (`librsvg2-common`), and takes every library and data file from that machine, so rebuild for each release to pick up WebKitGTK security updates. The Windows zip is unaffected. `.github/workflows/native.yml` builds both zips and keeps them as short-lived workflow artifacts; it releases nothing.

- **Layout.** `wh3mm` (launcher, `whmm-launcher`, links only the C runtime), `wh3mm-app` (the Tauri program), `whmm-cli` (the Rust program; works from any folder), `libonnxruntime.so.1`, `lib/` (bundled libraries, WebKit helper processes, pixbuf loaders, input methods), `share/` (GTK settings schemas, Adwaita icons, MIME database), `resources/` (`whmm-steam`, `libsteam_api.so`, `luaSocket/`, `WH3NativePatchHelper.exe`, `WH3AssetHost/`, compression CSV), `schema/`, `licenses/`, `package-files.txt` (the list of the package's files, used by the updater). No links; Unix permissions are stored in the zip.
- **Windows inputs.** The LuaSocket DLL, the native patch helper and WH3AssetHost are Windows programs that run under Proton. They are build outputs under `tools/`: the first two are tracked, and packaging downloads WH3AssetHost if it is missing (see `WH3_ASSET_HOST.md`). Packaging stops, naming the file, if one is missing or not an x64 PE. The LuaSocket DLL is rebuilt with `tools/luaSocket/src/build.ps1` (MSVC; see `tools/luaSocket/readme.txt`).
- **Manifest.** `BUNDLED_LIBRARIES` pins the library set: the script computes what the programs need and stops when it differs, so a new dependency is looked at. `HOST_LIBRARIES` lists what is never bundled: glibc, libstdc++/libgcc (the system's graphics drivers may need newer ones than Ubuntu 22.04 has, and a bundled older copy would be loaded first), GL/EGL/GBM/DRM, Wayland, X and xkbcommon client libraries, fontconfig/freetype/harfbuzz (they must match the system's font configuration) and base libraries they load themselves. Every `NEEDED` entry of every ELF file must be in one of the two. The finished zip is read back against the manifest and its permissions checked.
- **Relocation.** `libwebkit2gtk` has the folder of its helper processes compiled in. The script replaces it with a same-length `/proc/self/fd/200/...`, and the app opens `lib/` as close-on-exec descriptor 200 (`whmm-tauri/src/linux.rs`). Nothing depends on the working directory, and no other program inherits the descriptor. Libraries, helpers and modules find each other by `$ORIGIN` run paths; the app itself is found through `LD_LIBRARY_PATH`, which it removes from its environment before starting anything.
- **Environment.** The launcher records the user's value of every variable it sets (`WHMM_HOST_ENV_<NAME>`); every place that starts a program calls `whmm_core::host_env::restore`, so Steam, the game, `xdg-open` and the rest get the user's own environment. A new place that starts a program must call it too (`whmm-backend/src/host_env_tests.rs`).
- **Starting.** The launcher tries (1) a normal start, (2) safer graphics (`WEBKIT_DISABLE_DMABUF_RENDERER=1`, with the NVIDIA driver also `__NV_DISABLE_EXPLICIT_SYNC=1`), (3) the system's WebKitGTK if installed. An attempt failed only when the app ended before its main page reported ready (`app_main_page_ready`, sent once the page is mounted and has its first state, with or without a game folder; `app_control_ready` still means "the mod list can be controlled" and is not used for this), other than by exit code 0 or a signal to the launcher; a web process that dies before that makes the app exit with code 70. There is no time limit, so two instances never run at once. The attempt that worked is kept per app version in `linux-start.txt` in the user data folder. When all fail, the message goes to stderr, to `linux-start.log` there, and to `zenity`, `kdialog` or a GTK dialog, naming missing files or libraries (English only). Without a display (exit 78) nothing else is tried.
- **By hand.** A window that stays blank cannot be detected: start with `wh3mm --safe-graphics`, `--system-webkit` or `--normal-graphics`, or set `WHMM_START=safe|system|normal`. A chosen start is the only attempt and is not remembered.
- **Running window.** A web process that dies is logged and its window reloaded once (staged pack edits live in Rust and survive); a second death within a minute shows a message instead.
- **Undecorated windows on Linux.** Every app window (main, viewers, skills, tech trees) has no native frame; `TopBar` draws the buttons and is the drag region (`main-window-controls.json` lists `windows` and `linux`). Moving, double click to maximize and the 5 px resize inset are Tauri's own (`_NET_WM_MOVERESIZE` or `xdg_toplevel.move/resize`). The inset covers the outer 5 px of a scroll bar at the window edge. The builders create each window hidden and show it afterwards: tao removes the title bar with a GTK title bar widget on Wayland, and done on a shown window this changes the window size at every start. System dialogs and the launcher's messages keep their native frame. There is no close question for unsaved pack edits, as on Windows.
- **Started programs.** Programs the app starts (Steam, Flatpak, Snap, protontricks, `xdg-open`, the native patch helper) get the user's own environment and a session of their own (`whmm_core::host_env::restore` and `detach`, `setsid`), so closing the app or its terminal does not end them.
- **Updater.** The launcher stays the parent of `wh3mm-app`, passes on arguments, signals and the exit code, records its own path in `app-control.json` and is also the updater's helper ("App updater on Linux").
- **Own folder only.** A packaged app (both systems) looks for its files (asset host, patch helper, LuaSocket, ONNX Runtime, compression table, schemas) only inside its own folder, apart from paths given by the shell. Development also looks in the repository it was built from (`launch_resources::development_root`, `schema_dir`).
- **Windows-only features.** AssetEditor starts nothing on Linux and says `windowsOnlyFeature` in the app's language. 3D previews, the Unit Painter, the optimiser and "Check visual assets" run WH3AssetHost through Protontricks (experimental, see `WH3_ASSET_HOST.md`); without it they say `protontricksRequired`.
- **Quitting.** SIGTERM quits like closing the app, so the window state and config are saved. A Steam sidecar still running 3 s after quit began is killed through the app's own child handle, except one that uploads or updates a Workshop item. Under Wayland (where a window cannot know its position) the saved position is neither restored nor overwritten.
- **Opening files and links.** `xdg-open` is watched for 1 s: missing, or failing within that time, is an error as on Windows; a program that keeps running is not waited for.
- **Not included.** TLS and gvfs GIO modules (pages are local; the file dialog shows local files), GStreamer plugins (the app plays no media), print backends, input method modules of ibus and fcitx (GTK's own, including Wayland and XIM, are included), GTK translations (the system's are used when GTK 3 is installed).

## Release checklist

Before the tag:

1. Run `yarn set-version <version>` (or `major`, `minor`, `patch`) and commit the result. It sets `package.json`, the Cargo workspace (`native/Cargo.toml`, `native/Cargo.lock`) and the MCP server version in the headless parity golden; CI and the package scripts refuse a difference between `package.json` and `native/Cargo.toml`.
2. Licences: read the "licences to check" the package scripts print. Nothing else is open; what ships and why is under "Licences" below.

The release:

3. Push the tag of the commit to release: `git tag v<version>`, `git push origin v<version>`. CI first checks that the tag names the version, then runs all tests, builds both zips (Linux on an updated Ubuntu 22.04, the oldest target) and, only if everything passed, creates a **draft** release with them (job `draft-release`). Users see nothing yet: the updater reads `releases/latest`, which leaves out drafts.
4. Test the zips of the draft: start, a game launch, and on Windows the in-app update from the previous release, which needs a fake release server because the updater cannot see a draft. Try the Linux zip on a real Linux desktop or Steam Deck (it has only run under WSL): start, window move and resize with a real mouse, Steam, game launch, clipboard under Wayland.
5. Write the release notes in the draft and publish it as the latest release. From then on the updater offers it.

If something goes wrong: after a random CI failure, re-run the failed jobs; a re-run replaces the zips of a draft and refuses a published release. For a bug, delete the draft and the tag, fix it, and tag the new commit. Once published, never reuse a version.

Always:

- Every release carries **both** zips, `wh3mm-win32-x64-<version>.zip` and `wh3mm-linux-x64-<version>.zip`: the updater treats a release without a zip for its system as no update, and the one of 2.33.0 takes the only zip of a release whatever its system. So never publish by hand with one zip and add the other later.
- `https://shazbot.github.io/WH3-Mod-Manager/download/` downloads the zip of the latest release for the visitor's system (Windows or Linux; any other system gets both buttons). The page (`site/download/index.html`, published by `.github/workflows/pages.yml`) finds the zips by the names `wh3mm-win32-x64*.zip` and `wh3mm-linux-x64*.zip`, so keep those prefixes.
- Release again when WebKitGTK or GTK get security updates: the Linux zip carries its own copies.

## Licences

- **Notices.** `scripts/third-party-notices.cjs` writes `licenses/THIRD-PARTY-NOTICES.txt`; texts that no installed package has are in `scripts/licences/`. A new version of `onnxruntime-node` needs its own `ThirdPartyNotices.txt` there, a new react-icons set an entry in `ICON_SETS`, a new Game Icons icon its author in `GAME_ICON_AUTHORS`; the build or `test/packageTauri.node.test.ts` stops until then.
- **Icons.** Font Awesome and VS Code icons are CC BY 4.0, Game Icons CC BY 3.0: the notices name the authors.
- **Steamworks.** Only the redistributable library ships, unmodified, under section 1.1(b) of Valve's SDK Access Agreement.
- **WebView2.** Microsoft's terms (sections 2 and 9) want users to accept them and to be told about data collection: the question before the installation (`webview2.rs`), the notices and the README do that.
- **Linux libraries.** The zip has LGPL and other copyleft libraries, WebKitGTK with a changed path. `licenses/LINUX-LIBRARIES.txt` names the exact Ubuntu version of each with its Launchpad source address and the script that changes WebKitGTK, and promises the source to anyone whose address stops working. The sources are not attached to a release (about 400 MB); keep that promise as long as a release is offered.

## App updater

Code: `whmm-backend/src/app/update/` (`release.rs`, `unpack.rs`, `processes.rs`, `script.rs`, `helper.ps1`), called from `whmm-tauri/src/update.rs`. Windows and the packaged Linux app ("App updater on Linux" below): elsewhere, and in development, `app_update_prepare` fails. The bullets below describe Windows where they name its files.

- **Check.** Removes stale `%TEMP%\wh3mm-update-<pid>` folders (real folders only; kept when the pid runs or the helper holds `helper.lock`), then reads the latest release. Only a zip named for the running system counts (`win32` or `linux` as a part of its name); a release without one is no update, so **every release must carry both zips**.
- **Prepare.** Refusals (development, system, an update already running, no write access) are errors like any other failure, so the error box shows the reason; an update already running is not disturbed. The URL must be the asset URL of the latest release as Rust fetched it. Download: https only, at most 5 redirects, hosts `github.com`, `objects.githubusercontent.com`, `release-assets.githubusercontent.com`; status 200; size equal to the asset's `size` (and `Content-Length`); SHA-256 `digest` when given; 60 s stall timeout; 1 GiB limit. Unpack: no entry leaves staging, no links or duplicate names, at most 50,000 entries and 4 GiB, CRC checked, one top folder allowed, `wh3mm.exe` (`MZ`) required.
- **Apply.** Fails, naming them, while other programs run from the install folder (the app's own `whmm-steam`, `WH3AssetHost`, `WH3NativePatchHelper` and helper processes are stopped by its exit). Starts `update.cmd`/`update.ps1`, waits 30 s for `update-ready` (else `update-cancelled` and the process tree is killed); the app then exits. Its `ExitRequested` handler also flushes pending config writes.
- **Helper.** Waits for the app, then 30 s for programs in the install folder (any left: nothing changes). Refuses links, and a file/folder mismatch. Each replaced file is moved to `<install>\.wh3mm-update-backup-<random>\files`, the new one is copied beside the target, flushed and renamed; `wh3mm.exe` last; other files are not touched. A file held by something else (sharing or lock violation, access denied) is retried for up to 15 s per operation, in the swap and in the undo; other errors fail at once. An error undoes everything and starts the old version; if the undo fails the app is not started and the backup stays. Log: `<user data>\update.log`.
- **Power cut.** Nothing resumes by itself. Before the swap: the install is unchanged. During it: some files are new, some old, possibly a `*.wh3mm-new-*` file, and one file (maybe `wh3mm.exe`) may exist only in the backup folder; `journal.txt` there lists what was being replaced. Copying `files` back over the install restores it.
- **Test build.** The cargo feature `update-test-endpoint` (off by default) reads the release URL from `WHMM_UPDATE_TEST_RELEASE_URL` and allows http on 127.0.0.1.

## App updater on Linux

`whmm-backend/src/app/update/linux.rs` and `whmm-launcher/src/update.rs`. Check, download, verification and the question are those of Windows.

- **Allowed** only when the app is `wh3mm-app` started through the `wh3mm` beside it (`WHMM_LAUNCHER`) and every file of `package-files.txt` is there. A development run, another layout or a damaged package is refused with the reason.
- **Unpack.** Of the zip's permissions only "executable" counts: files become 0755 or 0644 (never setuid or the like); links, pipes, sockets and devices are refused; `wh3mm`, `wh3mm-app`, `node` and the two WebKit helper processes must be executable x86-64 ELF files; every file of the new `package-files.txt` must be there. Staging is `wh3mm-update-<pid>` in the temporary folder, created with mode 0700 and refused when the name is taken.
- **Running programs** are found by `/proc/<pid>/exe` inside the installation folder (links resolved, ` (deleted)` names included). The app's launcher, WebKit processes and `whmm-steam` end with it; the CLI, an MCP server (`whmm-cli`) or another copy block the update by name. Processes of other users cannot be read: they are not counted, and they keep running on the files they opened.
- **Helper.** The installed launcher itself, `wh3mm --apply-update <plan>`, run from the installation folder, so the temporary folder may be mounted `noexec`; it has the user's environment. It locks the installation folder (`flock`), so a second helper gives up and a launcher started meanwhile says that an update is being installed. It writes `update-ready`, waits for the app and the launcher, then 30 s for other programs from the folder, shows a progress window through `zenity` or a `kdialog` notice if present, and at the end starts `wh3mm` again, detached.
- **Replacement.** Refuses links and file/folder mismatches. The journal in `.wh3mm-update-backup-<random>` lists everything before anything changes; each replaced file gets a second hard link in the backup (a copy with permissions and time where the file system has no hard links), each new file is written and `fsync`ed beside its target, and only then are they renamed over the old ones, `wh3mm-app` and `wh3mm` last. No file is ever missing. Folders are `fsync`ed before the journal says `done`. An error undoes everything, restarts the old version and then says why; if the undo fails nothing is started and the message names the backup.
- **Old files.** As on Windows, files the update lacks stay, except files under `lib/` that the installed `package-files.txt` lists and the new package does not have: a leftover library or GTK module could be loaded by the new version. The user's own files are not listed and stay.
- **Power cut or killed helper.** Nothing resumes by itself. The launcher sees a journal without `done`, does not start, and says to run `wh3mm --repair-update` (which restores the previous version from the backup) or to unpack the download into a new folder. Cut before the journal was complete: nothing had changed and the app starts.
- **Options and start mode.** The updated app is started without command line options: as described under "By hand", a start chosen with `--safe-graphics` and the like is not remembered. `WHMM_START` in the user's environment still applies. The remembered start mode belongs to a version, so the new one tries the normal start again.
- **Log.** `<user data>/update.log`, with the home folder written as `~`.

## WebView2 missing

`whmm-tauri/src/webview2.rs`. Windows only; it runs before the Tauri runtime is created.

- **Check** (`platform::webview2_installed`): `tauri::webview_version()`, which is the loader's `GetAvailableCoreWebView2BrowserVersionString`, the call window creation depends on. It covers the per-machine and per-user installs Microsoft documents and `WEBVIEW2_BROWSER_EXECUTABLE_FOLDER`.
- **Missing.** A Yes/No box. No: the download address, exit 1. Yes: `resources\MicrosoftEdgeWebview2Setup.exe /install` (Microsoft's progress window, not elevated by WHMM, so a user without rights gets a per-user install), after `WinVerifyTrust` and a signer check for "Microsoft Corporation"; messages are pumped while waiting. Then the start goes on in the same process. If the installer reports success but the runtime is not seen, WHMM restarts once with `WHMM_WEBVIEW2_RETRIED=1`, and that process asks nothing. A missing or unsigned bootstrapper, a failed or cancelled install (with exit code) show the address and exit.
- **Window creation fails anyway** (a webview error from the first window; Tauri would panic without a message): the same question, then one restart. After that restart only a message.
- The boxes are topmost, so they are seen after an update (`helper.ps1` starts the app and closes its own window as soon as the app is idle).

## Electron leftovers

Releases up to 2.x were Electron apps. Their in-app update only adds and overwrites, so the Electron files stay in the install folder; the app removes exactly those (`whmm-backend/src/app/leftovers/`).

- **List.** `leftovers/electron_files.txt`, embedded in the exe: CRC-32, size and path of every file of the published Windows releases that the Tauri package does not have, and the folders they had without files. `node scripts/update-electron-files.cjs` rewrites it from the releases of `Shazbot/WH3-Mod-Manager`, reading only the zip directories (HTTP range requests, no login); versions 3 and later are left out. Now 167 releases, 2,576 entries, 938 paths, 172 KB. `test/packageTauri.node.test.ts` fails when a file of the package manifest is listed, so **adding a file to the package may need the list rewritten**.
- **When.** Three seconds after the main window is up, on its own thread, only in a release build (not the smoke run), for an exe named `wh3mm.exe` that is not under a cargo target folder, and only while `resources\app\package.json` names `wh3mm`. No update can start while it runs.
- **What.** A file goes only if path (without case, as Windows), size and CRC-32 match a listed one; it is checked and deleted through one handle that keeps others from writing. A read-only file goes too. Kept: changed files, links, anything behind a junction, unlisted files. If the root holds an `.exe` that neither app shipped, the root files and `locales` are left alone. Then the listed folders that are empty are removed, deepest first.
- **Retry.** `resources\app\package.json` is removed last and stays while any file could not be removed, so a later start continues after a locked file or an interrupted run.
- **Log.** One line per removed, kept and failed file and a summary with counts, bytes and time, in the app log. No message in the UI.
- **User data.** Nothing in `%APPDATA%\wh3mm` is touched, including what Electron's browser kept there.
