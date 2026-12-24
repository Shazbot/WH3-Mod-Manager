# Native benchmarks

These are historical measurements. The Node addon and the `benchmark-native-*.mjs` / `build-pack-core.mjs` scripts were removed with Electron (tag `last-electron`), so the commands below no longer run.

## decompressPackedPayload (Milestone 1)

`node scripts/build-pack-core.mjs && node scripts/benchmark-native-decompress.mjs [pack]`. Decodes every compressed entry of vanilla `db.pack` (1604 entries, 8.2 MiB stored), sequentially, TS (`zlib` zstd/inflate + lz4-napi) versus Rust (sync below 64 KiB, libuv pool above). Windows, release build, second round (first is warm-up).

| Implementation | Total  | Output throughput |
| -------------- | ------ | ----------------- |
| TS             | 277 ms | 359 MiB/s         |
| Native         | 153 ms | 648 MiB/s         |

Round 1 (warm-up): TS 270 ms, native 160 ms.

Event-loop delay (`monitorEventLoopDelay`, 1 ms resolution) is not a meaningful comparison in this script: the loop awaits promises back-to-back, so timer-based sampling barely runs (TS reported 0.0 ms, i.e. no samples; native 22 to 32 ms worst, from the sampling timer waiting behind pool completions). Real-world responsiveness gains come from the pool offload of large entries and were not isolated here.

## Pack reader (Milestone 2)

`node scripts/build-pack-core.mjs && node scripts/benchmark-native-pack-index.mjs [data dir]`. Vanilla wh3 packs, the three with the most entries plus `db.pack`. Median of 7 runs after a warm-up, ms. Windows, release build, warm OS cache.

| Pack            | Entries | Size     | TS `readPackIndex` | Rust `open` | Rust `open` + `toCorePack()` |
| --------------- | ------- | -------- | ------------------ | ----------- | ---------------------------- |
| audio_en.pack   | 184667  | 4686 MiB | 54.3               | 34.4        | 359.0                        |
| audio_base.pack | 163352  | 5456 MiB | 38.3               | 26.9        | 315.3                        |
| anim2.pack      | 114260  | 717 MiB  | 38.5               | 35.1        | 238.7                        |
| db.pack         | 1604    | 8 MiB    | 0.5                | 0.3         | 2.9                          |

All payloads of `db.pack` (1604 entries, sequential, median of 3): TS `openRawPackReadSession().readPayload` 188 ms (527 MiB/s), Rust `NativePackReader.readPayload` 221 ms (450 MiB/s). One libuv round trip per entry outweighs the faster decode for small entries.

Conclusion: do not swap `readPackIndex` in production. TS already indexes the largest vanilla packs in 40 to 55 ms; the Rust parse is only about 1.3x faster and building the JS object graph costs 6 to 9x more than TS parsing. The reader pays off only when the index stays in Rust (M3 batch job) and just results cross the boundary.

## Compression analysis (Milestone 3)

(Historical comparison: the TypeScript analysis path was retired in N2c, so the script now only compares the default thread count with `WHMM_NATIVE_THREADS=1`; the `ts` column below is no longer reproducible.) `node scripts/benchmark-native-compression-analysis.mjs [pack ...]`. Wall time of `analyzeCompressionPacks` on one vanilla pack at a time (read-only, in-memory cache cleared per run): sequential TypeScript (lz4-napi + `@mongodb-js/zstd` on the libuv pool) versus the Rust batch benchmark with the default thread count (min(cores - 1, 8) = 8 on this 12-thread machine) and with `WHMM_NATIVE_THREADS=1`. Median of 3 after a warm-up run, ms. Windows, release build, warm OS cache. Each mode produced identical accepted/error counts.

| Pack                              | Files benchmarked | TS   | Native (8 threads) | Native (1 thread) |
| --------------------------------- | ----------------- | ---- | ------------------ | ----------------- |
| ui3.pack (103 MiB)                | 873               | 1206 | 297                | 774               |
| models4.pack (203 MiB)            | 176               | 660  | 356                | 654               |
| vfx_models.pack (43 MiB)          | 25                | 138  | 97                 | 142               |
| 0_hero_skills.pack (2 MiB)        | 232               | 57   | 10                 | 18                |
| terrain_camp_models.pack (13 MiB) | 0                 | 33   | 31                 | 30                |

Roughly 4x on UI-sized files with many entries; about 1.9x on the model pack, which is dominated by a few large files. One thread in Rust matches the TS path (which already overlaps two codec calls on the libuv pool), so the gain is the parallelism. Fidelity (`test/compressionAnalysis/nativeBenchFidelity.node.test.ts`): 0 size mismatches and 0 decision changes over the five packs above. Sizes only match because `Cargo.lock` pins libzstd 1.5.6; with the default zstd 0.13.5 (libzstd 1.5.7) zstd sizes differed by up to 137 bytes on 1 MB inputs.

## DB codec (Milestone 4)

`node scripts/build-pack-core.mjs && node scripts/benchmark-native-db-codec.mjs [data dir]`. Every wh3 table of vanilla `db.pack` that TypeScript parses (1603 tables, 966078 rows, 99 MiB of payload; one table has no bundled schema), whole pack per run, median of 5 after a warm-up, ms. Windows, release build, payloads preloaded in memory. "Rust parse only" returns just the cell count, so nothing crosses the boundary; the JSON column is the `ParsedDbTable`-shaped document (712 MiB for this pack).

| TS `parseDbTable` | Rust parse only | Rust parse to JSON string | Rust parse + `JSON.parse` |
| ----------------- | --------------- | ------------------------- | ------------------------- |
| 3019              | 503             | 2299                      | 7219                      |

Conclusion: the Rust parse itself is about 6x faster than TS, but handing parsed tables to JS costs more than it saves (JSON.parse alone makes it 2.4x slower than TS). A JS-facing native parse would never pay off; the codec only helps Rust-side consumers (global search, vanilla cache builders) that keep rows in Rust and return results. Production stays on TS.

## Global search pre-filter (Milestone 5)

**Historical (S2b):** the pre-filter and `scripts/benchmark-native-search-prefilter.mjs` were deleted when the global search moved to Rust; the "TS only" and "Rust pre-filter" columns cannot be reproduced.

`node scripts/benchmark-native-search-prefilter.mjs [pack ...]` (set `WHMM_BENCH_QUERIES=a,b,c` to change the queries). Case-insensitive literal search over every text and rigid model file (at most 32 MiB each) of vanilla packs, read-only. "TS only" reads, decompresses, decodes and scans every wanted file one after another through the packCore readers, as `searchPackFiles` does. "Rust pre-filter" is `prefilterSearchPack` (12 hardware threads, default pool of 8); "TS on candidates" scans only the files it did not rule out. Median of 3 after a warm-up, ms. Windows, release build, warm OS cache. Match counts of both paths were checked to be equal. "hellebron" is a rare query (68 and 22 matches), "zzqqxx_absent_query" matches nothing.

| Pack                               | Query               | Wanted files | Claimed no match | TS only | Rust pre-filter | TS on candidates | Total with pre-filter | Matches |
| ---------------------------------- | ------------------- | ------------ | ---------------- | ------- | --------------- | ---------------- | --------------------- | ------- |
| data_script.pack                   | faction             | 2258         | 1809             | 334     | 70              | 95               | 165                   | 6944    |
| data_script.pack                   | hellebron           | 2258         | 2240             | 281     | 67              | 12               | 79                    | 68      |
| data_script.pack                   | zzqqxx_absent_query | 2258         | 2258             | 259     | 69              | 0                | 69                    | 0       |
| data.pack                          | faction             | 1918         | 1663             | 219     | 47              | 65               | 112                   | 1523    |
| data.pack                          | hellebron           | 1918         | 1918             | 208     | 54              | 0                | 54                    | 0       |
| data.pack                          | zzqqxx_absent_query | 1918         | 1918             | 200     | 57              | 0                | 57                    | 0       |
| anim2.pack                         | faction             | 4963         | 4963             | 513     | 382             | 0                | 382                   | 0       |
| anim2.pack                         | hellebron           | 4963         | 4961             | 487     | 409             | 1                | 410                   | 22      |
| anim2.pack                         | zzqqxx_absent_query | 4963         | 4963             | 482     | 425             | 0                | 425                   | 0       |
| models4.pack (2678 rigid, 200 MiB) | faction             | 4655         | 4653             | 2076    | 502             | 1                | 503                   | 10      |
| models4.pack                       | hellebron           | 4655         | 4655             | 2091    | 474             | 0                | 474                   | 0       |
| models4.pack                       | zzqqxx_absent_query | 4655         | 4655             | 2158    | 547             | 0                | 547                   | 0       |

Roughly 4x on rigid models, 2 to 5x on script and data packs, nearly 1x on `anim2.pack`: its 4963 small text files sit scattered in a 717 MiB pack, the read cost dominates and the pre-filter shares one file handle across its threads, so the parallel reads barely overlap. The time is wall time of the whole stage; the pre-filter also removes the per-file `setImmediate` yields and the per-file Buffer allocations from the main process.

## Vanilla DB and loc cache builders (Milestone 6)

(Historical: the script was removed together with the TypeScript builders it compared against.) `node scripts/benchmark-native-vanilla-caches.mjs [data dir] [runs]`. Builds the real WH3 `WDBC` (every table of `db.pack`) and `WLCC` (`local_en.pack`) in memory, TypeScript against Rust, median of 3 after a warm-up, ms. Windows, release build, warm OS cache, 12 hardware threads (Rust pool of 8). The TypeScript DB path is the production one (`readPayload` + `parseDbTable` + `buildVanillaDbCacheFromTables`, including the gzip of the metadata block); the Rust DB path includes the same TypeScript framing (JSON parse of the metadata, gzip, concatenation). The loc path reads, parses and builds in both.

| Cache                | Size     | Contents                            | TS ms | Rust ms | Speedup | Byte-identical |
| -------------------- | -------- | ----------------------------------- | ----- | ------- | ------- | -------------- |
| WDBC (db.pack)       | 13.5 MiB | 1603 tables, 966078 rows, 1 skipped | 9298  | 1422    | 6.5x    | true           |
| WLCC (local_en.pack) | 21.1 MiB | 248 loc files                       | 1764  | 925     | 1.9x    | true           |

Both files are byte-identical to the TypeScript output (`test/vanillaDbCache/nativeBuildFidelity.node.test.ts`). The DB build also keeps the main thread free: the TypeScript path decodes 99 MiB of tables on it, the Rust path runs in a libuv task.

## XML checks (M7)

`WHMM_FIDELITY=1` run of `test/modCompat/nativeXmlCheckFidelity.node.test.ts` on the 14 profiling mods (the same pack set as `profileMissingRefs.node.test.ts`), Windows, release addon. `findPackTableReferencesOptimized` wall time over all 14 mods plus vanilla packs, two runs each, JS (`WHMM_NATIVE=off`) vs native:

| path                   | run 1   | run 2   |
| ---------------------- | ------- | ------- |
| JS (fast-xml-parser)   | 6618 ms | 6599 ms |
| native `checkXmlFiles` | 2546 ms | 2868 ms |

Vanilla corpus (271 packs, 49,037 xml-ish files, 560 M chars, decoded like `readPack`): JS reference 15,470 ms, native 2,610 ms for the checks alone (includes marshalling the strings into Rust). Zero mismatches in both runs; 203 mod files with validator errors, 1,778 missing file refs and 612 `console.log` lines identical.

## TS: DB reference loop

Hoisted the per-column decisions of the DB reference loop in `findPackTableReferencesOptimized` out of the row loop (own-key and reference membership, target, `vanillaDBFileNames.has`), resolve each cell at most once, cache the lazily created containers per column, and dedupe `refOrigins` with a per-column `Set` of values instead of `JSON.stringify` per origin. Output is identical to the frozen oracle (`test/helpers/missingRefsReference.ts`): `WHMM_FIDELITY=1` `test/modCompat/missingRefsLoopFidelity.node.test.ts` on the 14 profiling mods plus vanilla compares the return value, 612 `console.log` calls and the unique-id and analysis-error registries, all equal.

`WHMM_PROFILE=1` `test/modCompat/profileMissingRefs.node.test.ts`, Windows, release addon, `findPackTableReferencesOptimized` (excl. loading), ms:

| measure                                     | before      | after       |
| ------------------------------------------- | ----------- | ----------- |
| cold                                        | 2751        | 2018        |
| warm #1 / #2                                | 2766 / 2602 | 1806 / 2037 |
| table work only (no lua/xml text), two runs | 1202, 1138  | 524, 524    |
| pack loop, 14 mods (phase run)              | 2173        | 1639        |
| pack loop, vanilla (phase run)              | 398         | 242         |

The fidelity test's own alternating runs gave oracle 2647 / 2567 ms against new 2108 / 2177 ms.

## compressAnalyzedPack: native pipeline (M8)

Controlled run, Windows, release addon. Each run starts from a fresh `copyFileSync` of the real pack into a temp dir (output also in a temp dir, deleted after each run); 5 alternating rounds (TS first in even rounds, native first in odd ones); whole `compressAnalyzedPack` wall time in ms. TS = injected default codecs (sequential loop). **Outputs are byte-identical** (fidelity test: same bytes and `compressedFileCount` for all three packs).

| pack                           | size -> output | files compressed | TS median (min/max) | native median (min/max) |
| ------------------------------ | -------------- | ---------------- | ------------------- | ----------------------- |
| ui3.pack                       | 103 -> 16 MiB  | 873              | 1553 (1486/1587)    | 1090 (1082/1183)        |
| models4.pack                   | 203 -> 168 MiB | 99               | 2207 (1182/2774)    | 2281 (1243/2709)        |
| ovn_albion.pack (workshop mod) | 585 -> 551 MiB | 131              | 4840 (4476/5592)    | 4430 (4280/5482)        |

The earlier uncontrolled numbers (ovn_albion TS 6726 vs native 10053 ms) were noise: that test reused the same output path, so later runs also paid for replacing an existing file, and file-cache state differed per run. Models4 and ovn_albion are I/O dominated: the spread within one path (1182-2774 ms) is larger than the TS/native difference, so native is "no slower", not faster, there.

Temporary instrumentation (3 rounds, removed again), ms, native / TS: `ovn_albion` copy of uncompressed entries 1289, 1268, 1482 / 799, 1421, 1099 (varies as much within a path as between); final prefix write + truncate + fsync 2293, 2141, 2074 / 2489, 1756, 1728; native compress+verify summed 740 ms (wall of the in-order writer waiting on the pipeline: 10 ms), reads of originals 90 ms. `ui3`: native compress summed 490 ms over 4 concurrent tasks, writer wait 155 ms, total 1100 vs TS 1500-1700. `models4`: fsync tail 1150-1300 vs 1900-2100, copy about 430 for both. So concurrent reads do not measurably slow `copyRange`; the large fixed cost on big packs is the destination fsync and the raw copy, which the pipeline cannot reduce.

