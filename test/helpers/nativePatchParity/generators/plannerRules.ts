import { bytesOf, padded, sha256Hex } from "../bytes";
import { lz4Frame } from "../codecs";
import { encode, manifest, TARGET_SHA256, withParameters, type Json } from "../manifests";
import { broken, e, fx, missingAsset, mf, named, ok, pk, warn } from "./plannerKit";

const hexSha = (value: Buffer | string) => sha256Hex(value);
const withBlocks = (id: string, blocks: Json[], extra: Json = {}) => manifest(id, "1.0.0", { blocks, ...extra });
const zeroBlock = (id: string, size: number, extra: Json = {}) => ({
  id,
  size,
  alignment: 16,
  protection: "rw",
  source: { zero: true },
  ...extra,
});

// =====================================================================================================================
// Selection
// =====================================================================================================================
fx(
  "sel-higher-version-in-lower-priority-pack",
  ["s3.sel.version"],
  "2.0.0 in the lower-priority pack beats 1.0.0 in the higher one",
  [pk("low", [mf("p", named("sel.pkg", "2.0.0", "two"))]), pk("high", [mf("p", named("sel.pkg", "1.0.0", "one"))])],
);
fx(
  "sel-prerelease-precedence",
  ["s3.sel.version"],
  "a release beats its prerelease; prerelease identifiers compare numerically",
  [
    pk("a", [
      mf("a", named("pre.a", "1.0.0-beta.2", "beta2")),
      mf("b", named("pre.a", "1.0.0-beta.11", "beta11")),
      mf("c", named("pre.b", "1.0.0-beta.1", "beta1")),
      mf("d", named("pre.b", "1.0.0", "release")),
      mf("e", named("pre.c", "1.0.0-alpha", "alpha")),
      mf("f", named("pre.c", "1.0.0-alpha.1", "alpha1")),
    ]),
  ],
);
fx("sel-equal-version-priority-wins", ["s3.sel.priority"], "equal versions: the higher priority pack wins", [
  pk("low", [mf("p", named("sel.pkg", "1.0.0", "low"))]),
  pk("high", [mf("p", named("sel.pkg", "1.0.0", "high"))]),
]);
fx(
  "sel-equal-version-lower-priority-listed-later",
  ["s3.sel.priority"],
  "equal versions: the higher-priority pack is listed first in the enabled order but has a higher priority number",
  [
    pk("first", [mf("p", named("sel.pkg", "1.0.0", "first"))], { priority: 9 }),
    pk("second", [mf("p", named("sel.pkg", "1.0.0", "second"))], { priority: 2 }),
  ],
);
fx(
  "sel-build-metadata-ignored",
  ["s3.sel.build-metadata", "s3.sel.priority"],
  "1.0.0+low and 1.0.0+high have equal precedence: priority decides",
  [
    pk("lowpack", [mf("a", named("sel.pkg", "1.0.0+low", "meta-low"))], { priority: 0 }),
    pk("highpack", [mf("b", named("sel.pkg", "1.0.0+high", "meta-high"))], { priority: 10 }),
  ],
);
fx(
  "sel-build-metadata-same-pack-path-tiebreak",
  ["s3.sel.build-metadata", "s3.sel.path-tiebreak"],
  "equal precedence in one pack: the smaller normalized path wins",
  [pk("a", [mf("b", named("sel.pkg", "1.0.0+b", "meta-b")), mf("a", named("sel.pkg", "1.0.0+a", "meta-a"))])],
);
fx(
  "sel-path-tiebreak-case-and-separators",
  ["s3.sel.path-tiebreak"],
  "ties compare lower-cased normalized paths: B < c < D",
  [
    pk("a", [
      e("whmm_patches\\D.wh3patch.json", encode(named("t.pkg", "1.0.0", "D"))),
      e("whmm_patches/B.wh3patch.json", encode(named("t.pkg", "1.0.0", "B"))),
      e("whmm_patches/c.wh3patch.json", encode(named("t.pkg", "1.0.0", "c"))),
    ]),
  ],
);
fx(
  "sel-lower-priority-pack-listed-first-tie",
  ["s3.sel.priority"],
  "the path tie-break never crosses packs",
  [
    pk("one", [mf("z", named("t.pkg", "1.0.0", "one-z"))]),
    pk("two", [mf("a", named("t.pkg", "1.0.0", "two-a"))], { priority: 0 }),
  ],
  { enabled: ["one", "two"] },
);

