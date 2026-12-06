# Cache parity fixtures

`test/fixtures/cacheParity/manifest.json` pins the SHA-256 of every fixture input and golden. The WVPI store builder
fixture is generated from real synthetic packs by `test/vanillaPackIndex/indexFile.node.test.ts`; its expected decoded
identity, load order, winners, and normalized raw-byte hash live beside the input description.

After reviewing an intentional expected-output change, run the focused Vitest files with
`WHMM_WRITE_CACHE_GOLDENS=1` and `--no-file-parallelism` so they update the shared manifest serially. The test writes the deterministic normalized output to its `golden.json` and updates the
fixture hashes in `manifest.json`; run it again without the switch in both addon modes.

Default table-version fixtures include both the actual binary synthetic `db.pack` store output and the approved pre-schema initialization case: TypeScript caches zero versions before schema loading, while the Rust expectation comes from pack headers.

Existing store coverage reused for the current cache step:

- WVPI store policy and races: `test/vanillaPackIndex/indexFile.node.test.ts` (temporary Electron userData, pack fixtures,
  retry/build policy and confirmed-path rules). The added fixture exercises `captureVanillaPackIndexRequest` through
  `resolveVanillaPackIndex` and pack parsing.
- WDBC disk-store output is built by `getVanillaDbCacheReader` against a synthetic pack and the bundled schema in
  `test/cacheParity.node.test.ts`; its identity stamps are checked live against Node's bigint stats. The decoded direct
  builder and reader coverage also reuses `test/vanillaDbCache/read.node.test.ts` and
  `test/vanillaDbCache/staleSchema.node.test.ts`.
- WLCC disk-store output is built through `openOrBuildVanillaLocCache` in `test/vanillaLocCache/store.node.test.ts`; the
  test pins the `.bin` contents and `.bin.id` field set, then opens the store-written bytes with the Rust reader. The
  same file covers identity, ordered pack sets, publish/reopen and failures.
- WVFC shared-cache writer output is pinned by `test/vanillaPackFilesCache.node.test.ts`; its fixture rewrites current
  vanilla records while keeping a foreign data-folder record and a legacy names-only record. That file also covers
  current-manifest records and the AssetHost cache contract surface.

Step 2 schema and version coverage:

- `test/schemaParity.node.test.ts` hashes the complete ordered renderer schema version maps for WH3 and WH2, samples
  table fields after the `_tables` reference rewrite, records the three IPC push maps, and snapshots the complete
  `flowsNative.deepCloneReferences()` request object in TypeScript key order. The Rust `RefGraph` is crate-private and
  does not expose that request shape; this test records that parity gap instead of claiming a Rust comparison.
- `test/defaultTableVersionsPackParity.node.test.ts` builds an actual synthetic binary `db.pack` and drives
  `getDefaultTableVersions()` through `readPack`, covering versioned/unversioned headers, the missing-schema rule,
  duplicate table files, malformed paths and the inert `unusedtables` root. `test/defaultTableVersionsParity.node.test.ts`
  pins the recipe-A identity and persisted JSON key and records D-DEFAULT-VERSIONS-RACE using controlled concurrent
  parser results.
- `test/defaultTableVersionsReal.node.test.ts` is opt-in with `WHMM_CACHE_PARITY_REAL=1`. It verifies the installed
  WH3 pack's audited SHA/size/mtime before reading it and pins the resulting map summary. The audited raw header count is
  569, while TS yields 568 nonzero map values because the one schema-less table is set to zero.
- `native/crates/whmm-flows/src/launch_cache.rs` pins four exact v17 signature hashes using the real private `key`
  function and the TypeScript default-version golden. It uses stable relative fixture paths and fixed mtimes; the schema
  fixture bytes are checked against the bundled WH3 schema by the TS test. There is no exported addon command that
  returns this key, so the focused Rust unit test is the available test seam.
