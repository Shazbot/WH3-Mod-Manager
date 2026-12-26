# WHMM Rust backend architecture findings

## Outcome (2026-12-25)

The review below describes the code before these changes; its line numbers are not updated. Timings are from one Windows machine with the `fast-dev` profile unless noted. An optimization was kept only at 10% less time or peak memory with identical output.

- **Done:** A07, N01, A04, N02, N03 (`2b559b93`); A08, A11, N04, N05 (`192d1000`); the first steps of A01 and A12 (`45d96221`, effect not measured); A02 as an index-only order.
- **A07 limit:** ctime is left out on purpose, because launch staging hard-links packs and that changes it. A write in place that keeps size and mtime is still not detected.
- **N01 limit:** the dictionary is limited to 1.5 GiB and output to the declared size plus one byte. There is no fixed cap on the total size.
- **A02, kept:** icon batches over three packs are 15-20% faster for 10 to 70 icons per pack and 4% for 600. The open packs hold 4.9 MB instead of 8.7 MB. Shared readers were not tried; overlapping opens were not counted.
- **A09, tried and reverted:** chunks of 16 with 380 mods made Skills 23% and Unit Viewer 11% slower, for 3% and under 1% less peak memory. Tech was not measured.
- **A03, not built:** the copy is 1.5-3% of the vanilla LOC cache build and does not affect its peak.
- **A01 native numeric columns, not built:** at most 1.7% of a Skills build and 2.3% of a Unit Viewer build.
- **A10, not built:** every table of `db.pack` weighs 532 MB, under the 768 MB budget, so nothing is evicted with one schema revision. A duplicate miss costs at most about 52 ms; whether any occur was not measured.
- **A12 protocol, not built:** serializing and parsing the final result is at most about 1.5% of a search. Transfer through Tauri was not measured.
- **A14, done later (dev profile):** a clean CLI build takes 109 s, 45% of it `whmm-backend`; after a backend change 53 s, nearly all of it `whmm-backend`. The backend is 1.8% of the program's code, so a split could shorten builds but not the program. The shared parts are now in `whmm-platform`, and the CLI no longer builds the backend: a clean build takes 77 s, and a backend change recompiles nothing.

## Executive summary

Prioritize **protecting edits against file replacement**, **bounding ESF decoding**, and **making physical cache identity platform-aware**. The strongest memory opportunity is the lifetime of intermediate mod tables across parallel builds. The smallest performance experiment is reusing the viewer's existing DB index in DB Clone. None of the performance gains below has been measured.

The migration premise has expired. WHMM already runs on Tauri v2. The current backend has useful ownership boundaries, including per-pack readers, revision-keyed parsed tables, feature build coordination and binary asset transport. Preserve those mechanisms. A universal pack service, a new actor runtime and a wholesale change to typed columns would all widen the regression surface before establishing which work dominates.

### Ranked shortlist

| Rank | ID  | Decision  | Why first                                                                                                |
| ---: | --- | --------- | -------------------------------------------------------------------------------------------------------- |
|    1 | A07 | Recommend | A same-size replacement with preserved mtime can evade edit conflict checks.                             |
|    2 | N01 | Recommend | ESF decoding can reserve up to 2 GiB immediately and retry without an output ceiling.                    |
|    3 | A04 | Recommend | Physical paths differing only in case can select the same vanilla data on Linux.                         |
|    4 | N02 | Recommend | Recursive pruning uses stack proportional to the depth of a disabled flow branch.                        |
|    5 | N03 | Recommend | Staged thumbnail updates can wait indefinitely under sustained activity and repeatedly scan the catalog. |
|    6 | A09 | Benchmark | Three builders hold all parallel mod projections before applying the first one.                          |
|    7 | A10 | Benchmark | Parsed-table budgets multiply by open pack and overflow discards all resident tables in that pack.       |
|    8 | N04 | Recommend | Two DB Clone loops repeat a full scan already implemented as a lazy index.                               |
|    9 | A01 | Benchmark | An optional column request can reconstruct the entire cached table per requested optional field.         |
|   10 | A12 | Benchmark | Desktop search sends batches and returns the complete result set again.                                  |