// =====================================================================================================================
// Composition
// =====================================================================================================================
fx("comp-more-than-256-packages", ["s3.comp.more-than-256"], "257 selected packages", [
  pk("a", [
    e("whmm_patches/m{i}.wh3patch.json", encode(manifest("bulk.{i}")).toString("utf8"), { repeat: { count: 257 } }),
  ]),
]);
fx(
  "comp-256-packages-ok",
  ["s3.comp.more-than-256", "s3.sel.sorted-by-id"],
  "256 selected packages pass (ids sort ordinally: bulk.0010 after bulk.0009)",
  [
    pk("a", [
      e("whmm_patches/m{i}.wh3patch.json", encode(manifest("bulk.{i}")).toString("utf8"), { repeat: { count: 256 } }),
    ]),
  ],
);
const tgt = (hash: string) => ({ target: { id: "game", filename: "Warhammer3.exe", machine: "amd64", sha256: hash } });
fx("comp-different-target-hashes", ["s3.comp.target-hashes"], "two packages declare different Warhammer3.exe hashes", [
  pk("a", [
    mf("a", manifest("hash.a", "1.0.0", tgt("a".repeat(64)))),
    mf("b", manifest("hash.b", "1.0.0", tgt("b".repeat(64)))),
    mf("c", ok("hash.none")),
  ]),
]);
fx("comp-requires-missing", ["s3.comp.requires"], "a required package is not selected", [
  pk("a", [mf("a", manifest("dep.a", "1.0.0", { requires: [{ id: "dep.missing", version: "1.0.0" }] }))]),
]);
fx("comp-requires-wrong-version", ["s3.comp.requires"], "a required package is selected at another version string", [
  pk("a", [
    mf("a", manifest("dep.a", "1.0.0", { requires: [{ id: "dep.b", version: "1.0.0" }] })),
    mf("b", named("dep.b", "1.0.1", "b")),
  ]),
]);
fx("comp-requires-ok", ["s3.comp.requires"], "a satisfied dependency", [
  pk("a", [
    mf("a", manifest("dep.a", "1.0.0", { requires: [{ id: "dep.b", version: "1.0.0" }] })),
    mf("b", ok("dep.b")),
  ]),
]);
fx("comp-conflicts", ["s3.comp.conflicts"], "a conflicting package is selected: both ids are implicated", [
  pk("a", [mf("a", manifest("con.a", "1.0.0", { conflicts: ["con.b"] })), mf("b", ok("con.b"))]),
]);
fx(
  "comp-conflicts-warn-side-skipped",
  ["s3.comp.conflicts", "s3.retry.warn-skip", "s3.retry.error-package-ids"],
  "con.b (warn) is skipped for a conflict declared by con.a (abort); con.a then applies",
  [pk("a", [mf("a", manifest("con.a", "1.0.0", { conflicts: ["con.b"] })), mf("b", warn("con.b"))])],
);
fx("comp-claims-shared", ["s3.comp.claims"], "two packages claim one (domain, key)", [
  pk("a", [
    mf("a", manifest("claim.a", "1.0.0", { claims: [{ domain: "unit", key: "x" }] })),
    mf("b", manifest("claim.b", "1.0.0", { claims: [{ domain: "unit", key: "x" }] })),
  ]),
]);
fx("comp-claims-distinct-ok", ["s3.comp.claims"], "claims that differ in domain or key do not collide", [
  pk("a", [
    mf("a", manifest("claim.a", "1.0.0", { claims: [{ domain: "unit", key: "x" }] })),
    mf(
      "b",
      manifest("claim.b", "1.0.0", {
        claims: [
          { domain: "unit", key: "y" },
          { domain: "other", key: "x" },
        ],
      }),
    ),
  ]),
]);
const write = (id: string, rva: string, expected: string, bytes = "cc".repeat(expected.length / 2)) => ({
  id,
  at: { module: "game", rva },
  expected,
  bytes,
});
fx("comp-write-overlap", ["s3.comp.write-overlap"], "module writes of two packages overlap by one byte", [
  pk("a", [
    mf("a", manifest("wr.a", "1.0.0", { writes: [write("w", "0x1000", "90909090")] })),
    mf("b", manifest("wr.b", "1.0.0", { writes: [write("w", "0x1003", "9090")] })),
  ]),
]);
fx("comp-write-adjacent-ok", ["s3.comp.write-overlap"], "adjacent module writes do not overlap", [
  pk("a", [
    mf("a", manifest("wr.a", "1.0.0", { writes: [write("w", "0x1000", "90909090")] })),
    mf("b", manifest("wr.b", "1.0.0", { writes: [write("w", "0x1004", "9090")] })),
  ]),
]);
fx("comp-write-overlap-same-package", ["s3.comp.write-overlap"], "two writes of one package overlap", [
  pk("a", [
    mf("a", manifest("wr.a", "1.0.0", { writes: [write("w1", "0x2000", "90909090"), write("w2", "0x2002", "9090")] })),
  ]),
]);
fx(
  "comp-write-overlap-hex-rva-case",
  ["s3.comp.write-overlap"],
  "RVAs spelled with different hex case and zeros are normalized by BigInt",
  [
    pk("a", [
      mf("a", manifest("wr.a", "1.0.0", { writes: [write("w", "0xABC0", "9090")] })),
      mf("b", manifest("wr.b", "1.0.0", { writes: [write("w", "0x0abc1", "9090")] })),
    ]),
  ],
);
fx(
  "comp-payload-total-over-512mib",
  ["s3.comp.payload-total-limit"],
  "declared block sizes of one package sum past 512 MiB (not allocated)",
  [
    pk("a", [
      mf(
        "a",
        withBlocks("big.a", [
          ...Array.from({ length: 8 }, (_, i) => zeroBlock(`b${i}`, 64 * 1024 * 1024)),
          zeroBlock("extra", 1),
        ]),
      ),
    ]),
  ],
);
fx(
  "comp-payload-total-over-512mib-skips-warn",
  ["s3.comp.payload-total-limit", "s3.retry.empty-ids-all", "s3.retry.warn-skip"],
  "the total-limit error implicates every package: the warn one is skipped, then the abort one fits",
  [
    pk("a", [
      mf(
        "a",
        withBlocks(
          "big.a",
          Array.from({ length: 5 }, (_, i) => zeroBlock(`b${i}`, 64 * 1024 * 1024)),
          { on_failure: "warn" },
        ),
      ),
      mf(
        "b",
        withBlocks(
          "big.b",
          Array.from({ length: 4 }, (_, i) => zeroBlock(`b${i}`, 64 * 1024 * 1024)),
        ),
      ),
    ]),
  ],
  { notes: "the surviving package allocates 256 MiB of zero blocks" },
);
fx(
  "comp-validation-error-aborts-selected-version",
  ["s3.comp.validation-error", "s3.disc.invalid-kept-for-selection"],
  "a kept invalid candidate that wins selection fails composition",
  [pk("a", [mf("a", broken("bad.pkg", "warn")), mf("b", warn("other.pkg"))])],
);

