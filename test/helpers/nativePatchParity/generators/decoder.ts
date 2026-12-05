import { readFileSync } from "node:fs";
import path from "node:path";

import { bytesOf } from "../bytes";
import { deflateRawStored, filler, lz4Frame, lz4Literals, lz4Sequence, zlibStored, zstdRawFrame } from "../codecs";
import { manifest, encode } from "../manifests";
import type { Bytes, DecodeInput } from "../types";

const TEXT = Buffer.from("native patch parity payload ".repeat(12));
/** `deflateRawSync` / `deflateSync` / `zstdCompressSync` (Node 24, level default) output of TEXT, frozen as constants. */
const REAL_RAW = Buffer.from("y0ssySxLVShILEnOUChILMosqVQoSKzMyU9MUcgblSNZDgA=", "base64");
const REAL_ZLIB = Buffer.from("eJzLSyzJLEtVKEgsSc5QKEgsyiypVChIrMzJT0xRyBuVI1kOAOZxfzk=", "base64");
const REAL_ZSTD = Buffer.from("KLUv/WBQAB0BAOBuYXRpdmUgcGF0Y2ggcGFyaXR5IHBheWxvYWQgAQDEvDqd", "base64");

const lz4Fixture = (kind: "plain" | "checksummed"): Buffer =>
  Buffer.from(
    (
      JSON.parse(
        readFileSync(path.join(__dirname, "..", "..", "..", "fixtures", "nativePatchManifestLz4Frames.json"), "utf8"),
      ) as Record<string, string>
    )[kind],
    "base64",
  );

type Options = {
  compressed?: boolean;
  max?: number;
  expected?: number;
  /** Junk bytes before the stored bytes in the file (`start_pos`). */
  startPos?: number;
  /** Junk bytes after them. */
  tail?: number;
  requiresAddon?: boolean;
  notes?: string;
  entryOverride?: Partial<DecodeInput["entry"]>;
  missingFile?: boolean;
  shortRead?: boolean;
  fileOverride?: Bytes;
};

const out: DecodeInput[] = [];
const dec = (name: string, covers: string[], description: string, stored: Buffer, options: Options = {}) => {
  const startPos = options.startPos ?? 0;
  const file: Bytes =
    options.fileOverride ?? bytesOf(Buffer.concat([filler(startPos, 0x11), stored, filler(options.tail ?? 0, 0x22)]));
  out.push({
    kind: "decoder",
    name: `decode-${name}`,
    description,
    covers: ["fn:readNativePatchPackEntry", ...covers],
    file,
    entry: {
      name: "whmm_patches/payload.wh3patch.json",
      file_size: stored.length,
      start_pos: startPos,
      is_compressed: options.compressed ?? true,
      ...options.entryOverride,
    },
    maxDecodedBytes: options.max,
    expectedDecodedBytes: options.expected,
    requiresAddon: options.requiresAddon,
    missingFile: options.missingFile,
    shortRead: options.shortRead,
    notes: options.notes,
  });
};

const d = (n: number) => `s2.diff-${n}`;
const small = Buffer.from("hello decoder");

