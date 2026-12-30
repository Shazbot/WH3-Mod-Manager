# Headless pack tools

The headless tools read and write WH3 pack files without starting the app. They are one Rust program, `whmm-cli` (`native/crates/whmm-cli` over `whmm-automation`), which is the command line and, as `whmm-cli mcp`, the MCP server. It needs no Node.js and no other files: the WH3 schema and all codecs are part of the program, and it works from any folder. Unknown RMV2 versions or layouts remain explicitly unsupported rather than guessed.

The TypeScript tools this replaced (`src/cli`, `src/mcp`, `src/automation`) were last present in commit 732f20cb. `scripts/headless-parity.mjs` compares the program with the answers recorded from them.

## Build and run the CLI

```sh
yarn build:cli        # release build: native/target/release/whmm-cli(.exe)
yarn build:cli:dev    # quicker development build in native/target/fast-dev (rust-lld on Windows)
yarn cli --help       # builds the development profile and runs it
whmm-cli pack info /absolute/path/to/example.pack --format json
whmm-cli pack list /absolute/path/to/example.pack --path-prefix db/ --limit 100 --format json
whmm-cli pack list /absolute/path/to/example.pack --glob '**/*.dds' --format json
whmm-cli pack read /absolute/path/to/example.pack scripts/example.lua --output /absolute/path/to/example.lua
```

In the examples below `whmm-cli` stands for the program wherever it is: a packaged app folder or `native/target/release`.

All packages ship it in the app folder, beside the app: `whmm-cli.exe` on Windows (with version resources and a UTF-8 code page manifest), `whmm-cli` in the Linux Tauri package. There is no macOS package. From a packaged Windows folder:

```powershell
.\whmm-cli.exe --help
.\whmm-cli.exe pack info 'D:\mods\example.pack' --format json
```

A caller must read both standard output and standard error: the result is on standard output, while diagnostics (warnings, resolved pack names), progress and cache statistics are on standard error. Check the exit code as well.

`whmm native status` is still in the help text (it is part of the recorded help output) but fails as not available: the program has no separate addon to report.

Globs match complete internal paths. `*.dds` matches only root-level files; use `**/*.dds` to find DDS files in nested folders too. Quote glob patterns so your shell passes them to the CLI unchanged. Use forward slashes in patterns even when the returned pack paths contain backslashes.

### Pack names and file globs

Any input pack (`packPath`, `packPaths`, `vanillaPackPaths`, `sourcePackPaths`, `baselinePackPath`/`--baseline`, `beforePath`, `afterPath`) can be a bare file name ending in `.pack`. If no such file exists relative to the working directory, it is looked up in the game data folder and then in the workshop content folder (`<id>/<name>.pack` under each workshop item). The data folder comes from `gameDataPath`/`--game-data` when supplied, otherwise from the usual game data discovery below. The workshop folder comes from WHMM settings (`gameFolderPaths.wh3.contentFolder`), otherwise it is derived from a Steam data path (`steamapps/common/<game>/data` → `steamapps/workshop/content/1142710`). A data folder hit wins over workshop copies. A name found in several workshop items fails with `CONFLICT` and lists the candidates, and a name found nowhere fails with `INVALID_ARGUMENT`. Each resolution adds a `PACK_NAME_RESOLVED` info diagnostic on stderr. Under MCP, the data and workshop folders must be inside the read roots. Output paths are never resolved this way.

`pack read` (`pack_read_file`) also accepts a glob as the file path when there is no exact match. The glob follows the `pack list --glob` rules and must match exactly one file. Several matches fail with `CONFLICT` and list up to 20 of them.

```sh
whmm-cli pack read pj_console.pack '**/pj_console.lua'
```

Use `--with-vanilla` on commands that resolve supporting assets: `pack validate`, `pack subset`, `pack textures`, `pack diff --affected-units`, `asset users`, `asset resolve`, `asset references`, `asset materials`, `loc lookup`, and `unit resolve`. For example, validate a mod whose textures are supplied by the base game without writing an input JSON file:

```sh
whmm-cli pack validate /mods/example.pack --with-vanilla --format json
whmm-cli pack validate /mods/example.pack --with-vanilla --game-data '/games/Total War WARHAMMER III/data' --format json
```

Game data discovery checks, in order, explicit `--game-data` (`gameDataPath` in JSON/MCP), `WHMM_GAME_DATA_PATH`, native WHMM settings (`wh3mm/config.json`), Windows WHMM settings under WSL, then Steam libraries. Under WSL, saved Windows paths are converted to WSL paths automatically. Steam discovery reads library metadata and `appmanifest_1142710.acf` to find the game install directory. Explicit overrides are authoritative; unavailable automatic candidates are skipped. If discovery cannot find readable data, pass `--game-data <directory>` or set `WHMM_GAME_DATA_PATH`.

Only packs listed in that directory's `manifest.txt` are included, in manifest order; unrelated mod packs in the data directory are excluded. Missing or empty manifests fail explicitly. Explicit `vanillaPackPaths` precede the manifest packs, supporting mods take priority over vanilla, and the target pack is highest. For affected diffs, the before and after target packs are loaded in separate environments. MCP and JSON requests use `"withVanilla": true` with the same discovery and filesystem permissions; configured read roots must allow the settings/config metadata, manifest, and base game packs. The flag adds resolution providers; subset copying still requires `--include-vanilla` in `selfContained` mode. Other command-specific fields still use `--input` as before.

The CLI defaults to readable text. Use `--format json` for the full `{ ok, data, diagnostics }` or `{ ok: false, error }` envelope; result data goes to stdout and diagnostics go to stderr. `pack diff --affected-units --format checklist` prints compact review rows. Progress is enabled on interactive stderr; use `--progress` in scripts or `--no-progress` to suppress it. Throttled messages identify loading, comparison, indexing, traversal, and enrichment phases and leave JSON stdout unchanged. Exit codes are `0` success, `1` unexpected error, `2` invalid arguments, `3` I/O or access failure, `4` unsupported operation/format, `5` validation or conflict, and `130` cancellation.

Use `--input <json-file>` for complex requests. The file contains operation fields; the command supplies the operation name and positional pack/table paths. Use it with `pack validate` to supply supporting `packPaths` and `vanillaPackPaths`, or use `--with-vanilla` to include base game packs automatically. For example, `pack table query` accepts:

```json
{
  "filters": [{ "field": "unit", "op": "eq", "value": "wh_main_emp_inf_swordsmen" }],
  "sort": [{ "field": "unit", "direction": "asc" }],
  "columns": ["unit", "category"],
  "offset": 0,
  "limit": 100
}
```

`pack table patch`, `pack write`, `pack create`, `pack subset`, and the `asset` commands also accept JSON operation fields. Inspect `whmm-cli --help` for all commands and flags. Outputs use copy-on-write publication, and existing destinations are rejected by default; pass `--overwrite` to replace an output atomically.

## Extract folders

`pack extract` accepts ordered pack paths and repeatable `--folder` options. Folders match recursively on directory boundaries, case-insensitively; omit them to extract every file. Internal paths are retained beneath `--output`. Later packs override earlier packs at the same internal path; table rows from different files are not merged.

