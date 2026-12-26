# Native benchmarks

History, in short form: measured while the backend was ported (Windows unless noted), against the former TypeScript code
and the Node addon. The scripts are gone (tag `last-electron`), so nothing here can be rerun as it was. The full notes are in
the git history of this file.

## decompressPackedPayload (Milestone 1)

Decodes every compressed entry of vanilla `db.pack` (1604 entries, 8.2 MiB stored), sequentially, TS (`zlib` zstd/inflate + lz4-napi) versus Rust (sync below 64 KiB, libuv pool above).

| Implementation | Total  | Output throughput |
| -------------- | ------ | ----------------- |
| TS             | 277 ms | 359 MiB/s         |
| Native         | 153 ms | 648 MiB/s         |

## Pack reader (Milestone 2)

Vanilla wh3 packs, the three with the most entries plus `db.pack`.

| Pack            | Entries | Size     | TS `readPackIndex` | Rust `open` | Rust `open` + `toCorePack()` |
| --------------- | ------- | -------- | ------------------ | ----------- | ---------------------------- |
| audio_en.pack   | 184667  | 4686 MiB | 54.3               | 34.4        | 359.0                        |
| audio_base.pack | 163352  | 5456 MiB | 38.3               | 26.9        | 315.3                        |
| anim2.pack      | 114260  | 717 MiB  | 38.5               | 35.1        | 238.7                        |
| db.pack         | 1604    | 8 MiB    | 0.5                | 0.3         | 2.9                          |

## Compression analysis (Milestone 3)

(Historical comparison: the TypeScript analysis path was retired in N2c, so the script now only compares the default thread count with `WHMM_NATIVE_THREADS=1`; the `ts` column below is no longer reproducible.) `node scripts/benchmark-native-compression-analysis.mjs [pack ...]`.

| Pack                              | Files benchmarked | TS   | Native (8 threads) | Native (1 thread) |
| --------------------------------- | ----------------- | ---- | ------------------ | ----------------- |
| ui3.pack (103 MiB)                | 873               | 1206 | 297                | 774               |
| models4.pack (203 MiB)            | 176               | 660  | 356                | 654               |
| vfx_models.pack (43 MiB)          | 25                | 138  | 97                 | 142               |
| 0_hero_skills.pack (2 MiB)        | 232               | 57   | 10                 | 18                |
| terrain_camp_models.pack (13 MiB) | 0                 | 33   | 31                 | 30                |

## DB codec (Milestone 4)

Every wh3 table of vanilla `db.pack` that TypeScript parses (1603 tables, 966078 rows, 99 MiB of payload; one table has no bundled schema), whole pack per run, median of 5 after a warm-up, ms.

| TS `parseDbTable` | Rust parse only | Rust parse to JSON string | Rust parse + `JSON.parse` |
| ----------------- | --------------- | ------------------------- | ------------------------- |
| 3019              | 503             | 2299                      | 7219                      |

## Global search pre-filter (Milestone 5)

**Historical (S2b):** the pre-filter and `scripts/benchmark-native-search-prefilter.mjs` were deleted when the global search moved to Rust; the "TS only" and "Rust pre-filter" columns cannot be reproduced.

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

## Vanilla DB and loc cache builders (Milestone 6)

(Historical: the script was removed together with the TypeScript builders it compared against.) `node scripts/benchmark-native-vanilla-caches.mjs [data dir] [runs]`.

| Cache                | Size     | Contents                            | TS ms | Rust ms | Speedup | Byte-identical |
| -------------------- | -------- | ----------------------------------- | ----- | ------- | ------- | -------------- |
| WDBC (db.pack)       | 13.5 MiB | 1603 tables, 966078 rows, 1 skipped | 9298  | 1422    | 6.5x    | true           |
| WLCC (local_en.pack) | 21.1 MiB | 248 loc files                       | 1764  | 925     | 1.9x    | true           |

## XML checks (M7)

run of `test/modCompat/nativeXmlCheckFidelity.node.test.ts` on the 14 profiling mods (the same pack set as `profileMissingRefs.node.test.ts`), Windows, release addon.

| path                   | run 1   | run 2   |
| ---------------------- | ------- | ------- |
| JS (fast-xml-parser)   | 6618 ms | 6599 ms |
| native `checkXmlFiles` | 2546 ms | 2868 ms |

## TS: DB reference loop

Hoisted the per-column decisions of the DB reference loop in `findPackTableReferencesOptimized` out of the row loop (own-key and reference membership, target, `vanillaDBFileNames.has`), resolve each cell at most once, cache the lazily created containers per column, and dedupe `refOrigins` with a per

| measure                                     | before      | after       |
| ------------------------------------------- | ----------- | ----------- |
| cold                                        | 2751        | 2018        |
| warm #1 / #2                                | 2766 / 2602 | 1806 / 2037 |
| table work only (no lua/xml text), two runs | 1202, 1138  | 524, 524    |
| pack loop, 14 mods (phase run)              | 2173        | 1639        |
| pack loop, vanilla (phase run)              | 398         | 242         |

## compressAnalyzedPack: native pipeline (M8)

Controlled run, Windows, release addon.

| pack                           | size -> output | files compressed | TS median (min/max) | native median (min/max) |
| ------------------------------ | -------------- | ---------------- | ------------------- | ----------------------- |
| ui3.pack                       | 103 -> 16 MiB  | 873              | 1553 (1486/1587)    | 1090 (1082/1183)        |
| models4.pack                   | 203 -> 168 MiB | 99               | 2207 (1182/2774)    | 2281 (1243/2709)        |
| ovn_albion.pack (workshop mod) | 585 -> 551 MiB | 131              | 4840 (4476/5592)    | 4430 (4280/5482)        |

## Mixer startpos faction removal (M9)