Per-call native compress+verify vs TS (475 vs 373 ms on `ovn_albion`'s 105 MB, sequential, one file after another in one process): Rust side on 16 MiB of mixed data, release: LZ4 compress 8.9 ms + streaming verify 5.4 ms, zstd compress 13.2 ms + verify 3.3 ms. The verify is cheaper than a `read_to_end` decode (8.1 ms), `Buffer` input is borrowed (no copy), and the frame is returned as one `Buffer::from(Vec)`. No avoidable copy was found; the measured gap is within the noise of that sequential, cache-order dependent comparison.

## Mixer startpos faction removal (M9)

Windows, release addon, vanilla `wh3_main_combi` `startpos.esf` (9.4 MB packed, 65 MB inner, 1,138,208 records, 560 factions), read-only; outputs in a temp dir. Each implementation runs in its own child process (`node --max-old-space-size=8192`), wall time is the whole `removeFactionsFromStartpos` (read input, edit, verify, recompress, write output), peak RSS is `process.resourceUsage().maxRSS` of that child (Windows peak working set). `test/esfNativeFidelity.node.test.ts` (`WHMM_FIDELITY=1`); outputs are byte-identical and the reports deep-equal in both scenarios.

| scenario                                                                                                     | factions   | TS time / peak RSS | native time / peak RSS |
| ------------------------------------------------------------------------------------------------------------ | ---------- | ------------------ | ---------------------- |
| keep-owners: 98 keys requested (150 free + 6 region owners, pruned to the removable set), 92 removed, 6 kept | 560 -> 468 | 51.9 s / 1800 MB   | 13.4 s / 565 MB        |
| transfer: 1 region owner with a transfer + 39 free keys                                                      | 560 -> 520 | 38.5 s / 2340 MB   | 13.3 s / 572 MB        |

Roughly 3-4x faster and a third of the memory on the vanilla file. The 3.2 GB peak and ~2 min in the Mixer worker come from Mixer's own, larger startpos (not measurable here); the ratio is what carries over. The single-run TS numbers vary with V8 GC timing (the same edit measured 40 s / 2.2 GB in a vitest worker). Stage A only (unchanged tree, write, LZMA repack with stream check): native 3.9 s vs TS 7.4 s, in-process, including a 400 ms LZMA decode and a 2.0 s preset-0 encode in Rust.

Rust-side phases for the keep-owners run (release, `examples` harness since removed): decompress 0.4 s, tree 0.9 s, edit about 4.5 s (about ten streaming walks of the 65 MB inner file plus the tree edits), write 0.4 s, verify about 3.7 s (second tree plus the structural walks), repack about 2 s.

## Campaign save read and edit (M10)

Windows, release addon, the user's real saves read-only (largest: `Masters of Innovation_Auto-save.52149728416.save`, 13.2 MB packed, 126 MB inner, 2.88 M records, 272 factions with characters, 569 regions); edits go to copies and outputs in a temp dir on C:. Each side runs in its own child process (`node --max-old-space-size=8192`); time is the whole operation (read file, decompress, work, write output), peak RSS is `process.resourceUsage().maxRSS` of that child. `test/esfCampaignSaveNativeFidelity.node.test.ts` (`WHMM_FIDELITY=1`). Every extracted state deep-equals TS, every edited save is byte-identical to TS and every result deep-equals.

Read (`extractCampaignState`, with a synthetic `resourceBySlotTemplate`):

| save                                                  | regions / factions | TS time / peak RSS | native time / peak RSS |
| ----------------------------------------------------- | ------------------ | ------------------ | ---------------------- |
| Masters of Innovation_Auto-save.52149728416 (largest) | 569 / 272          | 4.1 s / 982 MB     | 1.5 s / 376 MB         |
| Reikland.12842985917                                  | 572 / 343          | 4.3 s / 1089 MB    | 1.4 s / 416 MB         |
| The Western Provinces.12146755628                     | 242 / 132          | 1.0 s / 319 MB     | 0.4 s / 100 MB         |

Write (`applyCampaignEdits`) on the largest save:

| edit set                                                                                              | applied        | TS time / peak RSS | native time / peak RSS |
| ----------------------------------------------------------------------------------------------------- | -------------- | ------------------ | ---------------------- |
| profiler: 1 region transfer with garrison + 1 move + 1 health                                         | 3              | 39.5 s / 3968 MB   | 8.2 s / 442 MB         |
| mixed: 4 diplomacy pairs + peace, up to 6 building swaps, 8 rank changes, 12 moves, 12 health changes | 43             | 21.9 s / 3705 MB   | 7.4 s / 442 MB         |
| transfers (+ one skipped abandonment)                                                                 | 1 (+1 skipped) | 30.4 s / 4046 MB   | 8.3 s / 442 MB         |
| combined                                                                                              | 46             | 30.4 s / 4038 MB   | 8.3 s / 443 MB         |

The `combined` set on the other two saves: Reikland 32.4 s / 3866 MB vs 6.9 s / 472 MB (45 applied), The Western Provinces 5.5 s / 976 MB vs 1.7 s / 126 MB (45 applied). Read is about 3x faster at a third of the memory; write is 3-5x faster at about a ninth of the memory (TS sits at the 4096 MB worker heap flag).

Memory note: the first native write built the full record tree (2.88 M records at about 270 bytes each) and peaked at 1331 MB (10.9 s). The edit now builds a _sparse_ tree (`tree::build_sparse_tree`): only the records that contain a replacement, plus the FACTION CHARACTER_ARRAY / ARMY_ARRAY records a garrison move touches, stay nodes; every other record is left inside its parent's raw bytes, which the writer copies verbatim. That is byte-identical to the full-tree write unless the record-name table repeats a name (checked; the full tree is used then) and is covered by the golden tests (both modes) and the four byte-identity scenarios above.

## Vanilla cache readers (F2a)

`WHMM_FIDELITY=1 vitest test/vanillaCacheReaderFidelity.node.test.ts`. TypeScript readers against the Rust readers through the backend commands (headless transport, in process). Windows, release addon, warm OS cache, one run. The DB cache was built from the real `db.pack` with the native builder into the temp folder (the user's `%APPDATA%\wh3mm` had no `vanilla-db-cache-wh3.bin` on the benchmark machine); the loc cache is the user's own `vanilla-loc-cache-wh3-*.bin`. Both caches were compared in full: 1603 DB tables / 7175 columns (typed rows, strings, numbers, I64 strings) and 266709 loc entries (key, value, rank, label, row index) plus a lookup for every key, all identical.

| Reader                          | File  | Open: TS | Open: Rust | Full dump: TS | Full dump: Rust |
| ------------------------------- | ----- | -------- | ---------- | ------------- | --------------- |
| WDBC, typed rows of every table | 14 MB | 15 ms    | 20 ms      | 1966 ms       | 2777 ms         |
| WLCC, walk of every entry       | 21 MB | 17 ms    | 6 to 33 ms | 196 to 228 ms | 738 to 817 ms   |

The Rust dump is **slower end to end** because it includes serialising every row to JSON text in Rust, crossing the napi boundary and `JSON.parse` in JS, which is exactly the cost of moving one consumer at a time. The decode itself is not the bottleneck (the TS reader decodes the same bytes in the same order of magnitude), which is why the F2a commands exist for parity and for later slices that consume the readers inside Rust, with no marshalling. Do not switch a TS consumer to these commands for speed. Peak RSS was not separable: the test process holds the freshly built cache and both result sets (366 MB before the Rust dump, 371 MB after the TS dump for WDBC; 479 MB for WLCC), so the readers' own footprint (the key blocks and offset arrays of the loc cache, the checkpoints and a 16 MB decoded-block cap for the DB cache) is below the noise of that measurement.

## Vanilla pack index and pack files cache readers (F2b)

`WHMM_FIDELITY=1 vitest test/vanillaPackCacheFidelity.node.test.ts`. The user's real `vanilla-pack-index-wh3.bin` (399,916 files, 271 packs) and `vanilla-pack-files-cache.bin` (286 packs, 814,193 packed files), TypeScript readers against the Rust commands (headless transport, in process). Windows, release addon, warm OS cache, one run, "warm" meaning the index is already open on both sides. Rust figures include serialising the result to JSON, the napi crossing and `JSON.parse`, which is what a consumer moved one at a time would pay.

| Operation                                        | TS                            | Rust                                       |
| ------------------------------------------------ | ----------------------------- | ------------------------------------------ |
| WVPI open: read + zstd inflate + decode          | 21 ms (19 inflate + 2 decode) | 20 to 23 ms                                |
| 1000 finds (`findVanillaPackContaining`)         | 36 ms                         | 32 ms                                      |
| Files under `""` (all 400k paths, `Map` / array) | 6187 ms                       | 1528 ms                                    |
| Tree page (root, 1000 children)                  | 2 ms                          | 1 ms                                       |
| Search `icon` (stops at 1000 results)            | 355 ms                        | 209 ms                                     |
| Search with no hit (scan of every path)          | 416 ms                        | 235 ms                                     |
| Files matching a suffix (full walk)              | 198 ms                        | 62 ms                                      |
| WVFC open: read + inflate + directory            | 44 to 52 ms                   | 43 to 46 ms                                |
| WVFC decode of all 286 records                   | 527 to 731 ms                 | 1064 to 1154 ms (incl. JSON of 814k names) |
| WVFC full decode vs `validate` (no output)       | 481 to 527 ms                 | 465 to 468 ms                              |

The index opens in about the same time because both sides are dominated by zstd inflate; the queries that touch every path are 2 to 4 times faster in Rust; the per-record WVFC dump is slower end to end for the same reason as F2a (JSON text for 814k names), while the decode itself is on par (`validate` decodes everything and returns only counts). Fuzz soak (`WHMM_FUZZ_ITERATIONS=3000`, both formats): 6000 mutated files, no divergence (WVPI 1362 ready / 1638 miss, WVFC 1763 ready / 1237 miss, 914 with an undecodable record).

## Lua syntax check (S1a)

`WHMM_FIDELITY=1 vitest test/modCompat/luaCheckStudy.node.test.ts`. All 3,292 unique `.lua` texts (49.2 M chars) of the vanilla packs and Workshop mods, `luaparse` 0.3.1 (5.2) against `full_moon` 3.0.0 (`lua52`) through `checkLuaFiles`. Windows, 12 logical cores, release addon, warm, one batch for the whole corpus.

| Checker                                                         | Time           |
| --------------------------------------------------------------- | -------------- |
| luaparse, serial, one JS thread                                 | 1.3 to 1.4 s   |
| full_moon, one thread (`RAYON_NUM_THREADS=1`)                   | 2.8 to 3.0 s   |
| full_moon, 12 threads                                           | 0.68 to 0.76 s |
| full_moon per pack batches incl. pool start-up (the study loop) | 1.47 s         |

full_moon builds a full syntax tree with trivia, so it is about 2x slower than luaparse per thread and scales only about 4x on 12 threads (allocation heavy). End to end the gain over luaparse is about 2x wall clock, not an order of magnitude; the main motivation for it would be getting the work off the JS thread, not speed.

## Compat check engine (S1b-1)

`WHMM_FIDELITY=1 vitest test/modCompat/compatRustParity.node.test.ts` (add `WHMM_COMPAT_VANILLA_SCRIPTS=1` for the vanilla option). The 14 profiling mods (9.8 GB of pack files, mostly audio that is only indexed; 12,900 XML-ish and 370 Lua files) plus 240 vanilla packs; TypeScript is `loadCompatPacks` (index + tables + scripts of the mods, vanilla index and the referenced vanilla tables) plus `getCompatData` (the nested checks, native XML prefetch included); Rust is one `compat_check` command through the real addon (loading, every check, JSON, headless transport; no table reference resolution on either side of the comparison below). Cold is the first run in the process, warm the second. Windows, 12 threads.

| Scenario                    | TS load                    | TS checks    | TS total     | Rust total   |
| --------------------------- | -------------------------- | ------------ | ------------ | ------------ |
| Default, cold               | 2.8 to 3.8 s               | 2.4 to 3.0 s | 5.3 to 6.3 s | 2.0 to 2.2 s |
| Default, warm               | 2.6 to 2.8 s               | 2.2 to 2.6 s | 4.9 to 5.4 s | 2.2 to 2.4 s |
| Vanilla scripts + XML, cold | 2.6 s + 5.9 s vanilla text | 8.4 s        | 16.9 s       | 6.7 s        |
| Vanilla scripts + XML, warm | 2.7 s + 7.1 s vanilla text | 5.8 s        | 15.6 s       | 6.0 s        |

TS load includes parsing the vanilla tables the references need (about 1.3 s of that is the `db.pack` read); `getCompatData` in TS includes the reference resolution. The S1b-1 Rust numbers above excluded it (see S1b-2 below). Rust phase trace (`WHMM_COMPAT_TRACE=1`, default scenario): open packs 70 ms, per-pack tables + text analysis 1.6 to 1.9 s (the slowest pack, `ovn_araby`, spends 470 ms on a batch of 140 large XML files and 950 ms in all; the others are 15 to 210 ms), vanilla tables 25 ms, registries and unique ids 20 ms, file reference filter 40 ms, file collisions 35 ms, table collisions 60 ms. The wall time is the slowest pack's XML batch, not the thread count. Serving the vanilla numeric-id tables from the WDBC cache instead of `db.pack` saves nothing visible here (6 small tables).

### S1b-2: with table reference resolution

Same harness, now with `missingTableReferences` on both sides (3 items on this corpus; identical, default and vanilla-scripts runs). Rust reads the full vanilla read plan (415 tables, all from `db.pack`) and collects references of every pack, vanilla included (their own keys). Two runs, Windows, 12 threads:

| Scenario                    | TS load                     | TS checks    | Rust total   |
| --------------------------- | --------------------------- | ------------ | ------------ |
| Default, cold               | 2.7 to 2.9 s                | 2.6 to 3.8 s | 2.9 to 3.3 s |
| Default, warm               | 2.7 s                       | 2.6 to 2.9 s | 2.9 s        |
| Vanilla scripts + XML, cold | 2.9 s + 6.0 s vanilla text  | 6.7 s        | 7.8 s        |
| Vanilla scripts + XML, warm | 3.8 s + 10.2 s vanilla text | 11.2 s       | 7.3 s        |

The vanilla-scripts rows come from one loaded-machine run, so they are noisy (the TS vanilla text step took 6 to 10 s). Rust phase trace (default scenario): per-pack tables + text analysis 1.7 to 2.0 s, **vanilla tables 70 to 110 ms (was 25 ms: 415 tables instead of 6), table references 330 to 430 ms** (collect over all 254 packs plus resolution; `db.pack` is one pack, so its table scan is the serial part), registries 20 ms, file reference filter 40 to 60 ms (265 ms once), file collisions 40 ms, table collisions 65 ms. Net cost of the reference resolution in Rust is about 0.5 s of wall time (S1b-1: 2.0 to 2.4 s, now 2.9 to 3.3 s on a quiet machine); the TS side moved less. A per-table parallel scan inside a pack is the obvious next step if this matters.

### S1b-3a: warm analysis cache

`WHMM_FIDELITY=1 vitest test/modCompat/compatRustParity.node.test.ts` now runs Rust twice with one fresh temp analysis cache file: cold (empty cache, writes it) and warm (every pack hits). Same corpus as above (14 mods, 240 vanilla packs), same machine, release addon, headless transport; results of cold and warm are byte-identical and identical to TypeScript in all 7 sections.

| Scenario                                                | Rust cold (empty cache)           | Rust warm (cache) | Cache file          |
| ------------------------------------------------------- | --------------------------------- | ----------------- | ------------------- |
| Default                                                 | 3.1 s (one run under load: 5.9 s) | 2.1 s             | 480 KB, 14 entries  |
| Vanilla scripts + XML (`WHMM_COMPAT_VANILLA_SCRIPTS=1`) | 8.7 s                             | 2.0 s             | 1.6 MB, 254 entries |

`WHMM_COMPAT_TRACE=1`, default scenario: "per-pack tables and analysis" 1,340 ms cold, 298 ms warm (what remains is the mods' table parsing); the other phases are unchanged (vanilla tables 150 ms, table references 470 to 640 ms, collisions 100 ms). With the vanilla option on, the per-pack phase drops from about 6.5 s to the same 0.3 s, so the run is bounded by table references and the collision checks.

**Note (S1b-3b):** every TypeScript row in this file (the XML check JS path, the DB reference loop oracle, `luaparse`, `getCompatData`, `loadCompatPacks`) measured code that has since been deleted. The numbers are historical and cannot be reproduced; only the Rust rows can be re-measured (`compatRustParity.node.test.ts` logs the Rust timings).

## Global search engine (S2a)

**Note (S2b):** the TypeScript rows (`TS ms`) measured `runGlobalSearch`, which has been deleted; they are historical. The fidelity test is Rust only now and prints the Rust column.

`WHMM_FIDELITY=1 vitest test/globalSearch/globalSearchNativeFidelity.node.test.ts`. The whole run, as the IPC handler does it: `runGlobalSearch` (real `readPack`, real `forEachPackedFileBuffer`, TypeScript vanilla readers over the app's own pack index and loc cache and a DB cache built into temp; **no M5 pre-filter**, which the handler adds in production) against the `global_search` command, on the 14 profiling mods plus the base game (271 packs). Release addon, one machine, one run each (noisy: the machine was otherwise idle but disk caches were warm). Every scenario returned identical responses (see `docs/NATIVE.md`); this is the first whole-run baseline, there was none before.

| Scenario                                                                         | Results        | TS ms          | Rust ms        | Speed-up    |
| -------------------------------------------------------------------------------- | -------------- | -------------- | -------------- | ----------- |
| `faction`, `wh3_main`, `xml` (hit the 5000 / 1000 limits early)                  | 5000           | 940 to 1600    | 600 to 990     | 1.5 to 1.8x |
| No match (`SetCampaignAI`, long s, Kelvin, CJK, absent)                          | 0              | 5400 to 8400   | 3800 to 5200   | 1.0 to 2.2x |
| `faction`, no limits                                                             | 385,687        | 7,964          | 6,768          | 1.2x        |
| Regex `wh3_main_\w+_hu\w*`, `campaign$`, `(?:a\|b)ttle_\d+`, `^faction` (limits) | 1,000 to 3,400 | 5,200 to 6,300 | 6,000 to 9,000 | 0.7 to 1.0x |
| Regex `wh3_main_\w+`, no limits                                                  | 395,024        | 14,275         | 15,083         | 0.9x        |
| Rigid models, vanilla, `wh3_main` case sensitive                                 | 294            | 87,839         | 36,762         | 2.4x        |
| Whole file (52 scenarios)                                                        |                | 232 s          | 175 s          | 1.3x        |

Reading: a search that scans every vanilla text file is dominated by reading and decompressing about 100k payloads, which both engines do with the same codecs, so the engine itself only buys 1.0 to 2x there. Rigid models (200 MiB decoded three ways per window) gain most. **Regex is not faster**: `regress` is a backtracking interpreter and V8's irregexp is faster on these patterns, so regex runs are 0.7 to 1.0x. Literal case insensitive search uses its own canonical-unit scan and is not affected. Candidates if S2b needs more: a literal prefix prefilter for regex (extract the required literal and skip files without it, as M5 does for literals), and overlapping file reads with scanning.

## Visuals units (S3a)

`WHMM_PROFILE=1 WHMM_PROFILE_FEATURES=visuals vitest test/profiling/featureBuilders.node.test.ts` (S3-0 harness: the real `getVisualsUnitsData` handler in process, 14 profiling mods, temp userData with the vanilla caches copied in, fresh module graph per run, REPS 3). TS = the handler before S3a (build of `HEAD` before this change), Rust = after. Median of the runs (ms); "blocked" is main-thread event-loop stall during the call.

| Scenario                                   | TS ms | Rust ms | TS blocked | Rust blocked | TS peak heap | Rust peak heap |
| ------------------------------------------ | ----- | ------- | ---------- | ------------ | ------------ | -------------- |
| scratch (no caches at all)                 | 4,202 | 2,798   | 3,115      | 1,710        | 403 MB       | 110 MB         |
| cold (vanilla caches only)                 | 1,970 | 440     | 1,784      | 270          | 670 MB       | 149 MB         |
| warm (feature caches present, new process) | 434   | 299     | 313        | 206          | 858 MB       | 189 MB         |
| hot (second call, same process)            | 192   | 154     | 167        | 95           | 628 MB       | 157 MB         |
| toggle (one mod newly enabled)             | 514   | 382     | 414        | 254          | 853 MB       | 209 MB         |

The response is 3,594,121 characters in both. What remains in the Rust figures is the TypeScript side of the handler (vanilla signature, opening the loc and DB caches, the identities and file-list prefill from the TypeScript cache); the unit list itself is built off the main thread and handed over as a JSON string.

## Skills data (S3b-1)

`WHMM_PROFILE=1 WHMM_PROFILE_FEATURES=skills WHMM_PROFILE_REPS=2 node --expose-gc vitest test/profiling/featureBuilders.node.test.ts` (S3-0 harness: the real `requestSkillsData` event and the first tree through `prefetchSkillsForSubtype`, in process, the 14 profiling mods, temp userData with the vanilla caches; one repetition of scratch, the mean of two for the others). TS is the pristine `980d518f` build, Rust is this change. "Blocked" is the event-loop stall total of the main thread; the peak heap is the JS heap (`heapUsed`), so the Rust model, which lives outside it, is not in the Rust column.

| Scenario                                   | TS ms  | Rust ms | TS blocked | Rust blocked | TS peak heap | Rust peak heap |
| ------------------------------------------ | ------ | ------- | ---------- | ------------ | ------------ | -------------- |
| scratch (no caches at all)                 | 26,614 | 11,103  | 24,976     | 9,098        | 1,043 MB     | 419 MB         |
| cold (vanilla caches only)                 | 16,416 | 1,795   | 16,193     | 976          | 1,230 MB     | 295 MB         |
| warm (feature caches present, new process) | 2,871  | 1,463   | 2,688      | 764          | 1,205 MB     | 345 MB         |
| hot (second call, same process)            | 163    | 149     | 67         | 76           | 1,055 MB     | 316 MB         |
| toggle (one mod newly enabled)             | 3,554  | 1,521   | 3,393      | 918          | 1,582 MB     | 424 MB         |

Reading: the cold 16 s main-thread stall of the TypeScript build is gone (1.8 s, of which about 1 s is the main thread: the load plan reads about 2,000 icon files out of the packs and registers them); scratch is dominated by building the vanilla DB cache, which both sides share. The first tree is 494 KB of JSON text from Rust (the TypeScript number is for another subtype, the first key of its table). Parity details, the TypeScript cold/warm split and the differences are in `docs/NATIVE.md` ("S3b-1").

## Tech tree data (S3b-2)

`WHMM_PROFILE=1 WHMM_PROFILE_FEATURES=tech WHMM_PROFILE_REPS=2 WHMM_PROFILE_TECH_SETS=3 node --expose-gc vitest test/profiling/featureBuilders.node.test.ts` (S3-0 harness: `getTechnologyNodeSets`, the first three trees through `getTechnologyTree`, and with Rust one `getTechnologyCatalog`, in process, the 14 profiling mods, temp userData with the vanilla caches; one repetition of scratch, the mean of two for the others). TS is the pristine `git archive` of `4026523c`, whose trees carry the three catalogs. "Per tree" is the mean of the three trees; "response" is all JSON text the three trees (and the catalog) put on the wire.

| Scenario                                   | TS ms  | Rust ms | TS blocked | Rust blocked | TS peak heap | Rust peak heap | TS per tree | Rust per tree |
| ------------------------------------------ | ------ | ------- | ---------- | ------------ | ------------ | -------------- | ----------- | ------------- |
| scratch (no caches at all)                 | 19,883 | 12,179  | 11,430     | 10,060       | 796 MB       | 426 MB         | 2,260 ms    | 153 ms        |
| cold (vanilla caches only)                 | 10,563 | 1,802   | 3,044      | 1,136        | 932 MB       | 277 MB         | 2,434 ms    | 6 ms          |
| warm (feature caches present, new process) | 10,014 | 1,776   | 2,893      | 1,096        | 1,104 MB     | 322 MB         | 2,298 ms    | 6 ms          |
| hot (second call, same process)            | 6,936  | 1,008   | 0          | 632          | 1,148 MB     | 338 MB         | 2,312 ms    | 7 ms          |
| toggle (one mod newly enabled)             | 9,970  | 1,622   | 2,872      | 1,018        | 1,341 MB     | 384 MB         | 2,290 ms    | 6 ms          |

Response size: the TypeScript sent 24.0 MB for three trees (every tree repeats the catalogs, 8 MB each); Rust sends 0.24 MB for the three trees plus one 7.9 MB catalog per model (cached by the renderer), 8.2 MB in total, and the catalog request is the bulk of the Rust figure (about 0.85 to 0.95 s, 0.6 to 1.0 s of it on the main thread, for 2,098 technologies, 17,804 effects and the icon list; it is not cached in the backend, only in the renderer).

Reading: every tree is now a few milliseconds instead of 2.3 s (the TypeScript rebuilt the three catalogs and the effect texts for each tree); the tab's first tree costs the build plus one catalog fetch, 1.8 s instead of 10 s with warm caches. Scratch is dominated by building the vanilla DB cache, which both sides share (later Rust builds read `technology/core-cache-<game>.bin`). The JS peak heap drops from 0.8 to 1.3 GB to 0.28 to 0.43 GB. The "hot" row is a second call of the same driver in the same process: the model is current on both sides, so the TypeScript still spends 2.3 s per tree and Rust only the catalog request.

## Unit viewer data (S3c)

`WHMM_PROFILE=1 WHMM_PROFILE_FEATURES=unitviewer WHMM_PROFILE_REPS=2 node --expose-gc vitest test/profiling/featureBuilders.node.test.ts` (S3-0 harness: `getUnitViewerCatalog`, `getUnitViewerDetails` for the first unit and `getVisualsUnitParts`, in process, the 14 profiling mods, temp userData with the vanilla caches; one repetition of scratch, the mean of two for the others). TS is the pristine `git archive` of `476f8175` (the whole built catalog cached on disk per mod set); the harness file is the same on both sides. Rust is with the finished-model cache (the first version, without it, had warm at 2,169 ms and 1,256 ms blocked).

| Scenario                                   | TS ms  | Rust ms | TS blocked | Rust blocked | TS longest stall | Rust longest stall | TS peak heap | Rust peak heap |
| ------------------------------------------ | ------ | ------- | ---------- | ------------ | ---------------- | ------------------ | ------------ | -------------- |
| scratch (no caches at all)                 | 13,102 | 11,487  | 11,171     | 8,953        | 1,586            | 1,370              | 705 MB       | 418 MB         |
| cold (vanilla caches only)                 | 3,770  | 2,659   | 3,446      | 1,518        | 1,761            | 102                | 1,114 MB     | 299 MB         |
| warm (feature caches present, new process) | 625    | 500     | 436        | 284          | 353              | 136                | 1,094 MB     | 352 MB         |
| hot (second call, same process)            | 90     | 98      | 6          | 28           | 13               | 28                 | 964 MB       | 361 MB         |
| toggle (one mod newly enabled)             | 4,693  | 2,342   | 4,323      | 1,364        | 2,108            | 111                | 1,784 MB     | 422 MB         |

Response size: 4.1 MB on both sides (catalog 3.3 MB, part list 0.78 MB, one unit 15 kB); Rust sends the catalog and the part list as JSON text.

Warm breakdown before the fix (main thread timestamps, 14 mods): build inputs 140 ms (vanilla DB reader 20, loc cache ensure 60 to 80, pack index 26), `unit_viewer_build` 1.6 to 2.2 s (core cache, 14 mods, assembly), stat icon read of 34 icons 45 to 75 ms. After: the model cache hit reads about 5 MB and parses only its header; a first version of the cache that parsed the units too took 0.9 s plus 0.13 s of decompression (160 MB of JSON with 14 mods), so the units are stored one blob each and decoded on demand.

Reading: every build that has to read tables is faster and no longer stalls the main thread (longest stall 100 to 140 ms instead of 0.35 to 2.1 s) with a third of the heap, and warm is at the TypeScript figure or better. The `prepareBackendBuildInputs` cost (140 ms) is shared with the tech and skills warm paths; they were not changed.

## Ancillaries data (S3d-1)

`WHMM_PROFILE=1 WHMM_PROFILE_FEATURES=ancillaries WHMM_PROFILE_REPS=2 node --expose-gc vitest test/profiling/featureBuilders.node.test.ts` (S3-0 harness: `getAncillariesCatalog` and `getAncillariesDetail` for the first ancillary, in process, the 14 profiling mods, temp userData with the vanilla caches; one repetition of scratch, the mean of two for the others). TS is the pristine `git archive` of `c962cc53` (per mod segment caches; its detail carries the catalog); the harness file is the same on both sides.

| Scenario                                                             | TS ms  | Rust ms | TS blocked | Rust blocked | TS longest stall | Rust longest stall | TS peak heap | Rust peak heap |
| -------------------------------------------------------------------- | ------ | ------- | ---------- | ------------ | ---------------- | ------------------ | ------------ | -------------- |
| scratch (no caches at all)                                           | 18,188 | 16,743  | 15,607     | 14,071       | 1,545            | 1,376              | 1,656 MB     | 2,114 MB       |
| cold (vanilla caches only)                                           | 4,526  | 2,752   | 3,464      | 1,613        | 1,604            | 100                | 1,096 MB     | 332 MB         |
| warm (feature caches present, new process)                           | 2,216  | 1,648   | 1,350      | 900          | 214              | 137                | 570 MB       | 401 MB         |
| hot (second call, same process)                                      | 209    | 113     | 34         | 62           | 28               | 37                 | 582 MB       | 431 MB         |
| toggle (one mod newly enabled, new process)                          | 2,372  | 1,995   | 1,530      | 1,122        | 218              | 116                | 738 MB       | 476 MB         |
| toggle live (one mod newly enabled, model of the other 13 in memory) | n/a    | 1,732   | n/a        | 1,045        | n/a              | 43                 | n/a          | 580 MB         |

Response size: TS 16.65 MB (catalog 8.32 MB, and the detail of ONE ancillary 8.33 MB because it carried the catalog again); Rust 8.33 MB (catalog 8.32 MB as JSON text parsed in the preload, detail 3.9 kB). Every click on an ancillary in the TypeScript app moved 8.3 MB; it now moves a few kB, and the catalog is fetched again only when the pending rows change.

Every row includes the first detail's ability tooltips, which build the skills model on both sides (about 1.3 s with 14 mods in the cold, scratch and toggle rows; the warm row reads the skills caches).

Warm breakdown (Rust, main thread): build inputs for the `cacheOnly` ask 80 to 100 ms, the finished model read from `model-cache-<game>.bin`, icon bytes registered from the build result, no vanilla pack opened.

Toggle breakdown (S3d-1 follow-up, 14 mods, vanilla core from its cache, timed with temporary spans). Before: inputs 100 + 50 ms, the `cacheOnly` build call 130 ms (a miss still parsed the whole stale 11.7 MB model file header), `ancillaries_build` 0.85 to 1.25 s, catalog command 90 to 135 ms, JSON.parse of the 8.3 MB catalog 28 ms, first detail 1.1 to 1.9 s (the skills build, out of scope). Inside `ancillaries_build`: readers 35 to 140 ms (vanilla loc cache, DB cache and pack index registered in a fresh backend; once per process in the app), core cache load 45 ms, 14 mod reads 60 ms (600 ms with a cold OS cache), merge 10 ms, `build_data` 350 ms (effect options 220 ms, ancillary effect rows 70 ms, ancillaries 35 ms, `rows_of` 18 ms), icon plan 170 ms, icon reads 55 ms, base64 15 ms, model store 6 ms. The base64, napi return and main's decode plus `registerIconAssets` were 15 + 12 ms in total, so the icons are not sent selectively. The ~0.5 s that looked unaccounted was the sum of the cache miss, the readers and the plan.

Fixes: the effect text helpers (`resolve_text_replacements`, `strip_loc_img_tags`) return the text at once when it holds no `{{tr:` / `[[img:` (they collected a `Vec<char>` and built a pattern `Vec` per position for every text; `build_data` 350 to 150 ms, shared with the other features); the vanilla icon lookup was `select_packs_holding_files` per icon, which lower-cased the name of every vanilla pack each time (170 to 15 ms; `FirstPackPathByName` computes the names once); a stale model cache file is rejected from the header's leading fields without parsing the rest (130 to 30 ms); the build takes the bytes of an icon from the previous in-memory model when its plan entry names the same pack path and the pack's size and mtime are unchanged, and does not open a pack that has nothing left to read (55 ms to about 25 ms for the new mod's icons; far more with a cold OS cache). Toggle live is the toggle inside a running app (the `togglelive` scenario of the harness builds the other 13 mods first in the same process): `ancillaries_build` 0.41 to 0.45 s, 1,732 ms in all with the 1.3 s skills build for the first detail.

Reading: warm does not regress against the TypeScript (1.6 s against 2.2 s), cold and scratch are faster and no longer stall the main thread (longest stall 100 to 140 ms against 1.6 s); the JS peak heap drops from 0.6 to 1.1 GB to 0.33 to 0.48 GB. After the follow-up the toggle is 1,995 ms against 2,372 ms for the TypeScript (it was 2,812 ms). The earlier explanation here (the TypeScript reused the per mod segments) was wrong: the TypeScript's segment caches held only raw rows, and it merged and derived everything and read every icon again (`registerAncillaryIcons`) on each toggle; it was simply faster at that than the first Rust version. Rust applies every mod live on top of the vanilla core (the design of S3b/S3c); the merge is cheap and the remaining toggle cost besides the skills build is `build_data` (150 ms), the mod reads and the inputs.

## Buildings data (S3d-2)

`WHMM_PROFILE=1 WHMM_PROFILE_FEATURES=buildings WHMM_PROFILE_REPS=2 node --expose-gc vitest test/profiling/featureBuilders.node.test.ts` (S3-0 harness: `getBuildingsCatalog` and the first region view, in process, the 14 profiling mods, temp userData with the vanilla caches; one repetition of scratch, the mean of two for the others). TS is the pristine `git archive` of `49349e82` (per mod segment caches; its region view carries the catalog); the harness file is the same on both sides (its buildings driver reads both the object and the JSON text catalog).

| Scenario                                                             | TS ms  | Rust ms | TS blocked | Rust blocked | TS longest stall | Rust longest stall | TS peak heap | Rust peak heap |
| -------------------------------------------------------------------- | ------ | ------- | ---------- | ------------ | ---------------- | ------------------ | ------------ | -------------- |
| scratch (no caches at all)                                           | 22,842 | 18,096  | 20,733     | 15,191       | 3,883            | 2,946              | 1,834 MB     | 1,560 MB       |
| cold (vanilla caches only)                                           | 9,741  | 6,704   | 9,108      | 5,491        | 3,885            | 3,712              | 1,460 MB     | 1,230 MB       |
| warm (feature caches present, new process)                           | 1,754  | 837     | 1,078      | 495          | 362              | 82                 | 850 MB       | 340 MB         |
| hot (second call, same process)                                      | 242    | 94      | 38         | 71           | 38               | 54                 | 864 MB       | 365 MB         |
| toggle (one mod newly enabled, new process)                          | 6,364  | 1,545   | 5,766      | 898          | 4,308            | 103                | 1,678 MB     | 307 MB         |
| toggle live (one mod newly enabled, model of the other 13 in memory) | 6,213  | 1,415   | 5,924      | 813          | 4,589            | 93                 | 1,889 MB     | 332 MB         |

Response size: TS 18.98 MB (catalog 8.0 MB, and the region view of ONE board 11 MB because it carried the catalog again); Rust 9.49 MB (catalog as JSON text parsed in the preload, view without a catalog). Every board change in the TypeScript app moved the catalog again; the catalog is now fetched on load, on a mod change, after a clear and when the settled pending rows change.

Warm and hot are about twice as fast as TS. The Rust column was re-measured after the startpos key fix below (the TS column is the original run). Before the fix the toggle rows were 4,866 / 5,153 ms (blocked 4,103 / 4,515, longest stall 3,222 / 3,619 ms, heap 371 / 880 MB), only 1.2 to 1.3x faster than TS.

Startpos stall (Phase A): `loadStartposRegionSlotTemplates` took 3.2 to 3.8 s on every toggle (its key hashed every enabled mod, so any toggle missed the memory and disk caches and `parseEsfDocument` re-parsed every vanilla startpos on the main thread), which is the whole longest stall of the toggle rows. The key now holds the vanilla startpos files plus only the mods that hold a usable `startpos.esf` (found from pack file names, no ESF reads before the cache check; disk cache version 2). The toggle of a mod without one takes 20 to 120 ms there; toggle is now about 1.5 s with a 100 ms longest stall (4.1x faster than TS, 3.2x faster than before), toggle live about 1.4 s. The cold and scratch rows still pay the 3 to 4 s startpos parse once (no startpos cache yet), which stays until S3e. One earlier togglelive repetition showed 2.6 s and 4.4 s (run to run noise, not startpos: 44 ms there); a clean rerun gave 1,411 / 1,418 ms. A pending-rows change costs one overlay build in Rust (420 to 540 ms) and a repeat with the same rows 6 to 8 ms (the memo).

## Campaign map (S3e)

`WHMM_PROFILE=1 WHMM_PROFILE_FEATURES=esfmap node vitest test/profiling/featureBuilders.node.test.ts` (S3-0 harness, `getEsfMap(mods)` with all 14 profiling mods, 3 repetitions, 1 for scratch). TS = the pristine `7b68792e` tree (its `loadEsfMapData` and decoration), Rust = this tree. Medians (ms), blocked and longest stall of the main thread, peak JS heap (MB); the response is 3.46 MB of JSON text in both.

| Scenario           | TS ms  | Rust ms | TS blocked | Rust blocked | TS longest stall | Rust longest stall | TS peak heap | Rust peak heap |
| ------------------ | ------ | ------- | ---------- | ------------ | ---------------- | ------------------ | ------------ | -------------- |
| scratch            | 23,290 | 16,264  | 20,196     | 12,182       | 7,372            | 1,349              | 454          | 466            |
| cold               | 15,344 | 6,276   | 13,823     | 3,636        | 7,851            | 124                | 1,368        | 326            |
| warm               | 1,202  | 1,005   | 716        | 595          | 335              | 125                | 785          | 346            |
| hot                | 93     | 132     | 0          | 68           | 0                | 11                 | 790          | 275            |
| toggle (ovn_araby) | 11,700 | 1,516   | 10,613     | 947          | 8,864            | 116                | 1,181        | 317            |
| toggle live        | 12,501 | 1,388   | 11,357     | 830          | 9,721            | 126                | 1,375        | 443            |

The Rust toggle rows are the median of 5 repetitions of one `warm,toggle,togglelive` run after the harness fix below (toggle 1,436 to 1,563 ms, toggle live 1,354 to 1,511 ms, warm 831 to 890 ms). The earlier 3-repetition runs had outliers of 2.6 to 14 s. Cause (established, a harness artifact, not the app): every `loadFresh` module graph keeps its `NativeBackend` reachable for the rest of the process (probably through the event and log callbacks it holds, which reference the module graph; the retention was measured, not traced: a forced GC did not lower RSS), so each repetition left about 450 MB of native model and reader memory behind (RSS 0.8 GB after the first repetition, 8.5 GB after a 15 repetition run, flat after a forced GC). On this 16 GB machine with the 6 GB WSL VM the free physical memory fell to about 500 MB around the 12th to 14th repetition, and exactly those repetitions took 2.5 to 5 s: the same single threaded phases got slower (`build_data` 0.45 s to 0.75 to 3.0 s, the 55 MB `buildings_build` answer reaching JS 0.2 s to 1.4 s), the mod reads and the cache loads did not. Neither a background model save (it ended within 0.1 to 1.5 s and never overlapped the next repetition: `settle` waits for it) nor a cache miss was involved (every slow repetition had the same hits and misses as the fast ones). A single app process does not grow: 10 alternating toggles inside one backend held at 1.3 to 1.4 s with RSS +16 MB per toggle. The harness now calls `NativeBackend.releaseMemory()` (drops every model, the cached map and the open readers; the backend stays usable) after each run, so the process stays at 1.4 to 1.8 GB RSS and the toggle rows are steady. Buildings alone, same harness: toggle 1,435 to 1,657 ms, toggle live 1,349 to 1,492 ms over 5 repetitions.

The toggle mod, `ovn_araby.pack`, holds no startpos and no campaign map asset (it has 177 `*_map.dds` material textures, which can never be a map background: the key ignores them), so the map payload comes from the cache. What the toggle still pays is the Buildings model of the other mods (about 0.6 s over warm) plus a decoration of 370 ms once after a model change (70 to 80 ms otherwise). TS rebuilt the map on every toggle (its signature hashed the mod list and the startpos reads and the 6 s payload ran on the main thread). Warm does not regress (1.0 s against 1.2 s); hot is 40 ms slower: the answer is now the payload as JSON text (plan about 30 ms to know the cache key, decoration 70 to 80 ms) instead of an object cached in main, and the text travels as a string (the preload parses it); the longest stall stays at 11 ms.

Phases of `esf_map` for combi with all 14 mods (ms): plan 28 to 40, built (reads, payload, PNG encode, image and cache writes) 1,850 to 2,040, decorate 70 to 80 (370 after a model change). The disk cache hit costs the plan plus about 100 ms (zstd, one parse of the payload for the decoration).

## Open-pack read commands (S4b-1)

Windows, 2026-11-29. The benchmark opened the largest stored DB table in `!scm_totn.pack` (3,236 MiB, 10,589 files). The table occupied 34,919 bytes in the pack and the Rust view occupied 1.1 MiB as JSON.

| Request    | TypeScript read and view | Rust open and view |
| ---------- | -----------------------: | -----------------: |
| First open |                    19 ms |      12 ms (6 + 6) |
| Repeat     |                    13 ms |   7–8 ms (3 + 4–5) |

TypeScript JSON serialization took 5 ms per request and parsing the Rust response took 3 ms. These runs used the existing OS file cache. The TypeScript repeat reread the pack, and the Rust repeat reused the reader and parsed table. S4c will compare the wired GUI against the existing retained-view path.

## Staged pack save (S4b-2)

Windows, 2026-11-29. Save As on `!b_mixer.pack` (26.3 MiB, 165 entries) added one file and removed one. The TypeScript index and Rust staging were prepared before timing. The final run took 197 ms for the TypeScript rewrite and 120 ms for the Rust save, including atomic publication. The outputs matched byte-for-byte. This is a single fixture measurement.

## Viewer IPC integration (S4c)

Windows. Five repeats of a 20,000-row synthetic table through `test/backend/viewerPackIpc.node.test.ts` measured a median of 91.2 ms for the retained TypeScript view and 71.6 ms for the Rust request. The test uses the actual main handler and preload, with Node's V8 serialization as a proxy for Electron's process transport. The measurement excludes grid rendering and includes decoding in preload.

## Viewer export and index fidelity (F3)

`WHMM_FIDELITY=1 vitest test/vanillaPackCacheFidelity.node.test.ts` reads the existing WVPI cache under `%APPDATA%\wh3mm` without modifying it. In addition to the full query parity checks, the warm per-operation report compares the viewer's root tree filter and a full `loc` search against the Rust `excludeViewerTables` filter. In a Windows release-addon run over 399,916 files in 271 packs, all compared query results matched. With both readers warm, the root viewer tree took 3 ms in both TypeScript and Rust. The viewer search for `loc` took 126 ms in TypeScript and 68 ms in Rust. Rust timings include the JSON round trip.

The real-addon IPC case in `test/backend/viewerPackIpc.node.test.ts` also checks staged and memory overlays, selected DB/LOC TSV output, exact raw bytes, an unsupported table alongside valid files, invalid output paths, and write failures. Synthetic Rust coverage checks the bounded exact-file selector and per-file skipping for unsupported schema paths.

## DB Clone pack append (S4d-1)

Windows, one isolated append of two generated files to a 26.3 MiB `!b_mixer.pack` with 165 existing entries. The Rust command and TypeScript writer produced identical bytes. The TypeScript rewrite took 221.5 ms and the Rust command took 205.9 ms. The measurement covers pack output only. The historical fixture was `test/dbCloneSave.node.test.ts` at `6410d005`, with `WHMM_FIDELITY=1`.

## DB Clone reverse lookup (S4d-2)

Windows, direct reads of `main_units_tables` in the installed WH3 `db.pack`, querying `land_unit` and returning `unit`. The retained TypeScript index took 178.85 ms to parse the table and build the index. Rust answered the first query in 61.78 ms and the following 15 in a median of 0.26 ms through the addon. All 16 responses matched. The test measures the lookup in isolation from tree construction and vanilla source routing. Run `test/dbCloneReverseRefs.node.test.ts` with `WHMM_FIDELITY=1`.

## DB Clone forward lookup (S4d-3)

Windows, direct reads of `main_units_tables` in the installed WH3 `db.pack`. All 16 `unit` key probes matched, including returned fields and schema references. TypeScript took 189.87 ms to parse and answer all probes. Rust took 60.51 ms through the addon, with 55.57 ms for the first query and a 0.32 ms median for the other 15. The test measures row lookup in isolation from tree construction and vanilla source routing. Run `test/dbCloneForwardRows.node.test.ts` with `WHMM_FIDELITY=1`.

## DB Clone execution inputs (S4d-4)

Windows, direct reads of `main_units_tables` in the installed WH3 `db.pack`. All 2,802 occupied `unit` keys and rows for 16 selected keys matched, including the encoded cells. TypeScript took 192.28 ms to parse and collect both results. Rust took 85.10 ms through the addon. Run `test/dbCloneSourceRows.node.test.ts` with `WHMM_FIDELITY=1`.

## DB Clone execution wiring (S4d-16b)

Windows, installed WH3, `executeDBDuplication` with the same saved tree and selection in three trees: the original TypeScript (`74412197`), the pre-wiring HEAD (`34f4fa43`, many small commands) and the new single `db_clone_execute` call. Opt-in: `WHMM_BENCH=1`, `test/dbCloneExecuteBench.node.test.ts` (case from a parity dump, one process per run). Cold is the first run of a new process (caches already on disk in a temp userData, nothing open in memory); warm is the next three runs of that process. 5 processes per row (5 cold, 15 warm); medians with min to max in ms. Small: `vanilla.effects`, 1 selected node, 3 rows, with localisation. Large: `vanilla.units` direct plus indirect, 600 selected nodes, 1,137 rows in 48 files, with localisation. Pack runs write to a temp data folder of hard links to the vanilla packs, never to the game folder.

| Case, destination | Run  | Original TS            | Pre-wiring HEAD           | New              |
| ----------------- | ---- | ---------------------- | ------------------------- | ---------------- |
| small, memory     | cold | 823 (790 to 872)       | 280 (260 to 282)          | 276 (256 to 328) |
| small, memory     | warm | 166 (145 to 256)       | 59 (56 to 66)             | 19 (16 to 33)    |
| small, pack       | cold | 864 (844 to 940)       | 272 (259 to 290)          | 274 (260 to 284) |
| small, pack       | warm | 172 (160 to 187)       | 60 (58 to 77)             | 22 (20 to 24)    |
| large, memory     | cold | 3,624 (3,475 to 3,951) | 14,281 (14,142 to 15,969) | 862 (838 to 902) |
| large, memory     | warm | 1,543 (1,439 to 1,756) | 13,682 (13,486 to 14,352) | 349 (336 to 406) |
| large, pack       | cold | 3,720 (3,415 to 4,015) | 14,406 (14,263 to 15,189) | 856 (779 to 910) |
| large, pack       | warm | 1,632 (1,489 to 1,796) | 13,978 (13,741 to 14,977) | 336 (310 to 435) |

Backend calls and bytes (per run, from a wrapper around the backend's `command` in the harness): the original makes none; the pre-wiring HEAD makes 63 calls (21 KB sent, 410 KB received) for the small case and 15,474 (6.9 MB sent, 5.4 MB received) for the large one; the new version makes 1 call (1.7 KB and 5.5 KB small; 3.0 MB sent and 2.3 MB received large, memory; 118 bytes received for a pack). Longest event-loop gap during a run, median: small 3 to 4 ms warm and about 80 ms cold (original TS: 33 ms to 697 ms), large 25 ms warm and 92 ms cold (original TS: up to 3.5 s on a pack write, 0 ms warm elsewhere because it runs synchronously between timer ticks). Peak RSS of the process: small 270 MB (original 427 to 507 MB), large 460 to 500 MB (original 1.07 to 1.6 GB).

Measured: the whole `executeDBDuplication` call including the cache preparation in main (loc cache, vanilla index), the argument build (the tree clone happens before the clock starts), the command, and the result rebuild. Not measured: tree building, IPC to the renderer, the dialog. The first version of the new call took 10.4 s warm on the large case; the benchmark showed the cause (a reverse-reference index cache of 16 columns that 600 nodes overflowed) and the numbers above are after the fix, see `docs/NATIVE.md` S4d-16b. An earlier cold run with caches rebuilt in every process (about 8 s for the vanilla pack index) is not representative and was dropped.

## DB Clone tree (S4d-18)

Windows, installed WH3, the reference tree builders `buildDBReferenceTree` and `buildDBIndirectReferences` with the same saved inputs in three trees: the original TypeScript (`74412197`), the intermediate version (`2f6f3b67`: TypeScript tree, many small `db_clone_forward_rows` / `db_clone_reverse_refs` commands) and the new one (`db_clone_tree` / `db_clone_indirect_refs`). Opt-in: `WHMM_BENCH=1`, `test/dbCloneTreeBench.node.test.ts`, one process per case and version; the same file ran in all three trees. One machine, one install; all vanilla DB tables are in `db.pack` (tables won by other vanilla packs were not measured, this install has none). The state of the machine is known only to this extent: every process started with no other node, cargo or rustc process running (checked and logged before each process), the OS file cache was warm, node v24.14.0. Nothing else is claimed about what the machine was doing.

Each version loaded its own addon, set with `WHMM_NATIVE_PATH` and checked from the process report of the running process (path and SHA-256 in every raw file): original `74412197` built in a separate copy (`SHA-256 16748880...`), intermediate `2f6f3b67` built in its own copy (`de186f0f...`), new = the worktree's addon (`0fe0df2d...`). The two old addons were built with `cargo build --release --locked --offline -p whmm-node` and a separate `CARGO_TARGET_DIR` each.

Inputs are saved results of the parity harness (`WHMM_FIDELITY`, `test/dbCloneTreeParity.node.test.ts`), chosen by node count. Every timed sample is compared completely with the dump's result outside the clock; a difference fails the run. Cases:

| Case     | Call                                                                        | Result nodes | Existing tree                       |
| -------- | --------------------------------------------------------------------------- | ------------ | ----------------------------------- |
| small    | `vanilla.building_levels_tables/direct-1895`                                | 51           | none                                |
| medium   | `vanilla.technologies_tables/direct-350`                                    | 2,445        | none                                |
| large    | `vanilla.agent_subtypes_tables/direct-220` (among the largest direct calls) | 19,840       | none                                |
| expand   | `vanilla.main_units_tables/expand-first-child-tree-only`                    | 14,287       | 19,425 nodes, flattened and rebuilt |
| indirect | `vanilla.effects_tables/indirect-first-child-norefs`                        | 8,442 nodes  | none                                |

Cold is the first call of a new process: the clock covers that call only (the build of the result and, in the new version, backend creation, the vanilla index lookup and the command); module imports, the schema load and the copy of the cache files into a temp userData happen before it. Warm is three measured calls after two unmeasured ones in the same process. Six processes per case and version, rotating the order of the versions every round (6 cold and 18 warm samples per cell, garbage collection before every sample). Medians in ms with min to max:

| Case     | Run  | Original TS            | Intermediate           | New                 |
| -------- | ---- | ---------------------- | ---------------------- | ------------------- |
| small    | cold | 2,993 (2,726 to 3,232) | 274 (257 to 300)       | 265 (248 to 301)    |
| small    | warm | 403 (373 to 451)       | 30.9 (29.4 to 35.0)    | 8.5 (7.8 to 10.9)   |
| medium   | cold | 2,901 (2,805 to 3,031) | 308 (290 to 335)       | 292 (283 to 313)    |
| medium   | warm | 496 (462 to 576)       | 50.8 (47.9 to 55.6)    | 21.2 (20.0 to 28.9) |
| large    | cold | 6,197 (6,128 to 6,335) | 2,299 (2,161 to 2,393) | 693 (663 to 754)    |
| large    | warm | 2,681 (2,562 to 2,841) | 2,057 (1,904 to 2,451) | 387 (373 to 488)    |
| expand   | cold | 5,906 (5,717 to 6,442) | 2,147 (1,955 to 2,255) | 684 (676 to 718)    |
| expand   | warm | 2,421 (2,296 to 2,748) | 1,856 (1,683 to 2,271) | 412 (392 to 493)    |
| indirect | cold | 1,873 (1,813 to 2,069) | 123 (116 to 158)       | 160 (155 to 181)    |
| indirect | warm | 65.0 (55.0 to 80.8)    | 28.4 (26.6 to 44.5)    | 39.9 (36.0 to 53.0) |

**Slower than an older version.** The indirect case is slower in the new version than in the intermediate one, warm and cold. The user accepted this on 2026-12-01. No renderer code was found that calls `buildDBIndirectReferences` (only the preload method and the main handler); tree building does its own indirect search inside Rust. A repeat in a new folder (8 processes per version, rotating order, 10 warm calls each, 80 warm samples per version) confirmed it: warm median 29.3 ms (26.9 to 46.1) intermediate, 40.7 ms (35.5 to 61.2) new, 62.6 ms (47.5 to 91.9) original; cold 125 ms intermediate, 160 ms new. A probe in separate processes (a throwaway file that wraps the backend's `command`, 40 warm calls per version) measured: the intermediate version's single `db_clone_reverse_refs` call takes a median of 15.7 ms wall for a 756 KB result, 28.6 ms for the whole call, so about 13 ms is outside the command, of which about 2.3 ms is parsing the reply; the rest was not broken down. The new `db_clone_indirect_refs` call takes 32.6 ms wall for a 2.0 MB result; outside it, parsing the reply took 4.3 ms and rebuilding the nodes 0.3 ms (39.2 ms for the whole call). So the new command takes about 17 ms longer than the reverse lookup in the intermediate version. What inside the new command takes the time (building the nodes, serialising 2.0 MB, handing the string to JavaScript) was not measured, so the cause is not known. For the other four cases the MEDIANS of the new version are faster than both older versions, warm and cold; the cold ranges of small and medium overlap with the intermediate version's.

Longest main-thread stall, median over the processes, ms. Cold: a 10 ms timer in the cold call itself, without the counting wrapper. Warm: a 2 ms timer in two untimed calls that also run the counting wrapper (`Buffer.byteLength` on the arguments and the reply, up to about 4 MB), which adds main-thread time, so the warm numbers include it. The method sees timer gaps: a deliberate 60 ms synchronous block in every process was read as 58.2 to 74.5 ms, so differences smaller than that spread (about 16 ms) cannot be told apart from measurement noise (no cause for the spread was measured). That includes the small and medium warm differences and the cold expansion difference:

| Case     | Original cold / warm | Intermediate cold / warm | New cold / warm |
| -------- | -------------------- | ------------------------ | --------------- |
| small    | 838 / 398            | 13.6 / 0.5               | 8.4 / 6.0       |
| medium   | 1,036 / 515          | 12.5 / 4.3               | 9.1 / 13.3      |
| large    | 3,837 / 2,613        | 15.4 / 22.8              | 13.9 / 22.9     |
| expand   | 3,423 / 2,447        | 14.1 / 23.5              | 21.7 / 42.1     |
| indirect | 234 / 60.0           | 15.1 / 19.8              | 9.9 / 14.6      |

The original runs the tree on the main thread (a stall of about the length of the call). Every stall of the new version whose median is longer than the intermediate version's: warm small 0.5 to 6.0 ms, warm medium 4.3 to 13.3 ms, warm large 22.8 to 22.9 ms, warm expansion 23.5 to 42.1 ms, and cold expansion 14.1 to 21.7 ms; all the other stalls are shorter or equal in the new version (cold small, medium, large and indirect, warm indirect). Several of these differences are inside the noise described above. The user accepted these stalls on 2026-12-01. The costs measured on the JavaScript side of the new call are flattening the existing tree, `JSON.stringify` of the arguments, parsing the reply and rebuilding the tree (below); what else the main thread does during a new-version call was not measured.

Backend calls and bytes per call (counted in separate untimed calls with a wrapper around the backend's `command`): the original makes none; the intermediate makes 83 / 102 / 3,980 / 4,052 / 1 calls (small / medium / large / expand / indirect) with 29 KB / 35 KB / 1.39 MB / 1.42 MB / 0.3 KB sent and 6.7 KB / 164 KB / 2.26 MB / 4.41 MB / 756 KB received; the new version makes 1 call in every case, with 0.5 KB / 0.5 KB / 0.5 KB / 4.03 MB / 0.5 KB sent and 10.3 KB / 481 KB / 4.11 MB / 2.90 MB / 2.01 MB received. Peak RSS of the process (median): large 1.40 GB original, 686 MB intermediate, 706 MB new.

Index lookup, `getVanillaPackIndexFile` in the new version, 5 processes: 38.9 ms cold (35.8 to 47.0, loaded from disk), 0.6 ms warm (0.5 to 0.8, 25 calls). Argument build and result rebuild (`WHMM_BENCH_MODE=split`, 5 processes, 10 warm repeats each, medians of the warm repeats): flattening the 19,425 node existing tree 2.6 ms, `JSON.stringify` of the arguments (4.0 MB) 8.6 ms; parsing the result string 1.3 ms (medium, 481 KB), 11.8 ms (large, 4.1 MB), 7.0 ms (expand, 2.9 MB); `rebuildDBCloneTree` 0.6 ms (medium), 3.3 ms (large), 1.5 ms (expand). Without an existing tree the argument build costs about 0.1 ms.

Not measured: IPC to the renderer, the dialog, tables won by other vanilla packs, and the time spent inside the Rust command. Raw files: one JSON per process under `%TEMP%\b1b2\bench\` (`round0` to `round5`, `index`, `split`, `rep-indirect1`, `probe2`). Run one process with `WHMM_BENCH=1 WHMM_BENCH_VERSION=<name> WHMM_BENCH_CASE=small|medium|large|expand|indirect WHMM_BENCH_OUT=<file.json> WHMM_NATIVE_PATH=<addon> WHMM_BENCH_DUMPS=<parity dump folder>`, with `WHMM_BENCH_MODE=index` or `split` (new version only) for the other two measurements; `WHMM_BENCH_WARMUPS` and `WHMM_BENCH_WARM` set the warm-up and warm counts. The old trees need the file copied into their `test` folder and their own addon (built in a separate copy with its own `CARGO_TARGET_DIR`).

**Index fix (2b-2).** The vanilla index fix (`b74ccb5c`) was checked against `e0a4dd4c` for identical results (`docs/NATIVE.md`, "Index confirmation (index fix 2b-2)") but was not benchmarked: the wait for the index save after an update, failed saves and the warm paths have no measurements. The results above describe the versions measured then, including the old names (`getVanillaPackIndexFile`, `prepareBackendBuildInputs`).

## Mod scan (C2)

Windows, 2026-12-01. Node v24.14.0, Vitest 4.1.11, rustc 1.100.0; the backend pool has 8 threads (`default_threads`). `getMods` for WH3 with 650 mods (4 modding, 268 data, 378 Workshop, no custom folders). **These are not cold-disk results**: the Windows file cache was warm. The reference is a copy of commit `1abdd15f` (the TypeScript scan) with its own C1 addon; the new tree has the Rust `mod_scan` command. Rome 2 (15 mods, one Workshop mod) was not benchmarked.

Method: one Vitest process is one measured process. The first `getMods` call is timed (in the new tree it includes loading the addon and creating the Rust backend), then one uncounted warm-up call, then 20 repeat calls. The two trees alternate (reference, new, new, reference, ...), 7 processes per tree and kind. Nothing wraps the timed calls except a silenced `console.log` and a counter on the Steam-root lookup, the same on both sides; the legacy conversion and the network are stubbed. `full` uses the real Steam subscription source. `scan` replaces the Steam root with a generated one covering every Workshop ID (a mocked `getSteamInstallPathFromMain`), which leaves one lookup and no production change. Every full scan makes exactly one lookup, because every Workshop mod has a saved subscription time; the lookup alone took about 2 ms. A separate untimed call confirmed the scanner: the new tree ran `mod_scan` once (`supported`) with no Node read of the data or Workshop root, and the reference read both roots and never called `mod_scan`. Stalls: `monitorEventLoopDelay` (1 ms resolution) in separate `stall` processes, for the first call and across the 20 repeats; the longest delay is reported.

The first version of the Rust scan listed and stat-ed every folder one after another. Its repeat calls were slower than the TypeScript scan. Median over 7 processes (min to max), ms:

|                                          | Reference           | New, sequential Rust scan | New, ordered parallel scan | Reference, same session as the parallel run |
| ---------------------------------------- | ------------------- | ------------------------- | -------------------------- | ------------------------------------------- |
| Full, first call                         | 77.9 (72.9 to 84.7) | 91.7 (88.0 to 118.4)      | 64.2 (59.0 to 76.1)        | 93.4 (78.0 to 124.6)                        |
| Full, repeat (median of process medians) | 53.9 (49.0 to 64.7) | 73.4 (69.5 to 76.1)       | 46.0 (42.9 to 54.0)        | 58.0 (50.3 to 64.7)                         |
| Scan, first call                         | 83.5 (68.7 to 98.6) | 89.7 (82.3 to 125.9)      | 62.4 (61.2 to 76.3)        | 73.8 (65.6 to 87.5)                         |
| Scan, repeat                             | 52.3 (48.6 to 66.1) | 75.9 (66.5 to 95.8)       | 47.3 (46.2 to 50.4)        | 59.2 (49.2 to 73.6)                         |
| Longest stall, first call                | 10.4 (9.4 to 15.3)  | 28.5 (15.5 to 30.8)       | 10.6 (8.9 to 14.3)         | 11.1 (9.1 to 14.0)                          |
| Longest stall, repeats                   | 10.9 (9.2 to 13.5)  | 29.4 (25.4 to 33.9)       | 13.7 (12.4 to 14.9)        | 14.6 (10.6 to 18.8)                         |

The reference was slower in the second session than in the first (58.0 against 53.9 ms for repeat full calls); no cause was measured, so each new column should be compared with the reference of its own session. In the second session the new repeat calls are not slower than the reference's: the medians are 12 ms lower for both full and scan time, though the ranges of the process medians overlap (full 42.9 to 54.0 against 50.3 to 64.7; scan 46.2 to 50.4 against 49.2 to 73.6). These are single runs of each version; no further session was run.

Where the time went in the sequential version (separate untimed runs, 3 processes per tree): the `mod_scan` command took 41.5, 37.9 and 43.5 ms per call, of about 73 to 76 ms for the whole call; the TypeScript side then made 521 `access` calls. A standalone Rust probe (std and rayon only, read-only on the same folders, 15 repeats, medians; the saved output is `probe\\probe-output.txt`, and an earlier run gave the same picture within about 10%) timed the same calls: listing the data and modding folders 0.34 and 0.03 ms; `symlink_metadata` of the 272 data and modding packs 7.8 ms sequential and 2.2 ms ordered parallel; listing the Workshop root 0.23 ms; the 378 Workshop folders (stat, listing and pack stat) 31.3 ms sequential and 7.9 ms parallel (stat alone 7.5 and 2.4, listing alone 10.6 and 3.0, pack stat alone 8.3 and 2.4); the full sequence 33.7 ms sequential and 10.5 ms parallel, with identical results in the same order. After the change the `mod_scan` command took 11.6, 12.2 and 12.4 ms per call.

The stall: the build of the 650 mods started all of them in one run of microtasks right after the command returned. A `setImmediate` sampler (diagnostic runs only) saw main-thread gaps of 28 to 35 ms starting at the end of the command, and the fs call timestamps showed 272 and then 249 `access` calls issued in two bursts. `JSON.parse` of the 207 KB reply took 0.7 to 1.0 ms. The `monitorEventLoopDelay` numbers also include idle waiting while the command runs (its 1 ms timer fires in steps of about 15 ms then, seen as gaps of 15 to 16 ms), which is a measurement artifact and not a blocked thread. With only the Rust change the stall stayed at 28 to 31 ms (3 processes). Building the mods in the groups `1abdd15f` used (modding, data, Workshop, each custom folder) brought it to 11 to 23 ms (3 processes), and the formal result above (10.6 and 13.7 ms) matches the reference's. With the setImmediate sampler in diagnostic runs, the longest block was 8.6 to 13.2 ms in the new tree and 8.4 to 9.9 ms in the reference.

Not measured: cold disk, a Workshop folder without a pack, custom folders, Rome 2 timing, other machines, and the time inside Rust beyond the command's wall time. Raw files: one JSON per process under `C:\Users\tilic\AppData\Local\Temp\whmm-c2-part2\bench\` (`raw` for the sequential version and its diagnostics, `raw-p3x` and `raw-p3y` for the two exploratory runs described above, `raw-p3` for the final run); the scripts are `bench-stats.py`, `bench-stats-p3.py`, `diag-stats.py` and the `bench*.ps1` and `bench-loop*.sh` runners next to them. The standalone probe and its output (`probe-output.txt`) are in `probe\`.

## S6-3 Workshop staging

Paired Windows runs compared the release addon with the Node staging path from `0b385851`. The 300 MiB copy fixtures matched in SHA-256, mtime, and normalized manifest contents. The cold source was prepared with unbuffered I/O, and the warm source was read before timing. The 400-mod runs reused all staged outputs.

| Workload                           | Pairs | Node median | Rust median | Median paired Rust minus Node |
| ---------------------------------- | ----: | ----------: | ----------: | ----------------------------: |
| Cold copy                          |     8 |    1,284 ms |    1,298 ms |                         +2 ms |
| Warm copy                          |     8 |    2,532 ms |    1,752 ms |                       −522 ms |
| Unchanged plan                     |    16 |       86 ms |      141 ms |                        +50 ms |
| Unchanged staging with checkpoints |    16 |     20.27 s |     29.82 s |                       +9.77 s |

Rust took longer in every unchanged pair. The user accepted the regression and approved continuing to S6-4.

## S7-6 launch flows

Information only; performance was not a goal. One Windows machine, release addon, a real temp cache and temp output folders, read-only corpus packs (folder listings before and after were equal). Both engines ran in one Vitest process (`WHMM_FLOW_CORPUS=1 WHMM_FLOW_BENCH=1 WHMM_FLOW_BENCH_CASE=<case>`, `test/helpers/flowParity/benchmark.ts`): TypeScript is the launch harness over `executeFlowsForPack` with a v16 cache, Rust is `flowsNative.runLaunchFlows`. "Stall" is the longest timer delay in the main thread (5 ms timer) during the run. Peak RSS is process-wide and includes memory the other engine left behind, so read it as indicative only. The vanilla caches were prepared before measuring.

**corpus-garrison-with-unit-mods** (one flow mod, cacheable):

| Run                                                                                     | TS time | Rust time | TS stall | Rust stall | TS peak RSS | Rust peak RSS |
| --------------------------------------------------------------------------------------- | ------: | --------: | -------: | ---------: | ----------: | ------------: |
| Cold                                                                                    |  806 ms |  4,280 ms |   632 ms |      16 ms |   1,901 MiB |     3,455 MiB |
| Warm, cache hit                                                                         |    2 ms |    100 ms |     0 ms |      16 ms |   1,925 MiB |     1,953 MiB |
| Warm, cache miss                                                                        |  751 ms |  4,203 ms |   650 ms |      16 ms |   1,959 MiB |     3,380 MiB |
| Manual run, largest corpus flow (`bjg_garrison_compat_generator`, 209,246 stored bytes) |  568 ms |    991 ms |   517 ms |      17 ms |   2,225 MiB |     2,110 MiB |

**corpus-all-seven-launch** (seven flow mods; one flow has errors, so neither engine stores a cache entry and every repeat is a full run):

| Run                             | TS time | Rust time | TS stall | Rust stall | TS peak RSS | Rust peak RSS |
| ------------------------------- | ------: | --------: | -------: | ---------: | ----------: | ------------: |
| Cold                            |  21.1 s |    28.8 s | 5,864 ms |     295 ms |   2,656 MiB |     4,039 MiB |
| Repeat 1 (no cache entry)       |  21.0 s |    28.4 s | 5,822 ms |     161 ms |   1,483 MiB |     2,936 MiB |
| Repeat 2 (changed options)      |  20.9 s |    28.2 s | 5,767 ms |      19 ms |   1,479 MiB |     2,941 MiB |
| Manual run, largest corpus flow |  462 ms |    963 ms |   412 ms |      16 ms |   1,531 MiB |     1,781 MiB |

Rust is slower in wall time (about 1.4x on the seven-mod launch, about 5x on the single small one, where the fixed cost is dominant) and uses more memory, but the main thread no longer stalls (TS blocks it for 0.4 to 5.9 s). Outputs matched by name between engines in every run.

## S8-3 native patch preparation

Windows with the release addon loaded, 2026-12-06. Each engine and input ran in
its own Vitest process with one warmup and seven measured preparations. Each
preparation indexed the listed packs, merged a two-row contribution, and built
one plan against a temporary target file. The contribution was stored in a
temporary pack for both engines. The corpus run also indexed the installed
`target_test_flow.pack` in place. The docs run used the template from
`docs/examples/target-unit-sets` in its temporary pack.

| Input                                            | Engine     | Median prepare (ms) | Max main-thread timer gap (ms) | Peak process RSS (MiB) |
| ------------------------------------------------ | ---------- | ------------------: | -----------------------------: | ---------------------: |
| `target_test_flow.pack` and two-row contribution | TypeScript |                49.3 |                           72.9 |                  674.9 |
| `target_test_flow.pack` and two-row contribution | Rust       |                53.7 |                           16.1 |                  292.7 |
| Docs template and two-row contribution           | TypeScript |                45.1 |                           62.1 |                  674.3 |
| Docs template and two-row contribution           | Rust       |                55.2 |                           16.1 |                  293.9 |

Timer gaps come from a 1 ms polling interval and include Windows timer
scheduling. Peak RSS includes the Vitest worker and fixture setup. These are
prepare-only measurements. They exclude launch flow execution, staging, helper
activation and Steam.

## S9 cache ownership

Windows release-addon measurements with temporary `userData`. Values are medians, in milliseconds for wall time and maximum main-thread gap, and decimal MB for peak RSS. Cold means an empty application cache. These runs did not flush the Windows file cache. Each row uses separate benchmark processes. WVPI uses separate TypeScript and Rust harness runs, so its timings include their respective adapter and setup costs. The other rows compare alternating processes, five samples per engine for WDBC and WLCC and three for WVFC and mod metadata.

| Path                         | TypeScript wall / gap / RSS | Rust wall / gap / RSS |
| ---------------------------- | --------------------------: | --------------------: |
| WVPI cold                    |         7,092 / 1,512 / 752 |      1,712 / 22 / 268 |
| WVPI warm                    |             34.6 / 14 / 608 |        32.2 / 22 / 57 |
| WDBC cold                    |           1,813 / 228 / 521 |      1,652 / 12 / 533 |
| WDBC warm                    |             11.2 / 0* / 228 |       18.7 / 10 / 186 |
| WLCC cold                    |            1,164 / 51 / 300 |      1,096 / 10 / 303 |
| WLCC warm                    |             65.1 / 0* / 127 |       28.7 / 10 / 120 |
| WVFC cold host warm-up       |           6,346 / 414 / 444 |        392 / 12 / 314 |
| WVFC full-cache hit          |              141 / 15 / 428 |         64 / 10 / 209 |
| WVFC startup reads and flush |               71 / 36 / 190 |         68 / 20 / 179 |
| Header scan cold             |           1,977 / 410 / 283 |        714 / 16 / 261 |
| Header scan warm             |             35.8 / 17 / 284 |       14.0 / 17 / 246 |
| Customizable scan cold       |             742 / 138 / 294 |      1,082 / 16 / 269 |
| Customizable scan warm       |             41.9 / 17 / 258 |       13.4 / 17 / 248 |

\* Zero means the gap sampler did not observe a turn during the measured operation. The mod metadata harness reports the event-loop monitor maximum. The harnesses use different timing scopes, so compare implementations within each row.

The user accepted the warm WDBC increase of about 8 ms and the cold customizable scan increase of 46%. The customizable corpus contains 537 WH3 data packs with indexes that the TypeScript baseline can read. The WVFC runs matched compressed and decoded bytes across both implementations on the 271-pack manifest and three-pack startup subset. WH3AssetHost loaded the temporary Rust-written 271-pack WVFC. Installed-game header parity also matched all 271 manifest packs.

Harnesses are `test/profiling/step4NativeWvpiBench.cjs`, `test/profiling/step4CacheBenchRunner.cjs`, `test/profiling/step4CacheBench.node.test.ts`, and `test/backend/packMetadataBenchmark.node.test.ts`. The latter two have their own opt-in environment variables. The WDBC measurements precede the per-hit `db.pack` stamp recheck in `aceb101e`; the installed-data parity run after that change passed separately.

## S10 compact GUI pack index

Windows, installed WH3 packs, median of seven runs. The Rust adapter timing includes opening the reader, sending compact metadata through N-API, and reconstructing the JavaScript entries.

| Pack              | TypeScript index | Rust compact adapter |
| ----------------- | ---------------: | -------------------: |
| `audio_en.pack`   |          61.9 ms |              95.9 ms |
| `audio_base.pack` |          49.5 ms |              79.1 ms |

The user accepted these measured costs for the addon-on bulk-index cutover. These timings cover index materialization in isolation.

## S11 mod file actions and watchers

Windows measurements from `test/s11Benchmark.node.test.ts` (`WHMM_BENCH=s11`).
Copy and fake-update runs used release addons. Watcher runs used fast-dev builds.
Times are medians in milliseconds unless marked as minima.

| Case                                        | TypeScript | Rust core | App adapter or Rust file action |
| ------------------------------------------- | ---------: | --------: | ------------------------------: |
| Copy one 300 MiB pack, fresh / overwrite    |  163 / 256 |           |                       160 / 259 |
| Copy 50 packs, fresh / overwrite            |  104 / 109 |           |                        97 / 108 |
| Fake update of 300 MiB, minimum             |       1920 |           |                            1926 |
| Watcher ready, 400 packs in 400 folders     |        414 |       141 |                             131 |
| Pack add, measured from end of copy         |       2038 |      2052 |                            2098 |
| Pack change, measured from end of copy      |       2026 |      2072 |                            2178 |
| Pack replacement, measured from rename      |       2121 |      2139 |                            2145 |
| Pack unlink, measured from delete           |        104 |       115 |                             103 |
| Six watchers, CPU time over 60 s idle       |         78 |         0 |                               0 |
| Open game log tail, CPU time over 60 s idle |         78 |           |                               0 |

Copy times varied with disk state in both modes. The fake-update pooled medians
were 3292 ms for TypeScript and 6408 ms for Rust during noisy disk runs. Rust
retains the durable sync introduced in C6b, and S11 changes only the replacement
and cleanup operations. Watcher latency includes the two-second settling window
for writes and stayed within the observed run-to-run spread.

## S15: WH3AssetHost serve mode

Windows, real `tools/WH3AssetHost/WH3AssetHost.exe` (host build 9e57c82a), release addon `517965356c32`. A temporary Vitest harness drove `createWh3AssetHostClient` with the addon on (native adapter) and with `WHMM_ASSET_HOST_RUNNER=node`, 5 full cycles per client, each spawning a fresh host. Inputs as the S15-A baseline: 271 vanilla packs in manifest order, a temp copy of `vanilla-pack-files-cache.bin`, `emp_ch_karl.variantmeshdefinition`, a new temp output root per run, `exportAnimations` with the first 20 `humanoid01\unarmed` clips. Medians in ms, `native / node`. The S15-A baseline is Node's `WHMM_NATIVE=off` / addon-on columns (both were the Node client). Run 1 alternated native then node per cycle right after the live checks; run 2 alternated the order per cycle and ran alone. The machine was noisier than during S15-A (`exportModel` ranged 0.9 to 4.8 s in both clients), so differences under about 50 ms are within noise.

| Step                        | S15-A baseline (off / on) | Run 1           | Run 2           |
| --------------------------- | ------------------------- | --------------- | --------------- |
| start + hello               | 323.0 / 330.0             | 566.1 / 539.1   | 455.5 / 441.8   |
| initialize                  | 303.8 / 311.5             | 382.3 / 369.4   | 362.0 / 315.3   |
| getAnimationCatalog         | 2267.1 / 2224.9           | 2726.9 / 2985.3 | 2458.6 / 2530.7 |
| exportModel                 | 917.6 / 919.5             | 2577.2 / 1988.7 | 987.3 / 1043.3  |
| exportAnimations (20 clips) | 628.3 / 624.9             | 826.0 / 846.0   | 652.9 / 646.9   |
| dispose call (sync)         | 0.4 / 0.3                 | 0.6 / 0.4       | 0.5 / 0.4       |
| dispose until child gone    | 97.4 / 86.4               | 0.7 / 0.5       | 0.6 / 0.5       |

`dispose until child gone` is not comparable with the baseline: S15-A waited for Node's `exit` event, this harness polls `process.kill(pid, 0)`. Both clients are below 2 ms in S15-3.

Results for the live checks (identical result JSON and SHA-256 of every output file between the clients, no differences) are in `s15/live-summary.md` of the migration notes.

### Overhead follow-up (hello and initialize)

Same host and inputs. Per client: start, hello, 200 sequential `hello()` round trips, then 10 `initialize` calls with the 271 packs in the same session (the host allows re-initialize). 3 rounds, client order alternated, so 600 hello and 30 initialize samples per client. Raw data: `s15/live-overhead.json`.

| ms | native median (p10 / p90) | Node median (p10 / p90) | native - Node median |
|---|---|---|---|
| hello | 0.254 (0.227 / 0.315) | 0.229 (0.184 / 0.311) | +0.025 |
| initialize | 287.4 (239.9 / 441.6) | 281.5 (239.4 / 438.0) | +5.9 |

The napi/pipe round trip costs about 0.03 ms more than the Node pipe, far below the 2 ms threshold, so no further breakdown was needed. Initialize is +6 ms at the median with identical p10, which is inside its spread; the earlier +13 and +47 ms were noise. The host's own initialize time dominates.

## S16: WH3AssetHost IPC manager

Windows, real `tools/WH3AssetHost/WH3AssetHost.exe` (host build 9e57c82a), release addon `19ea47c9e842` (S16-3b later rebuilt it as `3bc6b8b06dd6` for the painter case-only slot dedupe; the numbers below were taken with `19ea47c9e842`). A temporary Vitest harness drove the real `wh3AssetHostIpc` handlers and the `asset://model-preview` protocol with Electron mocked, with the addon on (Rust manager) and with `WHMM_ASSET_HOST_RUNNER=node` (Node client), 6 fresh runs per mode (a new module load and host each), alternating native and node. Inputs as `s16/bench-ts-9783f536.md`: 271 vanilla packs from the game `data` folder, `emp_ch_karl.variantmeshdefinition`, a 4-item batch, the 1-texture 4096x2048 painter export and 20 animation clips; the harness is kept in the migration notes (`s16/live/`). Medians in ms, `native / node`; the S16-A baseline is Node at 9783f536 (5 runs, earlier session).

| Step                         | S16-A baseline | S16 native / node |
| ---------------------------- | -------------- | ----------------- |
| start                        | 338.9          | 400.8 / 349.4     |
| first export (with prepare)  | 1654.8         | 10698.5 / 12277.9 |
| warm export                  | 222.8          | 383.4 / 265.5     |
| animation catalog            | 2082.4         | 2871.2 / 2698.2   |
| animations export            | n/a            | 839.2 / 750.0     |
| batch of 4                   | 1512.6         | 1950.8 / 3135.3   |
| preview reads, 11 files      | 321.6          | 485.6 / 596.2     |
| preview read, GLB only       | 5.1            | 3.3 / 3.5         |
| release                      | 24.5           | 18.2 / 21.9       |
| painter export               | 2005.0         | 1747.6 / 1761.1   |
| painter open                 | 5.7            | 4.9 / 12.9        |
| stop call (sync part)        | 1.1            | 1.4 / 1.7         |
| stop until child exit        | 1.3            | 2.8 / 2.9         |

The machine was far noisier than during S16-A. The host-side time dominates the long steps and varies by seconds between runs of the same mode (first-export `prepareHostMs` 1.8 to 15.9 s against 0.4 s in S16-A, batch `hostExportMs` 1.2 to 28 s, falling to 3 to 8 s in the last two runs once the pack files were in the file cache), so differences below about 300 ms on those steps are noise. Outputs were identical across modes (see `s16/live-results.md`). The Rust manager is not slower than Node on the preview, release, painter and stop steps. Native was slower in the median for start (+51 ms), warm export (+118), catalog (+173) and animations export (+89; native 757 to 1087, node 667 to 967 across the 6 runs). The ranges overlap on start, warm export and catalog; animations was the only step where native was above node in most runs.

## S17: Visuals session and Unit Viewer preview helpers

Windows, installed WH3 and the 14 profiling mods. The S17 harness drove the real IPC handlers and DDS protocol callback with Electron mocked, temp `userData`, and the release addon (`609E3E52815E25B2DB4618CB7B23DCE070DF37B47C1BD95038D6A220888A6FE0`). Five runs per row used fresh module graphs and the same inputs as S17-A at `1736003b`; the recursive extract was Karl Franz (24 files, 36,048,716 bytes, 4 skipped), the DDS was the 512×256 Karl body preview, and the UV inputs were the Karl VMD, animation table, skeleton and faction-mask bindings. Values are handler-level medians in ms.

| Step | Node S17-A median / max | Rust S17 median / max |
|---|---:|---:|
| cold session open | 1,374.9 / 1,609.5 | 1,269.0 / 1,408.4 |
| cold search `karl` first | 510.0 / 852.5 | 223.9 / 242.7 |
| warm session open | 381.0 / 412.3 | 429.0 / 457.5 (remeasure 409.9 / 488.6) |
| warm search `karl` first | 76.3 / 89.4 | 3.8 / 3.9 |
| hot search `karl` again | 73.0 / 86.5 | 3.3 / 4.3 |
| read VMD | 334.8 / 374.7 | 73.3 / 75.0 |
| VMD catalog | 77.9 / 121.9 | 0.9 / 1.0 |
| VMD catalog hot | 0.0 / 0.1 | 0.1 / 0.1 |
| recursive extract | 2,160.5 / 2,270.8 | 164.9 / 169.7 |
| DDS hover cold | 149.6 / 221.6 | 28.1 / 36.0 |
| DDS hover warm | 0.4 / 0.5 | 0.7 / 1.5 |
| UV VMD catalog | 186.4 / 205.2 | 40.9 / 42.9 |
| UV bin clips | 836.2 / 1,149.1 | 111.6 / 116.3 |
| UV skeleton tech fallback | 175.6 / 233.6 | 5.6 / 6.1 |
| UV existing skeleton | 494.1 / 547.1 | 1.1 / 1.6 |
| UV faction-mask bindings | 1,572.8 / 1,887.7 | 17.3 / 18.2 |
| UV catalog (context only) | 76.6 / 91.1 | 109.3 / 119.8 (not remeasured) |

The warm-open remeasurement used five fresh module graphs with the warmed disk cache and had a 409.9 ms median / 488.6 ms max (runs 488.6, 443.2, 403.5, 409.9, 409.2 ms). The user accepted this per-request regression. The combined warm open plus first search was 432.8 ms Rust versus 457.3 ms Node; after remeasurement it was 413.7 ms. The `getUnitViewerCatalog` context-only row was not remeasured because it is outside this slice's benchmark scope. `populate_uv_catalog` was a one-run, out-of-scope setup measurement in S17-A and is omitted from the comparison table.

The live handler run passed: search returned 201 results, VMD read/catalog succeeded, recursive extract matched the expected count/bytes/skips, DDS decoded to 512×256 RGBA pixels, all four UV helpers succeeded, the third session evicted the first, and a wh2→wh3 handler game switch expired the old session. The DDS PNG bytes differ from TypeScript while decoded pixels match. Two separate real-data Rust dumps had matching payload hashes and zero unexpected or missing records; the section counts and parity are recorded in the S17 section of `docs/NATIVE.md`. Raw Windows temp reports were `%TEMP%\s17-3\rust-final.json` and `%TEMP%\s17-3\warm-remeasure.json` during the run.

## S18: Unit Viewer asset protocol and image cache

Windows, installed WH3, the 14 profiling mods, Node 24.14.0, K: game drive, OS file cache warm. The harness drove the real IPC handlers and the real `registerAssetProtocol` with `protocol.handle` captured (Electron mocked, temp `userData` seeded with the vanilla caches, an untimed primer catalog build for the model cache) and the release addon (`A05DBB745387E907A974B7FFD58A13259C5E04A6D9B73C638D276DEEE6A50C89`). 5 runs per row, each on a fresh module graph; a cold row uses a fresh catalog session. Node numbers are the S18-A baseline at `0ae0f26d` (`bench-ts-0ae0f26d`, same method). Inputs: 4,568 units, roster = the largest group (470 card paths, 395 resolve), the first 200 roster paths as icon URLs (147 hit, 53 miss), 50 faction mask paths (44 hit, 6 miss). The mask set was rebuilt by walking the sorted variant mesh roots until 53 distinct mask paths were found, so it is not the exact S18-A set (43 hit, 7 miss, which included the literal `mask_path`). Bursts fire all requests at once.

| Step | Node S18-A median / max (ms) | Rust S18 median / max (ms) |
|---|---:|---:|
| catalog + session open, first | 189.0 / 207.8 | 156.8 / 175.0 |
| catalog + session open, second | 46.1 / 68.7 | 42.4 / 44.2 |
| details Karl Franz (cold session) | 239.5 / 273.5 | 60.2 / 82.5 |
| details longbeards | 67.0 / 112.0 | 2.3 / 2.5 |
| details hef spearmen | 61.0 / 64.0 | 2.0 / 2.2 |
| details orc boyz | 8.7 / 9.4 | 1.7 / 2.0 |
| details chaos warriors | 59.5 / 69.0 | 1.8 / 2.0 |
| prewarm roster (470 paths), cold | 373 / 574 | 101.9 / 135.0 |
| prewarm roster, warm | 63 / 84 | 5.4 / 5.5 |
| 200 icon requests, cold, total | 29,310 / 30,363 | 132.4 / 143.5 |
| 200 icon requests, cold, per request | 146.6 | 0.7 |
| 200 icon requests, cold, median latency | 23,850 | 118.4 / 128.9 |
| 200 icon requests, warm, total | 5,137 / 5,539 | 21.0 / 25.5 |
| 200 icon requests, warm, per request | 25.7 | 0.1 |
| 200 icon requests, warm, median latency | 14.5 | 11.8 / 14.2 |
| 50 DDS mask requests, cold, total | 8,886 / 9,195 | 458.9 / 473.5 |
| 50 DDS mask requests, cold, per request | 178 | 9.2 |
| 50 DDS mask requests, warm, total | 5,493 / 5,680 | 418.1 / 452.1 |
| 50 DDS mask requests, warm, per request | 110 | 8.4 |

No row is slower. The warm icon burst is cheap because the 53 misses no longer walk every pack through a pack read; a DDS mask still pays a DDS to PNG encode on every hit (warm 8.4 ms per request against 110 on Node).

Live handler run (same harness, one fresh graph): catalog 4,568 units in 35 groups; Karl Franz details gave 7 icons, all served 200; the roster prewarm resolved 395 of 470; the 200-icon burst gave 147 x 200 and 53 x 404 and the 50-mask burst 44 x 200 and 6 x 404, every 200 with `image/png` and `public, max-age=31536000, immutable`, every PNG mask decoding at its DDS header's size; 16 distinct large DDS files (144.7 MB stored, past the 64 MiB cap) were served 200 and the oldest two and newest two re-requested still answered 200 (eviction is not observable through the addon; the Rust tests assert it); a third catalog expired the first session (protocol 404, details and prewarm `Unit Viewer session expired`) while the second and third answered; a same-game and same-folder `setCurrentGame` kept the session (200), switching to rome2 expired it (404 and the expired strings) and stayed expired after switching back, and a new catalog worked.

## S20: Workshop optimizer and cache

Windows, Node 24.14.0, release addon SHA-256 `292ba0a0545e45fb64fb8eb61f2f29b8f3fd3d1eb0ac9cc7f4f531750cc24af9`, WH3AssetHost `0.6.0+9e57c82ac81b` (`output=57 scan=2 check=2`). The S20-A TypeScript baseline is at `8c182c1a` and uses the same machine and real game/Workshop data. The Rust harness used the in-process `NativeBackend` command API. Rust timings are from five warm requests in one Windows Node process and include the backend command and addon boundary. The TypeScript reference numbers are the five-warm-run medians from the baseline document.

| Measurement | TypeScript S20-A | Rust S20-3 | Scope |
|---|---:|---:|---|
| Game identity | 15.0 ms | 6.10 ms | 271 vanilla packs, digest matched `c01437b61f5e3e371982a7c770989b8e` |
| Optimizable-pack inspection | 198.6 ms | 71.56 ms | 378 Workshop packs, 211 optimizable in both runs, one batched Rust command |
| `buildExactKey` × 1,000 | 96.1 ms | not separately timed | Key bytes matched the oracle over all eligible real-data cases |
| `buildNarrowKey` × 1,000 | 16.3 ms | not separately timed | Key bytes matched the oracle over all eligible real-data cases |
| Housekeeping, synthetic 300-entry cache | 662.7 ms | 145.47 ms | Both had 300 entries/reports, 500 aliases, one failure marker, and no removals. Rust used existing Workshop files as source paths |
| Cache info, synthetic 300-entry cache | 391.5 ms | 25.33 ms | Same synthetic counts. Rust read 300 metadata files in the release addon |

Identity, inspection, cache info and housekeeping took less time in the Rust run. The S20-A synthetic cache generator was unavailable. The Rust benchmark used 301 existing Workshop source paths and generated cache files and reports in ten fresh temp roots. In the fake-host timing, TypeScript recorded 44 ms on a miss and 257 ms on a hit with stat and inspection supplied from memory. The Rust debug fixture test recorded 225.7 ms on a miss and 193.4 ms on a hit with fixture-pack reads. The figures include different I/O costs.

The guarded real-host pass used three small read-only Workshop packs, with all cache, WVFC user data, request, report and output paths under `%TEMP%\whmm-s20-3-<uuid>` through the explicit test/live cache-root override. Two results were ready. The host reported an input failure on the remaining pack.

| Input | Source bytes | First result | Repeat result | Output bytes |
|---|---:|---|---|---:|
| `!ZC_GREENSKIN_RESKIN.pack` | 22,320 | ready, 15.39 s | cache hit, 6.51 ms | 7,962 |
| `!@seb_wh3_realistic_flight.pack` | 44,048 | failed, 964 ms | `cached-failure` | — |
| `!ZC_EMPIRE_RESKIN.pack` | 268,647 | ready, 14.68 s | cache hit, 9.52 ms | 71,414 |

The realistic-flight pack's one VMD could not be parsed by WH3AssetHost (`PackTextureAtlasBatchService.ProcessCore`, exit 1). Rust wrote the expected host log and failure marker from the host error line. The repeat plan reported `cached-failure`. The headless CLI checked the greenskin output `bfadacfb43af5ab68244ffda8da4de87` and the Empire `reportDiagnostics=true` variant `6520186edaf56155e7c7983aec8f0242` with `--no-cache --full-payloads` against their exact source packs. The first-pass Empire artifact (`1ae1…`) had already been evicted by the one-entry-per-source policy, so the diagnostics variant was the remaining Empire output available to validate. Both checked outputs had `validationComplete=true`, `added=0`, `resolved=0` and `regressed=false`, with the existing `INVALID_XML` findings unchanged (two for greenskin and four for empire). The validator reported `valid=false` and each command returned exit 5.

A separate cancellation run canceled the greenskin optimization at its first progress event (`Loading source pack`). The command returned `CANCELLED` in 908 ms. The two cache entries (79,376 bytes total) were unchanged, the optimizer temp directory was empty, and no failure marker was created for the canceled key. A visual check of the greenskin pack completed in 5.55 s and wrote its report to the isolated temp root with 19 errors and 11 warnings (17 `MissingReference`, 2 `MalformedVariantMesh`, 11 `UnusableVariantMesh`). The in-process harness reaped the host child on completion. Launch-time behavior remains on the desktop checklist.

## S21: Workshop staging and pack compression

The frozen Windows TypeScript oracle from `0948a12d` covers 378 Workshop packs and 539 Data-folder packs. The Rust fast-dev replay matched every result field in both passes, including the two malformed Data packs. Three copied Workshop inputs matched the frozen compressed SHA-256 values. The separate-output, persistent-backup and no-eligible checks passed. The staging replay matched the plain-copy manifest and progress fixture, kept the compressed manifest byte-identical across a warm run, and produced the same three hashes.

The TypeScript baseline used the S20 release addon on Windows with Node 24.14.0. The whole-Workshop cold run took 271.4 s. The repeat run exhausted Node's default heap, so the parity runner measured independent cold/repeat pairs with one pack resident at a time. The legacy default configuration generates fresh codec identities per call, so the repeat requests benchmark the payloads again.

| Windows measurement | TypeScript S21-A | Rust fast-dev | Scope |
|---|---:|---:|---|
| Paired Workshop analysis, cold / repeat | 268.53 / 253.41 s | 392.74 / 379.41 s | 378 packs, sums of command times |
| Paired Data-folder analysis, cold / repeat | 56.43 / 41.16 s | 57.49 / 41.20 s | 539 packs, sums of command times |
| Copy staging with compression, cold / warm | 955.94 / 11.22 ms | 1,260.26 / 3.60 ms | Three copied Workshop packs, single runs |
| Staging plan, cold / warm | 6.56 / 2.70 ms | — | TypeScript planner only |
| Staging manifest read and parse | 0.89 ms | — | TypeScript staging manifest only |

Fast-dev results establish parity. Release results follow.

Release addon (SHA-256 `A89BBDFF…E52E59`), same scripts and method, Windows, Node 24.14.0. The Workshop run includes one pack that Steam updated after the TypeScript baseline, so its sizes differ from the oracle for that pack only.

| Windows measurement | TypeScript S21-A | Rust release | Scope |
|---|---:|---:|---|
| Paired Workshop analysis, cold / repeat | 268.53 / 253.41 s | 232.26 / 213.94 s | 378 packs, sums of command times |
| Paired Data-folder analysis, cold / repeat | 56.43 / 41.16 s | 44.92 / 29.38 s | 539 packs, sums of command times |
| Copy staging with compression, cold / warm | 955.94 / 11.22 ms | 1,020.9 / 7.6 ms | Three copied Workshop packs, median of 5 runs, temp folder on the C: drive |
| Manual compress, three Workshop packs | 21 / 175 / 192 ms | 27 / 218 / 316 ms | Single runs; TypeScript figures are from the frozen real-operations baseline |
| Live optimizing stage, cold / warm | — | 28.3 s / 41 ms | Three real Workshop packs, real WH3AssetHost |

Release analysis is faster than TypeScript on both scopes. Cold copy staging is about 7% slower than TypeScript on three small inputs and the warm run is faster. Single manual compress runs are slower than the TypeScript baseline (the largest by about 125 ms); they are single samples taken with a different cache state, so treat them as indicative only.

## S22: Mixer startpos trim and campaign saves

Before S22 these ran in Node worker forks that called the napi ESF functions. They are now backend commands in the Electron main process (decision D-MEM-INPROC), so the cost that matters is the process peak.

Method (S22-3, Windows, Node 24.14.0, release addon SHA-256 `72964A3F…C6A7BF`): a harness in a bare Node process (no Electron) loads the addon, creates the `NativeBackend` and then runs one scenario through the production adapters (`getTrimmedMixerStartpos`, `runEsfRequest` and the commands). Inputs are copies in a temp folder with a temp userData: the installed `!b_mixer.pack` with `db.pack` for the factions, and a copy of `Reikland_Auto-save`. Each scenario runs in a fresh process, three times; the table has the medians. Baseline RSS is the process RSS right before the call (addon loaded, backend created). Peak RSS is `process.resourceUsage().maxRSS` (peak working set) after the call. The warm trim runs on the file the cold run wrote. The save write applies one character move.

TypeScript fork numbers are from the S22 audit (`s22/audit.md`, same machine and inputs; method: peak RSS of the fork, `--max-old-space-size=256`, idle `node.exe` 33.6 MB). They used the release addon with SHA-256 `A89BBDFF…` (the S21-3 release build), which the audit had not verified as release at the time.

| Scenario | TypeScript fork: time / peak RSS | Rust in process: time | Baseline RSS | Peak RSS | Peak above baseline |
|---|---:|---:|---:|---:|---:|
| Mixer trim, cold | 17.8 s / 1,008 MB | 16.98 s | 37.0 MB | 993.8 MB | 957 MB |
| Mixer trim, warm (cache hit) | 29 ms | 37.2 ms | 37.2 MB | 63.6 MB | 26.6 MB |
| Save read | 1.46 s / 414 MB | 1.35 s | 37.1 MB | 410.3 MB | 373 MB |
| Save write (one edit) | 6.4 s / 471 MB | 6.24 s | 37.4 MB | 466.1 MB | 429 MB |

The cold trim of the audit ran 17.8 s and 17.4 s on its two runs. The three runs here took 16.98 to 17.08 s. In-process peak RSS is within 1.5% of the fork peak in every scenario, and the process drops back to 40 to 47 MB afterwards. The cost moved from a forked process into the main process: during a cold trim, main's RSS rises by about 1 GB for 17 s; a save read adds about 370 MB and a save write about 430 MB. Real Electron main starts from a larger baseline than the bare Node process used here; that was not measured. The fresh-process warm hit (37 ms) includes first-use costs; a repeat in the same process as the cold trim took 5.7 ms in the live run.

Live run (single runs, same harness, copies in `%TEMP%`): cold 17.1 s, warm 5.7 ms, save read 1.4 s, save write 6.2 s. A cancel by a 1.5 s timeout returned in 1.51 s and left no `.esf`, `.tmp` or `.input` file.

## S23: Workshop optimizer scheduler and report store

Windows Node v24.14.0 loaded the release addon with SHA-256 `ce1ba2371ee8dbb486a9a531c165dd35ceea162c102d3860f3ec7be362636146`. The two runs used the same synthetic PFH5 input shapes and one-shot fake host protocol. The fake host copies the input to model a ready result. These timings include the host process boundary and optimizer overhead.

| Operation | S22 addon with TypeScript orchestration (ms) | S23 release (ms) |
| --- | ---: | ---: |
| Prepare and plan 20 mods, cold misses | 329.35 | 303.22 |
| Prepare and plan 20 mods, warm hits | 350.25 | 359.75 |
| Optimize now, three produced mods | 596.98 | 585.34 |
| Optimize now, warm nothing to do | 140.91 | 140.94 |
| 20-mod report save | 1.53 | 1.86 |
| 20-mod report load | 0.32 | 5.93 |
| 300-mod report save | 2.10 | 10.80 |
| 300-mod report load | 7.67 | 7.68 |

Prepare and plan time includes session prepare and each plan call. Optimize now time spans the scheduler request, with asynchronous report writes drained outside the measurement. Each result is the median of seven samples after one warm-up.

Report medians use 20 operations at each size. The S22 save row times the TypeScript store directly. The S23 row includes the launch-report command, per-mod log formatting, events, and the atomic write. The S23 load timer includes native validation and transport of the raw JSON text. Report handling and its command boundary differ across those columns. These are isolated harness observations.

## S24: app control, game logs, pack import and modding packs

Windows Node v24.14.0 loaded the release addon with SHA-256 `1fb4bfb1b92342e034193936a66db74584f7c3b5c7a56ffb67c84752e4eb7e25`. The TypeScript column ran the pre-S24 modules from a temporary worktree at `16323b7c` with the same synthetic inputs, in the same process shape (adapter-level for Rust, so the Rust rows include JSON transport). Each result is the median of seven samples after one warm-up; raw samples are in `3-bench.json` and the scripts in `s24/3-harness/` (`bench.ts`, `bench-old.ts`).

| Operation | Input | TypeScript (ms) | Rust release (ms) |
| --- | --- | ---: | ---: |
| `game_log_list` | 200 script logs of about 4 KB plus `lua_mod_log.txt` | 5.7 | 8.0 |
| `pack_import_plan` | folder of 2,000 files (40 directories, 5 percent TSV) | 72.5 | 20.1 |
| `rpfm_tsv_convert` | 40,000 rows, 1.68 MB TSV, `unit_variants_tables` v5 from the bundled schema | 307.0 | 85.7 |
| `modding_folder_packs_create` | 20 folders of 101 files, 20 small TSVs | 1,006.5 | 265.5 |

The TypeScript conversion row includes `serializePackFileDataToBuffer`; Rust returns the serialized table bytes directly (both gave 1,839,473 bytes). `game_log_list` is the one row where Rust is slower: both sides read the first 8 KB of each log, and Rust pays an extra command round trip (JSON args and result) for a result that takes a few milliseconds either way; the difference was not investigated further because listing is not a hot path. The app-control pipe is not benchmarked: a status round trip over the real pipe with the dist CLI is dominated by starting the CLI process. These are isolated harness observations on one machine.
