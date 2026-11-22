# Native (Rust) addon

Optional Rust code exposed to Node through napi-rs v3. Milestone 0 is the foundation: `nativeVersion`, `echoBuffer`, `sleepTask`/`CancelToken` and a `panicForTest` hook. Everything must keep a TypeScript fallback.

## Layout

- `native/Cargo.toml`: workspace (`crates/whmm-core`, `crates/whmm-node`). `rust-toolchain.toml` pins the toolchain; `.cargo/config.toml` links the MSVC CRT statically.
- `whmm-core`: pure Rust, `#![forbid(unsafe_code)]`, no napi. Put logic here and unit test it with `cargo test`.
- `whmm-node`: cdylib, thin napi adapter only. Panics are caught (`guarded`) and become JS errors.
- `native/whmm-node-pkg/`: `index.cjs` loader, hand-written `index.d.ts`, and the gitignored `whmm_node.win32-x64-msvc.node`.
- `src/native/`: TS adapter (`loader.ts`, `index.ts`). No electron import, so the CLI/MCP use it too. Never import it from renderer code (`.dependency-cruiser.renderer.cjs` forbids it).

## Build

- `yarn build:native`: `cargo build --release -p whmm-node` and copies `whmm_node.dll` to the `.node` name. `node scripts/build-native.mjs --if-missing` builds only when absent (used by `yarn start`).
- `node scripts/verify-native.cjs`: checks the file exists, loads, and `nativeVersion()` matches the crate version. Run by `package`, `make`, `publish`.
- `cargo test --manifest-path native/Cargo.toml` (run from `native/` so the toolchain file applies).
- `node dist/cli/main.js native status [--format json]` prints the status.

## Loader and modes

`getNativeBinding()` is memoised and tries, in order: `WHMM_NATIVE_PATH`, `<bundle dir>/native/`, `<bundle dir>/../native/`, the repo's `native/whmm-node-pkg/`. It loads with `__non_webpack_require__` or `createRequire`, so bundlers never inline the `.node`. A failure is logged once and returns `undefined`: callers use the TypeScript path.

`WHMM_NATIVE=off|on|compare` (default `on`). `off` never loads the binary. `compare` runs both implementations where supported (see below). Read the env through a local `const env = process.env`: `vitest.config.mjs` inlines literal `process.env.X` at transform time.

## Electron external-buffer rule

Electron's V8 memory cage forbids `napi_create_external_buffer`. Never return `Vec<u8>`/`Buffer::from(vec)` expecting zero-copy; use `BufferSlice::copy_from(env, bytes)` (`napi_create_buffer_copy`, V8-allocated). `echoBuffer` does this.

## Adding a function

1. Logic in `whmm-core` with tests. 2. `#[napi]` wrapper in `whmm-node/src/lib.rs` (wrap work in `guarded`; long work as an `AsyncTask` with a `CancelToken` check). 3. Add the signature to `native/whmm-node-pkg/index.d.ts` and `NativeBinding` in `src/native/loader.ts`. 4. Add a typed wrapper in `src/native/index.ts` that falls back when the binding is missing.

## Packaging

- Electron main: webpack CopyPlugin puts the `.node` in `.webpack/main/native/` (packaged: `resources/app.asar`-adjacent `.webpack/main/native`).
- CLI/MCP: `yarn build:tools` copies it to `dist/native`, `dist/cli/native`, `dist/mcp/native`; `build-pack-core.mjs` to `tools/packCore/dist/native`; `scripts/package-cli.cjs` stages `resources/headless/native/` for `whmm-cli.exe`.

## Exported functions