// =====================================================================================================================
// References, fixups and parameters (validateReferenceSymbols, validateFixupAndParameterFields)
// =====================================================================================================================
const chain = (depth: number): Json => {
  let value: Json = { module: "game", rva: "0x1000" };
  for (let level = 0; level < depth; level++) {
    value = { relative: { from: value, kind: "rel32", operand_offset: 0, instruction_end_offset: 4 } };
  }
  return value;
};
const refCases: Array<[string, string, string, Json]> = [
  [
    "unknown-block",
    "s3.ref.unknown-block",
    "a symbol points at an unknown block",
    { symbols: { s: { block: "nope", offset: 0 } } },
  ],
  [
    "block-offset-exceeds",
    "s3.ref.block-offset",
    "a block reference past the block size",
    { symbols: { s: { block: "state", offset: 33 } } },
  ],
  [
    "block-offset-at-size-ok",
    "s3.ref.block-offset",
    "a block reference at exactly the block size passes (> not >=)",
    { symbols: { s: { block: "state", offset: 32 } } },
  ],
  [
    "unknown-symbol",
    "s3.ref.unknown-symbol",
    "a fixup target names an undefined symbol",
    { fixups: [{ kind: "abs64", at: { block: "state", offset: 0 }, target: { symbol: "ghost" }, addend: 0 }] },
  ],
  [
    "inherited-symbol-name",
    "s3.param.symbols-inherited-name",
    "a fixup target named toString is unknown (symbols has no prototype)",
    { fixups: [{ kind: "abs64", at: { block: "state", offset: 0 }, target: { symbol: "toString" }, addend: 0 }] },
  ],
  [
    "inherited-symbol-name-constructor",
    "s3.param.symbols-inherited-name",
    "a fixup target named constructor",
    { fixups: [{ kind: "abs64", at: { block: "state", offset: 0 }, target: { symbol: "constructor" }, addend: 0 }] },
  ],
  [
    "symbol-cycle",
    "s3.ref.cycle",
    "two symbols pointing at each other",
    { symbols: { a: { symbol: "b" }, b: { symbol: "a" } } },
  ],
  ["symbol-self-cycle", "s3.ref.cycle", "a symbol pointing at itself", { symbols: { a: { symbol: "a" } } }],
  [
    "unknown-signature",
    "s3.ref.unknown-signature",
    "a symbol uses an undefined signature",
    { symbols: { s: { signature: "nosig" } } },
  ],
  [
    "nesting-json-depth-limit",
    "s3.ref.nesting-json-limit",
    "relative references nested 40 levels hit the JSON parser's nesting limit before the planner's 64-level check",
    { symbols: { s: chain(40) } },
  ],
  [
    "nesting-ok-depth-20",
    "s3.ref.nesting-json-limit",
    "relative references nested 20 levels pass",
    { symbols: { s: chain(20) } },
  ],
  [
    "runtime-function-unknown-block",
    "s3.ref.unknown-block",
    "a runtime function with an unknown block",
    {
      runtime_functions: [
        {
          begin: { block: "nope", offset: 0 },
          end: { block: "state", offset: 4 },
          unwind: { block: "state", offset: 8 },
        },
      ],
    },
  ],
  [
    "fixup-at-exceeds-block",
    "s3.ref.fixup-at",
    "an abs64 fixup at offset 30 of a 32-byte block",
    {
      fixups: [{ kind: "abs64", at: { block: "state", offset: 30 }, target: { block: "state", offset: 0 }, addend: 0 }],
    },
  ],
  [
    "fixup-unknown-write",
    "s3.ref.fixup-write",
    "a fixup inside an unknown write",
    { fixups: [{ kind: "abs64", at: { write: "nope", offset: 0 }, target: { block: "state", offset: 0 }, addend: 0 }] },
  ],
  [
    "fixup-exceeds-write",
    "s3.ref.fixup-write",
    "a rel32 fixup at offset 2 of a 4-byte write",
    {
      writes: [write("w", "0x1000", "90909090")],
      fixups: [
        {
          kind: "rel32",
          at: { write: "w", offset: 2 },
          target: { block: "state", offset: 0 },
          addend: 0,
          relative_to: { write: "w", offset: 4 },
        },
      ],
    },
  ],
  [
    "fixup-relative-to-unknown-write",
    "s3.ref.fixup-write",
    "relative_to names an unknown write",
    {
      writes: [write("w", "0x1000", "90909090")],
      fixups: [
        {
          kind: "rel32",
          at: { write: "w", offset: 0 },
          target: { block: "state", offset: 0 },
          addend: 0,
          relative_to: { write: "nope", offset: 0 },
        },
      ],
    },
  ],
  [
    "fixup-relative-to-exceeds-write",
    "s3.ref.fixup-write",
    "relative_to offset 6 in a 5-byte write",
    {
      writes: [write("w", "0x1000", "9090909090")],
      fixups: [
        {
          kind: "rel32",
          at: { write: "w", offset: 1 },
          target: { block: "state", offset: 0 },
          addend: 0,
          relative_to: { write: "w", offset: 6 },
        },
      ],
    },
  ],
  [
    "fixup-overlap",
    "s3.ref.overlap",
    "two fixups claim overlapping bytes of one block",
    {
      fixups: [
        { kind: "abs64", at: { block: "state", offset: 0 }, target: { block: "state", offset: 16 }, addend: 0 },
        {
          kind: "rva32",
          at: { block: "state", offset: 4 },
          target: { block: "state", offset: 16 },
          addend: 0,
          base: { module: "game", rva: "0x0" },
        },
      ],
    },
  ],
  [
    "fixup-adjacent-ok",
    "s3.ref.overlap",
    "adjacent fixups pass",
    {
      fixups: [
        { kind: "abs64", at: { block: "state", offset: 0 }, target: { block: "state", offset: 16 }, addend: 0 },
        { kind: "abs64", at: { block: "state", offset: 8 }, target: { block: "state", offset: 16 }, addend: 0 },
      ],
    },
  ],
  [
    "parameter-destination-exceeds",
    "s3.ref.parameter-destination",
    "a u32 parameter at offset 30 of a 32-byte block",
    { parameters: [{ id: "p", type: "u32", default: 1, min: 0, max: 9, at: { block: "state", offset: 30 } }] },
  ],
  [
    "parameter-unknown-block",
    "s3.ref.parameter-destination",
    "a parameter in an unknown block",
    { parameters: [{ id: "p", type: "u32", default: 1, min: 0, max: 9, at: { block: "nope", offset: 0 } }] },
  ],
  [
    "parameter-overlaps-fixup",
    "s3.ref.overlap",
    "a parameter on top of a fixup",
    {
      fixups: [{ kind: "abs64", at: { block: "state", offset: 0 }, target: { block: "state", offset: 16 }, addend: 0 }],
      parameters: [{ id: "p", type: "u32", default: 1, min: 0, max: 9, at: { block: "state", offset: 4 } }],
    },
  ],
  [
    "parameters-overlap",
    "s3.ref.overlap",
    "two parameters on the same bytes",
    {
      parameters: [
        { id: "p", type: "u32", default: 1, min: 0, max: 9, at: { block: "state", offset: 0 } },
        { id: "q", type: "bool", default: true, at: { block: "state", offset: 3 } },
      ],
    },
  ],
  [
    "key-list-destination-exceeds",
    "s3.ref.parameter-destination",
    "an ascii_key_list whose entries run past the block",
    {
      parameters: [
        {
          id: "k",
          type: "ascii_key_list",
          default: ["a"],
          capacity: 4,
          max_key_bytes: 7,
          count_at: { block: "state", offset: 0 },
          entries_at: { block: "state", offset: 8 },
        },
      ],
    },
  ],
];
for (const [name, tag, description, extra] of refCases) {
  fx(`ref-${name}`, [tag], description, [pk("a", [mf("a", ok("ref.pkg", extra))])]);
}
fx(
  "ref-error-with-warn-policy",
  ["s3.ref.unknown-block", "s3.retry.warn-skip"],
  "a reference error in a warn package skips it",
  [pk("a", [mf("a", warn("ref.pkg", { symbols: { s: { block: "nope", offset: 0 } } })), mf("b", ok("fine.pkg"))])],
);