### Evidence boundary

Static review of local `feature/rust-backend` at `956932a824ce460bd555ef123e61aaa479215074`, including the working tree. Compared with the brief's `40172bda7d33962296d6682aea7b4831a2ff4db9`, Git reports 793 changed files under `native/crates` through HEAD. The old Node manifest is gone and the Tauri manifest and feature handle coordinator have appeared. The working tree additionally had **16 staged files** (+485/−32), no unstaged changes. These cover thumbnail watching, mod and Workshop behavior, renderer state, contracts, asset URLs, tests and IPC documentation. N03 uses staged lines. Other evidence uses the checked-out files. Recheck line numbers after rebasing.

The available graph indexes the sibling master checkout only. Evidence comes from direct source, manifests, docs and Git inspection. This is a subsystem review with targeted call-path checks, not exhaustive verification of every command, caller or interleaving. No builds, tests, benchmarks or live app runs. Existing tests cited below are specifications, not pass claims. Figures are source constants, bounds or complexity arguments. Confidence describes the mechanism, not the size or incidence of user impact.

**Path key** — Each code citation of the form `backend/packs.rs` expands to `native/crates/whmm-backend/src/packs.rs`. The same rule applies to core, features, flows, esf, search, compat, automation, cli, native-patches, steam, launcher and tauri. Other paths start at the repository root. Ranges are inclusive.

## Current architecture

- **Desktop.** The renderer calls the Tauri shim, which invokes shell commands over Rust application state. See `src/platform/tauriApi.ts:1253-1261`, `tauri/commands.rs:794-804` and `backend/app/global_search.rs:208-232,349-372`. The backend still exposes a JSON dispatcher and a separate buffer contract (`backend/backend.rs:303-324`). Do not assume every shell call traverses both. Painter open/export already use buffers (`tauri/asset_host.rs:128-166`), and icon serving shares bytes internally (`backend/app/feature/assets.rs:88-105`).
- **Feature builds.** Captured game, language, schema, cache and pack selections feed builders. Index selection falls back to the full vanilla list (`backend/app/feature/inputs.rs:191-226`). A per-feature turn, pending cell and epoch gate protect publication (`backend/app/feature/handles.rs:165-216`). Rayon jobs report through a oneshot (`backend/backend.rs:224-236`). Shared CPU capacity does not limit bytes held by simultaneous jobs.
- **Pack data.** The registry owns path slots, per-slot operations and replaceable reader holders. Each OpenPack owns file order, parsed tables, reverse indexes and a lazy DB index (`backend/packs.rs:209-236,328-363,409-448`). Staging shares immutable payloads via Arc. DB Clone uses the registry. Features open sorted readers, search opens target readers, and compatibility builds its own file metadata and lenient rows (`features/input.rs:26-38`, `search/engine.rs:30-40`, `compat/load.rs:18-30,44-72`). These are different views of disk data. A staged edit is not automatically visible to independent readers.
- **Other consumers.** CLI and MCP share automation, whose memory cache already accounts for file identity, payload limits and recency (`automation/cache.rs:47-69,99-120,139-180`). MCP has pending count, byte and unwritten-output limits despite channel types (`cli/mcp/session.rs:19-21,96-120`). Native patch discovery has its own virtual-path semantics (`native-patches/discovery.rs:51-72,109-125`). Steam queues callbacks and waits in its own process (`steam/main.rs:187-211`). Linux startup delegates to the launcher (`launcher/main.rs:1-17`). These boundaries serve distinct operational needs.

## Checklist disposition