- `nativeVersion`, `echoBuffer`, `sleepTask`/`CancelToken`, `panicForTest` (M0).
- `NativePackReader` (M2): see "Pack reader" below.
- `benchmarkCompressionRanges(packPath, jobs, { threads?, byteBudget?, zstdLevel }, onProgress?, token?)` (M3): see "Compression analysis" below.
- DB/LOC codec (M4): `NativeSchema` (`load`, `tableNames`, `versions`, `selectVersion`), `parseDbTableJson`, `parseDbTableWithSchemaJson`, `parseLocTableJson`, `rewriteDbTableNative`, `rewriteDbTableWithSchema`, `rewriteLocTableNative`, `countDbTableCellsWithSchema`: see "DB/LOC codec" below.
- `buildVanillaDbCacheNative(dbPackPath, game, orderedEntries, schema, threads?, token?)` and `buildVanillaLocCacheNative(game, packs, threads?, token?)` (M6), plus `NativeSchema.fromJson`: see "Vanilla cache builders" below.
- `prefilterSearchPack(packPath, { game, query, caseSensitive, text, rigid, maxFileBytes, onlyNames? }, token?)` (M5): see "Global search pre-filter" below.
- `checkXmlFiles(files: { kind, text }[])` (M7): see "XML checks" below.
- `compressPayload(buf, codec: "LZ4" | "ZSTD", zstdLevel)` (M8): see "compressAnalyzedPack pipeline" below.
- `decompressPackedPayloadSync(buf, maxOutputBytes)` / `decompressPackedPayloadAsync(...)` (M1): port of `decompressPackedPayload`, `whmm-core/src/compression.rs`. Errors carry only the last codec message; the TS wrapper adds `Failed to decompress packed payload (<context>): `.

## decompressPackedPayload

`src/packCore/compression.ts`: `decompressPackedPayloadTs` is the reference, `decompressPackedPayloadNative` the Rust path (sync binding below `NATIVE_DECOMPRESS_SYNC_THRESHOLD_BYTES` = 64 KiB, libuv pool otherwise), `decompressPackedPayload` validates the cap then picks: no binding (incl. `WHMM_NATIVE=off`) uses TS, `on` uses native, `compare` runs both, `console.warn`s on any mismatch (context, size, which side failed, first differing offset) and returns or throws the TS result. `UnsupportedPackCodecError` is TS-only; Rust always has LZ4 (`lz4_flex`).

Rust mirrors Node's zstd quirks: first frame only, trailing bytes ignored, truncated input returns the partial output, a total output that is an exact multiple of 16 KiB continues into the next frame, and `maxOutputBytes = 0` fails for zstd and inflate (Node needs `maxOutputLength >= 1`). Raw/zlib inflate needs a stream end ("unexpected end of file" otherwise). Caps are enforced while decoding (`max + 1` bytes read at most).

Tests: `test/packCore/compression.node.test.ts` (characterisation, differential, seeded fuzz), opt-in `compressionFidelity.node.test.ts` (`WHMM_FIDELITY=1`, `WHMM_GAME_DATA`, `WHMM_FIDELITY_PACKS=db.pack,local_en.pack|all`). Benchmark: `scripts/benchmark-native-decompress.mjs`, results in `native/BENCHMARKS.md`.

## Pack reader (M2)

`whmm-core/src/pack.rs` is a read-only port of `readPackIndex`, `readRawPayload` and `readPayload` (`src/packCore/packFile.ts`, `src/utility/packFileIndex.ts`). Validation order and `Invalid pack <path>: ...` messages are identical, including the unprefixed `Invalid packed-file compression flag N at P`, ascii signature decoding (high bit stripped) and lossy UTF-8 names. `PackGame` mirrors `packGameToHeader` / `packGameSupportsCompression`; add a game in both places. `PackReader` owns a `File` and the `PackIndex` and reads positionally (`seek_read` / `read_at`), so concurrent reads share no cursor. std's `File::open` uses FILE_SHARE_READ|WRITE|DELETE, so an open reader does not block mod updates or deletion.

`NativePackReader` (napi class, `whmm-node`): `open(path, game, maxIndexBytes?)`, `openAsync(...)`, getters `entryCount`/`fileSize`, `toCorePack()` (plain `CorePack` object), `readRaw(i)` (sync), `readPayload(i, maxLogicalPayloadBytes?)` (always a libuv task) and `close()`. After `close()` every member throws `Pack reader is closed for <resolved path>`; in-flight reads keep their own reference. Rust resolves `path` with `std::path::absolute` (matches `path.resolve` for normal Windows paths).