Windows, release addon, vanilla `wh3_main_combi` `startpos.esf` (9.4 MB packed, 65 MB inner, 1,138,208 records, 560 factions), read-only; outputs in a temp dir.

| scenario                                                                                                     | factions   | TS time / peak RSS | native time / peak RSS |
| ------------------------------------------------------------------------------------------------------------ | ---------- | ------------------ | ---------------------- |
| keep-owners: 98 keys requested (150 free + 6 region owners, pruned to the removable set), 92 removed, 6 kept | 560 -> 468 | 51.9 s / 1800 MB   | 13.4 s / 565 MB        |
| transfer: 1 region owner with a transfer + 39 free keys                                                      | 560 -> 520 | 38.5 s / 2340 MB   | 13.3 s / 572 MB        |

## Campaign save read and edit (M10)

Windows, release addon, the user's real saves read-only (largest: `Masters of Innovation_Auto-save.52149728416.save`, 13.2 MB packed, 126 MB inner, 2.88 M records, 272 factions with characters, 569 regions); edits go to copies and outputs in a temp dir on C:.

| save                                                  | regions / factions | TS time / peak RSS | native time / peak RSS |
| ----------------------------------------------------- | ------------------ | ------------------ | ---------------------- |
| Masters of Innovation_Auto-save.52149728416 (largest) | 569 / 272          | 4.1 s / 982 MB     | 1.5 s / 376 MB         |
| Reikland.12842985917                                  | 572 / 343          | 4.3 s / 1089 MB    | 1.4 s / 416 MB         |
| The Western Provinces.12146755628                     | 242 / 132          | 1.0 s / 319 MB     | 0.4 s / 100 MB         |

| edit set                                                                                              | applied        | TS time / peak RSS | native time / peak RSS |
| ----------------------------------------------------------------------------------------------------- | -------------- | ------------------ | ---------------------- |
| profiler: 1 region transfer with garrison + 1 move + 1 health                                         | 3              | 39.5 s / 3968 MB   | 8.2 s / 442 MB         |
| mixed: 4 diplomacy pairs + peace, up to 6 building swaps, 8 rank changes, 12 moves, 12 health changes | 43             | 21.9 s / 3705 MB   | 7.4 s / 442 MB         |
| transfers (+ one skipped abandonment)                                                                 | 1 (+1 skipped) | 30.4 s / 4046 MB   | 8.3 s / 442 MB         |
| combined                                                                                              | 46             | 30.4 s / 4038 MB   | 8.3 s / 443 MB         |

## Vanilla cache readers (F2a)

TypeScript readers against the Rust readers through the backend commands (headless transport, in process).

| Reader                          | File  | Open: TS | Open: Rust | Full dump: TS | Full dump: Rust |
| ------------------------------- | ----- | -------- | ---------- | ------------- | --------------- |
| WDBC, typed rows of every table | 14 MB | 15 ms    | 20 ms      | 1966 ms       | 2777 ms         |
| WLCC, walk of every entry       | 21 MB | 17 ms    | 6 to 33 ms | 196 to 228 ms | 738 to 817 ms   |

## Vanilla pack index and pack files cache readers (F2b)

The user's real `vanilla-pack-index-wh3.bin` (399,916 files, 271 packs) and `vanilla-pack-files-cache.bin` (286 packs, 814,193 packed files), TypeScript readers against the Rust commands (headless transport, in process).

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

## Lua syntax check (S1a)

All 3,292 unique `.lua` texts (49.2 M chars) of the vanilla packs and Workshop mods, `luaparse` 0.3.1 (5.2) against `full_moon` 3.0.0 (`lua52`) through `checkLuaFiles`.

| Checker                                                         | Time           |
| --------------------------------------------------------------- | -------------- |
| luaparse, serial, one JS thread                                 | 1.3 to 1.4 s   |
| full_moon, one thread (`RAYON_NUM_THREADS=1`)                   | 2.8 to 3.0 s   |
| full_moon, 12 threads                                           | 0.68 to 0.76 s |
| full_moon per pack batches incl. pool start-up (the study loop) | 1.47 s         |

## Compat check engine (S1b-1)

(add `WHMM_COMPAT_VANILLA_SCRIPTS=1` for the vanilla option).

| Scenario                    | TS load                    | TS checks    | TS total     | Rust total   |
| --------------------------- | -------------------------- | ------------ | ------------ | ------------ |
| Default, cold               | 2.8 to 3.8 s               | 2.4 to 3.0 s | 5.3 to 6.3 s | 2.0 to 2.2 s |
| Default, warm               | 2.6 to 2.8 s               | 2.2 to 2.6 s | 4.9 to 5.4 s | 2.2 to 2.4 s |
| Vanilla scripts + XML, cold | 2.6 s + 5.9 s vanilla text | 8.4 s        | 16.9 s       | 6.7 s        |
| Vanilla scripts + XML, warm | 2.7 s + 7.1 s vanilla text | 5.8 s        | 15.6 s       | 6.0 s        |

### S1b-2: with table reference resolution

Same harness, now with `missingTableReferences` on both sides (3 items on this corpus; identical, default and vanilla-scripts runs).

| Scenario                    | TS load                     | TS checks    | Rust total   |
| --------------------------- | --------------------------- | ------------ | ------------ |
| Default, cold               | 2.7 to 2.9 s                | 2.6 to 3.8 s | 2.9 to 3.3 s |
| Default, warm               | 2.7 s                       | 2.6 to 2.9 s | 2.9 s        |
| Vanilla scripts + XML, cold | 2.9 s + 6.0 s vanilla text  | 6.7 s        | 7.8 s        |
| Vanilla scripts + XML, warm | 3.8 s + 10.2 s vanilla text | 11.2 s       | 7.3 s        |