// ---- zstd -------------------------------------------------------------------------------------------------------
dec(
  "zstd-declared-size-ok",
  [d(3)],
  "single-segment frame with a 1-byte content size",
  zstdRawFrame([small], { contentSize: small.length }),
  { requiresAddon: true },
);
dec(
  "zstd-flag1-size-300",
  [d(3)],
  "2-byte content size field (+256) over two raw blocks",
  zstdRawFrame([Buffer.alloc(100, 1), Buffer.alloc(200, 2)], { contentSize: 300 }),
  { requiresAddon: true },
);
dec(
  "zstd-flag2-size-70000",
  [d(3)],
  "4-byte content size field",
  zstdRawFrame([Buffer.alloc(70000, 3)], { contentSize: 70000 }),
  { requiresAddon: true },
);
dec(
  "zstd-real-compressed",
  [d(3)],
  "a real zstd frame (Node 24 zstdCompressSync) with a 2-byte content size",
  REAL_ZSTD,
  { requiresAddon: true },
);
dec("zstd-no-content-size", [d(3)], "frame without a content size is refused before decoding", zstdRawFrame([small]), {
  notes:
    "TS error `Zstandard frame omits its content size; refusing an unbounded decode`, then every later attempt fails",
});
dec(
  "zstd-declared-over-max",
  [d(3), d(6)],
  "declared size 1000 over a 100 byte bound is refused before decoding",
  zstdRawFrame([small], { contentSize: 1000 }),
  { max: 100 },
);
dec(
  "zstd-declared-mismatch",
  [d(3)],
  "declared 5, one raw block of 3 bytes: the zstd library refuses the frame",
  zstdRawFrame([Buffer.from("abc")], { contentSize: 5 }),
  { requiresAddon: true },
);
dec(
  "zstd-declared-smaller-than-block",
  [d(3)],
  "declared 3, one raw block of 13 bytes",
  zstdRawFrame([small], { contentSize: 3 }),
  { requiresAddon: true },
);
dec(
  "zstd-declared-zero",
  [d(3)],
  "declared 0 with an empty last block decodes to nothing",
  zstdRawFrame([Buffer.alloc(0)], { contentSize: 0 }),
  { requiresAddon: true },
);
dec(
  "zstd-truncated-block",
  [d(4)],
  "the frame is cut inside its raw block: partial output, then the declared-size comparison",
  zstdRawFrame([Buffer.alloc(40, 5)], { contentSize: 40 }).subarray(0, 30),
  { requiresAddon: true },
);
dec("zstd-truncated-header", [d(4)], "only the four magic bytes", Buffer.from([0x28, 0xb5, 0x2f, 0xfd]));
dec(
  "zstd-truncated-size-field-1",
  [d(4)],
  "magic and descriptor, the 1-byte size field missing",
  zstdRawFrame([], { contentSize: 3, cutHeaderAfterDescriptor: true }),
);
dec(
  "zstd-truncated-size-field",
  [d(4)],
  "descriptor promises an 8-byte size, 3 bytes follow",
  Buffer.concat([zstdRawFrame([], { contentSize: 2n ** 40n, cutHeaderAfterDescriptor: true }), Buffer.from([1, 2, 3])]),
);
dec(
  "zstd-size-beyond-safe-integer",
  [d(3)],
  "8-byte content size 2^60",
  zstdRawFrame([small], { contentSize: 2n ** 60n }),
);
dec(
  "zstd-size-8-bytes-over-max",
  [d(3), d(6)],
  "8-byte content size 2^40 over the bound",
  zstdRawFrame([small], { contentSize: 2n ** 40n }),
  { max: 1000 },
);
dec(
  "zstd-two-concatenated-frames",
  [d(5)],
  "two frames of 3 bytes; the first declares 3, the library decodes both",
  Buffer.concat([
    zstdRawFrame([Buffer.from("abc")], { contentSize: 3 }),
    zstdRawFrame([Buffer.from("def")], { contentSize: 3 }),
  ]),
  { requiresAddon: true },
);
dec(
  "zstd-trailing-garbage",
  [d(5)],
  "a valid frame followed by non-frame bytes",
  Buffer.concat([zstdRawFrame([small], { contentSize: small.length }), Buffer.from([1, 2, 3, 4, 5, 6])]),
  { requiresAddon: true },
);
dec(
  "zstd-magic-at-4",
  [d(1)],
  "four filler bytes, then the frame (magic only at offset 4)",
  Buffer.concat([filler(4), zstdRawFrame([small], { contentSize: small.length })]),
  { requiresAddon: true },
);
dec(
  "zstd-magic-at-0-and-4",
  [d(1)],
  "magic at 0 and 4: the frame at 0 is invalid, the frame at 4 decodes (TS tries 0 first, Rust 4 first)",
  Buffer.concat([Buffer.from([0x28, 0xb5, 0x2f, 0xfd]), zstdRawFrame([small], { contentSize: small.length })]),
  { requiresAddon: true },
);
dec(
  "zstd-magic-at-0-and-4-both-invalid",
  [d(1)],
  "magic at 0 and 4, neither frame decodes: error texts in attempt order",
  Buffer.concat([Buffer.from([0x28, 0xb5, 0x2f, 0xfd]), Buffer.from([0x28, 0xb5, 0x2f, 0xfd, 0x28, 0x01, 0x02, 0x03])]),
  { requiresAddon: true },
);
dec(
  "zstd-offsets-0-and-4-different-structural-texts",
  [d(1)],
  "magic at 0 and 4 with different structural failures: the frame at 0 declares 181 bytes (over the 100-byte bound), the frame at 4 omits its content size; the 3+3 join shows the attempt order (0 first, then 4)",
  Buffer.from([0x28, 0xb5, 0x2f, 0xfd, 0x28, 0xb5, 0x2f, 0xfd, 0x00, 0x00, 0x00, 0x00]),
  { max: 100 },
);
dec(
  "zstd-magic-at-20",
  [d(1)],
  "frame at offset 20: found by the 0..32 scan",
  Buffer.concat([filler(20), zstdRawFrame([small], { contentSize: small.length })]),
  { requiresAddon: true },
);
dec(
  "zstd-magic-at-32",
  [d(1)],
  "frame at offset 32: the last scanned offset",
  Buffer.concat([filler(32), zstdRawFrame([small], { contentSize: small.length })]),
  { requiresAddon: true },
);
dec(
  "zstd-magic-at-33",
  [d(1)],
  "frame at offset 33: beyond the scan, nothing decodes",
  Buffer.concat([filler(33), zstdRawFrame([small], { contentSize: small.length })]),
);
dec(
  "zstd-dictionary-id-field",
  [d(3)],
  "descriptor with a 1-byte dictionary id: header size computed past it, the library refuses (no dictionary)",
  zstdRawFrame([small], { contentSize: small.length, dictionaryIdSize: 1 }),
  { requiresAddon: true },
);
dec(
  "zstd-skippable-frame",
  [d(2), d(9)],
  "skippable-frame magic 50 2A 4D 18 with 4 payload bytes: nothing tries zstd",
  Buffer.from([0x50, 0x2a, 0x4d, 0x18, 4, 0, 0, 0, 1, 2, 3, 4]),
);
dec(
  "zstd-skippable-frame-at-4",
  [d(2), d(9)],
  "skippable frame after 4 filler bytes",
  Buffer.concat([filler(4), Buffer.from([0x50, 0x2a, 0x4d, 0x18, 0, 0, 0, 0])]),
);