// =====================================================================================================================
// Payload sources
// =====================================================================================================================
const filePayload = Buffer.alloc(32, 0x5a);
const fileBlock = (bytes: Buffer, file = "payload.bin", size = 32) => ({
  id: "state",
  size,
  alignment: 16,
  protection: "rw",
  source: { file, sha256: hexSha(bytes) },
});
fx(
  "pay-file-in-pack",
  ["s3.pay.file-in-pack", "s3.pay.multi-block"],
  "a file block read from the manifest's own pack, plus a zero block",
  [
    pk("a", [
      mf("a", withBlocks("pay.a", [fileBlock(filePayload), zeroBlock("tail", 16, { protection: "r", alignment: 8 })])),
      e("whmm_patches/payload.bin", filePayload),
    ]),
  ],
);
fx(
  "pay-file-nested-manifest-folder",
  ["s3.pay.file-in-pack"],
  "a manifest in a subfolder resolves its payload relative to that folder",
  [
    pk("a", [
      e("whmm_patches/sub/x.wh3patch.json", encode(withBlocks("pay.a", [fileBlock(filePayload, "data/p.bin")]))),
      e("whmm_patches/sub/data/p.bin", filePayload),
    ]),
  ],
);
fx(
  "pay-file-backslash-source",
  ["s3.pay.file-in-pack"],
  "a backslash in source.file is kept by the planner and matches a slash entry through the key normalization",
  [
    pk("a", [
      mf("a", withBlocks("pay.a", [fileBlock(filePayload, "data\\p.bin")])),
      e("whmm_patches/data/p.bin", filePayload),
    ]),
  ],
);
fx(
  "pay-file-entry-name-case-and-separator",
  ["s3.pay.file-in-pack"],
  "the payload entry is found by normalized key whatever its case or separator",
  [pk("a", [mf("a", withBlocks("pay.a", [fileBlock(filePayload)])), e("WHMM_PATCHES\\Payload.BIN", filePayload)])],
);
fx("pay-file-missing", ["s3.pay.file-exactly-one"], "no pack entry for the payload (found 0)", [
  pk("a", [mf("a", withBlocks("pay.a", [fileBlock(filePayload)]))]),
]);
fx("pay-file-duplicate-entries", ["s3.pay.file-exactly-one"], "two entries normalize to the payload path (found 2)", [
  pk("a", [
    mf("a", withBlocks("pay.a", [fileBlock(filePayload)])),
    e("whmm_patches/payload.bin", filePayload),
    e("WHMM_PATCHES\\PAYLOAD.BIN", filePayload),
  ]),
]);
fx(
  "pay-file-origin-pack-only",
  ["s3.pay.file-origin-only"],
  "the payload sits in another enabled pack: only the manifest's own pack is searched",
  [
    pk("definition", [mf("a", withBlocks("pay.a", [fileBlock(filePayload)]))]),
    pk("other", [e("whmm_patches/payload.bin", filePayload)]),
  ],
);
fx("pay-file-hash-mismatch", ["s3.pay.file-hash"], "right size, wrong hash", [
  pk("a", [mf("a", withBlocks("pay.a", [fileBlock(Buffer.alloc(32, 1))])), e("whmm_patches/payload.bin", filePayload)]),
]);
fx("pay-file-size-smaller-than-block", ["s3.pay.file-size"], "the payload is shorter than the block", [
  pk("a", [
    mf("a", withBlocks("pay.a", [fileBlock(Buffer.alloc(16, 2), "payload.bin", 32)])),
    e("whmm_patches/payload.bin", Buffer.alloc(16, 2)),
  ]),
]);
fx(
  "pay-file-size-larger-than-block",
  ["s3.pay.file-size"],
  "the payload is longer than the block (the read bound is the block size)",
  [
    pk("a", [
      mf("a", withBlocks("pay.a", [fileBlock(Buffer.alloc(64, 2), "payload.bin", 32)])),
      e("whmm_patches/payload.bin", Buffer.alloc(64, 2)),
    ]),
  ],
);
fx(
  "pay-file-compressed-lz4",
  ["s3.pay.file-in-pack", "s2.diff-7"],
  "a compressed payload entry (LZ4 frame, content size known)",
  [
    pk("a", [
      mf("a", withBlocks("pay.a", [fileBlock(filePayload)])),
      e("whmm_patches/payload.bin", lz4Frame([{ stored: filePayload }], filePayload, { contentSize: "auto" }), {
        compressed: true,
      }),
    ]),
  ],
);
fx(
  "pay-file-compressed-wrong-size",
  ["s3.pay.file-size", "s2.diff-12"],
  "a compressed payload that decodes to another size than the block",
  [
    pk("a", [
      mf("a", withBlocks("pay.a", [fileBlock(filePayload, "payload.bin", 40)])),
      e("whmm_patches/payload.bin", lz4Frame([{ stored: filePayload }], filePayload), { compressed: true }),
    ]),
  ],
);
const b64 = (bytes: Buffer, text = bytes.toString("base64")) => ({
  id: "state",
  size: bytes.length,
  alignment: 16,
  protection: "rw",
  source: { base64: text, sha256: hexSha(bytes) },
});
const raw24 = Buffer.from("0123456789abcdefghijklmn");
fx("pay-base64-ok", ["s3.pay.base64"], "a canonical Base64 block", [
  pk("a", [mf("a", withBlocks("pay.a", [b64(raw24)]))]),
]);
fx(
  "pay-base64-uppercase-hash",
  ["s3.pay.base64"],
  "an uppercase SHA-256 in the manifest is lower-cased by validation",
  [
    pk("a", [
      mf(
        "a",
        withBlocks("pay.a", [
          { ...b64(raw24), source: { base64: raw24.toString("base64"), sha256: hexSha(raw24).toUpperCase() } },
        ]),
      ),
    ]),
  ],
);
fx("pay-base64-non-canonical-bits", ["s3.pay.base64-noncanonical"], "QR== decodes to 'A' but re-encodes as QQ==", [
  pk("a", [
    mf(
      "a",
      withBlocks("pay.a", [
        {
          id: "state",
          size: 1,
          alignment: 1,
          protection: "rw",
          source: { base64: "QR==", sha256: hexSha(Buffer.from("A")) },
        },
      ]),
    ),
  ]),
]);
fx(
  "pay-base64-invalid-length",
  ["s3.pay.base64-schema-rejects"],
  "a Base64 string whose length is not a multiple of 4",
  [
    pk("a", [
      mf(
        "a",
        withBlocks("pay.a", [
          {
            id: "state",
            size: 3,
            alignment: 1,
            protection: "rw",
            source: { base64: "QUJ", sha256: hexSha(Buffer.from("ABC")) },
          },
        ]),
      ),
    ]),
  ],
);
fx(
  "pay-base64-invalid-characters",
  ["s3.pay.base64-schema-rejects"],
  "a Base64 string with a character outside the alphabet",
  [
    pk("a", [
      mf(
        "a",
        withBlocks("pay.a", [
          {
            id: "state",
            size: 3,
            alignment: 1,
            protection: "rw",
            source: { base64: "QU*D", sha256: hexSha(Buffer.from("ABC")) },
          },
        ]),
      ),
    ]),
  ],
);
fx("pay-base64-whitespace", ["s3.pay.base64-schema-rejects"], "Base64 with a newline", [
  pk("a", [
    mf(
      "a",
      withBlocks("pay.a", [
        {
          id: "state",
          size: 3,
          alignment: 1,
          protection: "rw",
          source: { base64: "QUJD\n", sha256: hexSha(Buffer.from("ABC")) },
        },
      ]),
    ),
  ]),
]);
fx("pay-base64-padding-in-middle", ["s3.pay.base64-schema-rejects"], "Base64 with padding before the end", [
  pk("a", [
    mf(
      "a",
      withBlocks("pay.a", [
        {
          id: "state",
          size: 3,
          alignment: 1,
          protection: "rw",
          source: { base64: "QQ==QUJD", sha256: hexSha(Buffer.from("ABC")) },
        },
      ]),
    ),
  ]),
]);
fx("pay-base64-hash-mismatch", ["s3.pay.base64-hash"], "valid Base64, wrong hash", [
  pk("a", [
    mf(
      "a",
      withBlocks("pay.a", [{ ...b64(raw24), source: { base64: raw24.toString("base64"), sha256: "00".repeat(32) } }]),
    ),
  ]),
]);
fx("pay-base64-size-mismatch", ["s3.pay.size-mismatch"], "Base64 decodes to 24 bytes, the block says 30", [
  pk("a", [mf("a", withBlocks("pay.a", [{ ...b64(raw24), size: 30 }]))]),
]);
fx("pay-base64-empty", ["s3.pay.base64", "s3.pay.size-mismatch"], "an empty Base64 string against a 4-byte block", [
  pk("a", [
    mf(
      "a",
      withBlocks("pay.a", [
        {
          id: "state",
          size: 4,
          alignment: 4,
          protection: "rw",
          source: { base64: "", sha256: hexSha(Buffer.alloc(0)) },
        },
      ]),
    ),
  ]),
]);
const hexBlock = (hex: string, size: number, sha?: string) => ({
  id: "state",
  size,
  alignment: 4,
  protection: "rw",
  source: { hex, ...(sha ? { sha256: sha } : {}) },
});
fx("pay-hex-ok-no-hash", ["s3.pay.hex"], "a hex block without a hash", [
  pk("a", [mf("a", withBlocks("pay.a", [hexBlock("deadbeef", 4)]))]),
]);
fx("pay-hex-ok-with-hash-uppercase", ["s3.pay.hex"], "an uppercase hex block with its hash", [
  pk("a", [mf("a", withBlocks("pay.a", [hexBlock("DEADBEEF", 4, hexSha(Buffer.from("deadbeef", "hex")))]))]),
]);
fx("pay-hex-hash-mismatch", ["s3.pay.hex-hash"], "a hex block with a wrong hash", [
  pk("a", [mf("a", withBlocks("pay.a", [hexBlock("deadbeef", 4, "11".repeat(32))]))]),
]);
fx("pay-hex-size-mismatch", ["s3.pay.size-mismatch"], "four hex bytes against an 8-byte block", [
  pk("a", [mf("a", withBlocks("pay.a", [hexBlock("deadbeef", 8)]))]),
]);
fx("pay-hex-empty-string", ["s3.pay.hex", "s3.pay.size-mismatch"], "an empty hex string against a 4-byte block", [
  pk("a", [mf("a", withBlocks("pay.a", [hexBlock("", 4)]))]),
]);
fx(
  "pay-zero-and-protections",
  ["s3.pay.zero", "s3.pay.multi-block"],
  "zero blocks of every protection and alignment, in manifest order",
  [
    pk("a", [
      mf(
        "a",
        withBlocks("pay.a", [
          zeroBlock("code", 64, { protection: "rx", alignment: 4096 }),
          zeroBlock("ro", 8, { protection: "r", alignment: 1 }),
          zeroBlock("rw", 128, { alignment: 64 }),
        ]),
      ),
    ]),
  ],
);
fx(
  "pay-warn-payload-error-skips",
  ["s3.pay.file-hash", "s3.retry.warn-skip"],
  "a warn package with a failing payload is skipped, the next applies",
  [
    pk("a", [
      mf("a", withBlocks("pay.bad", [fileBlock(Buffer.alloc(32, 1))], { on_failure: "warn" })),
      e("whmm_patches/payload.bin", filePayload),
      mf("b", ok("pay.good")),
    ]),
  ],
);