| ID  | Disposition              | Current assessment                                                                                    |
| --- | ------------------------ | ----------------------------------------------------------------------------------------------------- |
| A01 | Investigate/benchmark    | Reduce redundant projection first. Native i64 storage already exists underneath text APIs.            |
| A02 | Investigate/benchmark    | Share ordering mechanics selectively. Reject universal reader ownership. See N04.                     |
| A03 | Investigate/benchmark    | Keep lossless cells. Measure cache weights and remove a LOC copy separately.                          |
| A04 | Recommend                | Separate physical identity from virtual paths. Defer blanket numeric DTO conversion.                  |
| A05 | Already resolved in part | Electron and N-API gone. Preserve JS-compatible projections and narrow desktop transport work to A12. |
| A06 | Already resolved in part | Epoch and same-key coordination exist. Reject a wholesale state rewrite.                              |
| A07 | Recommend                | Strengthen revision checks. Keep serialized commits.                                                  |
| A08 | Recommend                | Distinguish skipped tables and fallback causes without changing public error contracts.               |
| A09 | Investigate/benchmark    | Bound intermediate lifetimes first. Preserve existing cancellation and job coordination.              |
| A10 | Investigate/benchmark    | Calibrate viewer accounting, eviction and concurrent misses.                                          |
| A11 | Recommend                | Enforce ordered-map invariants on decode. Defer dependency substitutions.                             |
| A12 | Investigate/benchmark    | Profile the actual Tauri search path and retain completion guarantees.                                |
| A13 | Recommend                | Reuse indexed lookup and move unique icon buffers. See N04 and N05.                                   |
| A14 | Defer                    | Measure CLI coupling before changing crate boundaries.                                                |

## Correctness, resilience and maintainability

All timing below is **post-Tauri**. “Now” means the next correctness or maintenance batch. S denotes a localized edit, M a subsystem change, L a cross-contract change. Risk estimates concern the proposed change. Benefits are expected unless explicitly described as structural facts.

### A07 · Detect replaced edit bases even when metadata matches

**Correctness, I/O · recommend now · M effort, medium risk, high confidence.** `backend/packs.rs:80-86,409-448` defines Stamp as length and optional modification time. OpenPack reuse checks game and stamp and rechecks after open. Invalidation detaches a reader, leaving staging intact (477-488). The save gate, slot operation, source_replaced flag, staged stamp and writer callback provide real protection (3255-3359,3366-3373,3391-3429). They still cannot distinguish two files sharing that tuple. If another program replaces a staged base while preserving both values, a stale reader or edits based on the old file can be accepted. A missing mtime weakens the check further. No data loss was reproduced.

Use the existing platform stat facility (`backend/file_identity.rs:13-24,96-110`) to carry file identity and precise timestamps through open, staging and precommit checks. Validate the opened object against the path where possible. Fail conservatively for uncertain destructive saves, retaining edits. Alternative for unreliable filesystems is a staged-base content fingerprint, with extra I/O. Identity alone does not detect every in-place write or eliminate the final external rename race. Keep the global gate until source, destination and alias locking are proven. Test same-size same-mtime replacement, in-place changes, missing metadata, Save As over another open pack, duplicate names, cancellation before commit and failed Windows replacement. Verify staged state survives rejection and successful output reopens byte-for-byte where unchanged.

### N01 · Bound decode memory before trusting an ESF size

**Memory, correctness · recommend now · M, medium risk, high confidence.** `esf/compressed.rs:81-92,121-145,148-185` reads a file-supplied size. lzma_decompress gives the decoder u32::MAX as its memory limit and reserves min(size, 2³¹) bytes before the first loop checkpoint. Eight-MiB reads bound cancellation intervals, not total output. The unknown-length retry can keep growing until EOF before the final equality check. This is a capacity request, not measured resident memory.

