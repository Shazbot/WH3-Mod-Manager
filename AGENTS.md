# AGENTS.md

Be concise and token-conscious. Avoid unnecessary repository exploration, repeated file reads, and unrelated changes.

## Delegation

- Perform simple file and symbol discovery directly; do not spawn subagents for trivial searches or file reads.
- Keep planning, architectural decisions, and ambiguity resolution with the parent agent.
- Prefer delegating substantial implementation when executing an approved plan and a worker can complete it reliably. Outside planned workflows, delegate only when the expected benefit justifies the context and initialization overhead.
- Delegate exploration only when its scope justifies the additional agent context.
- For Claude Code, explicitly select Sonnet for delegated exploration and implementation. Use Opus subagents only when their stronger reasoning is necessary. For Codex use Luna High.
- Normally use at most one implementation worker. Use additional subagents only for genuinely independent work when the expected benefit outweighs the overhead.
- Use `fork_turns="none"` by default in Codex.
- Give workers a compact, self-contained task with goals, constraints, acceptance criteria, verified entry points, and relevant implementation patterns.
- Avoid duplicate repository exploration between the parent and workers; verify source behavior where correctness depends on it.
- Reuse workers for small related follow-up tasks when their existing context remains useful. Prefer a fresh worker with a concise handoff when the previous context is excessively large or the task changes substantially.
- Keep delegation and worker summaries concise.
- Optimize total task cost across all agents without sacrificing correctness.

## UI and UX

For any UI or UX work, read `docs/DESIGN.md` before making changes.

`docs/DESIGN.md` is the authoritative visual and interaction design specification.

Follow it unless the task explicitly requests behavior or design that conflicts with it.

Do not modify `docs/DESIGN.md` unless the task explicitly requests a design-system change.

For non-UI work, do not read `docs/DESIGN.md` unless relevant.

## Subsystem documentation

Before exploring code for these areas, consult the relevant sections of the matching document in `docs/`. Read the entire document only when necessary for understanding the task:

- `IPC.md`: main ↔ renderer channels by feature, message conventions, adding a channel.
- `FLOWS.md`: node-graph flows: format, node catalogue, manual vs launch execution, adding a node type.
- `CACHES.md`: every disk and memory cache: location, key, invalidation, adding a cache.
- `WH3_ASSET_HOST.md`: WH3AssetHost pipe protocol, optimize/check modes, versioning.
- `NATIVE.md`: Rust napi addon in `native/`: layout, build, loader, WHMM_NATIVE modes, adding a function, packaging.
- `HEADLESS.md`: headless CLI and MCP pack tools.
- `NATIVE_PATCHES.md`: native patch manifests, flow templates, launch behaviour.
- `REACT_COMPILER.md`: React Compiler setup, what stops a component compiling and how to fix it, opt-outs, `yarn check:react-compiler`.

When a change alters what one of these docs describes, update the doc in the same change.

## Codebase Memory MCP

Use Codebase Memory MCP for architecture discovery and persistent project knowledge.

- At task start, consult `manage_adr(mode="get")` when architectural context is relevant.
- Use `get_architecture` and targeted graph queries to locate subsystems, entry points, dependencies, and callers before broad filesystem searches.
- Check `index_status` when freshness is uncertain. Verify important findings against source code, which takes precedence over stored memory.
- Do not reindex unnecessarily.
- These instructions also apply to subagents. Ensure the index corresponds to the active worktree.
- If Codebase Memory MCP is unavailable or its index is unsuitable, fall back to targeted source searches rather than repeatedly attempting unavailable tools.

## Maintaining architectural memory

- After changes affecting subsystem responsibilities, interfaces, data flows, dependencies, or architectural constraints, update the relevant ADR sections.
- The ADR is over 8,000 characters, so `manage_adr(mode="set_sections")` is rejected ("merged ADR exceeds 8000 chars"). Read it with `manage_adr(mode="get")`, edit only the relevant sections, and write the whole document back with `manage_adr(mode="update")`. If the ADR ever drops below that size, `set_sections` works again; section names are bare headings such as `"STACK"`, without `##`.
- Preserve unrelated sections and valid historical decisions. Clearly supersede obsolete information.
- Record verified behavior, relevant source paths, and known design rationale. Do not invent historical decisions.
- Skip memory updates for changes that do not affect architecture.
- After major branch switches or merges, verify that the index and architectural memory reflect the current branch.
- Treat version-controlled architecture documentation as authoritative over CBM's local ADR.

## Implementation

- Follow existing project patterns and conventions.
- Make the smallest clean change that solves the task.
- Prefer targeted repository exploration over broad exploration.
- Avoid unrelated refactors, unnecessary abstractions, and new dependencies.
- Preserve existing behavior unless the task requires changing it.
- Run targeted tests or checks appropriate to the change.
- After changes that touch imports across renderer/main/tools, run `yarn check:deps`; use `yarn deps:baseline` only to intentionally accept a new violation (renderer/tools boundary rules are never baselined).
- Prefer targeted validation over expensive full-project checks when sufficient.

Use native Windows Git for this repository, ideally from PowerShell or Windows Terminal.
(located in /mnt/c/Program Files/Git/cmd/git.exe)

## TypeScript checks

