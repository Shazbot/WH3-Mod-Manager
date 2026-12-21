# Launch baseline fixtures (T6-0)

Plan 24 pins the Electron baseline to `4248e2e1`. The current feature worktree is
`d2a333ea`; one later commit adds multiple unrelated fixes. Baseline traces must record
which source revision was actually run. Do not label a `d2a333ea` run as the
formal baseline.

## Inert game target

`native/crates/whmm-backend/examples/fake_game.rs` is a no-op executable for a
disposable game-folder copy. It records argv, working directory, and the selected
Steam environment variables to the path in `WHMM_FAKE_GAME_RECORD`. Set
`WHMM_FAKE_GAME_EXIT_CODE` to simulate an early exit. Build the target for the
same OS as the Electron process and configure the disposable fixture's game
executable path to that artifact. Example:

```sh
cargo build --locked -p whmm-backend --example fake_game
```

On Windows, use the resulting `native/target/debug/examples/fake_game.exe` as
the fixture's executable. Never point WHMM at the installed game directory or
real user data. Keep each run's game directory and user-data directory under a
fresh temporary root, and remove only that root after confirming its path.
The target reports argv, the exact `used_mods.txt` or `my_mods.txt` bytes read
from its working directory, and selected Steam variables. It keeps a touched
16 MiB working set while waiting for an optional stop file; set
`WHMM_FAKE_GAME_STOP_FILE` to a fixture path and optionally
`WHMM_FAKE_GAME_WAIT_SECONDS` (clamped to 1–30) to hold it open for the process
poll. The process exits on stop-file creation or timeout.

## Electron driver

Create an isolated fixture before starting Electron:

```powershell
node test/launch-baseline/prepare-fixture.cjs K:\projects\whmm-rust-backend\.codex-t6-reference\disposable K:\projects\whmm-rust-backend\.codex-t6-reference\fake-game\target\debug\whmm-t6-fixture-validation.exe
```

Run the reference source with a fresh `--user-data-dir` at
`<disposable>\userdata`, `WHMM_NATIVE_PATH` set to the release addon built from
`4248e2e1`, `WHMM_FAKE_GAME_RECORD=<disposable>\fake-game.json`, and a
unique remote debugging port. After confirming that process is the isolated
reference instance, record a case:

```powershell
node test/launch-baseline/record-start-game.cjs 32177 K:\projects\whmm-rust-backend\.codex-t6-reference\disposable\game K:\projects\whmm-rust-backend\.codex-t6-reference\disposable\traces\plain.json
```

Use a private copy of Electron runtime so the dev app cannot rewrite the shared
runtime's config files. For the reference source, use the exact addon from the
`4248e2e1` build and assign unused Forge ports in its local `package.json`
(`loggerPort` and webpack `port`; never alter the source archive). Example from
PowerShell, after `prepare-fixture.cjs` and copying the Electron runtime into
the isolated reference root:

```powershell
$env:ELECTRON_OVERRIDE_DIST_PATH = 'K:\projects\whmm-rust-backend\.codex-t6-reference\electron-dist'
$env:WHMM_NATIVE_PATH = 'K:\projects\whmm-rust-backend\.codex-t6-reference\source\native\whmm-node-pkg\whmm_node.win32-x64-msvc.node'
$env:WHMM_FAKE_GAME_RECORD = 'K:\projects\whmm-rust-backend\.codex-t6-reference\disposable\fake-game.json'
node_modules\.bin\electron-forge.cmd start -- --mode development --user-data-dir=K:\projects\whmm-rust-backend\.codex-t6-reference\disposable\userdata --remote-debugging-port=32177
```

The driver checks the active `fromAppConfig` app folder path and data folder
against the exact fixture paths before it sends `startGame`; it aborts when no
config arrives or paths differ. The app config API does not expose `currentGame`,
but the runtime config includes it and the driver requires `wh3`; all three
observed active folder paths must match the WH3 fixture. Fixture preparation
refuses an existing root. The recorder resolves each mod path and refuses any
mod outside the disposable fixture, including symlinks that escape it.
It captures renderer events and intentionally omits the app-control pipe outcome
until its endpoint is verified as belonging to this isolated process.
It also normalizes fixture/userdata roots, hashes files in game and userdata
trees before and after the call, skips volatile Chromium caches/locks/logs, and
includes the fake game's atomic JSON record. Optional options JSON can
be flat `StartGameOptions` plus `case`, `captureMs`, `mods`, and `provenance`, or
an object with `launchOptions` and those metadata fields. Optional `saveName`
maps to the fourth `startGame` argument. `mods` is the renderer's `Mod[]` launch
argument, so staging cases can supply disposable fixture mods. Set the recorder
option `cancelStaging: true` to cancel the first running staging event from
the same renderer, using that event’s run ID.