// ---- LZ4 --------------------------------------------------------------------------------------------------------
const lz4Text = Buffer.from("lz4 frame payload, lz4 frame payload!");
const stored = (data: Buffer) => ({ stored: data });
dec(
  "lz4-fixture-plain",
  [d(11)],
  "npm LZ4 package frame without sizes or checksums (frozen fixture)",
  lz4Fixture("plain"),
);
dec(
  "lz4-fixture-checksummed",
  [d(11)],
  "npm LZ4 package frame with block and content checksums (frozen fixture)",
  lz4Fixture("checksummed"),
);
dec("lz4-stored-block", [d(7)], "one uncompressed block", lz4Frame([stored(lz4Text)], lz4Text));
dec(
  "lz4-literal-block",
  [d(7)],
  "one compressed block of literals",
  lz4Frame([{ compressed: lz4Literals(lz4Text) }], lz4Text),
);
const matchBlock = Buffer.concat([lz4Sequence(Buffer.from("abcd"), 4, 12), lz4Literals(Buffer.from("!"))]);
const matchOut = Buffer.from("abcdabcdabcdabcd!");
dec("lz4-match-block", [d(7)], "literals plus an overlapping match", lz4Frame([{ compressed: matchBlock }], matchOut));
dec(
  "lz4-content-size-ok",
  [d(8)],
  "content size equals the output",
  lz4Frame([stored(lz4Text)], lz4Text, { contentSize: "auto" }),
);
dec(
  "lz4-content-size-wrong",
  [d(8)],
  "content size 5, output 37 bytes",
  lz4Frame([stored(lz4Text)], lz4Text, { contentSize: 5 }),
);
dec(
  "lz4-content-size-over-max",
  [d(8)],
  "content size 1000 over the 100 byte bound is refused up front",
  lz4Frame([stored(lz4Text)], lz4Text, { contentSize: 1000 }),
  { max: 100 },
);
dec(
  "lz4-content-size-over-safe-integer",
  [d(8)],
  "content size 2^60",
  lz4Frame([stored(lz4Text)], lz4Text, { contentSize: Number(2n ** 60n) }),
);
dec(
  "lz4-header-checksum-bad",
  [d(11)],
  "corrupt header checksum",
  lz4Frame([stored(lz4Text)], lz4Text, { corruptHeaderChecksum: true }),
);
dec(
  "lz4-block-checksum-ok",
  [d(11)],
  "valid block checksum",
  lz4Frame([stored(lz4Text)], lz4Text, { blockChecksum: true }),
);
dec(
  "lz4-block-checksum-bad",
  [d(11)],
  "corrupt block checksum",
  lz4Frame([{ stored: lz4Text, corruptChecksum: true }], lz4Text, { blockChecksum: true }),
);
dec(
  "lz4-content-checksum-ok",
  [d(11)],
  "valid content checksum",
  lz4Frame([stored(lz4Text)], lz4Text, { contentChecksum: true }),
);
dec(
  "lz4-content-checksum-bad",
  [d(11)],
  "corrupt content checksum",
  lz4Frame([stored(lz4Text)], lz4Text, { contentChecksum: true, corruptContentChecksum: true }),
);
dec(
  "lz4-all-checksums-and-size-ok",
  [d(11)],
  "header, block and content checksums with a content size",
  lz4Frame([{ compressed: matchBlock }], matchOut, { blockChecksum: true, contentChecksum: true, contentSize: "auto" }),
);
dec(
  "lz4-dictionary-flag",
  [d(9)],
  "dictionary id flag with a 4-byte id",
  lz4Frame([stored(lz4Text)], lz4Text, { dictionaryId: 7 }),
);
dec(
  "lz4-reserved-flag-bit",
  [d(9)],
  "FLG reserved bit 0x02",
  lz4Frame([stored(lz4Text)], lz4Text, { reservedFlag: true }),
);
dec("lz4-bd-reserved-bits", [d(9)], "BD reserved bit 0x01", lz4Frame([stored(lz4Text)], lz4Text, { bdReserved: 0x01 }));
dec("lz4-version-0", [d(9)], "version bits 00", lz4Frame([stored(lz4Text)], lz4Text, { version: 0 }));
dec("lz4-version-2", [d(9)], "version bits 10", lz4Frame([stored(lz4Text)], lz4Text, { version: 2 }));
for (const code of [3, 4, 5, 6, 7]) {
  dec(
    `lz4-block-code-${code}`,
    [d(9)],
    `block maximum size code ${code}`,
    lz4Frame([stored(lz4Text)], lz4Text, { blockCode: code }),
  );
}
dec(
  "lz4-block-over-maximum",
  [d(9)],
  "block header declares 65537 bytes with the 64 KiB code",
  lz4Frame([{ stored: lz4Text, declaredSize: 65537 }], lz4Text, { blockCode: 4 }),
);
dec(
  "lz4-block-size-zero-declared",
  [d(9)],
  "compressed block whose header says 0 bytes ends the frame early",
  lz4Frame([{ compressed: lz4Literals(lz4Text), declaredSize: 0 }], lz4Text),
);
dec(
  "lz4-block-truncated",
  [d(11)],
  "block header promises more bytes than the payload holds",
  lz4Frame([{ compressed: lz4Literals(lz4Text), declaredSize: 200 }], lz4Text),
);
dec("lz4-missing-end-mark", [d(11)], "no end mark", lz4Frame([stored(lz4Text)], lz4Text, { omitEndMark: true }));
dec("lz4-truncated-header", [d(11)], "six bytes", lz4Frame([], Buffer.alloc(0)).subarray(0, 6));
dec(
  "lz4-truncated-content-size",
  [d(8)],
  "content size flag, 3 of 8 bytes",
  lz4Frame([], Buffer.alloc(0), { contentSize: 0 }).subarray(0, 4 + 2 + 3),
);
dec(
  "lz4-header-only-seven-bytes",
  [d(11)],
  "magic, FLG, BD and the checksum, then nothing",
  lz4Frame([], Buffer.alloc(0), { omitEndMark: true }),
);
const twoBlocksIndependentOut = Buffer.from("abcdefgh" + "abcdefgh");
const linkedFrame = (independent: boolean) =>
  lz4Frame(
    [stored(Buffer.from("abcdefgh")), { compressed: Buffer.concat([Buffer.from([0x04, 8, 0]), Buffer.from([0x00])]) }],
    twoBlocksIndependentOut,
    { independent },
  );