Check cancellation before decoder setup, bound dictionary memory and initial reservation independently, use fallible growth and stop either attempt at declared size plus one sentinel byte. Keep exact length validation. Separate limit failures from retryable decoder I/O. Derive a supported total budget from the largest accepted campaign and Mixer fixtures before enforcing a hard cutoff. The narrower alternative is a modest initial reserve and the sentinel alone. Test short, exact, oversized, mismatched and unknown-size streams, cancellation during retry and valid large saves. Measure peak committed memory and RSS. No format change required.

### A04 · Use physical file identity for vanilla cache eligibility

**Correctness, architecture · recommend now · M, medium risk, high confidence in comparison, conditional reachability.** `features/input.rs:230-260` and `compat/load.rs:91-96,120-122,150-177` lowercase and rewrite separators even on Linux before serving vanilla rows. Two distinct case-sensitive paths with matching internal table names and layouts can pass that check if both reach the consumer. The upstream pack list may prevent this in normal installations. `backend/vanilla_cache.rs:119-131` already distinguishes host platforms for registry keys. A correct cache header alone does not prove that the current reader is its source.

Pass validated source identity from the caller or use a shared platform-aware physical comparator. On uncertain matches parse the actual pack. A conservative first step is exact comparison on Linux. Keep virtual file normalization, JS equality and Windows aliases separate. Coordinate with A07, without requiring a persistent cache migration. Test case-only Linux directories with different rows, literal backslashes, Windows separator/case aliases, hard links and a replacement between preparation and read. Compare cached and uncached results.

### N02 · Remove recursion from flow branch pruning

**Correctness, responsiveness · recommend now · S, low risk, high confidence in depth dependence.** `flows/executor.rs:522-534,572-596` calls mark_connection_dead recursively for every newly unreachable outgoing edge. The dead set prevents repeated processing but a long single chain still consumes one stack frame per level. No failure threshold was measured. An unselected branch can trigger this work without executing its nodes.

Use an explicit stack of connections, pushing outgoing edges in reverse to preserve depth-first skipped order. Keep the existing live-incoming, executed and duplicate-edge checks. An input depth cap would reject some currently valid graphs. Test deep linear pruning, shared descendants with a live parent, cycles, duplicate handles and exact skipped order through manual and launch execution. No new dependency.

### N03 · Bound thumbnail refresh delay and catalog work

**Responsiveness, memory, CPU · recommend with staged work · M, medium risk, high confidence.** In staged `backend/app/watchers.rs:277-294,495-511,561-615`, the unbounded event queue feeds a biased select with receive first. Each image appends a path and resets the quiet deadline. Continuous images postpone refresh, and even a ready timer can lose to a backlog. The worker clones the listed objects. `backend/app/mods.rs:385-430` builds sets and resolves shared images. Back in the transaction (`backend/app/watchers.rs:616-640`) another catalog copy is searched from the start for every update, up to O(mods × updates) path comparisons.

Deduplicate pending image paths on arrival, retain quiet batching plus a maximum age, and service expired batches between pack events. Use a first-match path-to-index map built from the current transaction's list, preserving scope validation and touched-but-unchanged image notifications. If queue growth persists, coalesce image notifications upstream with a rescan fallback. Never drop ordered pack operations indiscriminately. Keep upload's independent fresh lookup (`backend/app/workshop_upload.rs:113-125`). Extend staged tests in `backend/app/watchers_tests.rs:608-690` and `backend/app/workshop.rs:927-940` with sustained repeats, mixed pack events, game switch during refresh and duplicate paths. Track oldest event age, queue depth, retained unique paths and transaction time.

### A08 · Preserve diagnostic reasons through best-effort feature reads

**Maintainability, correctness · recommend next · S–M, low risk, high confidence.** `features/input.rs:63-70,179-201,209-212,240-254` logs a payload failure, collapses cache errors to absence, retries the pack and can omit a failed table. `compat/load.rs:44-63` similarly logs read errors but can return None for unsupported schema, failed parsing or no cells. A successful fallback is normal. A missing contribution after both routes fail is harder to explain.

