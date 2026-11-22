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