dec(
  "lz4-linked-blocks-match-previous",
  [d(7)],
  "linked blocks: the second block copies from the first",
  linkedFrame(false),
);
dec(
  "lz4-independent-blocks-bad-offset",
  [d(7)],
  "independent blocks: the same match offset reaches into the previous block",
  linkedFrame(true),
);
dec(
  "lz4-match-offset-zero",
  [d(7)],
  "match offset 0",
  lz4Frame(
    [{ compressed: Buffer.concat([lz4Sequence(Buffer.from("abcd"), 0, 4), lz4Literals(Buffer.alloc(0))]) }],
    Buffer.alloc(0),
  ),
);
dec(
  "lz4-literals-overrun",
  [d(7)],
  "literal length 5 with 1 byte left",
  lz4Frame([{ compressed: Buffer.from([0x50, 0x41]) }], Buffer.alloc(0)),
);
dec(
  "lz4-truncated-literal-length",
  [d(7)],
  "literal length extension runs off the block",
  lz4Frame([{ compressed: Buffer.from([0xf0]) }], Buffer.alloc(0)),
);
dec(
  "lz4-truncated-match-offset",
  [d(7)],
  "match offset cut after one byte",
  lz4Frame([{ compressed: Buffer.from([0x10, 0x41, 0x01]) }], Buffer.alloc(0)),
);
dec(
  "lz4-truncated-match-length",
  [d(7)],
  "match length extension runs off the block",
  lz4Frame([{ compressed: Buffer.from([0x1f, 0x41, 0x01, 0x00]) }], Buffer.alloc(0)),
);
dec(
  "lz4-match-over-limit",
  [d(8)],
  "a match that runs past the 20 byte bound",
  lz4Frame(
    [{ compressed: Buffer.concat([lz4Sequence(Buffer.from("abcd"), 4, 60), lz4Literals(Buffer.alloc(0))]) }],
    Buffer.alloc(0),
  ),
  { max: 20 },
);
dec(
  "lz4-output-over-max",
  [d(6)],
  "a stored block of 200 bytes over a 100 byte bound",
  lz4Frame([stored(Buffer.alloc(200, 4))], Buffer.alloc(200, 4)),
  { max: 100 },
);
dec(
  "lz4-trailing-bytes-after-end-mark",
  [d(7)],
  "bytes after the end mark are ignored",
  lz4Frame([stored(lz4Text)], lz4Text, { trailing: Buffer.from([1, 2, 3, 4, 5]) }),
);
dec(
  "lz4-two-concatenated-frames",
  [d(7)],
  "only the first frame is returned",
  Buffer.concat([
    lz4Frame([stored(lz4Text)], lz4Text),
    lz4Frame([stored(Buffer.from("second frame"))], Buffer.from("second frame")),
  ]),
);
dec(
  "lz4-trailing-after-content-checksum",
  [d(7)],
  "garbage after a checksummed frame",
  lz4Frame([stored(lz4Text)], lz4Text, { contentChecksum: true, trailing: Buffer.from("garbage!") }),
);
dec(
  "lz4-magic-at-4",
  [d(1)],
  "four filler bytes then the frame",
  Buffer.concat([filler(4), lz4Frame([stored(lz4Text)], lz4Text)]),
);
dec("lz4-magic-at-20", [d(1)], "frame at offset 20", Buffer.concat([filler(20), lz4Frame([stored(lz4Text)], lz4Text)]));
dec(
  "lz4-magic-at-33",
  [d(1)],
  "frame at offset 33: beyond the scan",
  Buffer.concat([filler(33), lz4Frame([stored(lz4Text)], lz4Text)]),
);
dec(
  "lz4-legacy-magic",
  [d(9)],
  "legacy frame magic 02 21 4C 18",
  Buffer.from([0x02, 0x21, 0x4c, 0x18, 1, 0, 0, 0, 0x10, 0x41]),
);
dec(
  "lz4-skippable-magic",
  [d(9)],
  "LZ4 skippable frame magic 50 2A 4D 18",
  Buffer.from([0x50, 0x2a, 0x4d, 0x18, 2, 0, 0, 0, 0x10, 0x41]),
);
dec(
  "lz4-large-multi-block",
  [d(7)],
  "three stored blocks of 1000 bytes with the 64 KiB code (output buffer growth)",
  lz4Frame(
    [stored(Buffer.alloc(1000, 1)), stored(Buffer.alloc(1000, 2)), stored(Buffer.alloc(1000, 3))],
    Buffer.concat([Buffer.alloc(1000, 1), Buffer.alloc(1000, 2), Buffer.alloc(1000, 3)]),
  ),
);
dec(
  "lz4-manifest-hand-built",
  [d(11)],
  "a manifest-sized JSON text in one compressed literal block",
  lz4Frame([{ compressed: lz4Literals(encode(manifest())) }], encode(manifest())),
);

