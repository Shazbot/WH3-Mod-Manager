# Native patches

WHMM discovers native patch manifests at `whmm_patches/**/*.wh3patch.json` inside
enabled `.pack` files, including manifests directly inside `whmm_patches/`.
It reads the physical packs used for launch after staging, merging, overwrites,
and flow replacements.

Flow-driven native patches use declarative templates in
`whmm_patch_templates/**/*.wh3patchtemplate.json`. A flow selects a validated
template, binds its declared inputs, and sends an inspectable contribution through
the normal Save Changes node, or registers it directly for startup when its output
is unconnected. Templates contain no build scripts or executable
replacement logic.

Patches change the new game process's memory. They do not rewrite `Warhammer3.exe`.
Enabling, disabling, or updating a patch requires a new game process.

## Package selection and payloads

For each case-sensitive `package.id`, WHMM selects the highest SemVer precedence
across all discovered files, including files with identical virtual paths in
different packs. Equal versions use normal pack priority (below); within one pack the
ordinally first normalized manifest path wins. SemVer build metadata does not
increase version precedence. Dependencies must match the selected package's
declared version exactly; selection does not downgrade a package to satisfy a
dependency.

An external block payload is relative to its manifest's directory and must exist
in that same physical pack. For example:

```text
whmm_patches/officer_dead.wh3patch.json
whmm_patches/officer_code.bin
```

Another pack cannot replace `officer_code.bin` for this manifest. Companion
`assets`, in contrast, are checked against effective game content using normal
pack priority. Asset declarations do not create or modify pack entries.

Normal pack priority is the game's: of two enabled packs with the same file, the one
listed first in the mod list wins (checked on 9.0.6), so `!!a.pack` beats `!a.pack`.
Enabled packs beat the vanilla ones.

Payload hashes, exact sizes, and expected original bytes remain mandatory as
specified by the format. Selected packages abort launch on failure unless they
declare a different failure policy.

## Failure policy

Loader 2.1.0 adds an optional root field in both format versions:

```json
{ "on_failure": "abort" }
```

| Value    | When the patch fails                                                                                      |
| -------- | --------------------------------------------------------------------------------------------------------- |
| `abort`  | Abort launch. This is the default when the field is omitted.                                              |
| `warn`   | Skip the whole package, warn the user, and continue launching.                                            |
| `silent` | Skip the whole package and continue without a user warning. Diagnostic logs may still record the failure. |

Use `requires_loader.min_version: "2.1.0"` when relying on this field. It applies
to package validation, payloads, required assets, target hashes, address lookup,
guards, relocations and activation. The highest selected version is skipped as
a package; the loader does not downgrade to a lower version. Dependencies on a
skipped package are failures governed by each dependent package's own policy.

If native startup fails, the helper first terminates that startup process. WHMM
then starts a fresh process with the failed optional package removed. If no
packages remain, WHMM uses the normal launch path. Shared helper failures can
remove all optional packages before retrying required packages. It never releases
a process with a partially applied package.

Unreadable manifests, invalid JSON/duplicate keys and unrecognized policy values
cannot provide a trustworthy continue policy and still abort. Unconfirmed
termination or an already committed release also prevents automatic retry;
the manager reports the uncertain startup state instead of starting another game.
An existing helper session also remains an error, preventing duplicate launches.

## Flow-driven native patches

The Native Patch flow node lists valid templates from the flow's owning pack or a
selected enabled pack. Pack selection is stored by pack name, so a copied flow
does not retain an author's absolute workshop path. A template can declare scalar
inputs (`bool`, `u32`, `i32`, `f32`, or `ascii_key_list`) and bounded table
inputs. Scalar controls use manifest defaults and can bind to compatible flow
options. Table input IDs create named `TableSelection` sockets; rows must provide
the declared column names and types. `table_name` is a display label, while
column names define the accepted table shape.

Each declared table also exposes a purple **Schema** output. Connect it to Custom
Rows Input's schema input, then connect those rows back to the matching table
input on Native Patch. Schema connections read the validated template declaration
before runtime execution, so this wiring does not create an execution dependency
cycle. The editor fills in the row columns automatically and refreshes them when
the selected template changes. Saved editor schema metadata is never trusted for
execution. ASCII, bool, i32, u32, and f32 columns map to StringU8, Boolean, I32,
I64, and F32 respectively; I64 preserves the complete unsigned u32 range.