### S1b-3a: warm analysis cache

now runs Rust twice with one fresh temp analysis cache file: cold (empty cache, writes it) and warm (every pack hits).

| Scenario                                                | Rust cold (empty cache)           | Rust warm (cache) | Cache file          |
| ------------------------------------------------------- | --------------------------------- | ----------------- | ------------------- |
| Default                                                 | 3.1 s (one run under load: 5.9 s) | 2.1 s             | 480 KB, 14 entries  |
| Vanilla scripts + XML (`WHMM_COMPAT_VANILLA_SCRIPTS=1`) | 8.7 s                             | 2.0 s             | 1.6 MB, 254 entries |

## Global search engine (S2a)

**Note (S2b):** the TypeScript rows (`TS ms`) measured `runGlobalSearch`, which has been deleted; they are historical.

| Scenario                                                                         | Results        | TS ms          | Rust ms        | Speed-up    |
| -------------------------------------------------------------------------------- | -------------- | -------------- | -------------- | ----------- |
| `faction`, `wh3_main`, `xml` (hit the 5000 / 1000 limits early)                  | 5000           | 940 to 1600    | 600 to 990     | 1.5 to 1.8x |
| No match (`SetCampaignAI`, long s, Kelvin, CJK, absent)                          | 0              | 5400 to 8400   | 3800 to 5200   | 1.0 to 2.2x |
| `faction`, no limits                                                             | 385,687        | 7,964          | 6,768          | 1.2x        |
| Regex `wh3_main_\w+_hu\w*`, `campaign$`, `(?:a\|b)ttle_\d+`, `^faction` (limits) | 1,000 to 3,400 | 5,200 to 6,300 | 6,000 to 9,000 | 0.7 to 1.0x |
| Regex `wh3_main_\w+`, no limits                                                  | 395,024        | 14,275         | 15,083         | 0.9x        |
| Rigid models, vanilla, `wh3_main` case sensitive                                 | 294            | 87,839         | 36,762         | 2.4x        |
| Whole file (52 scenarios)                                                        |                | 232 s          | 175 s          | 1.3x        |

## Visuals units (S3a)

(S3-0 harness: the real `getVisualsUnitsData` handler in process, 14 profiling mods, temp userData with the vanilla caches copied in, fresh module graph per run, REPS 3).

| Scenario                                   | TS ms | Rust ms | TS blocked | Rust blocked | TS peak heap | Rust peak heap |
| ------------------------------------------ | ----- | ------- | ---------- | ------------ | ------------ | -------------- |
| scratch (no caches at all)                 | 4,202 | 2,798   | 3,115      | 1,710        | 403 MB       | 110 MB         |
| cold (vanilla caches only)                 | 1,970 | 440     | 1,784      | 270          | 670 MB       | 149 MB         |
| warm (feature caches present, new process) | 434   | 299     | 313        | 206          | 858 MB       | 189 MB         |
| hot (second call, same process)            | 192   | 154     | 167        | 95           | 628 MB       | 157 MB         |
| toggle (one mod newly enabled)             | 514   | 382     | 414        | 254          | 853 MB       | 209 MB         |

## Skills data (S3b-1)

(S3-0 harness: the real `requestSkillsData` event and the first tree through `prefetchSkillsForSubtype`, in process, the 14 profiling mods, temp userData with the vanilla caches; one repetition of scratch, the mean of two for the others).

| Scenario                                   | TS ms  | Rust ms | TS blocked | Rust blocked | TS peak heap | Rust peak heap |
| ------------------------------------------ | ------ | ------- | ---------- | ------------ | ------------ | -------------- |
| scratch (no caches at all)                 | 26,614 | 11,103  | 24,976     | 9,098        | 1,043 MB     | 419 MB         |
| cold (vanilla caches only)                 | 16,416 | 1,795   | 16,193     | 976          | 1,230 MB     | 295 MB         |
| warm (feature caches present, new process) | 2,871  | 1,463   | 2,688      | 764          | 1,205 MB     | 345 MB         |
| hot (second call, same process)            | 163    | 149     | 67         | 76           | 1,055 MB     | 316 MB         |
| toggle (one mod newly enabled)             | 3,554  | 1,521   | 3,393      | 918          | 1,582 MB     | 424 MB         |

## Tech tree data (S3b-2)

(S3-0 harness: `getTechnologyNodeSets`, the first three trees through `getTechnologyTree`, and with Rust one `getTechnologyCatalog`, in process, the 14 profiling mods, temp userData with the vanilla caches; one repetition of scratch, the mean of two for the others).

| Scenario                                   | TS ms  | Rust ms | TS blocked | Rust blocked | TS peak heap | Rust peak heap | TS per tree | Rust per tree |
| ------------------------------------------ | ------ | ------- | ---------- | ------------ | ------------ | -------------- | ----------- | ------------- |
| scratch (no caches at all)                 | 19,883 | 12,179  | 11,430     | 10,060       | 796 MB       | 426 MB         | 2,260 ms    | 153 ms        |
| cold (vanilla caches only)                 | 10,563 | 1,802   | 3,044      | 1,136        | 932 MB       | 277 MB         | 2,434 ms    | 6 ms          |
| warm (feature caches present, new process) | 10,014 | 1,776   | 2,893      | 1,096        | 1,104 MB     | 322 MB         | 2,298 ms    | 6 ms          |
| hot (second call, same process)            | 6,936  | 1,008   | 0          | 632          | 1,148 MB     | 338 MB         | 2,312 ms    | 7 ms          |
| toggle (one mod newly enabled)             | 9,970  | 1,622   | 2,872      | 1,018        | 1,341 MB     | 384 MB         | 2,290 ms    | 6 ms          |

## Unit viewer data (S3c)

