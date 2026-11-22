# Native benchmarks

## decompressPackedPayload (Milestone 1)

`node scripts/build-pack-core.mjs && node scripts/benchmark-native-decompress.mjs [pack]`. Decodes every compressed entry of vanilla `db.pack` (1604 entries, 8.2 MiB stored), sequentially, TS (`zlib` zstd/inflate + lz4-napi) versus Rust (sync below 64 KiB, libuv pool above). Windows, release build, second round (first is warm-up).

| Implementation | Total | Output throughput |
| --- | --- | --- |
| TS | 277 ms | 359 MiB/s |
| Native | 153 ms | 648 MiB/s |

Round 1 (warm-up): TS 270 ms, native 160 ms.

Event-loop delay (`monitorEventLoopDelay`, 1 ms resolution) is not a meaningful comparison in this script: the loop awaits promises back-to-back, so timer-based sampling barely runs (TS reported 0.0 ms, i.e. no samples; native 22 to 32 ms worst, from the sampling timer waiting behind pool completions). Real-world responsiveness gains come from the pool offload of large entries and were not isolated here.

## Pack reader (Milestone 2)

`node scripts/build-pack-core.mjs && node scripts/benchmark-native-pack-index.mjs [data dir]`. Vanilla wh3 packs, the three with the most entries plus `db.pack`. Median of 7 runs after a warm-up, ms. Windows, release build, warm OS cache.

| Pack | Entries | Size | TS `readPackIndex` | Rust `open` | Rust `open` + `toCorePack()` |
| --- | --- | --- | --- | --- | --- |
| audio_en.pack | 184667 | 4686 MiB | 54.3 | 34.4 | 359.0 |
| audio_base.pack | 163352 | 5456 MiB | 38.3 | 26.9 | 315.3 |
| anim2.pack | 114260 | 717 MiB | 38.5 | 35.1 | 238.7 |
| db.pack | 1604 | 8 MiB | 0.5 | 0.3 | 2.9 |

All payloads of `db.pack` (1604 entries, sequential, median of 3): TS `openRawPackReadSession().readPayload` 188 ms (527 MiB/s), Rust `NativePackReader.readPayload` 221 ms (450 MiB/s). One libuv round trip per entry outweighs the faster decode for small entries.

Conclusion: do not swap `readPackIndex` in production. TS already indexes the largest vanilla packs in 40 to 55 ms; the Rust parse is only about 1.3x faster and building the JS object graph costs 6 to 9x more than TS parsing. The reader pays off only when the index stays in Rust (M3 batch job) and just results cross the boundary.
