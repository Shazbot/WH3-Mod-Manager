// Regenerates native/crates/whmm-core/src/compress_frame_fixture.txt from lz4-napi and @mongodb-js/zstd.
// Usage: node scripts/gen-compress-frame-fixture.mjs
import { createRequire } from "node:module";
import { writeFileSync } from "node:fs";
const require = createRequire(import.meta.url);
const lz4 = require("lz4-napi");
const zstd = require("@mongodb-js/zstd");
const LEVEL = 3; // ZSTD_COMPRESSION_LEVEL

// Must match `mixed_input` in codec_bench.rs tests.
export const mixedInput = (n) => {
  const out = Buffer.alloc(n);
  let s = 0x12345678;
  for (let i = 0; i < n; i++) {
    const seg = Math.floor(i / 4096) % 3;
    if (seg === 0) out[i] = (i * 7) & 0xff;
    else if (seg === 1) {
      s ^= (s << 13) >>> 0; s >>>= 0;
      s ^= s >>> 17;
      s ^= (s << 5) >>> 0; s >>>= 0;
      out[i] = s & 0xff;
    } else out[i] = "abcdefgh".charCodeAt(i % 8);
  }
  return out;
};

const fnv64 = (buf) => {
  let h = 0xcbf29ce484222325n;
  for (const b of buf) { h ^= BigInt(b); h = (h * 0x100000001b3n) & 0xffffffffffffffffn; }
  return h.toString(16).padStart(16, "0");
};

const lines = ["# name codec inputLen frameLen fnv64(frame) [hex(frame) when small]"];
for (const [name, n] of [["empty", 0], ["one", 1], ["block", 65537], ["big", 5 * 1024 * 1024]]) {
  const input = mixedInput(n);
  for (const codec of ["LZ4", "ZSTD"]) {
    const frame = codec === "LZ4" ? await lz4.compressFrame(input) : await zstd.compress(input, LEVEL);
    lines.push([name, codec, n, frame.length, fnv64(frame), frame.length <= 64 ? frame.toString("hex") : ""].join(" ").trimEnd());
  }
}
writeFileSync(new URL("../native/crates/whmm-core/src/compress_frame_fixture.txt", import.meta.url), lines.join("\n") + "\n");