Introduce a local outcome or error enum at the feature loader first. Count expected misses separately from unsupported schemas, malformed payloads and I/O failures. Aggregate bounded diagnostics by pack and table. Preserve lenient rows, cancellation, existing output and `backend/error.rs:16-39` codes. An alternative is context-only logging at the failure points. Test corrupt cache with successful fallback, both paths failing, empty valid tables and unsupported versions. No dependency or new IPC field required.

### A11 · Make a deserialized ordered map immediately usable

**Maintainability · recommend next · S, low risk, high confidence.** `features/skills/ordmap.rs:6-15,29-53,102-114` derives Deserialize but skips the lookup index. Iteration and lookup can disagree until reindex. The normal cache path already repairs it (`features/skills/cache.rs:81`, `features/skills/extract.rs:222-229`). This is a type invariant hazard, not a demonstrated existing cache failure.

Deserialize through a private items representation that rebuilds the index once. Remove redundant outer repair only after verifying all nested maps. Alternative is restricting decode to a validated cache wrapper. Keep the existing serialized shape and first-position/last-value behavior. Test direct round trips before any manual repair, old cache fixtures and duplicate upserts. Avoid replacing DB Clone's different JS integer-key ordering (`backend/db_clone/refs.rs:81-99`) with insertion order.

## Performance and memory opportunities

### A09 · Bound parallel mod materialization before changing schedulers

**Memory, responsiveness · investigate next · M, medium risk, high confidence in lifetime.** skills_build (`backend/skills.rs:286-311,339-345`), tech_build (`backend/tech.rs:258-281,313-320`) and unit_viewer_build_inner (`backend/unit_viewer.rs:367-392`) collect a Vec of parallel ModRead results before applying them. At that barrier all successful projected tables, localization maps and UI names coexist with the base model. The number of Rayon threads limits active reads, not completed results held in the vector. Cancellation at mod entry does not interrupt an ongoing table read.

Pilot ordered chunks in Skills. Apply each completed chunk in original list order, release its tables, keep only the localization and icon data still needed, and poll cancellation between files and chunks. Compare current behavior with one and two chunks' worth of pool width per batch. A bounded ordered producer is an alternative if slow packs leave workers idle. Only add cross-feature admission if concurrent peak memory still warrants it. Test reversed and duplicate mod priorities, localization precedence, missing packs, cancelled builds and game changes. Compare peak live projected bytes, latency, throughput and cancellation tail. Coordinate with A01 but measure separately.

### A10 · Account for viewer memory across packs and avoid eviction cliffs

**Memory, CPU · investigate next · M–L, medium risk, high confidence.** `backend/pack_view.rs:350-369` charges buffer length plus 72 bytes per complete cell. `core/db/codec.rs:28-38,335-346` stores per-row vectors, ranges and owned values. Constant weight cannot track variable string capacities, row allocation slack or shared lifetimes. It can err in either direction. `backend/packs.rs:115-124,143-193,221-235,277-305` allocates separate 768 MiB table and 128 MiB reverse-index budgets **per open pack**. These are estimated admission limits, not reservations. The table cache clears all entries on overflow. Concurrent misses run make outside the lock and only deduplicate insertion. Live Arc users can outlast eviction.

Measure size_of for Cell, CellValue and row headers on supported targets, heap capacities, index overhead, miss overlap and live references. Compare measured retained bytes against weights. Pilot incremental weighted eviction per pack using the reverse cache as precedent. If many packs dominate, consider a shared viewer budget. If simultaneous same-key misses dominate, use a per-key initialization cell with failed-load cleanup. Avoid holding a map lock across parsing. Test alternating hot/cold tables just over capacity, oversized tables, schema revisions, concurrent page requests and pack close with active readers. Preserve disposable disk formats. A simple smaller cap alone may increase reparsing.

### N04 · Reuse the lazy DB index for source and column queries