TS: `src/packCore/nativePackReader.ts` exports `readPackIndexNative` and `openNativePackReader` (undefined without the binding). **No production code uses them.** Tests: `test/packCore/packReader.node.test.ts` (differential vs TS, seeded mutations, close semantics), opt-in `packReaderFidelity.node.test.ts` (`WHMM_FIDELITY=1`; every vanilla pack index, payload sha256 for `WHMM_FIDELITY_PACKS`). Benchmark: `scripts/benchmark-native-pack-index.mjs`, results in `native/BENCHMARKS.md`: marshalling the whole index to JS (`toCorePack`) is slower than the TS parse, so do not swap `readPackIndex`.

M3 plan: a Rust batch job opens `PackReader`s itself (via `whmm-core`, no napi), walks `index().entries` and calls `read_payload` on worker threads, and returns only results (hashes, parsed rows) to JS. JS then never materialises the entry list; `toCorePack()` stays a test and fallback hook.

## Compression analysis (M3)

`whmm-core/src/codec_bench.rs` is policy-free: `benchmark_ranges(path, jobs, opts, progress, cancel)` takes jobs `{ id, offset, length, codecs: LZ4 | LZ4+ZSTD }`, reads each range with a positional read (`pack::read_full`, same `short read at O: expected N, got M` message as the TS reader), then per codec compresses, decompresses, compares and returns the compressed frame length (no 4 byte header) or an error string. A read failure is a per-job `readError`; the other jobs still run. Jobs run on a dedicated rayon pool (not libuv), threads default to `min(available_parallelism - 1, 8)` (`WHMM_NATIVE_THREADS` overrides it in the analyzer), started in job order, with an in-flight byte budget (default 1 GiB, Mutex+Condvar; a job above the budget runs alone). Cancel is an `AtomicBool` checked before each job, between codecs and between 1 MiB LZ4 write chunks; a cancelled run rejects with `Compression benchmark canceled`. Results are in job order.

Codecs: LZ4 is a `lz4_flex` frame (`=0.13.1`, the version `lz4-napi` 2.10.0 embeds) with default `FrameInfo`, byte-length identical to `lz4-napi` `compressFrame` (checked in `test/compressionAnalysis/nativeBench.node.test.ts`). zstd is `zstd::bulk::compress` at the level passed from TS (`ZSTD_COMPRESSION_LEVEL`). **`Cargo.toml` pins `zstd =0.13.2` and a direct `zstd-sys =2.0.13` (libzstd 1.5.6; a unit test asserts `version_number() == 10506`)**, the libzstd that `@mongodb-js/zstd` 7.0.0 bundles (`mongodb:zstd_version`); with 1.5.7 sizes differ by a few bytes and borderline files could flip decisions. Do not change these pins without rerunning the fidelity test.

The napi export is an `AsyncTask` (blocks one libuv thread while rayon works). Progress is a non-blocking, weak `ThreadsafeFunction` called as `(completed, total, lastJobId)`, throttled to about 20 per second. The cancel token is the M0 `CancelToken`.

TS (`src/compressionAnalysis/analyzer.ts`): `analyzeOnePack` is split into a pure `classifyEntry`, a `BenchmarkExecutor` (`benchmarkSample`, `benchmarkFull`) and the unchanged per-entry apply loop. The sequential executor is the original read + `benchmarkCodec`. The native path first runs `prefetchNativeBenchmarks`: round A is one native call with full-payload jobs for normal files and three sample jobs per large file; the shared `aggregateLargeFileSamples` then decides which large files pass, and round B benchmarks those in full. The apply loop reads the results through `createPrefetchedExecutor` (anything missing falls back to the sequential executor), so warnings, counters, cache writes and ordering are unchanged. During the rounds `phase: "file"` progress events carry the last completed file; `options.isCanceled()` is polled every 100 ms and cancels the token, which surfaces as `CompressionAnalysisCanceled`. A native failure other than cancel falls back to the sequential path.

