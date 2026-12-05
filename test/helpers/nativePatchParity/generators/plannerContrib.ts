import { bytesOf, sha256Hex } from "../bytes";
import { contribution, contributionEntry, encode, row, scalarInput, template, type Json } from "../manifests";
import type { RuntimeContributionSpec } from "../types";
import { broken, ct, e, fx, mf, ok, pk, warn } from "./plannerKit";

const tpl = (version = "1.0.0", options: Parameters<typeof template>[1] = {}) => template(version, options);
const runtime = (
  bytes: Buffer,
  source = "terminal-source.pack",
  name = "Terminal source",
  file = contributionEntry("terminal"),
): RuntimeContributionSpec => ({
  sourcePack: { path: source },
  sourceModName: name,
  fileName: file,
  data: bytesOf(bytes),
});
const level = (max = 9) => scalarInput("level", { type: "u32", default: 1, min: 0, max }, 0);

fx(
  "contrib-stored-and-terminal-merge",
  ["s3.contrib.stored", "s3.contrib.terminal", "s3.contrib.table-merge-order", "s3.disc.terminal-pack"],
  "a stored and a terminal contribution merge through the same rules: rows of both land in the table block",
  [
    pk("saved", [ct("saved", contribution(tpl(), [row("saved_flag", "saved_set")], "saved"))], {
      displayName: "Saved Mod",
    }),
  ],
  { runtime: [runtime(contribution(tpl(), [row("terminal_flag", "terminal_set")], "terminal"))] },
);
fx(
  "contrib-terminal-only",
  ["s3.contrib.terminal", "s3.disc.terminal-pack"],
  "only a terminal contribution, no stored one",
  [pk("plain", [e("script/x.lua", "x")])],
  {
    runtime: [runtime(contribution(tpl(), [row("a", "b"), row("a", "c")], "terminal"))],
  },
);
fx(
  "contrib-terminal-two-entries-same-source",
  ["s3.contrib.terminal", "s3.disc.terminal-pack"],
  "two terminal contributions from one source path share one runtime source",
  [pk("plain", [e("script/x.lua", "x")])],
  {
    runtime: [
      runtime(
        contribution(tpl(), [row("a", "1")], "t1"),
        "terminal-source.pack",
        "Terminal source",
        contributionEntry("t1"),
      ),
      runtime(
        contribution(tpl(), [row("b", "2")], "t2"),
        "terminal-source.pack",
        "Terminal source",
        contributionEntry("t2"),
      ),
    ],
  },
);
fx(
  "contrib-terminal-duplicate-normalized-names",
  ["s3.contrib.duplicate-names", "s3.contrib.terminal"],
  "two terminal entries of one source whose names normalize alike",
  [pk("plain", [e("script/x.lua", "x")])],
  {
    runtime: [
      runtime(
        contribution(tpl(), [row("a", "1")], "t1"),
        "terminal-source.pack",
        "Terminal source",
        "whmm_patch_contributions/v1/Same.wh3patchcontrib.json",
      ),
      runtime(
        contribution(tpl(), [row("b", "2")], "t2"),
        "terminal-source.pack",
        "Terminal source",
        "whmm_patch_contributions\\v1\\same.wh3patchcontrib.json",
      ),
    ],
  },
);
fx(
  "contrib-terminal-priority-from-enabled-pack",
  ["s3.contrib.terminal", "s3.disc.terminal-pack"],
  "a terminal contribution whose source path equals an enabled pack path takes that pack's priority and path",
  [pk("mod", [e("script/x.lua", "x")], { displayName: "Mod Name", priority: 7 })],
  {
    runtime: [
      {
        sourcePack: { ref: "mod" },
        sourceModName: "Mod Name",
        fileName: contributionEntry("t"),
        data: bytesOf(contribution(tpl(), [row("a", "b")], "t")),
      },
    ],
  },
);
fx(
  "source-path-differs-from-enabled-pack",
  ["s3.contrib.terminal", "s3.disc.terminal-pack", "s7.source-path"],
  "the contribution's sourcePackPath (a modding path) is not the enabled pack path: TS keys it by the contribution's own path and gives the runtime source priority packs.length",
  [pk("foo", [e("script/x.lua", "x")], { fileName: "foo.pack", displayName: "Foo Mod" })],
  {
    runtime: [runtime(contribution(tpl(), [row("a", "b")], "t"), "modding/foo.pack", "Foo Mod")],
    acceptedDifferences: ["D-NP-SOURCE-PATH"],
    notes:
      "TS runtime source priority = packs.find(path === sourcePackPath)?.priority ?? packs.length = 1 here (one indexed pack). The priority is not observable in the plan (a contribution package id cannot compete with another candidate). Expected Rust: the contribution is keyed by the enabled pack (<TMP>/foo.pack), so sourcePackPath and sourcePackPaths use it and the priority is the enabled pack's (0).",
  },
);
fx(
  "contrib-duplicate-names-in-pack",
  ["s3.contrib.duplicate-names", "s3.contrib.stored", "s3.contrib.fallback-identity"],
  "two stored entries with names that normalize alike",
  [
    pk(
      "a",
      [
        e("whmm_patch_contributions/v1/A.wh3patchcontrib.json", contribution(tpl(), [row("a", "1")], "n1")),
        e("whmm_patch_contributions\\v1\\a.wh3patchcontrib.json", contribution(tpl(), [row("b", "2")], "n2")),
      ],
      { displayName: "Dup Mod" },
    ),
  ],
);
fx(
  "contrib-stored-size-limit",
  ["s3.contrib.stored-size-limit", "s3.contrib.fallback-identity"],
  "an index entry larger than 160 MiB + 1 MiB is refused before reading",
  [
    pk("a", [e(contributionEntry("huge"), "x", { index: { file_size: 160 * 1024 * 1024 + 1024 * 1024 + 1 } })], {
      format: "hand",
      displayName: "Huge",
    }),
  ],
);
fx(
  "contrib-stored-size-limit-exact-boundary",
  ["s3.contrib.stored-size-limit"],
  "stored size exactly 160 MiB + 1 MiB passes the stored check and fails the file range check",
  [
    pk("a", [e(contributionEntry("huge"), "x", { index: { file_size: 160 * 1024 * 1024 + 1024 * 1024 } })], {
      format: "hand",
      displayName: "Huge",
    }),
  ],
);
fx(
  "contrib-invalid-json-text",
  ["s3.contrib.invalid-text", "s3.contrib.fallback-identity"],
  "contribution that is not JSON: the pack display name stays the identity's source mod",
  [pk("a", [ct("bad", Buffer.from("{broken"))], { displayName: "Broken Mod" })],
);
fx(
  "contrib-invalid-keeps-provenance-name",
  ["s3.contrib.invalid-text", "s3.contrib.fallback-identity"],
  "a contribution with valid JSON but an unknown field: the identity's mod name comes from provenance.sourcePack; providers parsed earlier stay listed",
  [
    pk(
      "a",
      [
        ct("a-good", contribution(tpl(), [row("a", "1")], "good", { sourcePack: "Good.pack" })),
        ct(
          "b-bad",
          Buffer.from(
            JSON.stringify({
              ...JSON.parse(contribution(tpl(), [row("b", "2")], "bad", { sourcePack: "Bad.pack" }).toString()),
              extra: 1,
            }),
          ),
        ),
      ],
      { displayName: "Pack Display" },
    ),
  ],
);
fx(
  "contrib-fingerprint-mismatch",
  ["s3.contrib.invalid-identity"],
  "template fingerprint in the contribution does not match its embedded template",
  [
    pk(
      "a",
      [
        ct(
          "bad",
          Buffer.from(
            JSON.stringify({
              ...JSON.parse(contribution(tpl(), [row("a", "1")], "n").toString()),
              template: { id: "parity.flow", version: "1.0.0", fingerprint: "0".repeat(64) },
            }),
          ),
        ),
      ],
      { displayName: "Fingerprint" },
    ),
  ],
);
fx("contrib-invalid-base64-template", ["s3.contrib.invalid-text"], "template_base64 that is not canonical Base64", [
  pk(
    "a",
    [
      ct(
        "bad",
        Buffer.from(
          JSON.stringify({
            ...JSON.parse(contribution(tpl(), [row("a", "1")], "n").toString()),
            template_base64: "!!!",
          }),
        ),
      ),
    ],
    { displayName: "B64" },
  ),
]);
fx("contrib-payload-hash-mismatch", ["s3.contrib.invalid-text"], "an embedded payload whose size/hash do not match", [
  (() => {
    const bytes = Buffer.alloc(260 + 64, 1);
    const withFile = tpl("1.0.0", {
      blocks: [
        {
          id: "state",
          size: 324,
          alignment: 4,
          protection: "rw",
          source: { file: "payloads/state.bin", sha256: sha256Hex(bytes) },
        },
      ],
    });
    const good = JSON.parse(
      contribution(withFile, [row("a", "1")], "n", { payloads: [{ path: "payloads/state.bin", bytes }] }).toString(),
    );
    good.payloads[0].size = 5;
    return pk("a", [ct("bad", Buffer.from(JSON.stringify(good)))], { displayName: "Payload" });
  })(),
]);
fx("contrib-template-version-conflict", ["s3.contrib.template-conflict"], "the same template id at two versions", [
  pk(
    "a",
    [
      ct("one", contribution(tpl("1.0.0"), [row("a", "1")], "n1")),
      ct("two", contribution(tpl("1.1.0"), [row("b", "2")], "n2")),
    ],
    { displayName: "Versions" },
  ),
]);
fx(
  "contrib-template-fingerprint-conflict",
  ["s3.contrib.template-conflict"],
  "same id and version, different template content",
  [
    pk(
      "a",
      [
        ct("one", contribution(tpl("1.0.0"), [row("a", "1")], "n1")),
        ct("two", contribution(tpl("1.0.0", { maxRows: 4 }), [row("b", "2")], "n2")),
      ],
      { displayName: "Fingerprints" },
    ),
  ],
);
fx(
  "contrib-template-conflict-even-silent",
  ["s3.contrib.template-conflict"],
  "a template conflict ignores warn/silent policies",
  [
    pk("a", [
      ct("one", contribution(tpl("1.0.0", { on_failure: "silent" }), [row("a", "1")], "n1")),
      ct("two", contribution(tpl("1.1.0", { on_failure: "silent" }), [row("b", "2")], "n2")),
    ]),
  ],
);
fx(
  "contrib-scalar-conflict",
  ["s3.contrib.scalar-conflict"],
  "two providers give different values for one scalar input",
  [
    pk(
      "a",
      [
        ct("one", contribution(tpl("1.0.0", { scalars: [level()] }), [row("a", "1")], "n1", { scalars: { level: 2 } })),
        ct("two", contribution(tpl("1.0.0", { scalars: [level()] }), [row("b", "2")], "n2", { scalars: { level: 3 } })),
      ],
      { displayName: "Scalars" },
    ),
  ],
);
fx(
  "contrib-scalar-equal-values-merge",
  ["s3.contrib.scalar-merge", "s3.param.u32"],
  "equal scalar values merge; the u32 lands in the block",
  [
    pk("a", [
      ct("one", contribution(tpl("1.0.0", { scalars: [level()] }), [row("a", "1")], "n1", { scalars: { level: 4 } })),
      ct("two", contribution(tpl("1.0.0", { scalars: [level()] }), [row("b", "2")], "n2", { scalars: { level: 4 } })),
    ]),
  ],
);
fx("contrib-scalar-default-used", ["s3.contrib.scalar-merge"], "no scalar given: the parameter default (1) is used", [
  pk("a", [ct("one", contribution(tpl("1.0.0", { scalars: [level()] }), [row("a", "1")], "n1"))]),
]);
fx("contrib-table-group-conflict", ["s3.contrib.table-conflict"], "the same group with different value lists", [
  pk(
    "a",
    [
      ct("one", contribution(tpl(), [row("g", "1"), row("g", "2")], "n1")),
      ct("two", contribution(tpl(), [row("g", "1")], "n2")),
    ],
    { displayName: "Groups" },
  ),
]);
fx(
  "contrib-table-same-group-equal-lists-merge",
  ["s3.contrib.table-conflict", "s3.contrib.table-merge-order"],
  "equal value lists for a shared group merge once",
  [
    pk("a", [
      ct("one", contribution(tpl(), [row("g", "2"), row("g", "1")], "n1")),
      ct("two", contribution(tpl(), [row("g", "1"), row("g", "2")], "n2")),
    ]),
  ],
);
fx(
  "contrib-table-merge-order-ordinal",
  ["s3.contrib.table-merge-order"],
  "groups and values sort by UTF-16 code units: digits, uppercase, underscore, lowercase",
  [
    pk("a", [
      ct(
        "one",
        contribution(
          tpl("1.0.0", { capacity: 16 }),
          [row("b", "x"), row("B", "y"), row("_u", "z"), row("a", "10"), row("a", "9"), row("a", "Z"), row("a", "a")],
          "n1",
        ),
      ),
      ct(
        "two",
        contribution(
          tpl("1.0.0", { capacity: 16 }),
          [row("1", "m"), row("A", "k"), row("a.b", "q"), row("a-b", "r")],
          "n2",
        ),
      ),
    ]),
  ],
);
fx(
  "contrib-table-row-order-equivalence",
  ["s3.contrib.table-merge-order"],
  "the same rows in another input order produce the same table bytes",
  [pk("a", [ct("one", contribution(tpl(), [row("z", "1"), row("y", "2"), row("x", "3")], "n1"))])],
);
fx(
  "contrib-table-last-row-wins-per-value",
  ["s3.contrib.table-merge-order"],
  "duplicate (group, value) rows collapse before merging",
  [pk("a", [ct("one", contribution(tpl(), [row("g", "1"), row("g", "1"), row("h", "2")], "n1"))])],
);
fx(
  "contrib-empty-merged-table-drops-package",
  ["s3.contrib.empty-merged-drop", "s3.retry.all-skipped-undefined"],
  "a template with a table input and no rows in any provider: the package is dropped silently",
  [pk("a", [ct("one", contribution(tpl(), [], "n1")), ct("two", contribution(tpl(), [], "n2"))])],
);
fx(
  "contrib-empty-merged-table-drops-only-that-package",
  ["s3.contrib.empty-merged-drop"],
  "an empty table package is dropped, a second template with rows stays",
  [
    pk("a", [
      ct("one", contribution(tpl("1.0.0", { id: "empty.flow" }), [], "n1")),
      ct("two", contribution(tpl("1.0.0", { id: "full.flow" }), [row("a", "1")], "n2")),
    ]),
  ],
);
fx(
  "contrib-scalar-only-template-without-table",
  ["s3.contrib.empty-merged-drop", "s3.param.u32"],
  "a template without table inputs is kept even with no rows",
  [
    pk("a", [
      ct("one", contribution(tpl("1.0.0", { tables: false, scalars: [level()] }), [], "n1", { scalars: { level: 6 } })),
    ]),
  ],
);
fx(
  "contrib-standalone-collision",
  ["s3.contrib.standalone-collision"],
  "a contribution package id equals a standalone package id",
  [
    pk("a", [mf("same", ok("parity.flow")), ct("one", contribution(tpl(), [row("a", "1")], "n1"))], {
      displayName: "Collide",
    }),
  ],
);
fx(
  "contrib-priority-max-and-display-join",
  ["s3.contrib.priority-display-join", "s3.contrib.source-paths"],
  "two packs supply one template: display names are the distinct provenance names joined with a comma, paths are distinct pack paths",
  [
    pk("a", [ct("one", contribution(tpl(), [row("a", "1")], "n1", { sourcePack: "Alpha.pack" }))], {
      displayName: "A Mod",
    }),
    pk(
      "b",
      [
        ct("two", contribution(tpl(), [row("b", "2")], "n2", { sourcePack: "Beta.pack" })),
        ct("three", contribution(tpl(), [row("c", "3")], "n3", { sourcePack: "Beta.pack" })),
      ],
      { displayName: "B Mod" },
    ),
  ],
);
fx(
  "contrib-two-templates-sorted-by-id",
  ["s3.sel.sorted-by-id", "s3.contrib.stored"],
  "two templates merge separately and the plan lists them sorted by package id",
  [
    pk("a", [
      ct("z", contribution(tpl("1.0.0", { id: "z.flow" }), [row("a", "1")], "nz")),
      ct("a", contribution(tpl("1.0.0", { id: "a.flow" }), [row("a", "1")], "na")),
    ]),
  ],
);
fx(
  "contrib-raw-template-inputs",
  ["s3.contrib.raw-template-inputs"],
  "a pretty-printed embedded template: contentHash is the hash of its raw bytes and inputs come from re-parsing them",
  [
    (() => {
      const raw = Buffer.from(`${JSON.stringify(tpl(), null, 4)}\n`);
      return pk("a", [ct("one", contribution(tpl(), [row("a", "1")], "n1", { rawTemplate: raw }))]);
    })(),
  ],
);
fx(
  "contrib-merged-rows-over-max-rows",
  ["s3.contrib.merged-max-rows"],
  "two providers with different groups exceed max_rows 2 together",
  [
    pk(
      "a",
      [
        ct("one", contribution(tpl("1.0.0", { maxRows: 2, capacity: 8 }), [row("a", "1"), row("b", "2")], "n1")),
        ct("two", contribution(tpl("1.0.0", { maxRows: 2, capacity: 8 }), [row("c", "3")], "n2")),
      ],
      { displayName: "Rows" },
    ),
  ],
);
fx(
  "contrib-too-many-contributions-4096",
  ["s3.contrib.cap-4096"],
  "4097 stored contributions (aliasing one region) raise the contribution cap",
  [
    pk(
      "a",
      [
        e("whmm_patch_contributions/v1/c{i}.wh3patchcontrib.json", contribution(tpl(), [row("a", "1")], "n1"), {
          repeat: { count: 4097 },
        }),
      ],
      { format: "hand" },
    ),
  ],
);
fx(
  "contrib-destination-error-ignores-warn",
  ["s3.contrib.destination-before-policy", "s3.ref.parameter-destination"],
  "a template whose table destination exceeds its block fails with a package error although on_failure is warn",
  [
    pk("a", [
      ct(
        "one",
        contribution(
          tpl("1.0.0", {
            on_failure: "warn",
            blocks: [{ id: "state", size: 100, alignment: 4, protection: "rw", source: { zero: true } }],
          }),
          [row("a", "1")],
          "n1",
        ),
      ),
    ]),
  ],
);
fx(
  "contrib-embedded-payload-ok",
  ["s3.pay.file-embedded"],
  "a template file block served from an embedded contribution payload",
  [
    (() => {
      const bytes = Buffer.alloc(324, 3);
      const withFile = tpl("1.0.0", {
        blocks: [
          {
            id: "state",
            size: 324,
            alignment: 4,
            protection: "rw",
            source: { file: "payloads/state.bin", sha256: sha256Hex(bytes) },
          },
        ],
      });
      return pk("a", [
        ct("one", contribution(withFile, [row("a", "1")], "n1", { payloads: [{ path: "payloads/state.bin", bytes }] })),
      ]);
    })(),
  ],
);
fx(
  "contrib-embedded-payload-size-mismatch",
  ["s3.pay.file-embedded", "s3.pay.embedded-mismatch"],
  "the embedded payload has the right hash but not the block's size",
  [
    (() => {
      const bytes = Buffer.alloc(100, 3);
      const withFile = tpl("1.0.0", {
        blocks: [
          {
            id: "state",
            size: 324,
            alignment: 4,
            protection: "rw",
            source: { file: "payloads/state.bin", sha256: sha256Hex(bytes) },
          },
        ],
      });
      return pk("a", [
        ct("one", contribution(withFile, [row("a", "1")], "n1", { payloads: [{ path: "payloads/state.bin", bytes }] })),
      ]);
    })(),
  ],
);
fx(
  "contrib-embedded-payload-path-case",
  ["s3.pay.file-embedded"],
  "payload path matching is case-insensitive and slash-normalized",
  [
    (() => {
      const bytes = Buffer.alloc(324, 5);
      const withFile = tpl("1.0.0", {
        blocks: [
          {
            id: "state",
            size: 324,
            alignment: 4,
            protection: "rw",
            source: { file: "Payloads\\State.BIN", sha256: sha256Hex(bytes) },
          },
        ],
      });
      return pk("a", [
        ct("one", contribution(withFile, [row("a", "1")], "n1", { payloads: [{ path: "payloads/state.bin", bytes }] })),
      ]);
    })(),
  ],
);
fx(
  "contrib-skipped-package-identity-from-provenance",
  ["s3.retry.warn-skip", "s3.contrib.priority-display-join"],
  "a warn template whose asset is missing is skipped with the provenance names as its mod name",
  [
    pk(
      "a",
      [
        ct(
          "one",
          contribution(
            tpl("1.0.0", {
              on_failure: "warn",
              extraNativePatch: {
                assets: [
                  {
                    id: "a",
                    virtual_path: "script/missing.lua",
                    sha256: "00".repeat(32),
                    type: "pack_entry",
                    required: true,
                  },
                ],
              },
            }),
            [row("a", "1")],
            "n1",
            { sourcePack: "Source.pack" },
          ),
        ),
        mf("ok", ok("other.pkg")),
      ],
      { displayName: "Container" },
    ),
  ],
);
fx(
  "contrib-scalars-materialized-all-types",
  [
    "s3.param.bool",
    "s3.param.u32",
    "s3.param.i32",
    "s3.param.f32-round-even",
    "s3.param.f32-large",
    "s3.contrib.scalar-merge",
  ],
  "scalar inputs of every type through the contribution overrides",
  [
    (() => {
      const t = tpl("1.0.0", {
        tables: false,
        scalars: [
          scalarInput("flag", { type: "bool", default: false }, 0),
          scalarInput("big", { type: "u32", default: 1, min: 0, max: 4294967295 }, 1),
          scalarInput("neg", { type: "i32", default: 1, min: -2147483648, max: 2147483647 }, 2),
          scalarInput("tie", { type: "f32", default: 1, min: 0, max: 3.4028235e38 }, 3),
          scalarInput("huge", { type: "f32", default: 1, min: 0, max: 3.4028235e38 }, 4),
          scalarInput("tenth", { type: "f32", default: 1, min: 0, max: 100 }, 5),
        ],
      });
      return pk("a", [
        ct(
          "one",
          contribution(t, [], "n1", {
            scalars: { flag: true, big: 4294967295, neg: -2147483648, tie: 16777217, huge: 3.4028235e38, tenth: 0.1 },
          }),
        ),
      ]);
    })(),
  ],
);
fx(
  "contrib-ascii-key-list-scalar",
  ["s3.param.ascii-key-dedupe"],
  "an ascii_key_list scalar override with duplicates: deduped in declaration order",
  [
    (() => {
      const t = tpl("1.0.0", {
        tables: false,
        extraStateBytes: 300,
        scalars: [
          {
            input: "keys",
            parameter: {
              id: "keys",
              type: "ascii_key_list",
              default: ["x"],
              capacity: 4,
              max_key_bytes: 7,
              count_at: { block: "state", offset: 4 },
              entries_at: { block: "state", offset: 8 },
            },
          },
        ],
      });
      return pk("a", [
        ct("one", contribution(t, [], "n1", { scalars: { keys: ["beta", "alpha", "beta", "gamma_7"] } })),
      ]);
    })(),
  ],
);
fx(
  "contrib-scalar-param-named-like-object-member",
  ["s3.param.overrides-own-property"],
  "an unbound parameter named toString keeps its default; a bound one named constructor takes the override",
  [
    (() => {
      const t = tpl("1.0.0", {
        tables: false,
        scalars: [
          scalarInput("constructor", { type: "u32", default: 1, min: 0, max: 99 }, 0),
          {
            input: "bound",
            parameter: { id: "bound", type: "u32", default: 3, min: 0, max: 9, at: { block: "state", offset: 264 } },
          },
        ],
      });
      t.native_patch.parameters.push({
        id: "toString",
        type: "u32",
        default: 77,
        min: 0,
        max: 99,
        at: { block: "state", offset: 268 },
      });
      t.native_patch.parameters.push({
        id: "hasOwnProperty",
        type: "u32",
        default: 55,
        min: 0,
        max: 99,
        at: { block: "state", offset: 272 },
      });
      return pk("a", [ct("one", contribution(t, [], "n1", { scalars: { constructor: 9, bound: 4 } }))]);
    })(),
  ],
);
void warn;
void broken;
void (null as unknown as Json);
