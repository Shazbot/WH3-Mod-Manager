# Cache parity fixtures

`test/fixtures/cacheParity/manifest.json` pins the SHA-256 of every fixture input and golden. The WVPI store builder
fixture is generated from real synthetic packs by `test/vanillaPackIndex/indexFile.node.test.ts`; its expected decoded
identity, load order, winners, and normalized raw-byte hash live beside the input description.

After reviewing an intentional expected-output change, run the focused Vitest files with
`WHMM_WRITE_CACHE_GOLDENS=1` and `--no-file-parallelism` so they update the shared manifest serially. The test writes the deterministic normalized output to its `golden.json` and updates the
fixture hashes in `manifest.json`; run it again without the switch in both addon modes.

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