// =====================================================================================================================
// materializeParameters (standalone manifests)
// =====================================================================================================================
const TEMPLATE_TABLE = {
  id: "mapping_data",
  type: "table",
  capacity: 8,
  columns: [
    { name: "flag", type: "ascii", max_bytes: 15 },
    { name: "unit_set", type: "ascii", max_bytes: 15 },
  ],
  count_at: { block: "state", offset: 0 },
  entries_at: { block: "state", offset: 4 },
};
const slot = (n: number) => ({ block: "state", offset: n * 4 });
fx("param-bool-values", ["s3.param.bool"], "bool parameters true and false (one byte each)", [
  pk("a", [
    mf(
      "a",
      withParameters([
        { id: "t", type: "bool", default: true, at: slot(0) },
        { id: "f", type: "bool", default: false, at: slot(1) },
      ]),
    ),
  ]),
]);
fx("param-u32-bounds", ["s3.param.u32"], "u32 at 0, 1 and 4294967295", [
  pk("a", [
    mf(
      "a",
      withParameters([
        { id: "z", type: "u32", default: 0, min: 0, max: 4294967295, at: slot(0) },
        { id: "o", type: "u32", default: 1, min: 0, max: 4294967295, at: slot(1) },
        { id: "m", type: "u32", default: 4294967295, min: 0, max: 4294967295, at: slot(2) },
      ]),
    ),
  ]),
]);
fx("param-i32-bounds", ["s3.param.i32"], "i32 at the minimum, -1 and the maximum", [
  pk("a", [
    mf(
      "a",
      withParameters([
        { id: "lo", type: "i32", default: -2147483648, min: -2147483648, max: 2147483647, at: slot(0) },
        { id: "n", type: "i32", default: -1, min: -2147483648, max: 2147483647, at: slot(1) },
        { id: "hi", type: "i32", default: 2147483647, min: -2147483648, max: 2147483647, at: slot(2) },
      ]),
    ),
  ]),
]);
fx("param-u32-out-of-range-rejected", ["s3.param.u32"], "a u32 default above 4294967295 fails validation", [
  pk("a", [
    mf("a", withParameters([{ id: "x", type: "u32", default: 4294967296, min: 0, max: 4294967296, at: slot(0) }])),
  ]),
]);
const f32 = (id: string, value: number, n: number, min = -3.4028235e38, max = 3.4028235e38) => ({
  id,
  type: "f32",
  default: value,
  min,
  max,
  at: slot(n),
});
fx(
  "param-f32-rounding",
  ["s3.param.f32-round-even", "s3.param.f32-large"],
  "f32 parameters: 0.1, 16777217 (rounds down to even), 16777219 (rounds up to even), 3.4028235e38 (rounds to the largest float), -0, 1e-45, 1e-46 (rounds to zero), 1+2^-24 (tie to even)",
  [
    pk("a", [
      e(
        "whmm_patches/a.wh3patch.json",
        // JSON.stringify writes -0 as 0, so the text carries a sentinel that becomes a real -0 default.
        encode(
          withParameters(
            [
              f32("tenth", 0.1, 0),
              f32("tie_down", 16777217, 1),
              f32("tie_up", 16777219, 2),
              f32("huge", 3.4028235e38, 3),
              f32("negzero", 123456789, 4),
              f32("denorm", 1e-45, 5),
              f32("tiny", 1e-46, 6),
              f32("half_ulp", 1.0000000596046448, 7),
              f32("neghuge", -3.4028235e38, 8),
            ],
            64,
          ),
        )
          .toString("utf8")
          .replace('"default":123456789', '"default":-0'),
      ),
    ]),
  ],
);
fx(
  "param-f32-nan-and-infinity-rejected",
  ["s3.param.f32-large"],
  "a default that rounds to infinity fails validation",
  [pk("a", [mf("a", withParameters([f32("over", 3.4028236e38, 0, 0, 3.4028236e38)]))])],
);
fx(
  "param-ascii-key-list-dedupe-order",
  ["s3.param.ascii-key-dedupe"],
  "the default list [b, a, b, c] is deduped in declaration order into 8-byte slots",
  [
    pk("a", [
      mf(
        "a",
        withParameters(
          [
            {
              id: "k",
              type: "ascii_key_list",
              default: ["b", "a", "b", "c"],
              capacity: 4,
              max_key_bytes: 7,
              count_at: { block: "state", offset: 0 },
              entries_at: { block: "state", offset: 4 },
            },
          ],
          64,
        ),
      ),
    ]),
  ],
);
fx(
  "param-ascii-key-list-empty",
  ["s3.param.ascii-key-dedupe"],
  "an empty default list writes a zero count and clears the slots",
  [
    pk("a", [
      mf(
        "a",
        withParameters(
          [
            {
              id: "k",
              type: "ascii_key_list",
              default: [],
              capacity: 2,
              max_key_bytes: 3,
              count_at: { block: "state", offset: 0 },
              entries_at: { block: "state", offset: 4 },
            },
          ],
          16,
        ),
      ),
    ]),
  ],
);
fx(
  "param-ascii-key-list-fills-over-existing-bytes",
  ["s3.param.ascii-key-dedupe"],
  "the slot area is cleared before the keys are copied over a non-zero hex block",
  [
    pk("a", [
      mf(
        "a",
        manifest("param.fill", "1.0.0", {
          blocks: [{ id: "state", size: 24, alignment: 4, protection: "rw", source: { hex: "ff".repeat(24) } }],
          parameters: [
            {
              id: "k",
              type: "ascii_key_list",
              default: ["ab", "cd"],
              capacity: 2,
              max_key_bytes: 3,
              count_at: { block: "state", offset: 0 },
              entries_at: { block: "state", offset: 4 },
            },
          ],
        }),
      ),
    ]),
  ],
);
fx(
  "param-standalone-table-without-rows",
  ["s3.param.table-empty"],
  "a table parameter on a standalone manifest has no value: count 0, entries cleared",
  [
    pk("a", [
      mf(
        "a",
        manifest("param.table", "1.0.0", {
          format_version: 3,
          requires_loader: { min_version: "2.2.0", capabilities: ["blocks.v1", "table-parameters.v1"] },
          blocks: [{ id: "state", size: 260, alignment: 4, protection: "rw", source: { hex: "ab".repeat(260) } }],
          parameters: [TEMPLATE_TABLE],
        }),
      ),
    ]),
  ],
);
fx(
  "param-ids-named-like-object-members",
  ["s3.param.overrides-own-property"],
  "parameters whose ids are toString, constructor and hasOwnProperty keep their defaults",
  [
    pk("a", [
      mf(
        "a",
        withParameters([
          { id: "toString", type: "u32", default: 11, min: 0, max: 99, at: slot(0) },
          { id: "constructor", type: "u32", default: 22, min: 0, max: 99, at: slot(1) },
          { id: "hasOwnProperty", type: "u32", default: 33, min: 0, max: 99, at: slot(2) },
          { id: "valueOf", type: "bool", default: true, at: slot(3) },
        ]),
      ),
    ]),
  ],
);
fx("param-validation-default-outside-range", ["s3.param.u32"], "a default outside min/max fails validation", [
  pk("a", [mf("a", withParameters([{ id: "x", type: "u32", default: 10, min: 0, max: 5, at: slot(0) }]))]),
]);
fx(
  "param-format-1-manifest-with-hash",
  ["s3.target.present-ok"],
  "a format 1 manifest requires and carries the target hash",
  [pk("a", [mf("a", manifest("fmt.one", "1.0.0", {}, 1))])],
);
fx("param-format-3-manifest", ["s3.disc.manifest-name-match"], "a format 3 manifest without table parameters", [
  pk("a", [mf("a", manifest("fmt.three", "1.0.0", {}, 3))]),
]);
fx(
  "hand-index-header-less-packs",
  ["s3.disc.manifest-name-match", "s6.hand-index"],
  "packs built as a hand index over concatenated bytes (the form nativePatchReview uses), without a PFH header",
  [
    pk("a", [mf("a", ok("hand.a")), mf("b", ok("hand.b"), { compressed: false })], { format: "hand" }),
    pk("b", [mf("c", ok("hand.c"))], { format: "hand" }),
  ],
);