For an app-control launch/outcome trace, use the same-connection named-pipe
client. It checks that the current-user pipe server PID is the unique Electron
main process matching the supplied private runtime, remote-debugging port, and
fixture user-data path, then sends over that verified connection. It also checks
the fixture config and game/data/content roots. The output path must be a new
file inside the fixture. The fake executable may be absent for a missing-exe
case.

```powershell
powershell.exe -NoProfile -File test/launch-baseline/record-control-pipe.ps1 `
  -FixtureRoot K:\projects\whmm-rust-backend\.codex-t6-reference\run-plain-verified `
  -RuntimeRoot K:\projects\whmm-rust-backend\.codex-t6-reference\electron-dist `
  -Port 32177 `
  -OutputPath K:\projects\whmm-rust-backend\.codex-t6-reference\run-plain-verified\control-pipe-response.json
```

For Linux launch-plan probes, `fake-launcher.sh` is a no-op stand-in for
`steam`, `flatpak`, `snap` or `protontricks-launch`: copy it under the expected
command name into a private fixture `bin/`, make the copy executable, prepend
that directory to the child's `PATH`, and set
`WHMM_FAKE_LAUNCHER_RECORD=<disposable-root>/launcher.args`. It atomically writes
the command name as the first line and each argument as base64 on subsequent
lines, preserving spaces and newlines without JSON escaping. It never launches
another process. Set
`WHMM_FAKE_LAUNCHER_EXIT_CODE` to simulate a candidate failing.

## Mixer trim

Copy the four packs from `fixtures/mixer` into the disposable game's `data`
folder. The inputs come from `buildMixerWorld` for the
`used-by-mods-before-and-after-and-vanilla` scenario in
`test/helpers/mixerStartposWorld.ts`. Supply `before.pack`, `!b_mixer.pack`,
and `after.pack` with that explicit load order and set `hasStartpos` on Mixer.
Set `isRemoveUnusedMixerFactionsEnabled` in the launch options.

The first run removes factions 07 and 08. The repeat uses the same cached ESF.
The ESF extracted from the option pack matches the cache and the existing
Mixer golden byte for byte. For the override case, use `pack write` to add
`native/crates/whmm-esf/tests/fixtures/mini_startpos.esf` at
`campaigns/wh3_main_combi/startpos.esf` to a copy of `before.pack`. Enable that
copy before Mixer and mark it with `hasStartpos`. The launch reports the
override and omits the generated option pack.

## Optimizer with an inert host

Build the test executable with `node test/launch-baseline/build-inert-host.cjs
<absolute-scratch-output-dir>`. Set `WH3_ASSET_HOST_PATH` to its
`WH3AssetHost.exe`, `WHMM_INERT_HOST_ROOT` to the disposable fixture, and
`WHMM_INERT_HOST_RECORD` to a JSONL file inside it. Set the child process's
`TEMP` and `TMP` to an existing directory inside the fixture. The host
handles the version check, DDS capability check, and optimizer request by
copying synthetic pack bytes.

Create the synthetic Workshop pack with `pack create --input
test/launch-baseline/optimizer-pack-input.json`. Use the fixture mod metadata
from staging copy, updated for the generated pack, and set
`optimizeWorkshopModsOnStart: true`. The fixture uses tiny validated packs
for `data.pack`, `db.pack` and `data_script.pack`, listed in a disposable
`manifest.txt`. Use `skipOptimization: true` in the recorder options to send
the skip request on the first running staging event.

The skip reports `userSkipped`. The ordinary run invokes the inert optimizer
and reports `alreadyOptimal`, with byte-identical input, cache and staged
packs. The repeat reports `noVisualAssets` on an alias hit in this fixture.

## Captured traces

`windows-electron-4248e2e1.json` is the recorded baseline bundle. Its top-level
`provenance` records the source commit, shell, platform, and addon hash.
`rendererLaunches` maps case names to ordered renderer `events`, the fake
process record (argv, working directory, exact mod-list bytes, selected Steam
environment), and before/after `artifacts` manifests. The game-folder manifest
uses relative paths, byte lengths, and SHA-256; the user-data manifest includes
stable launch paths (`config.json`, `tempPacks`, optimizer state/report, native
patch helper and LuaSocket files) and excludes browser caches, locks, and logs.
Paths in events and records are normalized under `<fixture>` and `<userData>`.
`controlPipeLaunches` stores the verified app-control pipe success and
`LAUNCH_FAILED` response for missing executable.