- Run `yarn typecheck` after app changes. Also run `yarn typecheck:tools` when the change affects code covered by `tsconfig.tools.json` (such as `src/automation`, `src/cli`, `src/mcp`, `src/native`, or `src/packCore`).
- Both are incremental, with separate caches in `.cache/`. Don't delete the caches before routine checks.
- Webpack and `yarn start` don't check types, so a successful bundle doesn't replace a typecheck.
- `yarn typecheck:watch` keeps running and is for live development. Use `yarn typecheck` for one-off checks.
- `yarn typecheck:full` checks the app without the cache. Forge runs the same check before packaging, so otherwise run it only if an incremental result looks wrong. It doesn't cover the tools config or tests.

## Rust development

- For a checkout on a Windows drive, use Windows Cargo, Node, and Yarn.
- Run Cargo commands from `native/` to use the pinned toolchain and configuration.
- Prefer `cargo check -p <crate>` for compilation validation during implementation. It doesn't check crates that depend on `<crate>`. After changing a shared API, check those too or run `yarn check:rust` (whole workspace).
- Run targeted Rust tests for affected crates (`cargo test -p <crate>`).
- Avoid rebuilding the native addon when pure Rust validation is sufficient.
- Use `yarn build:native:dev` when testing Rust changes through Electron, CLI, MCP, or Vitest. First stop any process using the addon. For CLI or MCP, then run `yarn build:tools` to refresh the copies in `dist/`. `yarn start` builds the addon only if it is missing, so it doesn't pick up Rust changes.
- Use `yarn build:native` only for packaging, performance benchmarks, and final parity checks. Both builds write the same `.node` file, so run it before benchmarks or parity checks if the last build was a dev build. `yarn package` and `yarn make` already run it.

## Pack inspection and automation

Use WHMM's headless tools for inspecting, querying, editing, comparing,
validating, and subsetting WH3 pack files.

Documentation: `docs/HEADLESS.md` in the relevant WHMM checkout.

Prefer the WHMM MCP tools when available and appropriate for the active checkout. Otherwise invoke the CLI from the repository root. From WSL on a Windows checkout:

```bash
node.exe dist/cli/main.js --help
```

If the tooling is missing or its source changed, run `yarn build:tools` in that checkout using the platform-appropriate toolchain. From WSL on a Windows checkout, invoke Windows Yarn (e.g. `cmd.exe /d /c yarn build:tools`). For work outside WHMM, the usual checkout is `/mnt/k/projects/whmm`.

- Use --format json for machine-readable CLI results.
- Use explicit input packs and load order.
- Write modified packs to a separate output path.
- Validate generated packs before reporting success.
- Use pagination or explicit reports for large results.
- Inspect incomplete/unsupported coverage before relying on dependency graphs.
- Do not write one-off pack parsers when these tools support the operation.
- Use Node and native dependencies installed for the current platform.

Reuse src/packCore and src/automation when implementing pack functionality.
Keep CLI and MCP as adapters over the shared operation registry.
Rebuild the tools after changing their source before testing through the CLI.

## Development toolchain execution

The repository resides on the Windows filesystem and primarily targets Windows.

Prefer Windows-native tooling for builds, tests, linting, type checking, dependency installation, and packaging.

When operating from WSL, invoke Windows executables or existing repository scripts through Windows interoperability.

Prefer direct execution over generating temporary shell or batch scripts.

Reuse existing build artifacts and incremental compilation caches.

Do not mix Windows and Linux native dependencies or compilation artifacts.

Use Linux builds and tests only when validating Linux compatibility or when there is a specific technical advantage. Keep their build artifacts separate.

Keep routine text processing and lightweight automation in WSL when appropriate.

## WSL2 Windows Filesystem Performance

Windows-mounted paths (`/mnt/c`, `/mnt/k`, etc.) are slow to traverse from WSL2. Prefer Windows-native tools for filesystem searches:

- **`es.exe` (Everything):** Indexed filename and directory searches. (located at K:\tools\es.exe)
- **`rg.exe` (Windows ripgrep):** File content searches and ignore-aware file discovery.
- **Windows Coreutils (`ls.exe`, `find.exe`):** Directory listing and traversal when needed.
- **`git ls-files`:** Fast discovery of tracked repository files.

Convert WSL paths using `wslpath -w` before passing them to Windows tools:

```bash
WIN_DIR="$(wslpath -w "$PWD")"

es.exe -path "$WIN_DIR" -n 100 'ext:cs'
rg.exe -n 'someFunction' "$WIN_DIR"
ls.exe "$WIN_DIR"
```

Avoid recursive Linux `find`, `ls`, and `grep` on Windows mounts. Use normal Linux tools for WSL-native paths. Fall back when Windows tools are unavailable. Everything results may include ignored files and depend on its index being current.

## Shell output efficiency

Minimize unnecessary tool output to conserve context tokens.

- Keep exploratory shell output under ~100 lines by default.
- Prefer targeted `rg -n` searches with scoped paths and file globs.
- Use `rg --files` for file discovery instead of recursive directory listings.
- Avoid dumping large files; use targeted line ranges instead.
- For large logs, search for errors/warnings and inspect summaries.
- Use `git diff --stat` before inspecting targeted diffs.
- Save verbose command output to a temporary file when needed, then inspect relevant sections.
- Avoid repeating searches or rereading unchanged content.
- Increase output limits when completeness is necessary.
- Never hide failures or lose command exit codes through output filtering.

## Vanilla game files

If you need to reference vanilla game files you can find them extracted in K:/projects/wh3dump/ , the shaders branch in the folder has material shaders the game uses.

asset editor that builds the WH3AssetHost.exe is located in K:\projects\assedFork
Warhammer 3 is located in K:\SteamLibrary\steamapps\common\Total War WARHAMMER III