Native path conditions: a binding is available (not `WHMM_NATIVE=off`) and the caller did not inject `codecs`, `readRange` or `getPackSize` (injecting `getPackSize` is also how tests force the TS path). `WHMM_NATIVE=compare` runs both executors per file, `console.warn`s any difference in `compressedBytes` or error, and uses the TS results. The cache key is unchanged (`configurationIdentity`), so native and TS results are interchangeable in the in-memory cache; results are byte-identical because the zstd version is pinned.

Tests: `test/compressionAnalysis/nativeBench.node.test.ts`, opt-in `nativeBenchFidelity.node.test.ts` (`WHMM_FIDELITY=1`, `WHMM_GAME_DATA`, `WHMM_FIDELITY_PACKS`; the analyzer cache is in memory, nothing is written under the game folder). Benchmark: `scripts/benchmark-native-compression-analysis.mjs`, results in `native/BENCHMARKS.md`.

## DB/LOC codec (M4)

`whmm-core/src/db/` ports `src/packCore/dbCodec.ts`, the version selection of `loadPackedTable` (`src/automation/tables.ts`) and `src/schema.ts` loading. **No production caller uses it**; it is for Rust-side consumers (global search M5, vanilla cache builders M6). Every error message equals the TypeScript one (including the `TextDecoder` text `The encoded data was not valid for encoding utf-8`, and positions inside LOC row errors, which TS reports relative to its synthetic buffer).

- `schema.rs`: `FieldType` (unknown names kept as `Unknown`, which fails only when a row is read, like TS), `DbField {name, field_type, is_key}`, `DbVersion`, `Schema`. `Schema::from_json_bytes` / `load_zst(path)` read `definitions`, ignore unknown JSON fields, keep JSON key order for `table_names()` and sort versions newest first (`orderByVersion`, stable). `select_version(table, preamble_version)`: exact match when the preamble has a version, otherwise the first version 0 entry (`resolveParsedDBVersion(undefined, ...)`); there is no fallback to the newest layout.
- `codec.rs`: `read_preamble`, `parse_db_table(_ctx)`, `parse_loc_table`, `parse_field`, `serialize_cell`, `rewrite_rows` (`RowCell::Original(range) | Value`), `patch_cells`. `ParsedTable` keeps each cell as `start..end` into the source buffer plus a `CellValue`; nothing is copied. Booleans and optional flags are raw u8 (strict: at most 1). `StringU8` decodes strictly with the BOM kept. The GUID is `String::from_utf8_lossy` (same maximal-subpart replacement as `Buffer#toString("utf8")`; tested). The row-count fit check uses f64 division like TS.
- `StringU16` is `Vec<u16>` (JS strings may hold lone surrogates, Rust `String` cannot). F32 stays `f32` and is only widened when written to JSON. I64 is `i64`.
- `json.rs`: `ParsedDbTable`-shaped JSON for the napi surface. Buffers are base64, I64 a decimal string, F32/F64 numbers (non-finite as `"NaN"`, `"Infinity"`, `"-Infinity"`), StringU16 a string or `{ "u16": [code units] }` when not valid UTF-16, `schema` reduced to `{version, fields: [{name, field_type, is_key}]}`. Patch values use the same encodings (OptionalStringU8 `null` = flag 0). Patches are passed to napi as a JSON string; `serde_json` has `float_roundtrip` on, without it doubles parse 1 ulp off and byte-exact rewrites fail.
- napi (`whmm-node`): `parseDbTableWithSchemaJson(buf, schema, table, version?, label?)` mirrors `loadPackedTable` (empty schema, unknown table, preamble, selection, parse); with `label` (the packed path) the preamble/parse errors get the `Invalid DB preamble|table <path>: ` prefixes. Typed wrappers (and the `{nativeSchema, table, version}` selection union) are in `src/packCore/nativeDbCodec.ts`. Out-of-range or wrongly typed patch values fail with Rust messages, not Node's `RangeError` text (only the `StringU8` > 65535 case copies Node's).