**CPU, maintainability · recommend next · S, low risk, high confidence.** `backend/db_clone/source.rs:163-178,217-230` runs pack.sorted(), parses each path and filters the exact db root and table for both source_rows and column_values. `backend/packs.rs:248-263` already builds db_entries once from the same ordered iterator and predicate. Repeated lookups can visit matching entries only after the initial full pass.

Iterate those indexes, recovering the original entry by index where needed. Keep schema revision keys, raw ranges, UTF-16 comparisons and first-seen ordering. No new cache. The existing scan may be cheaper for a single cold query because the index stores every table. Compare cold and repeated requests on packs dominated by unrelated files. Test duplicate filenames, other DB roots, case differences, absent tables, multiple packs and identical results in order.

### A01 · Project requested columns without repeatedly rebuilding typed tables

**CPU, memory · investigate next · M, medium risk, high confidence.** `features/input.rs:90-116,143-158,162-205,209-223` materializes string columns. For each requested OptionalStringU8, typed_from_cache calls typed_table and searches the result, then copies selected text. Numeric slices are cloned into a temporary Numbers before formatting. `core/vanilla_db_cache/reader.rs:707-725,740-748,809-841,882-898,933-939` already stores native Arc<Vec<i64>> internally. Column and typed APIs stringify those integers. The feature path parses those strings through f64, matching the live cell_text conversion (`core/db/cell_view.rs:15-30`). Compatibility instead parses typed I64 text as integers (`compat/load.rs:124-144`). Above 2⁵³ adjacent values can share a display representation. No affected real key was established.

First borrow numeric slices and expose requested strings with presence, reusing existing pool and presence readers. A lower-effort alternative is lazy one-time typed_table per file when optional columns occur. Measure actual optional-field frequency first. Then pilot native columns only for proven numeric consumers such as `features/skills/extract.rs:505-510` and `features/tech/extract.rs:103-118`. Builders also include Buildings (`backend/buildings.rs:599-632`), Ancillaries (`backend/ancillaries.rs:425-452`) and Unit Viewer (A09). Do not impose a new representation across all features.

Test missing columns, absent versus present-empty optional strings, zero, signed extremes, values around 2⁵³, three-decimal floats and legacy prefix parsing. Keep exact internal values separate from legacy key/display formatting. Compare cached versus live output, allocations per selected row, whole-table calls and build time. Keep cache version unchanged unless stored representation changes.

### A02 · Share sorted order mechanics before sharing open readers

**Memory, I/O · investigate after A09 · S for order, L for shared readers, medium risk, high confidence.** SortedPack::open clones every name into a sorted tuple vector (`features/input.rs:26-44`). OpenPack::open already sorts entry indices (`backend/packs.rs:221-236`). Search and compatibility open independently as mapped above. Separate open sites establish possible overlap, not duplicate decompression on a particular user action.

Try an index-only permutation inside SortedPack with borrowed names and its own UTF-16 comparator. Keep the existing implementation if added indirection hurts locality. Count opens, index bytes, sorts and payload reads by physical identity in overlapping jobs before considering shared immutable index snapshots. Require A07-grade freshness, game and parser identity, schema revision for decoded tables, and explicit staged-versus-disk visibility. Keep load order outside a file index. Test stable ties, case, non-BMP names, duplicate first-match semantics and replacement while readers remain alive.

### A03 · Decode LOC rows in the original buffer

**Memory, CPU · investigate next · S–M, medium risk, high confidence.** `core/db/codec.rs:370-396` parse_loc_table_mode allocates a synthetic buffer of input length minus nine, copies the flag and suffix, reuses the DB preamble parser, then shifts every cell and trailing range. `automation/tables.rs:174` calls the strict path. This observation does not extend to every LOC reader. The temporary payload overlaps decoded rows.