Table declarations choose a `group_by` column and a `value_column`. Duplicate
group/value rows are removed. When several flows or mods provide the same
template, they can add different groups. Providers of the same group must declare
the same sorted set of values; otherwise launch fails and names both providers.
For a target that treats repeated flags as OR-ed sets, author each flag/unit-set
pair explicitly in normal flow nodes. Empty table inputs produce no contribution
package and do not activate template defaults.

Template format `wh3-native-patch-template` version 1 and contribution format
`wh3-native-patch-contribution` version 1 are strict JSON contracts. A template
binds each declared input to one unique scalar or table parameter in its native
patch manifest. Scalar-only templates may use native manifest versions 1 or 2;
table inputs require manifest version 3 and `table-parameters.v1`. A v1 table
binding must use the manifest table's two columns as one
`group_by`/`value_column` pair; source tables need those named columns, while
other source columns and the physical source table name do not affect binding.
Keys are case-sensitive. Repeated rows for one group form that group's value
set, and duplicate pairs are removed. Across providers, a group is accepted only
when every provider supplies the same sorted value set.

Each template is limited to 8 MiB. Table declarations are bounded by the native
parameter capacity and `max_rows`; all table inputs together are limited to
100,000 rows and resolved scalar/table inputs to 64 MiB per contribution. The
serialized contribution is limited to 160 MiB. Table destinations are validated
against block bounds and overlap rules before launch. Numeric and boolean table
cells each occupy a four-byte stride; a boolean stores 0 or 1 in its first byte
and leaves the following three bytes zero.

The node emits a raw file under `whmm_patch_contributions/v1/`, carrying the
validated template, hashed payload bytes, resolved input values, and flow/node
provenance. Save Changes writes that file into its output pack. If the Native
Patch node has no outgoing contribution connection, a successful startup flow instead passes
its contribution directly to the launch planner without creating a pack. These
terminal flows run again on each launch; their contributions are not persisted in
the flow output cache. Manual editor execution previews the contribution; startup
application requires the flow in an enabled pack. Disabled, pruned, empty, or
failed flows register no terminal contribution.
Schema output connections do not count as contribution connections and do not
disable terminal behavior.

At launch WHMM reads saved contributions from the final enabled packs after flow
generation and validates terminal contributions through the same parser and merge
rules. It combines matching template versions into one package before
checking conflicts with standalone patches. Malformed templates, incompatible
versions, conflicting group definitions, standalone package ID collisions, and
input capacity errors fail launch before standalone `on_failure` retry handling.
Failures during native block and runtime preparation can still follow the
manifest's `on_failure` policy. An enabled startup flow containing a Native
Patch node also aborts launch if that graph fails upstream of the node, at the
node, or downstream while saving its contribution. Disabled or pruned nodes are
skipped.

Templates and their payloads must be pack entries under
`whmm_patch_templates/`; file payloads are relative to the template's folder.
Template discovery validates declarations but never activates them. The flow
node reads only the selected template and its declared payloads; it does not run
scripts or replace the game's executable.

The [data-only example](examples/native-patch-flow/) shows a flow that authors
mapping rows with Custom Schema and Custom Rows nodes and passes them through a
template. It has no hook or write site and produces no gameplay change. It
documents the input plumbing only. The separate experimental
[target-unit-sets example](examples/target-unit-sets/) includes the expanded native
payload and an editable flag/unit-set mapping flow. Its template identity matches
the native package (`wh3.target-unit-sets`, version `0.1.0`). It checks expected hook
bytes without requiring a whole-executable hash; addresses and object layouts
remain build-specific. Runtime and gameplay validation remain outstanding
as recorded in the [target-unit flag audit](native-patch-target-unit-flag-audit.md).

## Built-in launch patches

Two Warhammer III start options carry patches of their own: `isGameOptimizationsEnabled` ("Optimize game") and
`isNativeLoggingEnabled`. There is no separate loader path. `launch_packs.rs` adds the manifests to the temporary option
pack (`!!!!out.pack`) as `whmm_patches/` entries, so discovery, selection, warnings and the helper treat them like any
mod's patches. The manifests are tracked files in `native/crates/whmm-backend/resources/launch-patches/`, generated by
the exporters in [`tools/nativePatchPackages`](../tools/nativePatchPackages/README.md) and embedded with
`include_bytes!`. All use format v2, `on_failure: "warn"`, no whole-executable hash and, except mimalloc, no companion DLL: code is found
by signatures, other addresses are decoded from matched instructions, and writes check the exact original bytes. A
package that no longer matches is skipped with a warning and the rest still apply. When several packages fail in one
attempt the helper reports them all, with each one's own message in `failedPackageMessages`, so they are skipped
together and every warning carries its own reason.

