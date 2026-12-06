export interface AcceptedDifference {
  id: string;
  description: string;
  fixtures: string[];
  comparison: "normalize" | "expect-different";
  treatment: string;
}

/** Approved before S9-0; later S9 steps add their cache, schema and header cases here. */
export const acceptedDifferences: AcceptedDifference[] = [
  {
    id: "D-CACHE-BYTES",
    description:
      "Parity is decoded content plus identity stamps. WDBC gzip bytes may differ across Node zlib and Rust zlib-rs; zstd bytes are exact only when both sides use the same library.",
    fixtures: [
      "wdbc/synthetic",
      "wdbc/store",
      "wlcc/ordered-overrides",
      "wlcc/store",
      "wvpi/store-build",
      "wvfc/records",
      "wvfc/writer-merge",
    ],
    comparison: "normalize",
    treatment: "Compare decoded records, full stamps and normalized raw hashes; do not compare gzip output bytes.",
  },
  {
    id: "D-VANILLA-PATHS-MEMO",
    description:
      "The TypeScript vanilla-pack path memo reuses paths when the pack-name set changes without changing its count.",
    fixtures: ["wvpi/path-memo"],
    comparison: "expect-different",
    treatment: "Keep the stale TypeScript path list as its golden; the Rust store is expected to return the new names.",
  },
  {
    id: "D-DEFAULT-VERSIONS-RACE",
    description:
      "A TypeScript request before schema initialization caches a zero-version map; initializing schema afterward does not refresh the in-memory result.",
    fixtures: ["default-versions/race"],
    comparison: "expect-different",
    treatment:
      "Pin the stale TypeScript zero map and compare it with versions read from the synthetic pack headers, including a table absent from schema.",
  },
  {
    id: "D-COMPAT-STAT",
    description:
      "TypeScript compatibility signatures trust a cached pack size and mtime without checking the current file.",
    fixtures: ["headers/cache-startup"],
    comparison: "expect-different",
    treatment: "Pin the stale TypeScript signature and the fresh filesystem stat expected from Rust.",
  },
  {
    id: "D-CUSTOMIZABLE-CACHE",
    description:
      "The TypeScript customizable-mods cache ignores the requested table list, includes empty cached results differently from fresh empty results, and rejects if a listed mod disappears before stat.",
    fixtures: ["customizable/tables-list-change", "customizable/empty-hit", "customizable/vanished-mod"],
    comparison: "expect-different",
    treatment:
      "Pin each TypeScript result and the corrected Rust expectation: recompute for the current tables, normalize empty results, and skip vanished mods.",
  },
];