After validating the LOC header, supply an equivalent preamble and original data offset to row parsing. Alternatively retain the current adapter if the strict path sees only small files. Check marker-like malformed bytes against read_preamble (`core/db/codec.rs:171-205`), Boolean mode, empty input, trailing bytes, exact spans and untouched-byte round trips. Measure copied bytes and peak allocation for large LOCs. Keep Vec<Vec<Cell>> for editing pending A10 evidence. A flat replacement would also need partial-row handling and lossless raw spans.

### N05 · Move icon payloads on their last use

**Memory, CPU · recommend next · S, low risk, high confidence.** `backend/app/feature/icon_reads.rs:30-58` groups requests by a linear search, reads each pack's wanted names in one pass, then clones each Vec of bytes out of the result map. `features/input.rs:47-60` already deduplicates reads. `backend/app/feature/icons.rs:29-39` subsequently converts owned bytes to shared storage.

Move buffers for unique or final uses and clone only for earlier aliases. Alternatively share Arc slices from extraction through registration if duplicate requests are frequent. Do not lose multiple original keys mapping to one normalized name. Preserve first-seen pack and request order, MIME and generation behavior. Test repeated aliases, missing icons and same-name collisions. Count payload bytes copied per icon batch before changing grouping or transport.

### A12 · Remove avoidable desktop search serialization work first

**IPC, responsiveness · investigate next · S for serialization, L for protocol, medium risk, high confidence.** The renderer stringifies requests and listens for result events (`src/platform/tauriApi.ts:1253-1261`). `search/state.rs:117-127,171-196` reports slices while retaining results. `backend/search.rs:114-128` builds a JSON value then stringifies it for a desktop window. The separate generic event path clones the batch. `search/engine.rs:170-184` moves the full vector into SearchResponse. `backend/app/global_search.rs:349-372` serializes the final result. This duplicates delivery for streamed hits, without a second full Rust vector clone at completion. Cancellation can suppress events, so the final result has independent value.

Serialize a borrowed desktop event struct directly. Measure final payload versus streamed bytes, time to first batch, WebView parse time and retained renderer memory. Only then consider an opt-in summary response with sequence tracking and recovery for missing batches. Keep full completion for existing consumers. Test main/viewer isolation, late listeners, dropped events, cancellation with partial results, truncation and identical final ordering. Benchmark paged DB, textures and models separately on actual Tauri runtimes before extending binary protocols.

## Hypotheses to narrow or decline

- **A04/A05 — numeric and JS compatibility.** `search/model.rs:240-266` retains f64 limits and `search/state.rs:171-189` compares integer counts directly against them. A cast truncating 1.5 to 1 changes when a second result is admitted. Defer conversion until boundary tests specify fractional, negative and oversized values. Preserve raw UTF-16 including lone surrogates (`backend/pack_view.rs:390-445`). Moving all wire types into parallel DTOs offers no demonstrated benefit.
- **A06/A09 — ownership.** Same-key build sharing and stale publication rejection already have targeted tests (`backend/app/feature/handles.rs:356-417`). The coordinator tracks one pending key, not an unlimited per-key cache. Cancellation is sticky via watch and duplicate active request IDs are rejected (`backend/backend.rs:19-37,105-110,278-292`). Preserve these. No demonstrated contention justifies ArcSwap, tokio-util, an actor rewrite or a second global job queue. Measure queue wait and active memory before scheduling changes.
- **A08/A11 — libraries.** The local domain issue is lost context, not syntax. Retain the current error surface and standard-library maps until a replacement demonstrates value. IndexMap would need cache-shape adaptation and would not by itself reproduce JS property order. No blanket thiserror, tracing, interning, base64, mmap or hasher migration. Check incremental dependencies, licensing, Windows/Linux support, build time and the workspace Rust 1.92 minimum (`native/Cargo.toml:5-9`) for any later proposal.
- **A14 — CLI dependency direction.** `native/crates/whmm-cli/Cargo.toml:11-12` → `native/crates/whmm-automation/Cargo.toml:9-13` → `native/crates/whmm-backend/Cargo.toml:9-22`. Automation consumes stat utilities, app discovery and control protocol (`automation/pack_access.rs:6`, `automation/discovery.rs:134,242,307`, `automation/app_client/mod.rs:14-15`). Tauri depends on backend (`native/crates/whmm-tauri/Cargo.toml:26`). This does not imply the CLI links Tauri. **Architecture, defer until measured, L effort, medium risk, high confidence in edges only.** Compare clean and incremental CLI build timings and feature graphs before extracting a small shared platform boundary. Moving stat alone leaves other edges. Preserve the current arrangement unless enough consumers can move together. Validate discovery, control protocol compatibility and CLI/MCP parity.