(S3-0 harness: `getUnitViewerCatalog`, `getUnitViewerDetails` for the first unit and `getVisualsUnitParts`, in process, the 14 profiling mods, temp userData with the vanilla caches; one repetition of scratch, the mean of two for the others).

| Scenario                                   | TS ms  | Rust ms | TS blocked | Rust blocked | TS longest stall | Rust longest stall | TS peak heap | Rust peak heap |
| ------------------------------------------ | ------ | ------- | ---------- | ------------ | ---------------- | ------------------ | ------------ | -------------- |
| scratch (no caches at all)                 | 13,102 | 11,487  | 11,171     | 8,953        | 1,586            | 1,370              | 705 MB       | 418 MB         |
| cold (vanilla caches only)                 | 3,770  | 2,659   | 3,446      | 1,518        | 1,761            | 102                | 1,114 MB     | 299 MB         |
| warm (feature caches present, new process) | 625    | 500     | 436        | 284          | 353              | 136                | 1,094 MB     | 352 MB         |
| hot (second call, same process)            | 90     | 98      | 6          | 28           | 13               | 28                 | 964 MB       | 361 MB         |
| toggle (one mod newly enabled)             | 4,693  | 2,342   | 4,323      | 1,364        | 2,108            | 111                | 1,784 MB     | 422 MB         |

## Ancillaries data (S3d-1)

(S3-0 harness: `getAncillariesCatalog` and `getAncillariesDetail` for the first ancillary, in process, the 14 profiling mods, temp userData with the vanilla caches; one repetition of scratch, the mean of two for the others).

| Scenario                                                             | TS ms  | Rust ms | TS blocked | Rust blocked | TS longest stall | Rust longest stall | TS peak heap | Rust peak heap |
| -------------------------------------------------------------------- | ------ | ------- | ---------- | ------------ | ---------------- | ------------------ | ------------ | -------------- |
| scratch (no caches at all)                                           | 18,188 | 16,743  | 15,607     | 14,071       | 1,545            | 1,376              | 1,656 MB     | 2,114 MB       |
| cold (vanilla caches only)                                           | 4,526  | 2,752   | 3,464      | 1,613        | 1,604            | 100                | 1,096 MB     | 332 MB         |
| warm (feature caches present, new process)                           | 2,216  | 1,648   | 1,350      | 900          | 214              | 137                | 570 MB       | 401 MB         |
| hot (second call, same process)                                      | 209    | 113     | 34         | 62           | 28               | 37                 | 582 MB       | 431 MB         |
| toggle (one mod newly enabled, new process)                          | 2,372  | 1,995   | 1,530      | 1,122        | 218              | 116                | 738 MB       | 476 MB         |
| toggle live (one mod newly enabled, model of the other 13 in memory) | n/a    | 1,732   | n/a        | 1,045        | n/a              | 43                 | n/a          | 580 MB         |

## Buildings data (S3d-2)

(S3-0 harness: `getBuildingsCatalog` and the first region view, in process, the 14 profiling mods, temp userData with the vanilla caches; one repetition of scratch, the mean of two for the others).

| Scenario                                                             | TS ms  | Rust ms | TS blocked | Rust blocked | TS longest stall | Rust longest stall | TS peak heap | Rust peak heap |
| -------------------------------------------------------------------- | ------ | ------- | ---------- | ------------ | ---------------- | ------------------ | ------------ | -------------- |
| scratch (no caches at all)                                           | 22,842 | 18,096  | 20,733     | 15,191       | 3,883            | 2,946              | 1,834 MB     | 1,560 MB       |
| cold (vanilla caches only)                                           | 9,741  | 6,704   | 9,108      | 5,491        | 3,885            | 3,712              | 1,460 MB     | 1,230 MB       |
| warm (feature caches present, new process)                           | 1,754  | 837     | 1,078      | 495          | 362              | 82                 | 850 MB       | 340 MB         |
| hot (second call, same process)                                      | 242    | 94      | 38         | 71           | 38               | 54                 | 864 MB       | 365 MB         |
| toggle (one mod newly enabled, new process)                          | 6,364  | 1,545   | 5,766      | 898          | 4,308            | 103                | 1,678 MB     | 307 MB         |
| toggle live (one mod newly enabled, model of the other 13 in memory) | 6,213  | 1,415   | 5,924      | 813          | 4,589            | 93                 | 1,889 MB     | 332 MB         |

## Campaign map (S3e)

(S3-0 harness, `getEsfMap(mods)` with all 14 profiling mods, 3 repetitions, 1 for scratch).

| Scenario           | TS ms  | Rust ms | TS blocked | Rust blocked | TS longest stall | Rust longest stall | TS peak heap | Rust peak heap |
| ------------------ | ------ | ------- | ---------- | ------------ | ---------------- | ------------------ | ------------ | -------------- |
| scratch            | 23,290 | 16,264  | 20,196     | 12,182       | 7,372            | 1,349              | 454          | 466            |
| cold               | 15,344 | 6,276   | 13,823     | 3,636        | 7,851            | 124                | 1,368        | 326            |
| warm               | 1,202  | 1,005   | 716        | 595          | 335              | 125                | 785          | 346            |
| hot                | 93     | 132     | 0          | 68           | 0                | 11                 | 790          | 275            |
| toggle (ovn_araby) | 11,700 | 1,516   | 10,613     | 947          | 8,864            | 116                | 1,181        | 317            |
| toggle live        | 12,501 | 1,388   | 11,357     | 830          | 9,721            | 126                | 1,375        | 443            |

## Open-pack read commands (S4b-1)

Windows, 2026-11-29. The benchmark opened the largest stored DB table in `!scm_totn.pack` (3,236 MiB, 10,589 files).