"Optimize game" is made of the optimizations in the table below, all on unless the user switches one off in "Choose optimizations…"
(`GameOptimizationsModal.tsx`). Only the switched-off ids are saved (`disabledGameOptimizations`), so a new
optimization starts on; unknown ids are ignored. With every one off, the option adds nothing to the option pack. The
ids, their order and their files are `GAME_OPTIMIZATIONS` in `launch_packs.rs`; `src/gameOptimizations.ts` has the same
ids with the dialog's groups and texts.

| Group    | Id                  | Packages (`whmm.` omitted) or script                                                          |
| -------- | ------------------- | --------------------------------------------------------------------------------------------- |
| AI turns | `fpCheck`           | `ai.fp-check`                                                                                 |
| AI turns | `smallBlocks`       | `ai.small-blocks`                                                                             |
| AI turns | `poolFree`          | `ai.pool-free`                                                                                |
| AI turns | `sortedLookup`      | `ai.sorted-lookup`                                                                            |
| AI turns | `textFilter`        | `ai.text-filter`                                                                              |
| AI turns | `textCompare`       | `ai.text-compare`                                                                             |
| AI turns | `tradePrices`       | `ai.trade-prices`                                                                             |
| AI turns | `listErase`         | `ai.list-erase`                                                                               |
| AI turns | `followerChecks`    | `script/campaign/mod/ai_followers_fast.lua`                                                   |
| AI turns | `initiativeChecks`  | `script/campaign/mod/ai_initiatives_fast.lua`                                                 |
| AI turns | `diplomacyContacts` | `script/campaign/mod/ai_contact_fast.lua`                                                     |
| Loading  | `readAhead`         | `load.read-files`                                                                             |
| Loading  | `fileMapping`       | `load.file-mapping`                                                                           |
| Loading  | `listSearches`      | `load.character-posts`, `load.find-by-name`, `load.building-synergies`, `load.influence-maps` |
| Loading  | `unpacking`         | `load.unpacking` (carries a zstd decoder; its licence is in the app's third-party notices)    |
| Loading  | `memorySteps`       | `load.memory-steps`                                                                           |
| Loading  | `lightProbes`       | `load.light-probes`                                                                           |
| Loading  | `diplomacyAll`      | `script/campaign/mod/load_diplomacy_fast.lua`                                                 |
| Saving   | `saveAffinity`      | `save.affinity`                                                                               |

`mimalloc` ("Experimental" in the dialog) is the exception: it is off unless the user turns it on, is saved in
`enabledGameOptimizations`, and "Enable all" leaves it alone. Its package `whmm.mimalloc` sends the game's `operator new`,
free and resize to mimalloc 3.6.1 in [`tools/mimalloc/WHMMMimalloc.dll`](../tools/mimalloc/readme.txt), the only built-in
patch with a DLL. At launch WHMM copies the DLL to `<userData>/mimalloc/<hash16>/` and writes that path into the
manifest's `dll_path` block (`mimalloc_manifest` in `launch_packs.rs`); the patch loads it on the game's first
allocation. If the load fails, the stock allocator stays; if WHMM cannot copy the DLL, it warns and launches without
the patch. It replaces the same code as `smallBlocks`, so that one is left out while mimalloc is on (the dialog shows
its checkbox unticked and disabled, and keeps the saved choice). It also clears a field of new fibers that stock leaves
unset, which crashed 9.0.5 with reused memory. Tested offline only
(`tools/mimalloc/src/check.py`), not in the game yet.

`load.read-files` reads each pack entry of 40 KB to 64 MB with ordinary `ReadFile` calls just before the game maps it,
so the pages are in Windows' file cache when the game uses them (SSD only; every failure is stock behaviour). It keeps
the id `readAhead` of the `PrefetchVirtualMemory` hint it replaced. It redirects the two calls of the game's view
function, which `load.file-mapping` changes inside; the two work together.

The four Lua parts are ordinary campaign scripts in the option pack, not native patches. Each changes vanilla
behaviour only when the code involved matches the version it was written for, and otherwise leaves it alone and says so
in the script log. `ai_initiatives_fast.lua` works around a game bug: Ogre and Chaos character upgrades add hundreds of
copies of one listener, which all run before every battle, and it keeps one. `load_diplomacy_fast.lua` replaces
`campaign_manager:force_diplomacy` while it loads, not at the first tick like the other three, because most `"all"`
calls come during the first tick. The order of mod scripts is up to the engine (by file name, it seems): a later mod that wraps the function wraps the
fast one; after an earlier mod changed it, it is left alone. Do not use `string.find` with its 4th argument in
these scripts: it breaks the game's Lua, and `pcall` does not catch it.

Native logging is the package `wh3.native-logging` 2.0.0.

Native logging also adds `script/_lib/mod/wh3_ext_native_logging.lua` (the manifest requires exactly those bytes) and
`script/enable_console_logging` to the option pack; the saved script logging setting is not changed. The option pack is
listed after the mods, so a mod with another file at that script path wins and native logging is skipped with a warning.

On Epic launches the patches are only announced, as for any native patch.

## Format versions

The loader version is `2.2.0`. The original format-v1 contract is supported with
its mandatory exact `target.sha256` and module-relative addresses. Structural
schemas are available at:

- [Format v1](../src/nativePatches/schema-v1.json)
- [Format v2](../src/nativePatches/schema-v2.json)
- [Format v3](../src/nativePatches/schema-v3.json)

The schemas describe structure. The loader additionally validates SemVer,
capabilities, paths, references, source hashes, lengths, instruction displacement
ranges, overlaps, dependencies, claims, and allocation/protection constraints.
Unknown fields are rejected outside `extensions`. Duplicate JSON keys are errors.

Format v2 retains the v1 fields and adds:

- Optional `target.sha256`. If present, it must match. If omitted, unrelated changes
  to the executable do not cause a whole-file hash rejection.
- A `signatures` array, which may be empty. Each signature has `id`, `module:
  "game"`, `pattern`, and optional `scope` (`"executable"` by default, or
  `"readable"`). Patterns contain space-separated hexadecimal bytes and `??`
  wildcards. Each must match exactly once in the selected mapped PE sections.
- Signature address references, such as `{ "signature": "hook", "offset": 0 }`.
  The optional offset is a signed integer relative to the matching address.
- Derived relative addresses, which decode an existing signed `rel8` or `rel32`
  operand. Both the operand offset and the full instruction-end offset are
  explicit; this also handles RIP-relative operands with trailing immediates.

Packages using signatures or derived references must declare `signatures.v2` in
`requires_loader.capabilities`. Existing capabilities are `blocks.v1`,
`fixups.v1`, `win64-unwind.v1`, and `startup-activation.v1`.

Example v2 address declarations (illustrative patterns, not a verified WH3 patch):

```json
{
  "signatures": [
    {
      "id": "call_site",
      "module": "game",
      "pattern": "E8 ?? ?? ?? ?? 84 C0 75 ?? 48 8B",
      "scope": "executable"
    }
  ],
  "symbols": {
    "hook": { "signature": "call_site", "offset": 0 },
    "original_callee": {
      "relative": {
        "from": { "signature": "call_site" },
        "kind": "rel32",
        "operand_offset": 1,
        "instruction_end_offset": 5
      }
    }
  }
}
```

This fragment belongs inside a complete v2 manifest. Write sites can use the
resolved `hook` symbol, while fixups can target `original_callee`.

Format v3 retains v2 and adds bounded `table` parameters. `ascii_key_list` is
also supported in formats v1 and v2, so scalar-only templates need not use v3.
The loader requires `table-parameters.v1` for table storage. Each table declares
named typed columns plus `count_at` and `entries_at` destinations in a validated
block. ASCII cells occupy `max_bytes + 1` bytes including a zero terminator;
numeric and boolean cells use four-byte slots, with boolean values stored in the
first byte and three zero padding bytes. All destinations participate in block
bounds, overlap, and capacity validation before launch.

## Compatibility across game updates

An RVA is relative to the loaded executable base, so it already handles ASLR.
It does not follow code that a game update moves inside the image. Signatures
handle that movement when their identifying patterns remain unique.

When migrating a package to v2, update **every** version-sensitive module
reference, including return destinations, called functions, data references,
guards, and original unwind parents. Keep exact expected bytes at write sites.
A matching signature and unchanged hook bytes do not prove that object layouts,
calling conventions, or the surrounding game behavior remain compatible.

## Startup and platforms

Windows uses the bundled x64 startup helper. Linux runs that helper through
Protontricks using WH3 Steam app ID `1142710` and the game's Proton environment.
Native and Flatpak Protontricks installations are supported. Missing prerequisites
produce a launch error when native patches are selected.

The helper holds startup while preparing payloads, relocations, protections, and
in-process unwind registration. It verifies original bytes again before activation
and waits for WHMM's release acknowledgement. Startup failure or cancellation
aborts the newly created process. It does not attach patches to an already running
game.

The helper creates the game as its debuggee, for which Windows would turn on the debug heap (tail, free and parameter
checks on every Windows heap) until the game exits, even after the detach. It sets `_NO_DEBUG_HEAP=1` in the game's
environment to prevent that; the startup harness checks it.

The helper searches every signature of every package in one pass over the game's sections (`signature_scan.h`: SSE2 and
up to four threads), so the scan time barely grows with the number of packages. A match never crosses an unreadable gap or
a section boundary.