## Measurement and regression plan

Use the same pinned revision, release settings, game/schema/language, exact pack list, order and machine for each paired run. Record pack count, bytes, row counts, storage and OS. Separate cold app/cache, warm cache and warm process runs. Record the OS page-cache state where known. Repeat paired runs, report sample count, median and spread, and use tail percentiles only with sufficient samples. Measure backend and WebView processes separately. Distinguish reservations, live allocations, peak RSS and retained RSS after handles are released. Record profiling overhead.

| Workload                                                    | Compare and record                                                                                | Acceptance checks                                                        |
| ----------------------------------------------------------- | ------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------ |
| Vanilla-only, DB/LOC/index cold and warm                    | Cache hits, fallback causes, typed-table calls, allocations, copied bytes, wall time              | Cached/live equivalence, optional and integer fixtures                   |
| Large ordered mod list, Skills/Tech/Units                   | Current versus chunked, then projection separately. Peak live ModRead bytes, CPU, RSS, throughput | Golden models, localization and override order                           |
| Large pack and many open packs                              | Repeated DB Clone, paging, reverse lookup, eviction, same-key parallel misses                     | Exact row order, hit rate, parses per key, retained bytes after close    |
| Concurrent search, viewer, compatibility and feature builds | Queue wait, time to first page, CPU saturation, cancellation lag, memory and open handles         | No stale publication, preserve interactive latency and completion        |
| Editing/save on Windows and Linux                           | External replacement, aliases, failed writes, Save As, discard, conflict timing                   | Reopen and compare raw unchanged bytes, preserve staged edits on failure |
| Desktop search and assets                                   | Sparse/dense hits, cancellation, large rows, icons, models, per-event and final bytes             | Full result parity, no missing events or leaked handles                  |
| ESF, flow and watcher stress                                | Largest supported campaign, malformed lengths, deep pruned graphs, image bursts                   | Bounded failure, deterministic skipped order and timely thumbnails       |

Use existing feature, search, flow and cache golden suites as baselines. Extend them with the cases listed per finding. Reject a speedup that changes supported-game behavior or increases peak memory beyond the workload budget. Establish that budget from baseline measurements and deployment constraints before setting numerical targets.

## Staged roadmap

1. **Protect correctness.** Add reproductions for A07, N01, A04 and N02. Confirm real caller reachability and platform behavior. Address N03 alongside the staged watcher work.
2. **Make costs visible.** Establish the measurements above, add bounded A08 diagnostics and verify A11 cache compatibility. Trial N04 and N05 independently.
3. **Reduce peak memory.** Compare A09 batching and A01 projection independently, then together. Use A10 measurements to select eviction or miss coordination. Evaluate A03 and A02 on the workloads where they apply.
4. **Change contracts only with evidence.** Evaluate A12 transport after borrowed serialization. Revisit A14 only with CLI build evidence. Keep migrations explicit, versioned and reversible where stored formats or external protocols change.

**Non-goals** include implementing these changes during review, adding dependencies, changing the pack format or deterministic ordering, silently altering JS-compatible keys, replacing the lossless editor representation, reintroducing Electron comparisons as a performance baseline, or claiming benchmark wins from static inspection.
