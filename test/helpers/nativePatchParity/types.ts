/** A byte string in an input description: text (UTF-8), Base64, or a text padded with a fill byte to a length. */
export type Bytes = { text: string } | { base64: string } | { padded: { text: string; length: number; fill: string } };

export interface PackEntrySpec {
  /** Entry name exactly as written to the pack index (`\` or `/`, any case). May contain `{i}` with `repeat`. */
  name: string;
  /** The stored bytes (already compressed when `compressed` is set). May contain `{i}` in `text` with `repeat`. */
  data: Bytes;
  /** The index `is_compressed` flag. */
  compressed?: boolean;
  /** Hand-index packs only: reuse the file region of the entry at this position (same `start_pos`, same size). */
  alias?: number;
  /** Expands this entry into `count` entries; `{i}` in the name and the text is the zero-padded (4) counter. */
  repeat?: { count: number };
  /** Hand-index packs only: replaces fields of the index entry written for this entry (the file keeps its bytes). */
  index?: { file_size?: number; start_pos?: number };
}

export interface PackSpec {
  id: string;
  /** File name inside the temp folder (`<TMP>/<fileName>`). */
  fileName: string;
  /** `pack`: a real PFH pack written by packCore; `hand`: header-less bytes plus a hand-made `{name, file_size, start_pos}` index. */
  format: "pack" | "hand";
  priority: number;
  displayName?: string;
  /** In file order (not name order). */
  entries: PackEntrySpec[];
  /** The path is not created on disk (a missing final pack). */
  missing?: boolean;
  /** Same physical file as another pack spec, spelled with another case (`fileName` differs from that pack's only by case). */
  sameFileAs?: string;
  /** Real packs: cut this many bytes off the end after writing (a stale index). */
  truncateBy?: number;
  /** Real packs: replace the file with these bytes (not a pack). */
  rawFile?: Bytes;
}

export interface RuntimeContributionSpec {
  sourcePack: { ref: string } | { path: string };
  sourceModName: string;
  fileName: string;
  data: Bytes;
}

export type ParityFixtureBase = {
  name: string;
  description: string;
  /** Tags: audit statements (`s3.discovery.cap-4096`), decoder differences (`s2.diff-3`), `fn:<exported function>`. */
  covers: string[];
  /** Needs the Rust addon for the TS reference run (a zstd frame is decoded by `src/native/zstd.ts`). */
  requiresAddon?: boolean;
  /** Goldens recorded on win32; the fixture only runs there (win32-only path rules). */
  windowsOnly?: boolean;
  /** Accepted-difference ids this fixture records (see `acceptedDifferences.ts`). */
  acceptedDifferences?: string[];
  /** Notes for the Rust side (what the TS golden does that Rust must reproduce). */
  notes?: string;
};

export interface PlannerInput extends ParityFixtureBase {
  kind: "planner";
  runId: string;
  /** The fake target exe. Absent: no file is created. */
  target?: Bytes;
  packs: PackSpec[];
  /** Enabled pack ids in launch order. Each pack is indexed the way `startGame` does (see `indexNativePatchPack`). */
  enabled: string[];
  /** Effective content packs in the order `startGame` indexes them, with their priorities. Default: the enabled packs. */
  effective?: Array<{ pack: string; priority: number }>;
  runtimeContributions?: RuntimeContributionSpec[];
}

export interface DecodeInput extends ParityFixtureBase {
  kind: "decoder";
  /** The whole header-less pack file. */
  file: Bytes;
  entry: { name: string; file_size: number; start_pos: number; is_compressed: boolean };
  maxDecodedBytes?: number;
  expectedDecodedBytes?: number;
  /** The pack file is not created. */
  missingFile?: boolean;
  /** Make the file shorter than the stored bytes after the index range check (short read), via a readSync stub. */
  shortRead?: boolean;
}

export type ParityInput = PlannerInput | DecodeInput;

export interface ParityNotice {
  packageId: string;
  packageName?: string;
  sourcePackPath?: string;
  sourceModName?: string;
  policy: string;
  message: string;
}

export interface ParityPlanBlock {
  id: string;
  size: number;
  alignment: number;
  protection: string;
  bytes: { size: number; sha256: string };
}

export interface ParityPlanPackage {
  manifestPath: string;
  sourcePackPath: string;
  sourceModName?: string;
  sourcePackPaths?: string[];
  contentHash: string;
  manifest: unknown;
  /** SHA-256 of `JSON.stringify(manifest)`: pins the key order and the mutations. */
  manifestJsonSha256: string;
  blocks: ParityPlanBlock[];
}

export interface ParityPlan {
  protocol: number;
  runId: string;
  targetPath: string;
  targetSha256?: string;
  packages: ParityPlanPackage[];
}

export interface ParityError {
  /** `NativePatchPackageError` or `Error` (`"Error"` for every other class: the class name is recorded). */
  class: string;
  message: string;
  packageIds?: string[];
  packages?: unknown[];
  /** `index`: thrown while indexing a pack (`startGame` reports these as pack errors, D-NP-INDEX-ERROR); `plan`: from the planner. */
  stage: "index" | "plan";
}

export interface PlannerObservation {
  engine: "ts" | "rust";
  outcome: "plan" | "undefined" | "error";
  plan?: ParityPlan;
  /** Skipped-package notices in emission order. */
  skipped: ParityNotice[];
  error?: ParityError;
  /** Packs the planner opened to read an entry, first open first, each once (`undefined` when not observable). */
  packsRead?: string[];
  /** How often the (lazy) effective-content-packs function ran: the planner computes it once (`effectivePacks ??=`). */
  effectiveContentCalls?: number;
}

export interface DecodeObservation {
  engine: "ts" | "rust";
  outcome: "ok" | "error";
  ok?: { length: number; sha256: string };
  error?: { class: string; message: string };
}

export type EngineName = "ts" | "rust";

/** The command functions the Rust planner is reached through (injectable, like the flows harness). */
export interface RustNativePatchCommands {
  native_patches_plan: (request: Record<string, unknown>) => Promise<{ engine?: string } & Record<string, unknown>>;
  native_patches_decode: (request: Record<string, unknown>) => Promise<{ engine?: string } & Record<string, unknown>>;
}
