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

/** One step of the scripted fake helper (a Node process that stands in for WH3NativePatchHelper.exe). */
export type HelperStep =
  | {
      op: "status";
      state: "starting" | "prepared" | "activated" | "release_ready" | "released" | "failed";
      message?: string;
      failedPackageIds?: string[];
      terminationConfirmed?: boolean;
      retryable?: boolean;
      /** Whose runId the status carries: this run's (default), another run's, or an empty one (the helper's early failure). */
      runId?: "own" | "other" | "empty";
    }
  | { op: "waitFor"; file: "release" | "cancel" | "decision"; maxMs?: number }
  | { op: "sleep"; ms: number }
  | { op: "exit"; code: number }
  /** Stay alive (until the harness kills it or a safety timeout ends it). */
  | { op: "hang" };

export interface HelperPlanSpec {
  runId: string;
  target?: Bytes;
  packs: PackSpec[];
  enabled: string[];
  effective?: Array<{ pack: string; priority: number }>;
}

/** `plan.json`, the payload files and the run folder from `writeNativePatchLaunchFiles`. */
export interface HelperPlanFilesInput extends ParityFixtureBase {
  kind: "helper-plan-files";
  planner: HelperPlanSpec;
  platform: "win32" | "linux";
  gameArguments: string[];
  gameWorkingDirectory: string;
  /** Make a prepared block's bytes differ from its size (index of package and block). */
  corruptBlock?: { package: number; block: number };
  /** Create the run folder first (EEXIST). */
  preexistingRunFolder?: boolean;
  /** Names of payload files to create first in the payload folder (wx collisions): not used for plan.json. */
  preexistingPayload?: string;
}

/** `resolveNativePatchLaunchInvocation` for a platform with injected finder and flatpak probe. */
export interface HelperInvocationInput extends ParityFixtureBase {
  kind: "helper-invocation";
  platform: string;
  /** The helper source file that exists (bytes) or is missing. */
  helperSource: "present" | "missing";
  /** What the PATH finder returns for each command (`null`: not found). */
  finder: Record<string, string | null>;
  /** The `flatpak info` probe: succeeds or throws. */
  flatpakProbe?: "ok" | "throws";
  steamId: string;
}

export interface HelperEnsureInput extends ParityFixtureBase {
  kind: "helper-ensure";
  /** State of the app-data copy before the call. */
  existing: "none" | "identical" | "different" | "directory";
  source: "present" | "missing" | "directory";
}

export interface HelperLifecycleInput extends ParityFixtureBase {
  kind: "helper-lifecycle";
  driver: "plan" | "helper";
  planner: HelperPlanSpec;
  /** Plan driver: platform of the launch (linux makes the launcher protontricks and ignores helper exits). */
  platform: "win32" | "linux";
  /** One script per spawned helper (the last one repeats). */
  attempts: HelperStep[][];
  /** Helper driver only: activation timeout in virtual milliseconds. */
  timeoutMs?: number;
  /** Plan driver: the helper resource does not exist (ensureHelperInAppData fails). */
  helperMissing?: boolean;
  corruptBlock?: { package: number; block: number };
  /** Virtual-time factor (real time runs this many times faster for the launch code). */
  timeScale: number;
  /** Helper driver: the spawn call itself throws synchronously. */
  spawnThrows?: boolean;
  /** Helper driver: report the launcher as this kind. */
  launcher?: "windows" | "protontricks";
}

export interface MessagesInput extends ParityFixtureBase {
  kind: "helper-messages";
  /** nativePatchUserMessage cases and reportNativePatchSkip cases. */
  userMessages: Array<{
    outcome: "skipped" | "stopped" | "unknown";
    packages: Array<{ packageId: string; packageName?: string; sourcePackPath?: string; sourceModName?: string }>;
  }>;
  skipNotices: Array<{
    packageId: string;
    packageName?: string;
    sourcePackPath?: string;
    sourceModName?: string;
    policy: "warn" | "silent";
    message: string;
  }>;
}

export type HelperInput =
  | HelperPlanFilesInput
  | HelperInvocationInput
  | HelperEnsureInput
  | HelperLifecycleInput
  | MessagesInput;

/** `listNativePatchFlowTemplates` (the IPC handler of the template picker) on one pack. */
export interface TemplatesIpcInput extends ParityFixtureBase {
  kind: "templates-ipc";
  pack: PackSpec;
}

export type ParityInput = PlannerInput | DecodeInput | HelperInput | TemplatesIpcInput;

export interface HelperObservation {
  engine: "ts" | "rust";
  /** Everything recorded for the scenario; paths and run ids normalized. */
  result: unknown;
}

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
  native_patches_list_flow_templates?: (
    request: Record<string, unknown>,
  ) => Promise<{ engine?: string } & Record<string, unknown>>;
  native_patches_helper_protocol?: (
    request: Record<string, unknown>,
  ) => Promise<{ engine?: string } & Record<string, unknown>>;
  native_patches_plan: (request: Record<string, unknown>) => Promise<{ engine?: string } & Record<string, unknown>>;
  native_patches_decode: (request: Record<string, unknown>) => Promise<{ engine?: string } & Record<string, unknown>>;
}