// ---- inflate ----------------------------------------------------------------------------------------------------
const rawStored = deflateRawStored(small);
const zlibStream = zlibStored(small);
for (const offset of [0, 4, 8, 12, 16, 20, 24, 3]) {
  dec(
    `inflate-raw-at-${offset}`,
    [d(1), d(14)],
    `raw deflate stream at offset ${offset}`,
    Buffer.concat([filler(offset), rawStored]),
  );
  dec(
    `inflate-zlib-at-${offset}`,
    [d(1), d(14)],
    `zlib stream at offset ${offset}`,
    Buffer.concat([filler(offset), zlibStream]),
  );
}
dec("inflate-real-raw-at-0", [d(14)], "real deflate-raw output (Node 24)", REAL_RAW);
dec("inflate-real-zlib-at-0", [d(14)], "real zlib output (Node 24)", REAL_ZLIB);
dec("inflate-real-raw-at-4", [d(14)], "real deflate-raw output after 4 bytes", Buffer.concat([filler(4), REAL_RAW]));
dec(
  "inflate-trailing-garbage",
  [d(14)],
  "bytes after the end of the deflate stream",
  Buffer.concat([rawStored, Buffer.from([9, 9, 9, 9])]),
);
dec(
  "inflate-zlib-bad-adler",
  [d(14)],
  "zlib stream with a corrupt Adler-32",
  (() => {
    const copy = Buffer.from(zlibStream);
    copy[copy.length - 1] ^= 0xff;
    return copy;
  })(),
);
dec(
  "inflate-over-max",
  [d(6), d(14)],
  "stored deflate block of 200 bytes over a 100 byte bound",
  deflateRawStored(Buffer.alloc(200, 5)),
  { max: 100 },
);
dec("inflate-max-zero", [d(6), d(14)], "a zero byte bound reaches Node's maxOutputLength >= 1 check", rawStored, {
  max: 0,
});
dec(
  "inflate-garbage-no-codec",
  [d(11)],
  "eight bytes no codec accepts: first three and last three errors",
  Buffer.from([1, 2, 3, 4, 5, 6, 7, 8]),
);
dec(
  "inflate-garbage-long-error-list",
  [d(11)],
  "40 bytes of 0xAA: offsets 4, 0, 8, 12, 16 in raw and zlib forms give 10 errors, first 3 plus last 3 kept",
  filler(40),
);
dec(
  "inflate-garbage-one-offset",
  [d(11)],
  "five bytes: only offset 4 and 0 are tried (4 errors, all shown)",
  filler(5),
);