```sh
whmm-cli pack extract base.pack override.pack \
  --folder script --folder ui --output /tmp/extracted --format json
```

Use `--with-vanilla` to discover the game data directory through the existing settings/environment/Steam discovery, or supply `--game-data`. Only manifest-listed packs are included. `--language` selects a localization pack and defaults to `en`; other `local_<language>.pack` files are excluded. Explicit pack paths take priority over vanilla. Use repeatable `--loose-file <internal-path>` options to also include selected manifest-listed loose files. These selections override vanilla pack entries at the same path; explicit packs still take priority. Loose-file selections are included independently of folder filters, and must remain inside the discovered game data directory. Supported language codes are `br`, `cn`, `cz`, `en`, `fr`, `ge`, `it`, `kr`, `pl`, `ru`, `sp`, `tr`, and `zh`.

Supported DB/LOC files default to RPFM TSV exports at `<internal-path>.tsv`. `--keys-first` moves key columns first, retaining relative schema order within keys and other columns. Rows keep source order. Exports use four-decimal floats, exact I64 integers, lowercase booleans, uppercase hexadecimal colours (including schema-annotated RGB groups), padded metadata rows, escaped tabs/newlines, and UTF-8/LF with a final newline. LOC control characters use two backslashes; DB control characters use one. Ordinary quotes and backslashes remain literal. These options do not change existing GUI exports. Unknown table schemas or versions are retained as raw payloads at the original internal path, with `EXTRACT_RAW_TABLE` warnings. Files that cannot be read, decoded, or converted (including malformed supported tables) are skipped with `EXTRACT_FILE_FAILED` warnings, and extraction continues. `--table-format raw` extracts all files without table conversion and cannot be combined with `--keys-first`.

For the seven folders versioned in `wh3dump` (including its two loose text files):

```sh
whmm-cli pack extract --with-vanilla --language en \
  --folder db --folder documentation --folder script --folder script_data \
  --folder text --folder ui --folder variantmeshes \
  --loose-file text/build_info --loose-file text/default_keys.xml \
  --keys-first --output /tmp/wh3dump-export --format json
```

Extraction includes all asset formats, including PNG, DDS, TGA, and rigid models ignored by that repository. It does not read `.gitignore`. Use a fresh output directory to compare with an existing dump from the same game version. `--overwrite` replaces existing destination files but retains unrelated and stale files. It never synchronizes or deletes files. CLI JSON input files must be outside the extraction directory.

Destination collisions and source aliases are checked before writing. Files publish atomically and source snapshots are checked during extraction. Per-file read/decode/conversion failures do not abort the batch: the command exits successfully, with `complete: false`, a `skippedFiles` count, and a `failures` list containing each path, source, error code, and reason. A skipped file creates no output and leaves any previous destination untouched. Cancellation, source changes, filesystem-policy/access violations, unsafe paths, destination conflicts, and output-write failures still return nonzero and may leave completed files; temporary files are cleaned up. JSON results also include resolved source packs, extraction/TSV/raw counts, unsupported-table and shadowed-file counts, and bytes written. `--report` writes this summary and diagnostics; progress stays on stderr. The shared MCP operation is `pack_extract`, with `packPaths`, `folders`, `looseFiles`, `outputPath`, `withVanilla`, `gameDataPath`, `language`, `tableFormat`, `keysFirst`, `overwrite`, and `reportPath` fields, under the usual read/write-root policy.

## Automation caches

The CLI and MCP server keep a 128 MiB retained-memory cache by default. Set `--cache-memory-mib` to an integer from 1 through 1024. The limit bounds the cache's own estimate of what it retains; it is not the process's total memory use. It holds pack indexes, decoded DB/LOC tables, XML references and model metadata; a one-request CLI process does not keep what a scan over every asset reads.

The one disk cache is the per-pack visual reference files. The CLI writes them by default under `%LOCALAPPDATA%\wh3mm` on Windows, `$XDG_CACHE_HOME/wh3mm` (or `~/.cache/wh3mm`) on Linux, and `~/Library/Caches/wh3mm` on macOS, in that root's `headless/` namespace. `--cache-dir` overrides the root; an unusable default falls back to memory with a notice, an unusable explicit one fails. MCP keeps its memory cache across requests and needs an explicit, policy-authorized `--cache-dir` for persistence; it does not pick a disk folder outside its roots. `--whmm-cache-dir` is still accepted and checked (it must be a folder, and under MCP inside a read root), but nothing is read from it: unlike the TypeScript tools there are no DB/LOC disk caches and the app's DB/LOC and Visuals catalog caches are not used. With tables and localization in memory, `unit resolve`, `loc lookup` and `asset materials` would gain at most 0.3 s of 1.4-1.7 s from them on vanilla plus SFO.

Visual reference metadata is stored in `headless/visuals/references/<pack-path-hash>.bin`, in the same format as `src/visuals/referenceCache.ts`. The app writes the same files under its user data folder when a launch with the low-detail assets has to find what data mods use. Each pack is independent: changing one mod preserves unchanged vanilla and other-mod metadata. The key includes canonical source identity, parser revision and logical-payload limit. Stored data is raw XML references and RMV2 material/texture slots, without geometry or payload buffers. Uncompressed RMV2 sources use bounded range reads for headers and material records; 1 MiB per-part and 32 MiB per-model metadata budgets report excess or unsupported metadata as incomplete. Ownership, dependency graphs, unit matches and load-order winners are rebuilt for each request. A scan checks each pack's identity once, when the request ends. `--cache-stats` includes a `visuals` section with reference hits and misses, source parses and persistent writes; it reports no readers.

For repeated unit-impact queries:

```sh
whmm-cli asset users /mods/example.pack textures/unit.dds --with-vanilla --format json \
  --cache-dir /tmp/whmm-headless-cache --cache-stats
whmm-cli pack table query /absolute/path/to/mod.pack db/main_units_tables/data --input query.json --format json \
  --cache-memory-mib 256 --cache-stats
whmm-cli unit resolve --input unit.json --format json --no-cache
```

`--no-cache` disables memory and disk caches, even if other cache flags are present. `--cache-stats` writes a JSON snapshot to stderr at CLI completion and after each MCP request. Cache status never changes operation JSON or diagnostics. Cache folders do not grant permission to read packs or write outputs: MCP still enforces its roots, `--cache-dir` must be under a read root, and persistence also requires it under a write root. If the cache folder is readable but has no matching write root, the server uses memory and read-only reference files and says once on stderr that persistence is off.

Queries, lookups and reference traversal use decoded rows. Byte-sensitive operations (extract, patch, write, create, clone, diff hashing, validate, subset) use the original payloads. Fresh immutable pack indexes may be shared within a request after reauthorizing and checking the current file identity; graph results, merged winners and rendered localization are not cached.

For example, create a pack with a text file and a source file using `create.json`:

```json
{
  "packType": "mod",
  "dependencies": ["example_dependency.pack"],
  "files": [
    { "path": "text/intro.txt", "text": "A new pack file" },
    { "path": "scripts/setup.lua", "sourcePath": "/absolute/path/to/setup.lua" }
  ]
}
```

