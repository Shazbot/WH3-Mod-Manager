# Native benchmarks

## decompressPackedPayload (Milestone 1)

`node scripts/build-pack-core.mjs && node scripts/benchmark-native-decompress.mjs [pack]`. Decodes every compressed entry of vanilla `db.pack` (1604 entries, 8.2 MiB stored), sequentially, TS (`zlib` zstd/inflate + lz4-napi) versus Rust (sync below 64 KiB, libuv pool above). Windows, release build, second round (first is warm-up).

| Implementation | Total | Output throughput |
| --- | --- | --- |
| TS | 277 ms | 359 MiB/s |
| Native | 153 ms | 648 MiB/s |

Round 1 (warm-up): TS 270 ms, native 160 ms.

Event-loop delay (`monitorEventLoopDelay`, 1 ms resolution) is not a meaningful comparison in this script: the loop awaits promises back-to-back, so timer-based sampling barely runs (TS reported 0.0 ms, i.e. no samples; native 22 to 32 ms worst, from the sampling timer waiting behind pool completions). Real-world responsiveness gains come from the pool offload of large entries and were not isolated here.
