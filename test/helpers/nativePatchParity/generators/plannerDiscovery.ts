import { bytesOf, padded } from "../bytes";
import { deflateRawStored, zlibStored, zstdRawFrame } from "../codecs";
import { contribution, encode, manifest, row, template } from "../manifests";
import type { PackEntrySpec } from "../types";
import { broken, e, ct, fx, lz4Fixture, mf, ok, pk } from "./plannerKit";

// =====================================================================================================================
// Pack file order versus name order (audit top risk 1)
// =====================================================================================================================
fx(
  "order-notices-follow-file-order",
  ["s3.order.notices", "s3.disc.invalid-warn-no-version"],
  "three invalid warn manifests written c, a, b: notices follow the pack's file order",
  [
    pk(
      "a",
      [
        e("whmm_patches/c.wh3patch.json", encode({ on_failure: "warn", package: { id: "c.pkg", name: "C" } })),
        e("whmm_patches/a.wh3patch.json", encode({ on_failure: "warn", package: { id: "a.pkg", name: "A" } })),
        e("whmm_patches/b.wh3patch.json", encode({ on_failure: "silent", package: { id: "b.pkg", name: "B" } })),
      ],
      { displayName: "Order Mod" },
    ),
  ],
);
fx(
  "order-first-invalid-abort-in-file-order",
  ["s3.order.error-identity", "s3.disc.invalid-abort"],
  "two invalid abort manifests written z, a: the error names the first in file order",
  [
    pk("a", [
      e("whmm_patches/z.wh3patch.json", encode({ package: { id: "z.pkg", name: "Z" } })),
      e("whmm_patches/a.wh3patch.json", encode({ package: { id: "a.pkg", name: "A" } })),
    ]),
  ],
);
fx(
  "order-duplicate-name-message-names-second",
  ["s3.order.duplicate", "s3.disc.dup-normalized"],
  "Z.wh3patch.json then z.wh3patch.json: the duplicate message names the second entry",
  [pk("a", [mf("Z", ok("z.pkg")), mf("m", ok("m.pkg")), e("whmm_patches\\z.wh3patch.json", encode(ok("z2.pkg")))])],
);
fx(
  "order-tie-in-pack-unsorted",
  ["s3.order.tie", "s3.sel.path-tiebreak"],
  "same package, same version, entries written z, M, a: the smallest normalized path wins whatever the file order",
  [
    pk("a", [
      mf("z", ok("tie.pkg", { package: { id: "tie.pkg", version: "1.0.0", name: "from z" } })),
      mf("M", ok("tie.pkg", { package: { id: "tie.pkg", version: "1.0.0", name: "from M" } })),
      mf("a", ok("tie.pkg", { package: { id: "tie.pkg", version: "1.0.0", name: "from a" } })),
    ]),
  ],
);
fx(
  "order-equal-priority-packs-first-wins",
  ["s3.order.tie", "s3.sel.priority"],
  "equal version in two packs of equal priority: the first pack in the enabled list stays",
  [
    pk("first", [mf("p", ok("same.pkg", { package: { id: "same.pkg", version: "1.0.0", name: "first" } }))], {
      priority: 5,
    }),
    pk("second", [mf("p", ok("same.pkg", { package: { id: "same.pkg", version: "1.0.0", name: "second" } }))], {
      priority: 5,
    }),
  ],
);
{
  const tpl = template("1.0.0");
  fx(
    "order-contribution-provider-names-follow-file-order",
    ["s3.order.contributions", "s3.contrib.scalar-conflict"],
    "two stored contributions written b then a with conflicting scalars: the error names providers in file order",
    [
      pk(
        "a",
        [
          ct(
            "zz",
            contribution(
              template("1.0.0", {
                scalars: [
                  {
                    input: "level",
                    parameter: {
                      id: "level",
                      type: "u32",
                      default: 1,
                      min: 0,
                      max: 9,
                      at: { block: "state", offset: 260 },
                    },
                  },
                ],
              }),
              [row("f", "s")],
              "b-node",
              { scalars: { level: 2 } },
            ),
          ),
          ct(
            "aa",
            contribution(
              template("1.0.0", {
                scalars: [
                  {
                    input: "level",
                    parameter: {
                      id: "level",
                      type: "u32",
                      default: 1,
                      min: 0,
                      max: 9,
                      at: { block: "state", offset: 260 },
                    },
                  },
                ],
              }),
              [row("g", "t")],
              "a-node",
              { scalars: { level: 3 } },
            ),
          ),
        ],
        { displayName: "Order Contribs" },
      ),
    ],
  );
  void tpl;
}
{
  const tpl = template("1.0.0");
  fx(
    "order-contribution-first-provider-rows-and-names",
    ["s3.order.contributions", "s3.contrib.priority-display-join"],
    "contributions written in non-name order across two packs: display names and source paths join in provider order",
    [
      pk("late", [ct("z", contribution(tpl, [row("zf", "zs")], "z-node", { sourcePack: "Zeta.pack" }))], {
        displayName: "Late",
      }),
      pk("early", [ct("a", contribution(tpl, [row("af", "as")], "a-node", { sourcePack: "Alpha.pack" }))], {
        displayName: "Early",
      }),
    ],
  );
}

