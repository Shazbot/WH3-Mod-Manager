import * as zlib from "node:zlib";
import type { NativeBinding } from "../../src/native/loader";
import { lz4CompressFrame } from "./lz4Frame";

/** mulberry32: small deterministic PRNG. */
export const prng = (seed: number) => {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
};
export const randomBytes = (seed: number, n: number): Buffer => {
  const r = prng(seed);
  return Buffer.from(Array.from({ length: n }, () => Math.floor(r() * 256)));
};
export const textBytes = (n: number): Buffer =>
  Buffer.from("warhammer mod manager ".repeat(Math.ceil(n / 22)).slice(0, n));

export const MAX = 64 * 1024 * 1024;
export const prefixes = [0, 4, 8, 16, 20, 32, 33];

export const withPrefix = (payload: Buffer, n: number, random: boolean, seed: number): Buffer =>
  Buffer.concat([random ? randomBytes(seed, n) : Buffer.alloc(n), payload]);

const concatZstd = (...parts: Buffer[]) => Buffer.concat(parts.map((p) => zlib.zstdCompressSync(p)));
const skippableFrame = Buffer.concat([Buffer.from([0x50, 0x2a, 0x4d, 0x18, 3, 0, 0, 0]), Buffer.from([1, 2, 3])]);

/** The LZ4 frame of `plain` from the addon (byte-identical to the former the npm LZ4 package output, see the codec goldens). */
const nativeLz4 = (binding: NativeBinding, plain: Buffer) => binding.compressPayload(plain, "LZ4", 3);

export const payloads = async (binding: NativeBinding) => {
  const small = textBytes(100);
  const mib = Buffer.concat([textBytes(512 * 1024), randomBytes(5, 512 * 1024)]);
  const cases: Record<string, { compressed: Buffer; plain: Buffer }> = {
    "zstd small": { compressed: zlib.zstdCompressSync(small), plain: small },
    "zstd 1MiB": { compressed: zlib.zstdCompressSync(mib), plain: mib },
    // Node's zstdDecompressSync decoded only the first frame and ignored the rest.
    "zstd concatenated": { compressed: concatZstd(small, textBytes(300)), plain: small },
    "zstd skippable only": { compressed: skippableFrame, plain: Buffer.alloc(0) },
    "lz4 helper": { compressed: await lz4CompressFrame(mib), plain: mib },
    "deflate raw": { compressed: zlib.deflateRawSync(mib), plain: mib },
    zlib: { compressed: zlib.deflateSync(mib), plain: mib },
    "lz4 native": { compressed: await nativeLz4(binding, mib), plain: mib },
  };
  return cases;
};

export interface DecompressCase {
  label: string;
  buf: Buffer;
  max: number;
}

/** Every input of the differential / golden test, in a fixed order. */
export const differentialCases = async (binding: NativeBinding): Promise<DecompressCase[]> => {
  const cases: DecompressCase[] = [];
  // Equal labels (e.g. a cut of 5 bytes twice for a tiny frame) are the same input: keep the first.
  const seen = new Set<string>();
  const add = (label: string, buf: Buffer, max = MAX) => {
    if (seen.has(label)) return;
    seen.add(label);
    cases.push({ label, buf, max });
  };
  const all = await payloads(binding);

  for (const [name, { compressed }] of Object.entries(all)) {
    for (const n of prefixes) {
      for (const random of [false, true]) add(`${name} p${n} r${random}`, withPrefix(compressed, n, random, n + 7));
    }
  }
  for (const [name, { compressed }] of Object.entries(all)) {
    add(`${name} trailing`, Buffer.concat([compressed, randomBytes(3, 64)]));
    add(`${name} trailing zeros`, Buffer.concat([compressed, Buffer.alloc(8)]));
    for (const cut of [1, 2, 5, Math.floor(compressed.length / 2)]) {
      add(`${name} cut ${cut}`, compressed.subarray(0, Math.max(0, compressed.length - cut)));
    }
  }
  const extra = zlib.zstdCompressSync(textBytes(500));
  for (const size of [16383, 16384, 16385, 32768, 65536]) {
    const frame = zlib.zstdCompressSync(Buffer.alloc(size, 7));
    add(`frame ${size} + frame`, Buffer.concat([frame, extra]));
    add(`frame ${size} + frame capped`, Buffer.concat([frame, extra]), size);
    add(`frame ${size} + garbage`, Buffer.concat([frame, randomBytes(size, 9)]));
  }
  for (const [label, compressed] of [
    ["zstd", zlib.zstdCompressSync(Buffer.alloc(0))],
    ["deflate", zlib.deflateRawSync(Buffer.alloc(0))],
  ] as const) {
    add(`zero cap ${label}`, compressed, 0);
  }
  for (const n of [0, 1, 2, 3, 4, 5, 8, 16, 33, 100, 1000, 70000]) {
    add(`random ${n}`, randomBytes(n + 100, n));
    add(`zeros ${n}`, Buffer.alloc(n));
  }
  const plain = textBytes(5000);
  for (const [label, compressed] of [
    ["zstd", zlib.zstdCompressSync(plain)],
    ["lz4", await lz4CompressFrame(plain)],
    ["deflate", zlib.deflateRawSync(plain)],
    ["zlib", zlib.deflateSync(plain)],
  ] as const) {
    for (const max of [0, 4999, 5000, 5001]) add(`cap ${label} ${max}`, compressed, max);
  }
  const plain500 = textBytes(500);
  add(
    "both magics",
    Buffer.concat([
      Buffer.from([0x04, 0x22, 0x4d, 0x18, 0, 0, 0, 0]),
      Buffer.from([0x28, 0xb5, 0x2f, 0xfd, 1, 2, 3, 4]),
      zlib.zstdCompressSync(plain500),
    ]),
  );
  add(
    "lz4 then zstd",
    Buffer.concat([Buffer.alloc(4), await lz4CompressFrame(plain500), zlib.zstdCompressSync(plain500)]),
  );

  const small = [
    zlib.zstdCompressSync(textBytes(300)),
    await lz4CompressFrame(textBytes(300)),
    zlib.deflateRawSync(textBytes(300)),
    zlib.deflateSync(textBytes(300)),
  ];
  const pool = [
    ...small,
    ...small.map((s) => withPrefix(s, 4, true, 9)),
    ...small.map((s) => withPrefix(s, 16, false, 9)),
  ];
  const r = prng(12345);
  const pick = <T>(a: T[]) => a[Math.floor(r() * a.length)];
  for (let i = 0; i < 500; i++) {
    let buf = Buffer.from(pick(pool));
    const kind = Math.floor(r() * 4);
    if (kind === 0) {
      for (let k = 0; k < 1 + Math.floor(r() * 3); k++) buf[Math.floor(r() * buf.length)] ^= 1 << Math.floor(r() * 8);
    } else if (kind === 1) buf = buf.subarray(0, Math.floor(r() * buf.length));
    else if (kind === 2) {
      const other = pick(pool);
      const cut = Math.floor(r() * buf.length);
      buf = Buffer.concat([buf.subarray(0, cut), other.subarray(Math.floor(r() * other.length))]);
    } else buf = Buffer.concat([buf, randomBytes(i, Math.floor(r() * 40))]);
    add(`fuzz ${i} kind ${kind}`, buf, r() < 0.2 ? 200 : MAX);
  }
  return cases;
};