| Request    | TypeScript read and view | Rust open and view |
| ---------- | -----------------------: | -----------------: |
| First open |                    19 ms |      12 ms (6 + 6) |
| Repeat     |                    13 ms |   7–8 ms (3 + 4–5) |

## Staged pack save (S4b-2)

Save As on `!b_mixer.pack` (26.3 MiB, 165 entries) added one file and removed one. The final run took 197 ms for the TypeScript rewrite and 120 ms for the Rust save, including atomic publication.

## Viewer IPC integration (S4c)

Five repeats of a 20,000-row synthetic table through `test/backend/viewerPackIpc.node.test.ts` measured a median of 91.2 ms for the retained TypeScript view and 71.6 ms for the Rust request.

## Viewer export and index fidelity (F3)

With both readers warm, the root viewer tree took 3 ms in both TypeScript and Rust. The viewer search for `loc` took 126 ms in TypeScript and 68 ms in Rust.

## DB Clone pack append (S4d-1)

Windows, one isolated append of two generated files to a 26.3 MiB `!b_mixer.pack` with 165 existing entries. The TypeScript rewrite took 221.5 ms and the Rust command took 205.9 ms.

## DB Clone reverse lookup (S4d-2)

The retained TypeScript index took 178.85 ms to parse the table and build the index. Rust answered the first query in 61.78 ms and the following 15 in a median of 0.26 ms through the addon.

## DB Clone forward lookup (S4d-3)

TypeScript took 189.87 ms to parse and answer all probes. Rust took 60.51 ms through the addon, with 55.57 ms for the first query and a 0.32 ms median for the other 15.

## DB Clone execution inputs (S4d-4)

TypeScript took 192.28 ms to parse and collect both results. Rust took 85.10 ms through the addon.

## DB Clone execution wiring (S4d-16b)

Windows, installed WH3, `executeDBDuplication` with the same saved tree and selection in three trees: the original TypeScript (`74412197`), the pre-wiring HEAD (`34f4fa43`, many small commands) and the new single `db_clone_execute` call.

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

## DB Clone tree (S4d-18)

