import { bytesOf } from "../bytes";
import { fx, mf, ok, pk, e } from "./plannerKit";

fx(
  "index-error-missing-pack",
  ["s6.index.missing", "s6.index"],
  "an enabled final pack does not exist (the indexing step raises the pack error)",
  [pk("a", [mf("a", ok("idx.a"))]), pk("gone", [], { missing: true })],
  { acceptedDifferences: ["D-NP-INDEX-ERROR"] },
);
fx(
  "index-error-not-a-pack",
  ["s6.index.not-a-pack", "s6.index"],
  "an enabled file that is not a pack",
  [
    pk("a", [mf("a", ok("idx.a"))]),
    pk("junk", [], {
      rawFile: bytesOf("this is not a pack file, just text of some length to pass the header size check...."),
    }),
  ],
  { acceptedDifferences: ["D-NP-INDEX-ERROR"] },
);
fx(
  "index-error-truncated-pack",
  ["s6.index.truncated", "s6.index"],
  "a real pack cut short: the index claims bytes past the end",
  [pk("cut", [mf("a", ok("idx.a")), e("script/pad.lua", "x".repeat(200))], { truncateBy: 120 })],
  { acceptedDifferences: ["D-NP-INDEX-ERROR"] },
);
fx(
  "index-error-effective-pack-missing",
  ["s6.index.effective", "s6.index"],
  "the effective content packs include a missing pack; the error arises inside the planner's retry loop (an asset check) and reaches the caller as a package error",
  [
    pk("a", [
      mf(
        "a",
        ok("idx.a", {
          assets: [
            { id: "s", virtual_path: "script/x.lua", sha256: "00".repeat(32), type: "pack_entry", required: true },
          ],
        }),
      ),
    ]),
    pk("gone", [], { missing: true }),
  ],
  {
    enabled: ["a"],
    effective: [
      { pack: "gone", priority: -1 },
      { pack: "a", priority: 0 },
    ],
    acceptedDifferences: ["D-NP-INDEX-ERROR"],
  },
);
fx(
  "index-effective-pack-index-valid-but-unused",
  ["s6.index.effective"],
  "a valid vanilla stand-in in the effective list is only indexed when an asset is checked",
  [pk("a", [mf("a", ok("idx.a"))]), pk("vanilla", [e("script/x.lua", "x")])],
  {
    enabled: ["a"],
    effective: [
      { pack: "vanilla", priority: -1 },
      { pack: "a", priority: 0 },
    ],
  },
);
fx(
  "index-same-pack-twice-raises-priority",
  ["s6.index.memo"],
  "a pack indexed for both the enabled list and the effective list keeps one object whose priority is the maximum",
  [
    pk("def", [
      mf(
        "a",
        ok("idx.a", {
          assets: [
            { id: "s", virtual_path: "script/x.lua", sha256: "ab".repeat(32), type: "pack_entry", required: true },
          ],
        }),
      ),
      e("script/x.lua", "x"),
    ]),
    pk("other", [e("script/x.lua", "y")]),
  ],
  {
    effective: [
      { pack: "def", priority: 9 },
      { pack: "other", priority: 1 },
    ],
  },
);