```sh
whmm-cli pack create /absolute/path/to/new.pack --input create.json --format json
```

Add or replace files with `write.json`; each change must specify exactly one of `text` and `sourcePath` (remove needs neither):

```json
{
  "files": [
    { "op": "add", "path": "text/notes.txt", "text": "Added" },
    { "op": "replace", "path": "scripts/setup.lua", "sourcePath": "/absolute/path/to/setup.lua" },
    { "op": "remove", "path": "obsolete/file.bin" }
  ]
}
```

```sh
whmm-cli pack write /absolute/path/to/source.pack --output /absolute/path/to/edited.pack --input write.json --format json
```

Patch a table by selecting exactly one row and setting typed fields. For example, `patch.json` can contain:

```json
{
  "patches": [{ "op": "update", "where": [{ "field": "key", "op": "eq", "value": "probe" }], "set": { "value": 85 } }]
}
```

```sh
whmm-cli pack table patch /absolute/path/to/source.pack db/_kv_rules_tables/data___rlqre5 --output /absolute/path/to/patched.pack --input patch.json --format json
```

## Run the MCP server

The server is `whmm-cli mcp`. It speaks JSON-RPC over stdin/stdout; startup and transport diagnostics go to stderr, so a client must keep stdout for the protocol and should keep the stderr log.

```sh
whmm-cli mcp --read-root /absolute/path/to/packs --write-root /absolute/path/to/output
```

At least one existing `--read-root` is required; repeat the flag for more. Reads must remain within the roots. Writes are denied unless one or more `--write-root` folders are supplied. The server cannot expand its roots after startup. `--max-response-bytes` accepts `1024` through `1048576` (default 1 MiB). `--cache-dir`, `--cache-memory-mib`, `--no-cache` and `--cache-stats` are described under "Automation caches", `--allow-game-control` under "Control the running app". `whmm-cli mcp --help` prints the usage.

Configuration for Windows (replace the user and folder names; a packaged app folder or a `yarn build:cli` output):

```json
{
  "mcpServers": {
    "wh3mm-packs": {
      "command": "C:\\Users\\Example\\wh3mm\\whmm-cli.exe",
      "args": [
        "mcp",
        "--read-root",
        "D:\\SteamLibrary\\steamapps\\common\\Total War WARHAMMER III\\data",
        "--read-root",
        "C:\\Users\\Example\\AppData\\Roaming\\The Creative Assembly\\Warhammer3\\scripts",
        "--write-root",
        "C:\\Users\\Example\\Documents\\WH3ModOutput"
      ]
    }
  }
}
```

Under WSL, run a Linux build with Linux paths:

```json
{
  "mcpServers": {
    "wh3mm-packs": {
      "command": "/home/example/wh3mm/whmm-cli",
      "args": [
        "mcp",
        "--read-root",
        "/mnt/c/Program Files (x86)/Steam/steamapps/common/Total War WARHAMMER III/data",
        "--write-root",
        "/mnt/k/wh3mods/output"
      ]
    }
  }
}
```

An app update is refused while a server from the installation folder is running on Windows.

## Differences from the TypeScript tools

`test/fixtures/headlessParity/intended.json` lists, case by case, where the answers deliberately differ from the recorded ones:

- With `--with-vanilla`, only the language pack the game would load (`local_en.pack`) is taken from the manifest, not every `local_*.pack`; `vanillaPackPaths`, `textureResolutionPacks` and localized names follow.
- Cache statistics count what this program does: no DB or LOC disk caches or readers, the pack index opened once per request, and other size estimates.
- A write report is published when the write root is outside the read roots; the Node server published the pack and then failed.
- `native status` is not available (see above), and nothing reads `--whmm-cache-dir`.

## Control the running app

The `app`, `mods` and `game` commands talk to the running WHMM app instead of reading packs. They change the same mod list you see in the app and launch the game the same way as the Play button, including Workshop staging, native patches, flows and launch options.

```sh
whmm-cli app status --format json
whmm-cli mods list --enabled-only --format json
whmm-cli presets list --format json
whmm-cli presets show --preset "Campaign" --format json
whmm-cli mods set --preset "Campaign" --enable my_mod.pack --dry-run --format json
whmm-cli mods set --only my_mod.pack --only 2789857593 --format json
whmm-cli mods set --order framework.pack --order my_mod.pack --order my_submod.pack --format json
whmm-cli game launch --format json
whmm-cli game launch --temporary --only my_test_mod.pack --skip-intros --script-logging --format json
whmm-cli game launch --temporary --only my_test_mod.pack --optimize-game --low-detail-assets --native-logging --format json
whmm-cli game launch --temporary --only my_test_mod.pack --lua-socket --format json
whmm-cli game launch --time-campaign-load --format json
whmm-cli game launch --continue --format json
whmm-cli game stop --format json
whmm-cli game relaunch --continue --format json
```