From `activated` on, and in `failed` as far as the attempt got, `status.json` carries an optional
`timings` object (`startupMs`: process creation to the loader gate, `scanMs`, `patchMs`: after the scan to activation).
The protocol stays 1 and an older helper sends none. The app writes it to `main.log` as one
`Native patch timings: …` line per attempt.

The usual launch path is used when no native patches are discovered. Scalar and
table parameter values are validated and materialized before activation; native
patch parameters do not expose live in-game controls.

### Helper protocol in Rust (S8-2)

The Rust launch host in `whmm-backend/src/app/launch_native.rs` resolves the packaged helper and falls back to the development copy. Prepare and launch results and skip events carry player-facing notices separately from diagnostics.

`whmm-native-patches/src/helper/` owns the helper lifecycle: the run folder and
`plan.json` (`files.rs`), the helper copy in app data and the launcher argv
(`invocation.rs`), the status, signal and decision files (`status.rs`), the helper
state machine and the retry loop (`launch.rs`), and the clock, process and PATH
seams (`host.rs`, `LaunchHost`). These differences from the retired TypeScript
implementation are pinned by Rust tests:

- D-NP-ORPHAN: a failed write of the run files removes the run folder that call
  created (an existing folder is left alone).
- D-NP-LINUX-EXIT: a non-Windows launcher that exits before any status of this run
  (`protocol` 1 and the run id) fails the attempt after `LINUX_LAUNCHER_EXIT_GRACE_MS`
  (10 s), or at the activation timeout when that is shorter, with
  `cancellationAcknowledged: true` and `Native patch helper exited before reporting
  any state (<exit text>).` Once any status of this run was seen, exits stay ignored.