Tests: `test/packCore/dbCodec.native.node.test.ts` (synthetic tables, ~550 seeded mutations, patches, schema tables and selection against `getSchemaForGame`), opt-in `dbCodecFidelity.node.test.ts` (`WHMM_FIDELITY=1`, every table of `db.pack` and every loc of `local_en.pack`: parse, selection, no-patch and every-cell rewrites on both sides), shared normaliser `test/helpers/dbComparable.ts`, Rust unit tests and proptests in `db/tests.rs`. Benchmark: `scripts/benchmark-native-db-codec.mjs`, results in `native/BENCHMARKS.md` (a JS-facing native parse never pays off).

## Global search pre-filter (M5)

`whmm-core/src/search_prefilter.rs`. For one pack, Rust opens a `PackReader`, selects the wanted files and reads, decompresses, decodes and scans them in parallel (rayon pool and `ByteBudget` shared with `codec_bench`, cancel flag checked between files). It returns the names of files that **certainly contain no match**; TypeScript then skips reading those and runs the unchanged scanners (`scanTextForMatches`, `scanBytesForMatches`) on everything else, so results, `filesScanned`, `skippedFiles`, limits and stop semantics stay identical. When in doubt Rust does not claim a file; a false positive only costs time, a false negative is a bug.

Semantics (work in UTF-16 code units like JS):
- Text files (`isTextPackedFilePath` and `.xml.material`, `whmmflows\`, the load order rules file, ported exactly): `decodePackedTextBuffer` (a leading `FF FE` means UTF-16LE of the rest, else lossy UTF-8), then a substring search over the whole text. Rigid models (`.rigid_model_v2`): whole-buffer lossy UTF-8 plus UTF-16LE at byte alignments 0 and 1 (a superset of the windowed `scanBytesForMatches`).
- Case-sensitive: plain unit substring search. Case-insensitive: both sides go through the ECMAScript non-unicode `Canonicalize` (uppercase if that is exactly one unit and does not map non-ASCII to ASCII; surrogates unchanged), which is what `RegExp(escaped, "i")` does. Rust uses `char::to_uppercase`; a test checks the whole BMP against a Node generated table (`canonicalize_js_fixture.txt`). Rust's std Unicode tables can be newer than the engine's ICU (4 units differ today, all extra mappings Rust has and JS does not); the test fails if Rust ever separates two units JS equates.
- Never claimed: files over `maxFileBytes` (stored `file_size`, as TS), read or decompress failures, decoded output over 64 MiB, duplicate names in the pack. The query is not pre-filtered at all when it is empty, regex, over `MAX_GLOBAL_SEARCH_QUERY_LENGTH`, or contains U+FEFF or U+FFFD (`canPrefilterQuery`, also enforced in Rust). A query with a lone surrogate reaches Rust as U+FFFD and is therefore not pre-filtered.
- `onlyNames` (vanilla winning files) are matched after `replace("/", "\\").toLowerCase()` like the TS `files.has(...)` check.
- Open failures reject; TS then searches the pack normally. `game` is needed to open the pack (compression flag layout): `appData.currentGame`.

Wiring: `GlobalSearchRunDeps.prefilterPackFiles` / `prefilterCompare`. `searchPackFiles` (`src/globalSearch/searchFiles.ts`) takes an optional `PackFilesPrefilter`; `run.ts` passes it from `searchPackTarget` and `searchVanillaFilesTarget` (with `onlyNames`). A claimed file that the TS `wanted` accepts is passed to `context.markFile` in index order and not read. `ipcMainListeners.ts` builds the dep with `createNativePackPrefilter` (`src/globalSearch/nativePrefilter.ts`): it polls `isCanceled` every 100 ms and cancels the token, and returns `undefined` on any native error (one `console.warn`), without a binding or with `WHMM_NATIVE=off`. `WHMM_NATIVE=compare` reads every file anyway and warns when a claimed file has a match. The CLI/MCP have no global search path today; add the dep there if one appears.

Tests: Rust unit and proptests in `search_prefilter.rs`; `test/globalSearch/nativePrefilter.node.test.ts` (differential over folding traps, end to end `runGlobalSearch` with and without the dep, compare mode); opt-in `nativePrefilterFidelity.node.test.ts` (`WHMM_FIDELITY=1`, `WHMM_GAME_DATA`, `WHMM_FIDELITY_PACKS`, default `data_script.pack,data.pack,anim2.pack,models4.pack`). Benchmark: `scripts/benchmark-native-search-prefilter.mjs`, results in `native/BENCHMARKS.md`.

## Vanilla cache builders (M6)

`whmm-core/src/vanilla_db_cache/` (`mod.rs` build, `codec.rs` checksum, column codec and front-coded block) and `vanilla_loc_cache.rs` build the **content** of the `WDBC` and `WLCC` caches. Both are **byte-identical** to the TypeScript builders (`buildVanillaDbCacheFromTables`, `buildVanillaLocCacheBytes`), so the formats and versions are unchanged. The readers stay in TypeScript.

Split with TypeScript:
- **Collation stays in TS.** `selectVanillaDbTableEntries` (`src/vanillaDbCache/exactBuild.ts`) filters with `parseDBTablePath` and sorts with `Intl.Collator`; the loc pack set (`indexExactVanillaLocPackSet`) validates names and sorts them for `gui` order. Rust gets ordered entries `{ index, name, dbName }` (db) or `{ path, entries }` (loc) and never sorts them. Every other sort (string pool, loc keys and source labels, front-coded blocks) is a JS default sort, i.e. **UTF-16 code unit order**; Rust sorts `Vec<u16>`, not UTF-8 bytes.
- **WDBC framing stays in TS.** The metadata block is `zlib.gzipSync(JSON, 9)` (Node's zlib), so Rust does not gzip. Metadata offsets are payload relative, so they do not depend on the gzip length: Rust returns `metaJson` (`payloadBytes`, `pool`, `tables`, with offsets) and the `payload` (pool, checkpoints, columns). TS adds the identity fields (`createVanillaDbCacheMeta`) and frames with `assembleVanillaDbCacheBytes` (`encodeVanillaDbCacheMetaBlock`, `encodeVanillaDbCacheHeader`). The identity is not passed to Rust.
- **WLCC has no compression**, so Rust returns the whole file.

Rust semantics (all checked by byte comparison):
- Per db.pack entry: `read_payload`, `read_preamble`, `resolve_parsed_db_version` (not the M4 `select_version`: it falls back to version 0 and rejects a table newer than the schema), the unsupported-type skip, `parse_db_table_ctx(.., game)`. Skip reasons: `no matching schema`, `unsupported field type X`, `parse failed: <msg>`, and later `string contains an unpaired UTF-16 surrogate`. Skipped lists keep TS order (parse skips, then builder skips). A duplicate normalized path rejects with `Duplicate normalized DB table path: <path>`.
- Numeric columns pick bit-packed ints (exact ints, not -0, span <= 0xffffffff), else float32 (every value exact in f32), else float64. F32 is widened to f64 first. **NaN keeps its bit pattern**: V8 `DataView.setFloat64` writes the payload and sign it holds, so canonicalising the NaN in Rust produced different bytes (found by the byte comparison). I64 is exact; dictionary columns store pool ranks; OptionalStringU8 stores its presence byte as its own numeric column.
- Tables are read and encoded on a rayon pool in entry order (results are collected in order, so the output is deterministic); the cancel flag is checked per table.

TS wiring: `buildVanillaDbCacheExact` (`exactBuild.ts`, used by `vanillaDbCache/store.ts` `buildCacheFile`) and `buildVanillaLocCacheExact` (`vanillaLocCache/nativeBuild.ts`, used by `openOrBuildVanillaLocCache` when the request carries `packSet`). Mode `on` uses Rust and, on any native failure, `console.warn`s and rebuilds in TypeScript; `off` is TypeScript only; `compare` builds both, warns with the first differing offset and the lengths, and publishes the **TS** bytes. While Rust runs, TS polls `isCurrent()`/`isSourceStillCurrent()` (loc: `shouldCancel` and the pack identity) every 100 ms and cancels the token. Validation (`openVanillaDbCache` on the new bytes) and `publishCacheFiles` are unchanged. The headless `cacheService` still builds with the TypeScript functions.

Tests: Rust unit tests in `vanilla_db_cache/tests.rs` (hand computed bytes, UTF-16 order, cancel); `test/vanillaDbCache/nativeBuild.node.test.ts` and `test/vanillaLocCache/nativeBuild.node.test.ts` (synthetic packs, byte equality, reader rows); opt-in `test/vanillaDbCache/nativeBuildFidelity.node.test.ts` (`WHMM_FIDELITY=1`, `WHMM_GAME_DATA`; real `db.pack` and `local_en.pack` built in memory). Benchmark: `scripts/benchmark-native-vanilla-caches.mjs`, results in `native/BENCHMARKS.md`.

## XML checks for the mod compat check (M7)

`whmm-core/src/xml_check/` ports the parts of **fast-xml-parser 4.5.7** that `appendToFileChecksRegistry` (`src/modCompat/fileSyntaxChecks.ts`) uses, branch for branch: `validator.rs` (`validator.js`), `parser.rs` (`OrderedObjParser.js` plus the `compress` step of `node2json.js`, which can throw) and `doctype.rs` (`DocTypeReader.js`). It works on UTF-16 code units end to end (napi `Utf16String`), so lone surrogates in texts, values and error messages are lossless. `js.rs` holds the JS string primitives (`\s`/`trim` set, `isName` classes, `substring` swap, line/col like `getLineNumberForPosition`, `toUpperCase`, `JSON.stringify` of strings).

**The fast-xml-parser version is pinned.** `test/modCompat/nativeXmlCheck.node.test.ts` fails when `node_modules/fast-xml-parser/package.json` is not `4.5.7`; on a bump, re-read the reference files and re-verify the port (rerun the differential and fidelity tests) before changing the pin.

`check_file(kind, units)`: kinds `vmd`, `wsmodel`, `material` run `parse(text, true)` (strict validation, then the parse with the collecting callback) and return `values` on success; a throw (validation failure, DOCTYPE errors, tag mismatch, `maxNestedTags` 101, entity expansion limits, `compress` TypeError) falls through to `validate(text, { allowBooleanAttributes: true })`, which every file gets. An error other than `Multiple possible root nodes found.` is returned as `{ code, msg, line, col? }` (`col` is absent for `Start tag expected.`). `fallback: true` means the JS validator would throw a TypeError (an attribute named `hasOwnProperty` shadows `attrNames.hasOwnProperty`); the TS side then runs its original JS path for that file.

Quirks reproduced on purpose: `__proto__` attributes are never "repeated"; the default `processEntities` object has no `maxEntityCount`; DOCTYPE entity values are applied with JS `replace` `$` patterns (`$$`, `` $` ``, `$'`; `$&` cannot occur because values with `&` are not registered); the last DOCTYPE entity definition wins; `&#x3e;` (lowercase hex letter) is not a default entity; the parser, unlike the validator, keeps the BOM; `<![` blocks use `substring` (arguments swap).