The 48 renderer traces include the plain and named-save launches, an
already-running refusal, four option-pack flags, copy/symlink/compression
staging, normal-exit staging cleanup, staging cancellation, two launch failures
after staging, and mod-list fallback and write failure. They also cover loose
modding-folder generation, the newer-data-pack refusal, LuaSocket resource
preparation and a missing-resource failure, and close-on-play. They also cover blocked staging and option-pack
directories, successful and skipped data overwrites, units-as-generals,
a successful XML flow with and without a data overwrite, Mixer trim and
override, and optimizer skip and run with the inert host. The close-on-play
trace records the pre-exit events and the verified exit of the isolated process.
The LuaSocket case checks the copied resource and loader pack. The fake game
does not load the DLL. The flow-user-options trace reached flow processing and
produced no output pack with the bundled WH3 schema. See
[Synthetic flow and overwrite inputs](SYNTHETIC-FLOWS-OVERWRITES.md).

The control-pipe outcomes cover plain launch, missing executable, fake-game
exit 37, and unwritable mod lists. The three failure responses returned
`LAUNCH_FAILED`. Both failures after staging removed the staged files. `addonDisabledStartup` records the reference's failure to
answer the folder/config handshake with `WHMM_NATIVE=off`. The recorder refused
to send a launch.

## Native-patch launch with an inert helper

`native/crates/whmm-backend/examples/fake_native_patch_helper.rs` stands in for
`WH3NativePatchHelper.exe`. It follows the status-file protocol (`--plan --status
--release --cancel --decision`) and records what it saw, but never creates, suspends
or patches a process, so the fake game does not run after a "patched" launch.
Build it outside the Cargo workspace (a copy as the only source of a scratch crate
that depends on `serde_json`, as for `fake_game`).

The pinned `4248e2e1` build picks `<process.resourcesPath>/WH3NativePatchHelper.exe`
before its development copy under `tools/nativePatchHelper`. Put the inert helper in the
`resources` folder of the private Electron runtime copy; never delete it for a case, because
the pinned build would then fall back to the real helper. Start Electron with
`WHMM_INERT_PATCH_ROOT=<fixture root>` and
`WHMM_INERT_PATCH_RECORD=<fixture>/patch-helper-calls.jsonl` (the helper refuses paths outside
the root). `<fixture>/patch-mode.json` is `{"attempts":[{"mode":"release"}|{"mode":"fail",...}|{"mode":"exit","exitCode":3}]}`;
attempt N uses entry N (the last repeats). `fail` accepts `message`, `failedPackageIds`,
`retryable` and `terminationConfirmed`. Enable Workshop mods that contain
`whmm_patches/<id>.wh3patch.json` (format 2; an `on_failure: "warn"` copy is optional)
and use staging mode `copy`. The recorder's userData manifest includes `nativePatchRuns`.

Recorded: started, an optional package skipped (unpatched launch of the fake game), a
retry after the optional package was skipped, a required-package failure, unconfirmed termination
(run files and staged mods are kept), and the helper exiting without a status file.

## Flow cache

The launch flow cache key reads `<data>/manifest.txt` and stamps every vanilla pack. A fixture
data folder without `manifest.txt` never stores or hits the cache, which is why the earlier
repeats regenerated identical bytes. With the manifest, `flow-cache-store` writes
`flow-execution-cache.bin` and `flow-cache-hit` shows `Using cached flow output...` with the
file unchanged. `flow-output-directory-blocked` (a file named `whmm_flows`) pins the flow
launch error and `overwrite-unreadable-refused` (an unreadable pack with data overwrites) the
overwrite refusal with staging cleanup. `launch-concurrent-staging-run` sends two
`startGame` calls in one tick (`concurrentLaunches: 2`) with a 134 MB staging copy; the
second reports `failed/alreadyRunning`.

## Linux shell integration

`record-linux-shell.cjs <pinned-source> <new t6-linux-* dir> <output.json>` runs natively on
Linux (the fixture needs real execute bits, so keep it off the Windows-mounted drive) and
transpiles the pinned `gameLaunch.ts` and `nativePatches/launch.ts` in memory. With fake
`steam`, `flatpak`, `snap` and `protontricks-launch` scripts it records candidate order,
availability probes, early-exit behaviour and the Protontricks/Flatpak native-patch
invocations. No Linux Electron runtime or addon exists, so the Rust launch commands are
stubbed and the TypeScript spawn path is what is recorded.

Remaining matrix: gamePath/dataFolder missing (silent return, step 6), non-WH3 games, and a Rust-side Linux
launch trace (only the existing `launch_io` unit tests pass natively under WSL: 11 passed).