// =====================================================================================================================
// Assets (effective content packs)
// =====================================================================================================================
const lua = Buffer.from("-- companion script\n");
const asset = (virtualPath: string, bytes: Buffer, extra: Json = {}) => ({
  id: "script",
  virtual_path: virtualPath,
  sha256: hexSha(bytes),
  type: "pack_entry",
  required: true,
  ...extra,
});
fx(
  "asset-found-in-own-pack",
  ["s3.asset.winner-priority", "s3.asset.lazy-once"],
  "the asset sits in the manifest's own pack; the lazy pack list runs once for two packages",
  [
    pk("a", [
      mf("a", ok("asset.a", { assets: [asset("script/companion.lua", lua)] })),
      mf("b", ok("asset.b", { assets: [asset("script/companion.lua", lua)] })),
      e("script/companion.lua", lua),
    ]),
  ],
);
fx(
  "asset-winner-by-priority",
  ["s3.asset.winner-priority"],
  "the replacement in the higher-priority pack wins and its hash is the one expected",
  [
    pk("def", [
      mf("a", ok("asset.a", { assets: [asset("script/companion.lua", Buffer.from("replacement"))] })),
      e("script/companion.lua", lua),
    ]),
    pk("repl", [e("script/companion.lua", Buffer.from("replacement"))]),
  ],
);
fx(
  "asset-winner-hash-mismatch",
  ["s3.asset.hash-mismatch", "s3.asset.winner-priority"],
  "the winning replacement differs from the expected hash",
  [
    pk("def", [
      mf("a", ok("asset.a", { assets: [asset("script/companion.lua", lua)] })),
      e("script/companion.lua", lua),
    ]),
    pk("repl", [e("script/companion.lua", Buffer.from("replacement"))]),
  ],
);
fx(
  "asset-effective-priority-differs-from-enabled",
  ["s3.asset.winner-priority"],
  "effective priorities (not the enabled ones) decide: the 'repl' pack is given a lower effective priority",
  [
    pk("def", [
      mf("a", ok("asset.a", { assets: [asset("script/companion.lua", lua)] })),
      e("script/companion.lua", lua),
    ]),
    pk("repl", [e("script/companion.lua", Buffer.from("replacement"))]),
  ],
  {
    effective: [
      { pack: "def", priority: 5 },
      { pack: "repl", priority: -3 },
    ],
  },
);
fx(
  "asset-in-vanilla-pack-only",
  ["s3.asset.winner-priority"],
  "the asset exists only in a vanilla pack that is not enabled (negative effective priority)",
  [
    pk("def", [mf("a", ok("asset.a", { assets: [asset("script/companion.lua", lua)] }))]),
    pk("vanilla", [e("script/companion.lua", lua)]),
  ],
  {
    enabled: ["def"],
    effective: [
      { pack: "vanilla", priority: -1 },
      { pack: "def", priority: 0 },
    ],
  },
);
fx("asset-duplicate-in-pack", ["s3.asset.duplicate"], "two entries of one pack normalize to the asset path", [
  pk("a", [
    mf("a", ok("asset.a", { assets: [asset("script/companion.lua", lua)] })),
    e("script/companion.lua", lua),
    e("Script\\COMPANION.lua", lua),
  ]),
]);
fx(
  "asset-duplicate-in-lower-priority-pack-still-fails",
  ["s3.asset.duplicate"],
  "the duplicate check applies to every pack, not just the winner",
  [
    pk("low", [e("script/companion.lua", lua), e("script/Companion.LUA", lua)]),
    pk("def", [
      mf("a", ok("asset.a", { assets: [asset("script/companion.lua", lua)] })),
      e("script/companion.lua", lua),
    ]),
  ],
);
fx("asset-missing", ["s3.asset.missing"], "a required asset exists nowhere", [
  pk("a", [mf("a", ok("asset.a", { assets: [asset("script/companion.lua", lua)] }))]),
]);
fx("asset-hash-mismatch", ["s3.asset.hash-mismatch"], "the only copy has another hash", [
  pk("a", [
    mf("a", ok("asset.a", { assets: [asset("script/companion.lua", Buffer.from("other"))] })),
    e("script/companion.lua", lua),
  ]),
]);
fx(
  "asset-compressed-entry",
  ["s3.asset.winner-priority", "s2.diff-6"],
  "a compressed asset entry decoded with the 512 MiB bound",
  [
    pk("a", [
      mf("a", ok("asset.a", { assets: [asset("script/companion.lua", lua)] })),
      e("script/companion.lua", lz4Frame([{ stored: lua }], lua), { compressed: true }),
    ]),
  ],
);
fx(
  "asset-warn-missing-skips-package",
  ["s3.asset.missing", "s3.retry.warn-skip"],
  "a warn package with a missing asset is skipped",
  [pk("a", [mf("a", missingAsset("asset.a", "warn")), mf("b", ok("asset.b"))], { displayName: "Asset Mod" })],
);
fx(
  "asset-uppercase-hash-in-manifest",
  ["s3.asset.hash-mismatch"],
  "an uppercase asset hash in the manifest is lower-cased by validation and then matches",
  [
    pk("a", [
      mf("a", ok("asset.a", { assets: [asset("script/companion.lua", lua, { sha256: hexSha(lua).toUpperCase() })] })),
      e("script/companion.lua", lua),
    ]),
  ],
);
fx(
  "asset-effective-not-computed-without-assets",
  ["s3.asset.lazy-once"],
  "no asset anywhere: the effective pack list is never computed",
  [pk("a", [mf("a", ok("asset.a"))])],
);