- Mods are named by pack name (with or without `.pack`), Workshop ID, or display name. A name that matches nothing, or more than one mod, fails the whole request and lists every problem.
- `--preset` applies a saved preset first (replacing the selection, like choosing it in the app), then `--only` enables exactly the listed mods and disables the rest, then `--enable` and `--disable` adjust individual mods. Always-enabled mods stay on and produce an `APP_CONTROL_WARNING` diagnostic.
- `--order` sets the load order. The listed mods are enabled and load first, in the order given. Every other manual load order position is cleared, so the remaining enabled mods follow in WHMM's automatic order (by name, adjusted by load order rules), just as if their positions had been reset in the app. A mod listed twice, or listed in both `--order` and `--disable`, fails the request. For long lists, put `"order": [...]` in a `--input` JSON file. `--order` also works with `game launch`, including `--temporary`.
- Results list `enabledMods` in load order. `mods set` also reports `changed.loadOrder`, which is true when mods that were enabled before and after now load in a different relative order. `mods list` sorts enabled mods first, in load order, with each one's zero-based `loadOrder` position and `hasManualLoadOrder` (a position set by hand rather than the automatic one).
- `presets list` summarizes each saved preset (`name`, `version`, `modCount`, `enabledCount`, `missingCount` for entries with no installed mod, `isLastSelected`). `presets show --preset <name>` returns `enabledMods` (the load order if the preset were applied now, including always-enabled mods, the same as `mods set --preset --dry-run`) and `mods`, one per preset entry in preset order: `name`, `isEnabled`, `isInstalled`, `hasManualLoadOrder`, and for installed mods `path` (the pack's absolute path on disk), `humanName`, `workshopId`, `author`, `categories`, `source`, `isInData` and `loadOrder` (position in `enabledMods`). An unknown preset fails with `VALIDATION`. Both are read-only.
- `mods set` saves the change like a UI edit. `--dry-run` reports `changed.enabled`, `changed.disabled` and the resulting `enabledMods` without applying them.
- `game launch` applies and saves any selection first, records the "On Last Game Launch" preset like the Play button (not for `--continue` or `--temporary`), and waits until the game process starts or the launch fails (`--launch-timeout`, default 900 seconds, since Workshop staging and optimization can take a while). `--temporary` launches with the selection without changing the saved mod list. `--continue` loads the most recent save and `--save <name>` a specific one. `--skip-intros`, `--script-logging`, `--auto-start-battle` and `--auto-start-campaign` (Immortal Empires as Karl Franz in WH3 or Truth Behind the Myth as Achilles in Troy; a campaign script also presses Continue on the new game's loading screen) turn the option on for this launch only; the two auto-start options drive the main menu, so a launch rejects both, and turning one on also turns off a saved setting for the other; JSON input can also set `options.makeUnitsGenerals` and `options.closeAppOnPlay`, or turn options off. `--game wh3` refuses to launch when the app is set to another game; the command never switches games.
- `--optimize-game` (MCP `options.optimizeGame`), `--native-logging` (`options.nativeLogging`) and `--low-detail-assets` (`options.lowDetailAssets`) turn on "Optimize game" (with the optimizations the app has switched on; a launch cannot choose them), native script logging (which also turns on script logging) and low-detail test assets for this launch only; in JSON input they can also turn a saved setting off. Low-detail assets support WH3 and Troy. Game optimizations and native logging support WH3 only. Other games ignore unsupported options. In the app they are checkboxes under Game Start Parameters in the Game launch category of Other Options and in the Play button's right-click menu. With low-detail assets two sub-options are on unless turned off: `--no-low-detail-mods` (`options.lowDetailModAssets: false`) leaves the enabled mods' own assets as they are, and `--low-detail-data-mods` (`options.lowDetailSkipDataMods: false`) also shrinks what mods in the data folder hold and the game or mod assets their units use. `--low-detail-exclude <mod>` (repeatable; `options.lowDetailExcludedMods: [...]`) keeps a mod and what its units use at full detail wherever it is installed; the list replaces the one chosen in the app for this launch, and an unknown mod fails the request. Absent options keep the app's settings.
- `--time-campaign-load` (MCP `options.timeCampaignLoad`) implies `--auto-start-campaign` and `--script-logging` and is rejected with a custom battle, `--continue`/`--save`, or those options turned off. The campaign scripts record `os.clock()` when the frontend presses start campaign and log `WHMM: campaign load took X seconds` when the campaign loading screen's Continue button is pressed (polled every 500 ms), so the result is start-campaign press to Continue press. After the game starts, the launch waits for that line in the new campaign `script_log_*` (`--campaign-load-timeout`, default 600 seconds) and adds `campaignLoad` to the result: `{ measured: true, seconds, scriptLog }` or `{ measured: false, reason }` (timeout, game exit, or a failure line) with a warning; the launch still succeeds. `game stop` works while it waits. wh3 only.
- `--lua-socket` (MCP `options.luaSocket`) turns on LuaSocket RPC for this launch only; it is never saved and has no UI toggle. It is wh3 only: other games fail with `VALIDATION`. WHMM copies the bundled `WH3LuaSocketLate.dll` to `<appData>/luaSocket/<hash>/` (a new DLL version gets a new folder, because the game pins a loaded DLL until it exits) and adds a loader to the temporary start-game pack (`script/_lib/mod/whmm_luasocket_late_loader.lua`). The loader runs in the frontend, campaign and battle Lua contexts and loads the DLL about 5 seconds after the UI is created; the ports are 23456 (frontend), 23457 (campaign) and 23458 (battle). The script log shows `WH3 late socket loader: loaded external DLL ...` when it worked (combine with `--script-logging`). If the DLL is missing the launch fails with `LAUNCH_FAILED`. The DLL finds the game's Lua functions by byte patterns when it loads; after a game update that changes one of them it binds nothing, and `WH3LuaSocketLate.log` beside the copied DLL names the function (`tools/luaSocket/readme.txt`). Do not combine it with the old startup-profile EXE/backend: the DLL rejects an existing backend and logs that to the script log. The old `wh3_luasocket_late_loader.pack` is unnecessary (a `__wh3_socket_late_loader` guard stops the loader from running twice if both are enabled).
- `game stop` force-kills the game the same way as the app's terminate button, so unsaved progress is lost. It waits until the process has exited, WHMM has noticed, and WHMM's post-exit Workshop staging cleanup has finished (`--stop-timeout`, default 30 seconds for the process to exit). It reports `wasRunning: false` when there was nothing to stop, and fails with `details.appCode: "STOP_FAILED"` (exit 1) when the game is still running after the timeout.
- `game relaunch`, or `game launch --restart`, stops a running game and launches again. The app first checks the whole request (mod names, preset, save, game) without launching, so a mistake fails before the game is touched. It then stops the game as above, waits 1.5 seconds like the Play button's relaunch, and launches; the result has `restarted: true` when a game was stopped. When nothing is running it is an ordinary launch.
- Launching without `--restart` fails with exit code 5 (`CONFLICT`) when the game is already running. Any launch or stop fails with `CONFLICT` while another launch or stop is in progress. A launch that the app starts but cannot complete exits 1 with `details.appCode: "LAUNCH_FAILED"` and the app's message.

**Starting the app.** `app status` never starts WHMM; it reports `running: false`. The other commands start WHMM when it is not running, wait for it to load its mod list (`--start-timeout`, default 60 seconds), then send the request. `--no-start-app` fails with exit code 3 instead. The executable is, in order: `--app-path`, `WHMM_APP_PATH`, the `wh3mm.exe` beside a packaged `whmm-cli.exe` (`wh3mm`, the launcher, beside `whmm-cli` on Linux), then the path a packaged WHMM records in `app-control.json` in its user data folder (`%APPDATA%\wh3mm`) each time it starts. Development builds do not record a path, so pass `--app-path` to start one.

**Transport.** The app listens on a per-user pipe: `\\.\pipe\wh3mm-control-<username>` on Windows, or a `0600` Unix socket named `wh3mm-control-<username>.sock` in `$XDG_RUNTIME_DIR` (or the temp directory) elsewhere. Only programs running as the same user can connect. Requests and replies are single JSON lines with a protocol version (`src/appControl/protocol.ts`); a CLI built for another protocol version gets a clear error. Under WSL, Linux sockets cannot reach the Windows pipe, so each request is relayed through `powershell.exe`, which adds about a second per request; paths given to `--app-path` may be Windows or WSL paths. The app answers only while **Allow the CLI and MCP to control WHMM** is on in its options (on by default); `app status` still works when it is off and reports `controlEnabled: false`.

**Server rules.** Only the first WHMM instance gets the pipe or socket: on Windows the pipe is created as the first instance with remote clients rejected, (the Unix socket is created with mode `0600` and only removed on quit by the instance that created it); a second app instance is ended by the single-instance plugin before it serves anything, and the first keeps answering. A request line may be at most 1 MiB; a longer line closes the connection without a reply. `--stop-timeout`, `--launch-timeout` and `--campaign-load-timeout` must be finite numbers above 0 and are capped at 7 days (604800 seconds); anything else uses the default. `game relaunch` stops a game process that is alive even when the app's running flag has not caught up yet. A launch that never reports an outcome clears its busy state when the launch timeout fires, so the next launch is not refused with `CONFLICT`. The app path is recorded in `app-control.json` only by a packaged build (built with `custom-protocol`).

**MCP.** `app_status`, `mods_list`, `presets_list` and `presets_get` are always available. `mods_set`, `game_launch` and `game_stop` change the user's mod list and start or kill the game, so the server registers them only when started with `--allow-game-control`. Their fields match the CLI: `preset`, `only`, `enable`, `disable`, `order`, `dryRun`, `temporary`, `continueLastSave`, `save`, `game`, `options`, `launchTimeoutSeconds`, `restart`, `stopTimeoutSeconds` (also on `game_stop`), `startApp`, `startTimeoutSeconds` and `appPath`. The MCP server handles one request at a time, so other tools wait while a launch is in progress. These tools do not use the read/write roots; reading `app-control.json` to find the executable is the only file access.

## Results and safety

Paged operations return a preview with `offset`, `limit`, `total`, `nextOffset`, and `hasMore`. Pages default to 100 records and allow at most 1000. Use `reportPath` (CLI `--report`) to write the complete JSON result when available; reports are explicit outputs and are never created automatically. MCP responses are capped by the configured byte limit. If a report was written, an oversized result returns a bounded summary and its path. Without a report, the tool returns an actionable error; a completed write includes completion information to avoid retrying it by mistake.

Writes validate staged output before atomic publication, default to no-overwrite, and reject output aliases of source files. Path policies resolve symlinks/junctions and enforce roots for pack files, source files, reports, and manifest-discovered packs. MCP calls run serially; cancellation is checked during scans and before publication, and temporary output is cleaned if a write is canceled.

## RMV2 inspection, comparison, validation, and patching

`rigid inspect` reads RMV2 versions 6, 7, and 8 using registered material and vertex layouts. It reports the skeleton, LOD distances, part counts and formats, bounding boxes, UV channel ranges, material and alpha metadata, texture slots, and supported parameters. Unknown versions are unsupported; unknown material or vertex layouts remain visible with incomplete coverage. `--texture-slots-only` skips UV, geometry, index, and parameter inspection while preserving material and texture-slot evidence.

```sh
whmm-cli rigid inspect /absolute/path/to/models.pack 'variantmeshes/models/unit.rigid_model_v2' --format json
whmm-cli rigid inspect /absolute/path/to/models.pack 'variantmeshes/models/unit.rigid_model_v2' --texture-slots-only --format json
```

`asset materials --input materials.json` reports declared material bindings per loading context and LOD/part. Supply ordered `packPaths` and optional `vanillaPackPaths`, plus exactly one of `assetPaths` (RMV2, WSModel, or VMD paths) or `unitKey` (an exact unit key). For example:

```json
{
  "packPaths": ["/absolute/path/to/mod.pack"],
  "vanillaPackPaths": ["/absolute/path/to/variants.pack", "/absolute/path/to/textures.pack"],
  "assetPaths": ["variantmeshes/models/unit.variantmeshdefinition"]
}
```

Direct loads use embedded RMV2 materials; WSModel loads use their explicit LOD/part XML material bindings. A same-named WSModel is never selected implicitly. `effectiveTextures` contains the selected material's declared slots; `embeddedTextures` remains separate evidence on WSModel loads. Shader sampling and implicit engine defaults are not inferred. Conditional branches and unit/engine provenance are retained, and unresolved or ambiguous bindings make coverage incomplete. Results support `--offset`, `--limit`, and `--report`.

`asset resolve` traverses supported embedded texture slots and labels incoming RMV2 edges with `loadMode: direct` or `wsmodel`. Engine references include the animation-to-LOD row chain. `asset references` groups direct loaders before WSModel bindings and reports target-specific loader counts. Supported rigid dependencies also participate in subset closure.

`pack diff` detects exact logical-content moves by comparing size and SHA-256 after path matches. It pairs duplicate candidates by sorted path; pairs from a duplicate group carry `ambiguous: true`. Moved entries use `status: "moved"` with `from` and `to`; `summary.movedCount` reports them, and they are excluded from `summary.added` and `summary.removed`. Set `detectMoves: false` in JSON/MCP or pass `--no-moves` to retain separate additions and removals.

Add `--affected-units` (or set `affectedUnits: true`) to trace changed visual files through before/after unit roots and correlate full DB/LOC row deltas with unit evidence. Supply ordered support mods with `packPaths`, plus `vanillaPackPaths` or `--with-vanilla` when needed; each state uses its own target pack as highest priority. Added, removed, changed, and moved files contribute both relevant paths. The result unions before/after unit states with path reasons, then groups the checklist by faction and evidence source: explicit custom-battle permission, visual fallback, unscoped, or unknown. Unsupported changed types and bounded incomplete analysis are reported in `affectedUnits.analysis`. Affected-unit paging uses `--semantic-offset` and `--semantic-limit` (or `semanticOffset` and `semanticLimit`); file-result paging uses the separate `--offset` and `--limit`. The full affected set is built before paging, and `--report` contains all affected units. An unchanged diff returns an empty complete affected-unit result without scanning unit roots.

Visual impact now starts from the changed paths. A request-local incoming-reference index joins effective XML/model references to lightweight unit roots, then enriches matched units. Before/after ownership stays separate. A cold index must still inspect relevant source files; warm runs reuse raw per-pack visual metadata. Queries for model/VMD/wsmodel changes skip RMV2 texture-slot scans, while texture changes require them. For DDS targets, unrelated DDS edges are filtered before provider resolution and index-edge accounting; other XML edges remain available for mixed seeds. Source scans reuse one authorized handle per pack for XML, compressed payloads, and uncompressed metadata ranges. Payloads are checked against the descriptor snapshot; the source path is reauthorized and compared when its scan ends, with final request snapshot checks retained. Handles close on success, failure, and cancellation. DB/LOC changes still evaluate full unit source evidence before pagination. Indexing has separate source/edge limits, so unrelated graph edges do not consume the changed-path traversal budget.

Use `--max-depth`, `--max-nodes`, `--max-edges`, and `--max-roots` with affected diffs; CLI values override `affectedMaxDepth`, `affectedMaxNodes`, `affectedMaxEdges`, and `affectedMaxRoots` in JSON. Diff defaults are 32 depth, 100,000 nodes, 500,000 traversal edges, and 100,000 roots. The maximum traversal edge budget is 5,000,000. `--max-scan-sources` and `--max-index-edges` control indexing (`affectedMaxScanSources` / `affectedMaxIndexEdges`, each defaulting to 1,000,000 with a 5,000,000 maximum). Limits and unreadable sources leave explicit incomplete coverage. Proven partial users remain in the result; `changedPathCoverage`, `unresolvedPaths`, and `limitReasons` identify follow-up work. A zero count with incomplete coverage does not establish that nothing is affected.

`--format checklist` prints one row per affected unit with its key, name, role, explicit custom-battle factions, and changed files. Rows are ranked by aggregate unique changed-path bytes, using the larger before/after logical size for each path. This measures review priority, not measured performance impact. JSON keeps `checklist.units` and full evidence. Unmapped assets remain visible for review; campaign hints are candidates, and `campaignOnly` is not asserted from a filename or missing battle permission alone.

```sh
whmm-cli pack diff /mods/before.pack /mods/after.pack --affected-units --with-vanilla \
  --format checklist --progress --max-edges 1000000 --report /tmp/unit-impact.json
```

Put ordered support packs and explicit vanilla packs in a JSON input when needed:

```json
{
  "packPaths": ["/mods/base.pack", "/mods/override.pack"],
  "vanillaPackPaths": ["/game/data/variants.pack", "/game/data/textures.pack"]
}
```

```sh
whmm-cli pack diff /mods/before.pack /mods/after.pack --affected-units --input diff-load-order.json --limit 25 --semantic-limit 25 --report /tmp/affected-units.json --format json
```

With `--details`, changed DDS paths include header field changes and per-surface, per-mip RGBA error statistics. `maxError` and `rmse` are in 8-bit channel byte units; sRGB values are compared as decoded samples without linearization. Same-format block compressed images also report byte-identical 4x4 blocks, including edge blocks. Pixel comparisons support BC1, BC2, BC3, and BC7 when dimensions and surface counts match. Different dimensions produce a header-only comparison. Unsupported layouts, volume textures, and truncated data include a diagnostic and do not claim a complete pixel result. Mips above the shared 16,777,216-pixel limit are skipped while smaller mips continue; the semantic record is marked incomplete. DDS mip comparisons use the existing `--semantic-offset`, `--semantic-limit`, and `--report` paging. Diff still hashes every selected logical payload; DDS decoding is limited to changed DDS paths and runs only with `--details`, so detailed comparisons can add substantial CPU and memory cost on large texture packs.

`pack diff --details` also includes bounded RMV2 semantic records for LODs, parts, material types, geometry, textures, and parameters. The geometry counters report changed vertices, positions, UV vertex/channel pairs, and indices. Texture records pair by numeric slot ID and occurrence, with before/after array indexes retained as evidence; additions and removals are paged with the other semantic records. Use `--semantic-offset`, `--semantic-limit`, or `--report` for additional records.

`pack validate` always parses RMV2 structure, even when `--full-payloads` is omitted. Malformed structure is an error; unsupported models or parts are warnings and make `validationComplete` false. `unresolvedRigidTextureCount` counts missing or ambiguous embedded texture paths. To resolve those paths against the base game, use `--with-vanilla` (optionally `--game-data <directory>`). For an explicit load order, pass a JSON input containing `vanillaPackPaths` and `packPaths`; each list is ordered from lower to higher priority, supporting packs take priority over vanilla packs, and the validated target pack is highest. Duplicate provider paths retain their last occurrence and highest role. A warning that WS material bindings are unused is emitted only when a direct loader and a valid explicit WS geometry/LOD/part/material binding both point to the same RMV2 model; matching filenames alone do not establish a binding. Non-finite vertex UVs are a `NON_FINITE_RMV2_UV` warning per part (they are left out of the UV ranges; non-finite positions remain errors). An embedded texture path that cannot name a packed file is an `INVALID_RMV2_TEXTURE_PATH` warning and is counted as unresolved. The 88-byte `weighted_texture_blend` material of terrain packs is an unsupported part. `tree_billboard_material` parts are read in full.

Pass `--baseline <pack>` (or `baselinePackPath` in JSON/MCP) to compare diagnostics from the validated target against another pack. Both packs use the same validation and load-order options, and both are treated as the highest-priority target in turn. Diagnostics match as a duplicate-aware multiset of code, severity, path, and message; moved paths are not remapped. The result pages `baselineComparison.added` and `.resolved` independently using `--offset` and `--limit`, reports `unchanged`, per-code before/after/delta counts, and sets `regressed` when any new warning or error appears. In baseline mode the regular diagnostics array contains only the added diagnostic page, while `valid` and `validationComplete` still describe the complete target validation. `--report` writes all target diagnostics and the unpaged comparison. Existing target errors continue to make CLI exit with code 5 and MCP report an error even when the added page is empty.

```json
{
  "baselinePackPath": "/absolute/path/to/base.pack",
  "vanillaPackPaths": ["/absolute/path/to/data.pack", "/absolute/path/to/variantmeshes.pack"],
  "packPaths": ["/absolute/path/to/base_mod.pack", "/absolute/path/to/texture_override.pack"]
}
```

```sh
whmm-cli pack validate /absolute/path/to/edited.pack --baseline /absolute/path/to/base.pack --with-vanilla --format json
whmm-cli pack diff /absolute/path/to/base.pack /absolute/path/to/edited.pack --details --semantic-limit 100 --format json
```

Missing or ambiguous embedded textures are warnings and are counted in `unresolvedRigidTextureCount`; `valid` describes structural validity. Require that counter to be zero when checking complete texture resolution. A bounded loader scan that cannot finish makes `validationComplete` false. Invalid embedded loader paths (including leftover absolute developer paths in base game WSModels) produce `INVALID_RIGID_LOADER_REFERENCE` warnings and incomplete loader coverage rather than aborting validation. Reference graph operations retain such paths as unsupported evidence with `INVALID_ASSET_REFERENCE` diagnostics; explicit user-supplied roots remain strictly validated.

`rigid patch` accepts an `edits` array. A selector may specify `lodIndex` and `partIndex`; omitted selectors apply to all matching parts. Texture `type` accepts a registered name or numeric ID, and `path: null` removes an existing slot. Custom terrain exposes its dedicated path as `TerrainTexturePath`; clearing it stores an empty path. Material changes must stay within the same registered layout family. `alphaMode` (`opaque` or `transparent`) edits or adds weighted-material integer parameter `0`; duplicate alpha records and layouts without encoded alpha are rejected. Paths must be valid UTF-8, contain no NUL, and fit within 255 encoded bytes. Overlapping edits are rejected. Every change is reparsed and checked before publication, with geometry and untouched bytes preserved. The output is a new single-model MOD pack at the source model's internal path; referenced textures remain external. A `tree_billboard_material` (89) part cannot be edited, and no part can be changed to that type; patching other parts keeps it byte for byte.

```json
{
  "edits": [
    {
      "lodIndex": 0,
      "partIndex": 1,
      "textures": [
        { "type": "Gloss", "path": null },
        { "type": "BaseColour", "path": "textures/unit_base_colour.dds" }
      ],
      "materialType": "weighted_skin",
      "alphaMode": "transparent"
    }
  ]
}
```

```sh
whmm-cli rigid patch /absolute/path/to/source.pack 'variantmeshes/models/unit.rigid_model_v2' --output /absolute/path/to/unit-patch.pack --input rigid-patch.json --format json
```

The MCP tools include `rigid_inspect`, `asset_materials`, `pack_validate`, `pack_diff`, `pack_textures`, `asset_users`, `unit_resolve`, `pack_search`, and `rigid_patch` with the same operation fields. `rigid_patch` requires an allowed write root and creates no output when validation or cancellation fails.

## DDS inventories and mip previews

`pack textures` inventories target-pack DDS files by default. `--effective` inventories the effective DDS providers across the target, ordered support packs, and vanilla providers; specifying support or vanilla packs, `gameDataPath`, or `--with-vanilla` also selects effective mode. The target remains highest priority. Use `--glob`, `--offset`, `--limit`, and `--report` to filter and page results; totals and format, dimension, and power-of-two breakdowns always cover the full selected set. Records include dimensions, format, declared/effective mip count, array/depth/cubemap details, stored and logical sizes, and estimated DDS payload bytes. The payload value is a layout estimate, not measured VRAM. Invalid or unsupported DDS files remain visible with diagnostics; unknown estimates are `null`.

```sh
whmm-cli pack textures /mods/example.pack --glob '**/*.dds' --limit 50 --report /tmp/textures.json --format json
whmm-cli pack textures /mods/example.pack --with-vanilla --format json
```

The MCP tool is `pack_textures` with the same filters, provider lists, paging, and report fields.

`pack texture inspect` reads one DDS header and optionally exports a mip preview:

```sh
whmm-cli pack texture inspect /absolute/path/to/example.pack 'textures/unit_diffuse.dds' --format json
whmm-cli pack texture inspect /absolute/path/to/example.pack 'textures/unit_diffuse.dds' --mip 2 --output /absolute/path/to/mip2.png --format json
```

The MCP equivalent is `pack_texture_inspect` with `packPath`, `filePath`, optional `mipLevel`, optional `surface`, and optional `outputPath`. `--report` / `reportPath` writes a metadata report. Inspection alone creates no files.

The result includes DDS/DXGI format, dimensions, declared/effective mip count, array/cubemap/volume information, and per-mip dimensions, offsets, byte sizes, and payload presence. Mip levels and surfaces are zero-based. Mip byte ranges describe surface zero; `selectedMip` adjusts the offset for `--surface` (default zero). A declared mip count of zero means one base level. Truncated chains are reported with `complete: false` and diagnostics; a missing selected payload cannot be exported.

Preview exports decode the actual stored mip, without resizing or generating mipmaps. PNG preview supports the existing BC1/DXT1, BC2/DXT3, BC3/DXT5, and DX10 BC7 decoders. sRGB data retains its stored channel values. Other formats still report header metadata; known BC4/BC5/BC6H and tightly packed common RGB layouts also expose mip byte ranges, while unsupported decoders return an explicit error on export. Padded RGB layouts and unknown formats do not claim verified offsets or chain completeness. Volume preview is unsupported. Preview size is capped at 16,777,216 pixels; choose a smaller mip for large textures.

Preview writes use the same allowed roots, source protection, atomic publication, and no-overwrite default as other outputs. Pass `--overwrite` to replace an existing PNG. `pack read` continues to extract the original DDS bytes without converting them.

## Localization and unit resolution

`localization_lookup` looks up visible translated text, exact localization keys, or DB keys. It returns the effective translation, raw localization text, source pack/file/row, and verified DB references with key fields. It uses the schema's localized fields and key ordering; composite keys retain every matching row rather than guessing which row a translated name identifies. GUI text replacements and display markup handling are shared with the headless path.

For example, save this as `lookup.json` (use packs for the language you want):

```json
{
  "packPaths": ["/absolute/path/to/mod.pack"],
  "vanillaPackPaths": ["/absolute/path/to/db.pack", "/absolute/path/to/local_en.pack"],
  "query": "Swordsmen",
  "searchBy": "text",
  "match": "contains",
  "tables": ["land_units_tables"],
  "limit": 20
}
```

```sh
whmm-cli loc lookup --input lookup.json --format json
```

Set `searchBy` to `dbKey` and `query` to a DB key to get its translations, or use `locKey` to look up a localization ID. Matching defaults to case-insensitive `exact`; `contains` is optional. `tables` narrows DB correlation, while unmatched localization IDs remain visible with an empty `dbReferences` array. `translationFound: false` distinguishes missing translations from existing empty text. Per-result DB references default to 100 (`referenceLimit`, maximum 1000); counts and truncation flags remain available. Explicit reports include all matching references.

`unit_resolve` accepts the same pack lists, query, matching, pagination, and report fields. `searchBy` is `key` (main-unit or land-unit key, default), `text` (translated land-unit name), `variant` (variant name), or `mesh` (normalized VMD, wsmodel, or rigid-model path). Mesh lookups follow incoming references to the relevant unit roots; they do not require a manual VMD search. `match` defaults to exact and can be set to `contains` for a basename or partial path. For example:

```sh
whmm-cli unit resolve --input unit.json --report /absolute/path/to/unit-report.json --format json
whmm-cli unit resolve /mods/example.pack wh_main_emp_inf_swordsmen --search-by key --match exact --format json
whmm-cli unit resolve /mods/example.pack visual_swordsmen --search-by variant --match contains --format json
whmm-cli unit resolve /mods/example.pack 'variantmeshes/variantmeshdefinitions/units/swordsmen.variantmeshdefinition' --search-by mesh --match contains --format json
```

The unit result includes:

- Main/land unit rows and localized names, with source evidence and effective DB precedence.
- Custom-battle faction permissions and their culture/subculture names. Faction-specific visual variants provide fallback scope only when explicit permission rows are absent; generic visuals do not widen explicit permissions.
- Campaign building recruitment rows, building culture variants, exclusive faction allow/deny rows, mercenary groups, and matching unit-set selector rules. Conditions, disabled flags, exclusions, and source rows are retained.
- Unit variants and VMD resolution, mounts, primary/extra engines, character subtypes and subculture overrides, faction-agent permissions, candidate character art sets, and uniforms.
- Optimizer army category (using the host resolver's UI-group/caste/category order), raw men/mount/engine counts, missing-reference issues, table coverage, and missing table names.

Campaign data is **rule evidence**, not a guarantee that a faction can recruit the unit in the current campaign. Scripts, alliances, unlocks, current buildings, and campaign state are not evaluated. Conditional character-art rows are candidates, not a claim of authoritative art selection. Native host scenario scaling, live/dead presence, rigid internals, geometry, LOD, texture, atlas, and performance checks are not run by this operation.

Nested unit details default to 100 (`detailLimit`, maximum 1000) with totals and truncation flags. JSON reports retain all matching units and nested details. Supply the relevant vanilla DB and localization packs for useful coverage; missing tables or unresolved unit visuals make the report incomplete. Use `--with-vanilla` to discover the saved WH3 game data path and include manifest packs. No language selection is inferred.

Both operations are also registered as MCP tools with the same typed inputs and filesystem restrictions.

## Tables, references, and subsets

DB and LOC queries use the bundled schema and exact typed values. I64 values are decimal strings. Filters in one query are combined with AND. An explicit table version must match a known schema version; an unknown schema/version is reported as unsupported. Table patches reject unknown schemas, invalid field types, ambiguous row selectors, and duplicate resulting keys. LOC identity uses only its key column.

`pack search` checks filenames and supported text payloads, and also searches typed DB field values by default. DB hits have `kind: "db"` and include the file, table, row identity/index, field, and typed value. Unsupported or malformed DB tables are skipped with diagnostics. Use `--no-content` (or `content: false`) to search filenames only; this skips text and DB values.

`asset_resolve_references` and `asset_find_references` accept explicit ordered pack lists. Mod packs are ordered lowest priority to highest priority; for asset paths the last matching mod pack wins, and vanilla packs are lower priority than mods. Use `withVanilla: true` or CLI `--with-vanilla` for saved-path discovery. A `gameDataPath` may be used to read its `manifest.txt`; manifest paths are confined to that directory. Graph traversal is bounded to depth 32, 10,000 nodes, and 50,000 edges. Results mark incomplete or unsupported coverage rather than treating unknown references as missing or resolved.

`asset users <targetPack> <assetPath>` (MCP `asset_users`) returns units that use the requested asset through supported incoming dependency chains. It includes variant, mount, engine, extra-engine, and character-uniform candidates, with chain paths, provider ownership, main/land keys, localized names, faction and custom-battle evidence, campaign rules, and conditional character-art candidates. `packPaths` supplies ordered support mods; vanilla options follow the same precedence rules, and the target is highest. Provider rows identify target/support ownership and effective, shadowed, or ambiguous files. The traversal is bounded and returns incomplete diagnostics when roots, indexing, traversal work, or chain walks exceed their limits.

Use repeatable `--unit <key>` options to select exact main-unit or land-unit keys (case-insensitive), and `--root-glob <pattern>` to select roots by a case-insensitive glob over the normalized full internal path. These filters can be combined. Unit filtering happens before per-unit joins; the root glob is applied after root discovery. The JSON result reports both filters, the target/support/vanilla pack scope, and total/selected/scanned unit and root counts. Filtered results describe only that requested scope; an unfiltered search still covers only the packs listed in the result, not every installed mod or game pack.

Batch lookups share pack loading and incoming-reference indexing. JSON/MCP `asset_users` accepts `targetPaths` instead of `targetPath`; `unit_resolve` accepts `queries` instead of `query`. Each list accepts 1–1000 entries and keeps results associated with its input. Existing single-input response shapes remain available. On the CLI, use `--paths-from <file>` with a pack positional argument and no single query/path. The UTF-8 file may contain blank lines and CRLF line endings, is limited to 1 MiB and 1000 nonblank lines, and is checked through the filesystem policy. Combine JSON load-order options with the list file, but omit JSON query/path fields. `--max-scan-sources` / `--max-index-edges` map to `maxScanSources` / `maxIndexEdges` on asset and unit queries.

```sh
whmm-cli asset users /mods/example.pack --paths-from assets.txt --with-vanilla --format json
whmm-cli unit resolve /mods/example.pack --paths-from models.txt --search-by mesh --format json
whmm-cli unit resolve /mods/example.pack ak_teb_guard_kossars_head_03 --search-by mesh --match contains --format json
```

`pack_search` accepts either `query` or `queries` (1–1000 strings) in JSON/MCP and scans each file once, associating matches with the matching queries. `regex: true` applies regular expressions; CLI `--regex` supports alternatives such as `'head_03|body_01'`. Filter before reading contents with `--glob '**/*.variantmeshdefinition'` or its search alias `--file-glob`; conflicting aliases are rejected. `--no-content` searches filenames only.

The graph budgets can be raised or narrowed directly on the CLI: `--max-depth` (0–32, default 32), `--max-nodes` (1–10,000, default 10,000), `--max-edges` (1–50,000, default 50,000), `--max-roots` (1–10,000, default 10,000), `--max-work-nodes` (1–1,000,000, default 100,000), and `--max-work-edges` (1–5,000,000, default 500,000). CLI values override the same fields in `--input` JSON. Roots are deduplicated, filtered, and ranked before `maxRoots`: the exact requested path comes first, then roots whose effective provider is the target pack, other mod roots, and vanilla roots. Equal-rank roots retain discovery order.

`usageComplete` reports whether root discovery and dependency traversal covered the requested unit/root and pack scope. `metadataComplete` reports whether rich roster, localization, recruitment, and character-art details for matched users are complete; `metadataCoverage` lists missing tables and diagnostics. The existing `complete` field is their conjunction. Missing `main_units`, `land_units`, or `unit_variants` data leaves usage incomplete because those tables define the unit/root mapping. Missing optional mount, engine, variant, or model references leave usage incomplete when a selected unit actually references unresolved data. Missing optional roster or recruitment tables can leave metadata incomplete without making the visual-user traversal incomplete.

Root discovery uses lightweight source joins. Full localization, recruitment, and source-row reports are built only for matched units. With `--cache-dir`, subsequent requests reuse parsed dependencies from unchanged packs instead of reading all model/XML payloads again. Cold requests still parse missing metadata, and fresh pack indexing plus graph assembly still have a cost on a large vanilla load list.

Unit scans keep sparse visual/DB/LOC path maps instead of duplicating every unrelated game-file entry. Explicit paths outside those types retain accurate provider lookup through on-demand indexing.

```sh
whmm-cli asset users /mods/example.pack textures/unit_diffuse.dds --with-vanilla --limit 100 --format json
```

An explicit DB file or row root uses the rows from that file's effective same-path pack provider, even when another table subfile wins cross-subfile row precedence. Outbound DB references use the effective cross-subfile rows selected by the shared normalized-filename precedence rule, matching GUI behavior.

Subset requests select files and/or DB rows from `sourcePackPaths`. Optional `packPaths` is the complete ordered mod load list and must include every source pack; when omitted, source order is used. The CLI's `pack subset source.pack --include 'variantmeshes/**' --output subset.pack` is a simple selection form. Complex selections can use JSON fields for paths, prefixes, globs, table names, asset roots, or row filters.

`closure` defaults to `none`; `direct` adds one layer and `transitive` walks supported dependencies. `mode` defaults to `external`, which records dependencies supplied by other packs without copying them. `selfContained` mode may copy external mod dependencies. Vanilla files remain external unless `includeVanilla` is explicitly true. `strict` defaults to false; use `--strict` or `"strict": true` to reject incomplete requested closure. A result reports `selfContained: true` only when the selected transitive closure has no known external or unsupported references. The manifest records selected roots, included files/rows, copied dependencies, and external, unresolved, unsupported, conflict, and coverage information.

## Limits and unsupported formats

- Logical payloads are limited to 256 MiB and pack indexes to 128 MiB. Table queries and supported text reads are paginated; a text preview is at most 64 KiB.
- Search defaults to at most 1,000 results. Diff semantic previews default to 100 rows and cap at 1,000.
- Visual-reference parsing covers supported WSModel, VMD, material, texture, and registered RMV2 relationships. Unknown rigid versions/layouts and unknown file types leave dependency closure incomplete; they do not establish a complete/self-contained graph. UV image preview/export is not implemented.
- DB/LOC operations need a matching bundled schema. Unknown table schemas can be retained as opaque data by unrelated pack copies, but cannot be queried or patched as typed rows.
- Payload decoding (zstd, LZ4, raw/zlib deflate) is part of the program and enforces the logical payload cap while decoding.

Validation reports distinguish malformed data from unsupported coverage. Inspect diagnostics and completion fields before treating a graph or subset as complete.