// ---- sizes, index and file checks --------------------------------------------------------------------------------
dec("empty-compressed", [d(10)], "a compressed entry with no bytes", Buffer.alloc(0));
dec("empty-uncompressed", [d(10)], "an uncompressed entry with no bytes", Buffer.alloc(0), { compressed: false });
dec("uncompressed-ok", [d(12)], "uncompressed bytes pass through", small, { compressed: false });
dec("uncompressed-with-start-pos", [d(12)], "entry in the middle of the file", small, {
  compressed: false,
  startPos: 7,
  tail: 5,
});
dec("uncompressed-over-bound", [d(6)], "13 bytes over a 5 byte bound", small, { compressed: false, max: 5 });
dec("uncompressed-exactly-bound", [d(6)], "13 bytes at a 13 byte bound", small, { compressed: false, max: 13 });
dec("stored-over-bounded-read-limit", [d(6), d(12)], "stored size 2 MiB over a 10 byte bound plus 1 MiB", small, {
  compressed: true,
  max: 10,
  entryOverride: { file_size: 2 * 1024 * 1024 },
});
dec(
  "stored-at-bounded-read-limit-uncompressed",
  [d(6), d(12)],
  "uncompressed, stored size 1 MiB + 10 over a 10 byte bound: the read limit passes, the uncompressed bound fails",
  small,
  {
    compressed: false,
    max: 10,
    entryOverride: { file_size: 1024 * 1024 + 10 },
    fileOverride: { padded: { text: "", length: 1024 * 1024 + 10, fill: "\u0001" } },
  },
);
dec("index-range-past-file-end", [d(12)], "file_size 20 on a 13 byte file", small, {
  compressed: false,
  entryOverride: { file_size: 20 },
});
dec("index-range-start-past-end", [d(12)], "start_pos beyond the file", small, {
  compressed: false,
  entryOverride: { start_pos: 100 },
});
dec("index-negative-size", [d(12)], "negative file_size", small, {
  compressed: false,
  entryOverride: { file_size: -1 },
});
dec("index-negative-start", [d(12)], "negative start_pos", small, {
  compressed: false,
  entryOverride: { start_pos: -1 },
});
dec("index-unsafe-size", [d(12)], "file_size 2^53", small, {
  compressed: false,
  entryOverride: { file_size: 9007199254740992 },
});
dec("index-unsafe-start", [d(12)], "start_pos 2^53", small, {
  compressed: false,
  entryOverride: { start_pos: 9007199254740992 },
});
dec("index-fractional-size", [d(12)], "file_size 1.5", small, { compressed: false, entryOverride: { file_size: 1.5 } });
dec("short-read", [d(12)], "the read returns one byte fewer than asked (stubbed readSync)", small, {
  compressed: false,
  shortRead: true,
});
dec("expected-size-match", [d(12)], "expected decoded size equals", small, {
  compressed: false,
  expected: small.length,
});
dec("expected-size-mismatch-uncompressed", [d(12)], "expected 5, 13 bytes", small, { compressed: false, expected: 5 });
dec(
  "expected-size-mismatch-compressed",
  [d(12)],
  "compressed entry decodes to 13 bytes, expected 99",
  zlibStored(small),
  { expected: 99 },
);
dec(
  "missing-pack-file",
  [d(13)],
  "the pack file does not exist: the OS error text is compared as its code and path (ENOENT <path>)",
  small,
  { compressed: false, missingFile: true },
);
dec("default-bound-text", [d(11)], "undecodable bytes with the default 512 MiB bound in the message", filler(9));
dec("manifest-bound-text", [d(11)], "undecodable bytes with an 8 MiB bound", filler(9), { max: 8 * 1024 * 1024 });

export const decoderFixtures = (): DecodeInput[] => out;