// =====================================================================================================================
// Target hash
// =====================================================================================================================
fx("target-hash-matches", ["s3.target.present-ok"], "a manifest hash equal to the target file's", [
  pk("a", [mf("a", manifest("tgt.a", "1.0.0", tgt(TARGET_SHA256)))]),
]);
fx(
  "target-hash-uppercase-in-manifest",
  ["s3.target.present-ok"],
  "an uppercase manifest hash is lower-cased and matches",
  [pk("a", [mf("a", manifest("tgt.a", "1.0.0", tgt(TARGET_SHA256.toUpperCase())))])],
);
fx(
  "target-hash-mismatch",
  ["s3.target.mismatch"],
  "the target file's hash differs: a plain Error for the active package",
  [pk("a", [mf("a", manifest("tgt.a", "1.0.0", tgt("ab".repeat(32))))])],
);
fx(
  "target-hash-mismatch-warn-skips",
  ["s3.target.mismatch", "s3.retry.warn-skip"],
  "a warn package with the wrong hash is skipped, the hashless package applies and the plan has no targetSha256",
  [
    pk("a", [
      mf("a", manifest("tgt.a", "1.0.0", { on_failure: "warn", ...tgt("ab".repeat(32)) })),
      mf("b", ok("tgt.b")),
    ]),
  ],
);
fx(
  "target-hash-absent-no-target-file",
  ["s3.target.absent"],
  "no hash anywhere: the target file is never read (and does not exist)",
  [pk("a", [mf("a", ok("tgt.a"))])],
  { target: null },
);
fx(
  "target-hash-first-selected-package-wins-plan-hash",
  ["s3.target.present-ok"],
  "targetSha256 of the plan is the first selected package's hash (by package id order)",
  [
    pk("a", [
      mf("z", manifest("tgt.z", "1.0.0", tgt(TARGET_SHA256))),
      mf("a", ok("tgt.a")),
      mf("m", manifest("tgt.m", "1.0.0", tgt(TARGET_SHA256))),
    ]),
  ],
);

fx(
  "target-hash-with-target-missing",
  ["s3.target.mismatch"],
  "a hash is declared but the target file does not exist: the OS error text is compared as its code and path (ENOENT <path>)",
  [pk("a", [mf("a", manifest("tgt.a", "1.0.0", tgt(TARGET_SHA256)))])],
  { target: null },
);