// =====================================================================================================================
// Discovery
// =====================================================================================================================
fx(
  "discovery-names-and-separators",
  ["s3.disc.manifest-name-match", "s3.disc.separators"],
  "backslash, slash and mixed-case manifest names are found; other names are ignored; manifestPath keeps the raw spelling",
  [
    pk("a", [
      e("whmm_patches\\back.wh3patch.json", encode(ok("back.pkg"))),
      e("whmm_patches/fwd.wh3patch.json", encode(ok("fwd.pkg"))),
      e("WHMM_PATCHES/Upper.WH3PATCH.JSON", encode(ok("upper.pkg"))),
      e("whmm_patches/sub/deep.wh3patch.json", encode(ok("deep.pkg"))),
      e("whmm_patches/readme.txt", "not a manifest"),
      e("other/ignored.wh3patch.json", encode(ok("ignored.pkg"))),
      e("whmm_patches.wh3patch.json", encode(ok("rootfile.pkg"))),
      e("whmm_patches/x.wh3patch.json.bak", encode(ok("bak.pkg"))),
    ]),
  ],
);
fx(
  "discovery-leading-slash-rejected",
  ["s3.disc.leading-slash", "s3.disc.virtual-path-reject"],
  "a name with a leading slash matches the manifest filter but fails the virtual path check",
  [pk("a", [e("/whmm_patches/lead.wh3patch.json", encode(ok("lead.pkg")))])],
);
fx(
  "discovery-leading-backslash-rejected",
  ["s3.disc.leading-slash", "s3.disc.virtual-path-reject"],
  "a leading backslash",
  [pk("a", [e("\\whmm_patches\\lead.wh3patch.json", encode(ok("lead.pkg")))])],
);
fx("discovery-traversal-rejected", ["s3.disc.virtual-path-reject"], "a .. component", [
  pk("a", [e("whmm_patches/../x.wh3patch.json", encode(ok("t.pkg")))]),
]);
fx("discovery-empty-component-rejected", ["s3.disc.virtual-path-reject"], "an empty component (double slash)", [
  pk("a", [e("whmm_patches//x.wh3patch.json", encode(ok("t.pkg")))]),
]);
fx("discovery-duplicate-normalized-case", ["s3.disc.dup-normalized"], "A and a differ only in case", [
  pk("a", [mf("A", ok("x.pkg")), mf("a", ok("y.pkg"))]),
]);
fx(
  "discovery-duplicate-normalized-separator",
  ["s3.disc.dup-normalized"],
  "backslash and slash spellings of one path",
  [
    pk("a", [
      e("whmm_patches\\dup.wh3patch.json", encode(ok("x.pkg"))),
      e("whmm_patches/dup.wh3patch.json", encode(ok("y.pkg"))),
    ]),
  ],
);
fx(
  "discovery-duplicate-normalized-dot-segment",
  ["s3.disc.dup-normalized"],
  "whmm_patches/./a and whmm_patches/a normalize alike",
  [
    pk("a", [
      e("whmm_patches/./a.wh3patch.json", encode(ok("x.pkg"))),
      e("whmm_patches/a.wh3patch.json", encode(ok("y.pkg"))),
    ]),
  ],
);
fx(
  "discovery-duplicate-normalized-non-ascii-lowercase",
  ["s3.disc.dup-normalized", "s3.disc.dup-unicode-lowercase"],
  "U+0130 (I with dot) lower-cases to i + U+0307, which equals a literal i + U+0307 name",
  [
    pk("a", [
      e("whmm_patches/İ.wh3patch.json", encode(ok("x.pkg"))),
      e("whmm_patches/i̇.wh3patch.json", encode(ok("y.pkg"))),
    ]),
  ],
);
fx("discovery-non-ascii-names-ok", ["s3.disc.dup-unicode-lowercase"], "non-ASCII manifest names that do not collide", [
  pk("a", [
    e("whmm_patches/İx.wh3patch.json", encode(ok("x.pkg"))),
    e("whmm_patches/é.wh3patch.json", encode(ok("y.pkg"))),
  ]),
]);
fx(
  "discovery-other-pack-same-names-allowed",
  ["s3.disc.dup-normalized", "s2.diff-13"],
  "the duplicate check is per pack: the same name in two packs is fine",
  [
    pk("a", [mf("same", ok("x.pkg"))]),
    pk("b", [mf("same", ok("x.pkg", { package: { id: "x.pkg", version: "1.0.0", name: "second pack" } }))]),
  ],
);
{
  const body = encode(ok("big.pkg"));
  const bigManifest = (i: number): PackEntrySpec =>
    e(`whmm_patches/m${i}.wh3patch.json`, padded(body.toString("utf8"), 8 * 1024 * 1024), i === 0 ? {} : { alias: 0 });
  fx(
    "discovery-budget-64mib-exhausted",
    ["s3.disc.budget-64mib"],
    "eight 8 MiB manifests (sharing one file region) use the 64 MiB budget; the ninth finds nothing left",
    [
      pk(
        "a",
        Array.from({ length: 9 }, (_, i) => bigManifest(i)),
        { format: "hand" },
      ),
    ],
    {
      notes:
        "the nine entries alias one 8 MiB region of a header-less pack (hand index), so the fixture stays small on disk and in input.json",
    },
  );
  fx(
    "discovery-budget-64mib-eight-ok",
    ["s3.disc.budget-64mib"],
    "exactly eight 8 MiB manifests (the same package id) fit the budget",
    [
      pk(
        "a",
        Array.from({ length: 8 }, (_, i) => bigManifest(i)),
        { format: "hand" },
      ),
    ],
  );
  const small = (name: string, bytes: number): PackEntrySpec => e(name, padded(body.toString("utf8"), bytes));
  fx(
    "discovery-budget-remaining-bound",
    ["s3.disc.budget-64mib", "s3.disc.budget-bound-per-entry"],
    "seven 8 MiB manifests then 7 MiB: 1 MiB remains and a 2 MiB manifest exceeds the per-entry bound",
    [
      pk(
        "a",
        [
          ...Array.from({ length: 7 }, (_, i) => bigManifest(i)),
          { ...small("whmm_patches/n7.wh3patch.json", 7 * 1024 * 1024), alias: undefined },
          small("whmm_patches/n8.wh3patch.json", 2 * 1024 * 1024),
        ],
        { format: "hand" },
      ),
    ],
  );
}
fx("discovery-cap-4096-ok", ["s3.disc.cap-4096"], "4096 manifests of one package id (aliasing one region)", [
  pk("a", [e("whmm_patches/m{i}.wh3patch.json", encode(ok("cap.pkg")), { repeat: { count: 4096 } })], {
    format: "hand",
  }),
]);
fx("discovery-cap-4096-exceeded", ["s3.disc.cap-4096"], "the 4097th candidate raises the cap error", [
  pk("a", [e("whmm_patches/m{i}.wh3patch.json", encode(ok("cap.pkg")), { repeat: { count: 4097 } })], {
    format: "hand",
  }),
]);
fx(
  "discovery-invalid-abort",
  ["s3.disc.invalid-abort"],
  "an invalid manifest without on_failure aborts with its raw package id",
  [pk("a", [mf("bad", { ...ok("bad.pkg"), unexpected: 1 })], { displayName: "Bad Mod" })],
);
fx("discovery-invalid-abort-explicit", ["s3.disc.invalid-abort"], "on_failure abort", [
  pk("a", [mf("bad", { ...ok("bad.pkg"), on_failure: "abort", blocks: [], unknown_field: 1 })]),
]);
fx(
  "discovery-invalid-on-failure-value",
  ["s3.disc.invalid-abort"],
  "an on_failure value outside abort/warn/silent cannot opt out",
  [pk("a", [mf("bad", { ...ok("bad.pkg"), on_failure: "ignore" })])],
);
fx(
  "discovery-invalid-json",
  ["s3.disc.invalid-json", "s3.disc.invalid-abort"],
  "invalid JSON: the identity is <pack path>:<manifest path>",
  [pk("a", [e("whmm_patches/broken.wh3patch.json", "{not json")], { displayName: "Broken" })],
);
fx("discovery-invalid-utf8", ["s3.disc.invalid-json"], "invalid UTF-8", [
  pk("a", [e("whmm_patches/broken.wh3patch.json", Buffer.from([0x7b, 0xff, 0xfe, 0x7d]))]),
]);
fx("discovery-invalid-duplicate-key", ["s3.disc.invalid-json"], "duplicate object keys", [
  pk("a", [e("whmm_patches/dup.wh3patch.json", '{"format":1,"format":2}')]),
]);
fx(
  "discovery-invalid-warn-with-version",
  ["s3.disc.invalid-warn-version", "s3.disc.invalid-kept-for-selection"],
  "warn with a valid id and version: kept as a candidate, skipped when selected",
  [pk("a", [mf("bad", broken("bad.pkg", "warn")), mf("good", ok("good.pkg"))], { displayName: "Warn Mod" })],
);
fx("discovery-invalid-silent-with-version", ["s3.disc.invalid-warn-version"], "silent with a valid id and version", [
  pk("a", [mf("bad", broken("bad.pkg", "silent")), mf("good", ok("good.pkg"))]),
]);
fx(
  "discovery-invalid-warn-without-version",
  ["s3.disc.invalid-warn-no-version"],
  "warn, valid id, no version: skipped at discovery",
  [
    pk(
      "a",
      [
        e("whmm_patches/bad.wh3patch.json", encode({ on_failure: "warn", package: { id: "bad.pkg", name: "Bad" } })),
        mf("good", ok("good.pkg")),
      ],
      { displayName: "Warn Mod" },
    ),
  ],
);
fx(
  "discovery-invalid-warn-bad-semver",
  ["s3.disc.invalid-warn-no-version"],
  "warn, valid id, a version that is not SemVer",
  [
    pk("a", [
      e(
        "whmm_patches/bad.wh3patch.json",
        encode({ on_failure: "warn", package: { id: "bad.pkg", version: "1.0", name: "Bad" } }),
      ),
    ]),
  ],
);
fx(
  "discovery-invalid-silent-no-package",
  ["s3.disc.invalid-warn-no-version"],
  "silent, no package object: identity falls back to <pack path>:<manifest path>",
  [pk("a", [e("whmm_patches/bad.wh3patch.json", encode({ on_failure: "silent" }))])],
);
fx("discovery-invalid-warn-non-string-id", ["s3.disc.invalid-warn-no-version"], "warn with a numeric package id", [
  pk("a", [
    e("whmm_patches/bad.wh3patch.json", encode({ on_failure: "warn", package: { id: 7, version: "1.0.0", name: 3 } })),
  ]),
]);
fx(
  "discovery-broken-higher-version-hides-lower",
  ["s3.disc.invalid-kept-for-selection", "s3.sel.version"],
  "a broken warn 2.0.0 beats a valid 1.0.0 and is then skipped: the package is not applied",
  [pk("a", [mf("v1", ok("hide.pkg")), mf("v2", broken("hide.pkg", "warn", "2.0.0"))])],
);
fx("discovery-no-manifests", ["s3.retry.all-skipped-undefined"], "no manifest anywhere: no plan", [
  pk("a", [e("script/x.lua", "x")]),
]);
fx("discovery-no-packs", ["s3.retry.all-skipped-undefined"], "no enabled pack", [], { enabled: [] });
fx(
  "discovery-compressed-manifests-lz4-zstd",
  ["s3.disc.compressed", "s2.diff-11"],
  "manifests stored LZ4 (npm frames) and zstd compressed",
  [
    pk("a", [
      mf("l", ok("lz4.pkg"), { data: bytesOf(lz4Fixture("plain")), compressed: true }),
      mf("s", ok("zstd.pkg"), {
        data: bytesOf(zstdRawFrame([encode(ok("zstd.pkg"))], { contentSize: encode(ok("zstd.pkg")).length })),
        compressed: true,
      }),
    ]),
  ],
  { requiresAddon: true },
);
fx(
  "discovery-compressed-manifest-zlib-garbage-at-offset-4",
  ["s3.disc.compressed", "s2.diff-1"],
  "a zlib-stored manifest: raw inflate at offset 4 (tried first) accepts the bytes as a fixed-Huffman stream and returns garbage, so the manifest is invalid JSON",
  [pk("a", [mf("z", ok("zlib.pkg"), { data: bytesOf(zlibStored(encode(ok("zlib.pkg")))), compressed: true })])],
);
fx("discovery-compressed-manifest-raw-deflate", ["s3.disc.compressed"], "a raw-deflate stored manifest", [
  pk("a", [mf("r", ok("raw.pkg"), { data: bytesOf(deflateRawStored(encode(ok("raw.pkg")))), compressed: true })]),
]);
fx(
  "discovery-compressed-manifest-undecodable",
  ["s3.disc.compressed", "s2.diff-11"],
  "a compressed manifest nothing decodes: the error is plain, not a package error",
  [pk("a", [mf("bad", ok("bad.pkg"), { data: bytesOf(Buffer.alloc(12, 0xaa)), compressed: true })])],
);
fx("discovery-manifest-over-8mib", ["s3.disc.budget-bound-per-entry"], "an uncompressed manifest of 8 MiB + 1", [
  pk("a", [e("whmm_patches/big.wh3patch.json", padded(encode(ok("big.pkg")).toString("utf8"), 8 * 1024 * 1024 + 1))], {
    format: "hand",
  }),
]);
fx(
  "discovery-same-name-two-packs-selection",
  ["s3.disc.manifest-name-match", "s3.sel.priority"],
  "the same manifest name in two packs: the higher priority pack wins",
  [
    pk("low", [mf("x", ok("x.pkg", { package: { id: "x.pkg", version: "1.0.0", name: "low" } }))]),
    pk("high", [mf("x", ok("x.pkg", { package: { id: "x.pkg", version: "1.0.0", name: "high" } }))]),
  ],
);