napi: `checkXmlFiles(files)` is **synchronous** (the caller is sync) and runs the files on rayon's global pool; one call per pack. Wrapped in `guarded()`. TS: `prefetchXmlFileChecks(pack)` (called by `findPackTableReferencesOptimized` before iterating a pack) stores one result per file in a `WeakMap<PackedFile, ...>`; `appendToFileChecksRegistry` consumes it (same `appendToFileToFileRegistry` call, same `console.log` lines, same dedupe), so its signature is unchanged. No binding, `WHMM_NATIVE=off` or a native throw (one `console.warn`) leaves the JS path untouched. `WHMM_NATIVE=compare` also runs `computeXmlCheckJs` per file, `console.warn`s the first difference and uses the JS path. `computeXmlCheckJs(kind, text)` is the pure JS reference shared by compare mode and the tests.

Tests: Rust unit tests in `xml_check/tests.rs`; `test/modCompat/nativeXmlCheck.node.test.ts` (version pin, ~200 handwritten cases under all four kinds, every BMP code unit in whitespace/name positions, 3000 seeded mutations, integration through `appendToFileChecksRegistry`); opt-in `nativeXmlCheckFidelity.node.test.ts` (`WHMM_FIDELITY=1`: every xml-ish file in the vanilla packs, and the profiling mods through `findPackTableReferencesOptimized` native vs JS with deep comparison of results, `packFileAnalysisErrors`, the file-to-file registry and the `console.log` lines; pack loading in `test/helpers/compatPacks.ts`). Benchmark numbers: `native/BENCHMARKS.md`.