// =====================================================================================================================
// Retry loop and failure policy
// =====================================================================================================================
fx(
  "retry-warn-skipped-others-apply",
  ["s3.retry.warn-skip", "s3.retry.error-package-ids"],
  "a warn package fails, the next one applies; the notice carries the failing package's identity and policy",
  [pk("a", [mf("a", missingAsset("retry.a", "warn")), mf("b", ok("retry.b"))], { displayName: "Retry Mod" })],
);
fx("retry-silent-skipped", ["s3.retry.silent-skip"], "a silent package fails: skipped, notice with policy silent", [
  pk("a", [mf("a", missingAsset("retry.a", "silent")), mf("b", ok("retry.b"))]),
]);
fx("retry-abort-throws", ["s3.retry.abort-throw"], "an abort package fails: a NativePatchPackageError for it", [
  pk("a", [mf("a", missingAsset("retry.a", "abort")), mf("b", ok("retry.b"))], { displayName: "Abort Mod" }),
]);
fx("retry-default-policy-is-abort", ["s3.retry.abort-throw"], "no on_failure means abort", [
  pk("a", [mf("a", missingAsset("retry.a"))]),
]);
fx(
  "retry-notices-follow-package-order",
  ["s3.retry.notice-order", "s3.retry.warn-skip", "s3.retry.silent-skip"],
  "notices follow the selected package order (sorted by id), not the order the failures happened or the file order",
  [
    pk("a", [
      mf("z", missingAsset("retry.z", "warn")),
      mf("a", missingAsset("retry.a", "silent")),
      mf("m", missingAsset("retry.m", "warn")),
      mf("ok", ok("retry.ok")),
    ]),
  ],
);
fx(
  "retry-failures-found-one-per-attempt",
  ["s3.retry.notice-order", "s3.retry.warn-skip"],
  "each attempt skips only the failing package, so later attempts skip later ones: notices are emitted per attempt",
  [
    pk("a", [
      mf("a", missingAsset("retry.a", "warn")),
      mf("b", ok("retry.b")),
      mf("c", missingAsset("retry.c", "warn")),
    ]),
  ],
);
fx("retry-all-skipped-is-undefined", ["s3.retry.all-skipped-undefined"], "every package skipped: no plan", [
  pk("a", [mf("a", missingAsset("retry.a", "warn")), mf("b", missingAsset("retry.b", "silent"))]),
]);
fx(
  "retry-dependent-abort-throws",
  ["s3.retry.fixpoint", "s3.retry.fixpoint-abort"],
  "retry.a (abort) requires retry.b, which fails and is skipped: retry.a fails with 'requires skipped native patch'",
  [
    pk("a", [
      mf("a", manifest("retry.a", "1.0.0", { requires: [{ id: "retry.b", version: "1.0.0" }] })),
      mf("b", missingAsset("retry.b", "warn")),
    ]),
  ],
);
fx(
  "retry-dependent-warn-skipped-too",
  ["s3.retry.fixpoint", "s3.retry.warn-skip"],
  "retry.a (warn) requires retry.b which is skipped: both are skipped, the dependent's message names the dependency",
  [
    pk("a", [
      mf("a", manifest("retry.a", "1.0.0", { on_failure: "warn", requires: [{ id: "retry.b", version: "1.0.0" }] })),
      mf("b", missingAsset("retry.b", "silent")),
      mf("c", ok("retry.c")),
    ]),
  ],
);
fx("retry-dependency-chain", ["s3.retry.fixpoint"], "c requires b requires a (failing): the fixpoint skips all three", [
  pk("a", [
    mf("a", missingAsset("chain.a", "warn")),
    mf("b", manifest("chain.b", "1.0.0", { on_failure: "warn", requires: [{ id: "chain.a", version: "1.0.0" }] })),
    mf("c", manifest("chain.c", "1.0.0", { on_failure: "silent", requires: [{ id: "chain.b", version: "1.0.0" }] })),
    mf("d", ok("chain.d")),
  ]),
]);
fx(
  "retry-dependency-chain-abort-at-the-end",
  ["s3.retry.fixpoint", "s3.retry.fixpoint-abort"],
  "the chain's last package is abort: the fixpoint throws for it",
  [
    pk("a", [
      mf("a", missingAsset("chain.a", "warn")),
      mf("b", manifest("chain.b", "1.0.0", { on_failure: "warn", requires: [{ id: "chain.a", version: "1.0.0" }] })),
      mf("c", manifest("chain.c", "1.0.0", { requires: [{ id: "chain.b", version: "1.0.0" }] })),
    ]),
  ],
);
fx(
  "retry-requires-skipped-first-dependency-reported",
  ["s3.retry.fixpoint"],
  "a package requiring two skipped packages names the first dependency in its requires order",
  [
    pk("a", [
      mf("a", missingAsset("dep.a", "warn")),
      mf("b", missingAsset("dep.b", "warn")),
      mf(
        "c",
        manifest("dep.c", "1.0.0", {
          on_failure: "warn",
          requires: [
            { id: "dep.b", version: "1.0.0" },
            { id: "dep.a", version: "1.0.0" },
          ],
        }),
      ),
    ]),
  ],
);
fx(
  "retry-requires-missing-warn-skipped",
  ["s3.comp.requires", "s3.retry.warn-skip"],
  "a warn package whose dependency is not selected is skipped with the requires message",
  [
    pk("a", [
      mf("a", manifest("retry.a", "1.0.0", { on_failure: "warn", requires: [{ id: "retry.gone", version: "1.0.0" }] })),
      mf("b", ok("retry.b")),
    ]),
  ],
);
fx(
  "retry-claims-conflict-skips-warn-package",
  ["s3.comp.claims", "s3.retry.empty-ids-all", "s3.retry.error-package-ids"],
  "a claim conflict implicates both packages: only the warn one is skippable",
  [
    pk("a", [
      mf("a", manifest("cl.a", "1.0.0", { claims: [{ domain: "x", key: "k" }] })),
      mf("b", manifest("cl.b", "1.0.0", { on_failure: "warn", claims: [{ domain: "x", key: "k" }] })),
    ]),
  ],
);
fx(
  "retry-claims-conflict-both-warn",
  ["s3.comp.claims", "s3.retry.warn-skip"],
  "both warn: both are skipped in one go, notices in package order",
  [
    pk("a", [
      mf("a", manifest("cl.a", "1.0.0", { on_failure: "warn", claims: [{ domain: "x", key: "k" }] })),
      mf("b", manifest("cl.b", "1.0.0", { on_failure: "silent", claims: [{ domain: "x", key: "k" }] })),
    ]),
  ],
);
fx(
  "retry-write-overlap-skips-warn-package",
  ["s3.comp.write-overlap", "s3.retry.warn-skip"],
  "an overlap error lists the first owner and the later package",
  [
    pk("a", [
      mf("a", manifest("wr.a", "1.0.0", { writes: [write("w", "0x1000", "90909090")] })),
      mf("b", manifest("wr.b", "1.0.0", { on_failure: "warn", writes: [write("w", "0x1001", "9090")] })),
    ]),
  ],
);
fx(
  "retry-too-many-packages-all-implicated",
  ["s3.comp.more-than-256", "s3.retry.empty-ids-all", "s3.retry.warn-skip"],
  "the empty package id list implicates everything: 257 warn packages are all skipped",
  [
    pk("a", [
      e("whmm_patches/m{i}.wh3patch.json", encode(warn("bulk.{i}")).toString("utf8"), { repeat: { count: 257 } }),
    ]),
  ],
);
fx(
  "retry-validation-error-in-selected-warn-skips-then-plan",
  ["s3.comp.validation-error", "s3.retry.warn-skip"],
  "the kept-invalid candidate is skipped at composition; the other package applies in the next attempt",
  [pk("a", [mf("a", broken("bad.pkg", "warn")), mf("b", ok("good.pkg"))], { displayName: "Retry Display" })],
);
fx(
  "retry-plain-error-implicates-only-active-package",
  ["s3.retry.active-package-only", "s3.retry.warn-skip"],
  "a payload error in one package does not skip another package whose id sorts earlier",
  [
    pk("a", [mf("a", missingAsset("act.a", "warn")), mf("b", ok("act.b")), mf("c", missingAsset("act.c", undefined))], {
      displayName: "Active",
    }),
  ],
);
void padded;
void bytesOf;