- D-NP-CANCEL-RELEASED: `released` seen while waiting for a cancellation
  acknowledgement is a start.

`native_patches_protocol_run` (main-only, diagnostic) runs one protocol step for the
S8-0 parity fixtures; every field only tests use starts with `test` (fake helper
program, injected PATH answers and Flatpak probe, time scale, run ids). Its launch
steps refuse to run without a fake helper. The scaled test clock stands still while
a fake helper starts (the harness flake fix: a loaded machine can take longer to
start the child than a scaled release window lasts).

`native/crates/whmm-backend/src/native_patch_parity_tests.rs` replays the 428 frozen input/golden pairs of the former TypeScript
implementation, checking the `manifest.json` hashes (Windows-only cases are skipped elsewhere). It creates temporary pack
fixtures and uses a scripted inert helper; it never starts the game or Steam. Keep the frozen fixtures unchanged when adding
parity behavior.

In the WH3 launch path, Rust passes the final pack order and the original source paths of staged and overwrite packs to the planner. Terminal flow contributions stay in memory until the planner consumes them. Rust uses the final pack path and priority for each contribution. A failed pack index produces a pack-read error in the launch UI.

The editor lists templates through Rust.

## Limits and validation

Limits are 8 MiB per manifest/template, 64 MiB across discovered manifests,
64 MiB per block, 512 MiB across selected block storage and contributions, 160
MiB per encoded contribution, 64 MiB of resolved table/scalar inputs per
contribution, and 256 selected packages. Zero blocks count toward storage limits.
Compressed pack entries are decoded with output limits.

Loader tests, native startup harnesses, and in-game feature tests verify different
things. A successful loader or harness run does not establish gameplay behavior
or compatibility with an untested game update.