## compressAnalyzedPack pipeline (M8)

`compressPayload(buf, codec, zstdLevel)` (`whmm-core` `codec_bench::compress_frame`, napi `AsyncTask` in `guarded()`, libuv pool) returns the frame `lz4-napi` `compressFrame` / `@mongodb-js/zstd` `compress(data, level)` produce, **byte-identical** (same pins as M3), and does the decompress-and-compare round trip inside Rust. A mismatch rejects with `WHMM_ROUND_TRIP_MISMATCH`; TS turns it into `<name>: compression round trip was not byte-identical`, so the error text equals the sequential path. Any other native failure makes TS warn once and use the TS codecs for that entry.

`compressAnalyzedPack` (`src/compressionAnalysis/compressor.ts`) keeps the whole transaction (stat checks, temp file, index patch, prefix rewrite, truncate, sync, replace/backup/rollback, result shapes). Only the production of compressed payloads changes, and only when a binding is loaded, `WHMM_NATIVE` is not `off` and the caller did **not** inject `options.codecs` (injected codecs, as tests do, always run the original sequential loop). `runNativePipeline`:
- up to `min(4, availableParallelism - 1)` (at least 1) eligible entries are read (`readAll`) and compressed concurrently, bounded by 512 MiB of original bytes (one larger entry still runs alone); 4 matches the libuv pool, which also serves the reads;
- one in-order writer copies uncompressed entries, waits for the next compressed entry, checks the threshold, patches the index, wraps and writes at the same `outputPosition`, emits the `phase: "file"` progress per entry in order (plus the final event);
- the error reported is the earliest failing entry's (the writer awaits in index order; later failures are swallowed, with no unhandled rejections);
- abort (`options.signal`) stops scheduling, and the writer throws the same abort error at the same checkpoints. **Rust compression is not interruptible mid-call**, so after a failure or abort the pipeline waits for the at most 4 in-flight tasks to settle before the files are closed. Nothing but the writer ever writes to the destination;
- `WHMM_NATIVE=compare` also runs the TS codecs per entry, `console.warn`s a frame mismatch and uses the TS frame.

`CompressPackOptions.nativeCompress` is a test hook replacing the binding call. Tests: Rust fixture test (`compress_frame_fixture.txt`, regenerate with `scripts/gen-compress-frame-fixture.mjs`; the 5 MiB frames are checked by length and FNV-1a hash), `test/compressionAnalysis/nativeCompressPack.node.test.ts` (300 seeded frames byte-equal to the TS codecs; whole packs byte-identical with `includeRigidModelV2` on and off; earliest error; fallback; abort; in place with `createBackup: false`), opt-in `nativeCompressPackFidelity.node.test.ts` (`WHMM_FIDELITY=1`, `WHMM_GAME_DATA`, `WHMM_FIDELITY_PACKS`, `WHMM_FIDELITY_MOD`). Results: `native/BENCHMARKS.md`.

Out of scope: `writeRawPack` / `rewritePackFromIndex` (packCore) are I/O bound raw copies; porting them gains nothing.