Windows, installed WH3, the reference tree builders `buildDBReferenceTree` and `buildDBIndirectReferences` with the same saved inputs in three trees: the original TypeScript (`74412197`), the intermediate version (`2f6f3b67`: TypeScript tree, many small `db_clone_forward_rows` / `db_clone_reverse_re

| Case     | Call                                                                        | Result nodes | Existing tree                       |
| -------- | --------------------------------------------------------------------------- | ------------ | ----------------------------------- |
| small    | `vanilla.building_levels_tables/direct-1895`                                | 51           | none                                |
| medium   | `vanilla.technologies_tables/direct-350`                                    | 2,445        | none                                |
| large    | `vanilla.agent_subtypes_tables/direct-220` (among the largest direct calls) | 19,840       | none                                |
| expand   | `vanilla.main_units_tables/expand-first-child-tree-only`                    | 14,287       | 19,425 nodes, flattened and rebuilt |
| indirect | `vanilla.effects_tables/indirect-first-child-norefs`                        | 8,442 nodes  | none                                |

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

| Case     | Original cold / warm | Intermediate cold / warm | New cold / warm |
| -------- | -------------------- | ------------------------ | --------------- |
| small    | 838 / 398            | 13.6 / 0.5               | 8.4 / 6.0       |
| medium   | 1,036 / 515          | 12.5 / 4.3               | 9.1 / 13.3      |
| large    | 3,837 / 2,613        | 15.4 / 22.8              | 13.9 / 22.9     |
| expand   | 3,423 / 2,447        | 14.1 / 23.5              | 21.7 / 42.1     |
| indirect | 234 / 60.0           | 15.1 / 19.8              | 9.9 / 14.6      |

## Mod scan (C2)

Windows, 2026-12-01. Node v24.14.0, Vitest 4.1.11, rustc 1.100.0; the backend pool has 8 threads (`default_threads`).

|                                          | Reference           | New, sequential Rust scan | New, ordered parallel scan | Reference, same session as the parallel run |
| ---------------------------------------- | ------------------- | ------------------------- | -------------------------- | ------------------------------------------- |
| Full, first call                         | 77.9 (72.9 to 84.7) | 91.7 (88.0 to 118.4)      | 64.2 (59.0 to 76.1)        | 93.4 (78.0 to 124.6)                        |
| Full, repeat (median of process medians) | 53.9 (49.0 to 64.7) | 73.4 (69.5 to 76.1)       | 46.0 (42.9 to 54.0)        | 58.0 (50.3 to 64.7)                         |
| Scan, first call                         | 83.5 (68.7 to 98.6) | 89.7 (82.3 to 125.9)      | 62.4 (61.2 to 76.3)        | 73.8 (65.6 to 87.5)                         |
| Scan, repeat                             | 52.3 (48.6 to 66.1) | 75.9 (66.5 to 95.8)       | 47.3 (46.2 to 50.4)        | 59.2 (49.2 to 73.6)                         |
| Longest stall, first call                | 10.4 (9.4 to 15.3)  | 28.5 (15.5 to 30.8)       | 10.6 (8.9 to 14.3)         | 11.1 (9.1 to 14.0)                          |
| Longest stall, repeats                   | 10.9 (9.2 to 13.5)  | 29.4 (25.4 to 33.9)       | 13.7 (12.4 to 14.9)        | 14.6 (10.6 to 18.8)                         |

## S6-3 Workshop staging

Paired Windows runs compared the release addon with the Node staging path from `0b385851`.

| Workload                           | Pairs | Node median | Rust median | Median paired Rust minus Node |
| ---------------------------------- | ----: | ----------: | ----------: | ----------------------------: |
| Cold copy                          |     8 |    1,284 ms |    1,298 ms |                         +2 ms |
| Warm copy                          |     8 |    2,532 ms |    1,752 ms |                       −522 ms |
| Unchanged plan                     |    16 |       86 ms |      141 ms |                        +50 ms |
| Unchanged staging with checkpoints |    16 |     20.27 s |     29.82 s |                       +9.77 s |

## S7-6 launch flows

Information only; performance was not a goal.

| Run                                                                                     | TS time | Rust time | TS stall | Rust stall | TS peak RSS | Rust peak RSS |
| --------------------------------------------------------------------------------------- | ------: | --------: | -------: | ---------: | ----------: | ------------: |
| Cold                                                                                    |  806 ms |  4,280 ms |   632 ms |      16 ms |   1,901 MiB |     3,455 MiB |
| Warm, cache hit                                                                         |    2 ms |    100 ms |     0 ms |      16 ms |   1,925 MiB |     1,953 MiB |
| Warm, cache miss                                                                        |  751 ms |  4,203 ms |   650 ms |      16 ms |   1,959 MiB |     3,380 MiB |
| Manual run, largest corpus flow (`bjg_garrison_compat_generator`, 209,246 stored bytes) |  568 ms |    991 ms |   517 ms |      17 ms |   2,225 MiB |     2,110 MiB |

| Run                             | TS time | Rust time | TS stall | Rust stall | TS peak RSS | Rust peak RSS |
| ------------------------------- | ------: | --------: | -------: | ---------: | ----------: | ------------: |
| Cold                            |  21.1 s |    28.8 s | 5,864 ms |     295 ms |   2,656 MiB |     4,039 MiB |
| Repeat 1 (no cache entry)       |  21.0 s |    28.4 s | 5,822 ms |     161 ms |   1,483 MiB |     2,936 MiB |
| Repeat 2 (changed options)      |  20.9 s |    28.2 s | 5,767 ms |      19 ms |   1,479 MiB |     2,941 MiB |
| Manual run, largest corpus flow |  462 ms |    963 ms |   412 ms |      16 ms |   1,531 MiB |     1,781 MiB |

## S8-3 native patch preparation

Windows with the release addon loaded, 2026-12-06.

| Input                                            | Engine     | Median prepare (ms) | Max main-thread timer gap (ms) | Peak process RSS (MiB) |
| ------------------------------------------------ | ---------- | ------------------: | -----------------------------: | ---------------------: |
| `target_test_flow.pack` and two-row contribution | TypeScript |                49.3 |                           72.9 |                  674.9 |
| `target_test_flow.pack` and two-row contribution | Rust       |                53.7 |                           16.1 |                  292.7 |
| Docs template and two-row contribution           | TypeScript |                45.1 |                           62.1 |                  674.3 |
| Docs template and two-row contribution           | Rust       |                55.2 |                           16.1 |                  293.9 |

## S9 cache ownership

Windows release-addon measurements with temporary `userData`.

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

## S10 compact GUI pack index

Windows, installed WH3 packs, median of seven runs.

| Pack              | TypeScript index | Rust compact adapter |
| ----------------- | ---------------: | -------------------: |
| `audio_en.pack`   |          61.9 ms |              95.9 ms |
| `audio_base.pack` |          49.5 ms |              79.1 ms |

## S11 mod file actions and watchers

Windows measurements from `test/s11Benchmark.node.test.ts` (`WHMM_BENCH=s11`).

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

## S15: WH3AssetHost serve mode

Windows, real `tools/WH3AssetHost/WH3AssetHost.exe` (host build 9e57c82a), release addon `517965356c32`.

| Step                        | S15-A baseline (off / on) | Run 1           | Run 2           |
| --------------------------- | ------------------------- | --------------- | --------------- |
| start + hello               | 323.0 / 330.0             | 566.1 / 539.1   | 455.5 / 441.8   |
| initialize                  | 303.8 / 311.5             | 382.3 / 369.4   | 362.0 / 315.3   |
| getAnimationCatalog         | 2267.1 / 2224.9           | 2726.9 / 2985.3 | 2458.6 / 2530.7 |
| exportModel                 | 917.6 / 919.5             | 2577.2 / 1988.7 | 987.3 / 1043.3  |
| exportAnimations (20 clips) | 628.3 / 624.9             | 826.0 / 846.0   | 652.9 / 646.9   |
| dispose call (sync)         | 0.4 / 0.3                 | 0.6 / 0.4       | 0.5 / 0.4       |
| dispose until child gone    | 97.4 / 86.4               | 0.7 / 0.5       | 0.6 / 0.5       |

### Overhead follow-up (hello and initialize)

Same host and inputs.

| ms         | native median (p10 / p90) | Node median (p10 / p90) | native - Node median |
| ---------- | ------------------------- | ----------------------- | -------------------- |
| hello      | 0.254 (0.227 / 0.315)     | 0.229 (0.184 / 0.311)   | +0.025               |
| initialize | 287.4 (239.9 / 441.6)     | 281.5 (239.4 / 438.0)   | +5.9                 |

## S16: WH3AssetHost IPC manager

Windows, real `tools/WH3AssetHost/WH3AssetHost.exe` (host build 9e57c82a), release addon `19ea47c9e842` (S16-3b later rebuilt it as `3bc6b8b06dd6` for the painter case-only slot dedupe; the numbers below were taken with `19ea47c9e842`).

| Step                        | S16-A baseline | S16 native / node |
| --------------------------- | -------------- | ----------------- |
| start                       | 338.9          | 400.8 / 349.4     |
| first export (with prepare) | 1654.8         | 10698.5 / 12277.9 |
| warm export                 | 222.8          | 383.4 / 265.5     |
| animation catalog           | 2082.4         | 2871.2 / 2698.2   |
| animations export           | n/a            | 839.2 / 750.0     |
| batch of 4                  | 1512.6         | 1950.8 / 3135.3   |
| preview reads, 11 files     | 321.6          | 485.6 / 596.2     |
| preview read, GLB only      | 5.1            | 3.3 / 3.5         |
| release                     | 24.5           | 18.2 / 21.9       |
| painter export              | 2005.0         | 1747.6 / 1761.1   |
| painter open                | 5.7            | 4.9 / 12.9        |
| stop call (sync part)       | 1.1            | 1.4 / 1.7         |
| stop until child exit       | 1.3            | 2.8 / 2.9         |

## S17: Visuals session and Unit Viewer preview helpers

Windows, installed WH3 and the 14 profiling mods.

| Step                      | Node S17-A median / max |                   Rust S17 median / max |
| ------------------------- | ----------------------: | --------------------------------------: |
| cold session open         |       1,374.9 / 1,609.5 |                       1,269.0 / 1,408.4 |
| cold search `karl` first  |           510.0 / 852.5 |                           223.9 / 242.7 |
| warm session open         |           381.0 / 412.3 | 429.0 / 457.5 (remeasure 409.9 / 488.6) |
| warm search `karl` first  |             76.3 / 89.4 |                               3.8 / 3.9 |
| hot search `karl` again   |             73.0 / 86.5 |                               3.3 / 4.3 |
| read VMD                  |           334.8 / 374.7 |                             73.3 / 75.0 |
| VMD catalog               |            77.9 / 121.9 |                               0.9 / 1.0 |
| VMD catalog hot           |               0.0 / 0.1 |                               0.1 / 0.1 |
| recursive extract         |       2,160.5 / 2,270.8 |                           164.9 / 169.7 |
| DDS hover cold            |           149.6 / 221.6 |                             28.1 / 36.0 |
| DDS hover warm            |               0.4 / 0.5 |                               0.7 / 1.5 |
| UV VMD catalog            |           186.4 / 205.2 |                             40.9 / 42.9 |
| UV bin clips              |         836.2 / 1,149.1 |                           111.6 / 116.3 |
| UV skeleton tech fallback |           175.6 / 233.6 |                               5.6 / 6.1 |
| UV existing skeleton      |           494.1 / 547.1 |                               1.1 / 1.6 |
| UV faction-mask bindings  |       1,572.8 / 1,887.7 |                             17.3 / 18.2 |
| UV catalog (context only) |             76.6 / 91.1 |          109.3 / 119.8 (not remeasured) |

## S18: Unit Viewer asset protocol and image cache

Windows, installed WH3, the 14 profiling mods, Node 24.14.0, K: game drive, OS file cache warm.

| Step                                    | Node S18-A median / max (ms) | Rust S18 median / max (ms) |
| --------------------------------------- | ---------------------------: | -------------------------: |
| catalog + session open, first           |                189.0 / 207.8 |              156.8 / 175.0 |
| catalog + session open, second          |                  46.1 / 68.7 |                42.4 / 44.2 |
| details Karl Franz (cold session)       |                239.5 / 273.5 |                60.2 / 82.5 |
| details longbeards                      |                 67.0 / 112.0 |                  2.3 / 2.5 |
| details hef spearmen                    |                  61.0 / 64.0 |                  2.0 / 2.2 |
| details orc boyz                        |                    8.7 / 9.4 |                  1.7 / 2.0 |
| details chaos warriors                  |                  59.5 / 69.0 |                  1.8 / 2.0 |
| prewarm roster (470 paths), cold        |                    373 / 574 |              101.9 / 135.0 |
| prewarm roster, warm                    |                      63 / 84 |                  5.4 / 5.5 |
| 200 icon requests, cold, total          |              29,310 / 30,363 |              132.4 / 143.5 |
| 200 icon requests, cold, per request    |                        146.6 |                        0.7 |
| 200 icon requests, cold, median latency |                       23,850 |              118.4 / 128.9 |
| 200 icon requests, warm, total          |                5,137 / 5,539 |                21.0 / 25.5 |
| 200 icon requests, warm, per request    |                         25.7 |                        0.1 |
| 200 icon requests, warm, median latency |                         14.5 |                11.8 / 14.2 |
| 50 DDS mask requests, cold, total       |                8,886 / 9,195 |              458.9 / 473.5 |
| 50 DDS mask requests, cold, per request |                          178 |                        9.2 |
| 50 DDS mask requests, warm, total       |                5,493 / 5,680 |              418.1 / 452.1 |
| 50 DDS mask requests, warm, per request |                          110 |                        8.4 |

## S20: Workshop optimizer and cache

Windows, Node 24.14.0, release addon SHA-256 `292ba0a0545e45fb64fb8eb61f2f29b8f3fd3d1eb0ac9cc7f4f531750cc24af9`, WH3AssetHost `0.6.0+9e57c82ac81b` (`output=57 scan=2 check=2`).

| Measurement                             | TypeScript S20-A |           Rust S20-3 | Scope                                                                                                                             |
| --------------------------------------- | ---------------: | -------------------: | --------------------------------------------------------------------------------------------------------------------------------- |
| Game identity                           |          15.0 ms |              6.10 ms | 271 vanilla packs, digest matched `c01437b61f5e3e371982a7c770989b8e`                                                              |
| Optimizable-pack inspection             |         198.6 ms |             71.56 ms | 378 Workshop packs, 211 optimizable in both runs, one batched Rust command                                                        |
| `buildExactKey` × 1,000                 |          96.1 ms | not separately timed | Key bytes matched the oracle over all eligible real-data cases                                                                    |
| `buildNarrowKey` × 1,000                |          16.3 ms | not separately timed | Key bytes matched the oracle over all eligible real-data cases                                                                    |
| Housekeeping, synthetic 300-entry cache |         662.7 ms |            145.47 ms | Both had 300 entries/reports, 500 aliases, one failure marker, and no removals. Rust used existing Workshop files as source paths |
| Cache info, synthetic 300-entry cache   |         391.5 ms |             25.33 ms | Same synthetic counts. Rust read 300 metadata files in the release addon                                                          |

| Input                             | Source bytes | First result   | Repeat result      | Output bytes |
| --------------------------------- | -----------: | -------------- | ------------------ | -----------: |
| `!ZC_GREENSKIN_RESKIN.pack`       |       22,320 | ready, 15.39 s | cache hit, 6.51 ms |        7,962 |
| `!@seb_wh3_realistic_flight.pack` |       44,048 | failed, 964 ms | `cached-failure`   |            — |
| `!ZC_EMPIRE_RESKIN.pack`          |      268,647 | ready, 14.68 s | cache hit, 9.52 ms |       71,414 |

## S21: Workshop staging and pack compression

The frozen Windows TypeScript oracle from `0948a12d` covers 378 Workshop packs and 539 Data-folder packs.

| Windows measurement                        |  TypeScript S21-A |      Rust fast-dev | Scope                                    |
| ------------------------------------------ | ----------------: | -----------------: | ---------------------------------------- |
| Paired Workshop analysis, cold / repeat    | 268.53 / 253.41 s |  392.74 / 379.41 s | 378 packs, sums of command times         |
| Paired Data-folder analysis, cold / repeat |   56.43 / 41.16 s |    57.49 / 41.20 s | 539 packs, sums of command times         |
| Copy staging with compression, cold / warm | 955.94 / 11.22 ms | 1,260.26 / 3.60 ms | Three copied Workshop packs, single runs |
| Staging plan, cold / warm                  |    6.56 / 2.70 ms |                  — | TypeScript planner only                  |
| Staging manifest read and parse            |           0.89 ms |                  — | TypeScript staging manifest only         |

| Windows measurement                        |  TypeScript S21-A |      Rust release | Scope                                                                        |
| ------------------------------------------ | ----------------: | ----------------: | ---------------------------------------------------------------------------- |
| Paired Workshop analysis, cold / repeat    | 268.53 / 253.41 s | 232.26 / 213.94 s | 378 packs, sums of command times                                             |
| Paired Data-folder analysis, cold / repeat |   56.43 / 41.16 s |   44.92 / 29.38 s | 539 packs, sums of command times                                             |
| Copy staging with compression, cold / warm | 955.94 / 11.22 ms |  1,020.9 / 7.6 ms | Three copied Workshop packs, median of 5 runs, temp folder on the C: drive   |
| Manual compress, three Workshop packs      | 21 / 175 / 192 ms | 27 / 218 / 316 ms | Single runs; TypeScript figures are from the frozen real-operations baseline |
| Live optimizing stage, cold / warm         |                 — |    28.3 s / 41 ms | Three real Workshop packs, real WH3AssetHost                                 |

## S22: Mixer startpos trim and campaign saves

Before S22 these ran in Node worker forks that called the napi ESF functions.

| Scenario                     | TypeScript fork: time / peak RSS | Rust in process: time | Baseline RSS | Peak RSS | Peak above baseline |
| ---------------------------- | -------------------------------: | --------------------: | -----------: | -------: | ------------------: |
| Mixer trim, cold             |                17.8 s / 1,008 MB |               16.98 s |      37.0 MB | 993.8 MB |              957 MB |
| Mixer trim, warm (cache hit) |                            29 ms |               37.2 ms |      37.2 MB |  63.6 MB |             26.6 MB |
| Save read                    |                  1.46 s / 414 MB |                1.35 s |      37.1 MB | 410.3 MB |              373 MB |
| Save write (one edit)        |                   6.4 s / 471 MB |                6.24 s |      37.4 MB | 466.1 MB |              429 MB |

## S23: Workshop optimizer scheduler and report store

Windows Node v24.14.0 loaded the release addon with SHA-256 `ce1ba2371ee8dbb486a9a531c165dd35ceea162c102d3860f3ec7be362636146`.

| Operation                             | S22 addon with TypeScript orchestration (ms) | S23 release (ms) |
| ------------------------------------- | -------------------------------------------: | ---------------: |
| Prepare and plan 20 mods, cold misses |                                       329.35 |           303.22 |
| Prepare and plan 20 mods, warm hits   |                                       350.25 |           359.75 |
| Optimize now, three produced mods     |                                       596.98 |           585.34 |
| Optimize now, warm nothing to do      |                                       140.91 |           140.94 |
| 20-mod report save                    |                                         1.53 |             1.86 |
| 20-mod report load                    |                                         0.32 |             5.93 |
| 300-mod report save                   |                                         2.10 |            10.80 |
| 300-mod report load                   |                                         7.67 |             7.68 |

## S24: app control, game logs, pack import and modding packs

Windows Node v24.14.0 loaded the release addon with SHA-256 `1fb4bfb1b92342e034193936a66db74584f7c3b5c7a56ffb67c84752e4eb7e25`.

| Operation                     | Input                                                                       | TypeScript (ms) | Rust release (ms) |
| ----------------------------- | --------------------------------------------------------------------------- | --------------: | ----------------: |
| `game_log_list`               | 200 script logs of about 4 KB plus `lua_mod_log.txt`                        |             5.7 |               8.0 |
| `pack_import_plan`            | folder of 2,000 files (40 directories, 5 percent TSV)                       |            72.5 |              20.1 |
| `rpfm_tsv_convert`            | 40,000 rows, 1.68 MB TSV, `unit_variants_tables` v5 from the bundled schema |           307.0 |              85.7 |
| `modding_folder_packs_create` | 20 folders of 101 files, 20 small TSVs                                      |         1,006.5 |             265.5 |
