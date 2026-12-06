import type { DBVersion } from "../../../src/packFileTypes";
import type { SerializedConnection, SerializedNode } from "../../../src/nodeGraph/types";
import type { FlowsExecuteGraphArgs } from "../../../src/backend/bindings";

/**
 * Flow parity harness types. The same input is run by today's TypeScript flow engine (`"ts"`, the golden source)
 * and, from S7-1 on, by the Rust command (`"rust"`). Everything the flow reads outside its graph is spelled out here,
 * so the Rust side is handed exactly the same facts.
 */

export type FlowEngineName = "ts" | "rust";

/** `manual`: the editor's Run (`isManualRun`, no nodeConfigs). `launch`: a game launch (`nodeConfigs`, no manual flag). */
export type FlowRunContext = "manual" | "launch";

export interface FlowParityRun {
  /** Free text, only for reading the golden. */
  name?: string;
  nodes: SerializedNode[];
  connections: SerializedConnection[];
  /** Launch runs only; a manual run sends none. */
  nodeConfigs?: Record<string, unknown>;
  /** Default true. Two flows run without a reset in a launch, so counters carry over. */
  resetCounters?: boolean;
  flowFileName?: string;
  /** Mod pack name (from `environment.modPacks`) that owns the flow; resolved to its temp path. */
  flowSourcePackName?: string;
  /**
   * The run's `nodes` and `connections` are a raw flow with `{{option}}` placeholders. The TS engine prepares them with
   * `launchFlows.prepareFlow` (what a launch does) before executing, and the observation carries the prepared graph.
   * The Rust request carries the raw graph plus this block, so S7-1's `prepareFlow` port is compared too.
   */
  prepare?: FlowPrepareOptions;
  /**
   * Start this run with a new `FlowExecutionContext`, as `executeFlowsForPack` does for every mod (today there is one
   * context per mod, and Rust keeps that: this is not an accepted difference, audit B15). The first run always starts
   * with a new context.
   */
  freshContext?: boolean;
}

export interface FlowPrepareOptions {
  /** The pack that owns the flow: also `useCurrentPack` and the automatic flow execution id. */
  packName: string;
  /** The flow's `options` array (SerializedNodeGraph.options). */
  options: unknown[];
  /** The player's values by option id (`UserFlowOptionValues.optionValues`). */
  optionValues?: Record<string, unknown>;
}

export interface FlowLaunchSpec {
  /** `UserFlowOptions`: pack name -> flow file name -> values. */
  userFlowOptions?: Record<string, Record<string, unknown>>;
  /** Mod name -> game-relative path of its overwrite copy (a seeded file). The flows of that mod run from the copy. */
  overwrites?: Record<string, string>;
  /**
   * Entries of `whmm_flows` whose removal fails while it is cleared. The removal is an injected function in the
   * driver (a real locked file cannot be made portably), the same shape as `fsExtra.removeSync` in `startGame`.
   */
  unremovable?: string[];
  /** Output file names whose set-aside rename fails (`setAsideWithheldOutputs` takes injected ops). */
  setAsideFails?: string[];
}

/** What a launch section decided, in the order `startGame` decides it. Paths use `<GAME>` and `<TMP>`. */
export interface FlowLaunchObservation {
  /** Mods (load order) whose pack has a `whmmflows\\` file. */
  modsWithFlows: string[];
  /** The launch stops here: the text the user sees (`reportGameLaunchError`). */
  launchError?: string;
  /** Clearing whmm_flows failed (today only logged; D-CLEAR). */
  clearError?: string;
  perMod: Array<{
    mod: string;
    pathUsed: string;
    hadErrors: boolean;
    createdPackPaths: string[];
    replacedPackPaths: string[];
    nativePatchFlowError?: string;
    notices: string[];
    outcomes: Array<{
      flowFileName: string;
      status: string;
      saves: Array<{ outputPath: string; replacedPackPaths: string[] }>;
    }>;
  }>;
  finalize?: {
    createdFlowPacks: string[];
    replacedPackPaths: string[];
    withheldOutputPaths: string[];
    error?: string;
    notices: string[];
  };
  cache?: {
    /** "no-flow-mods", "stored", "removed" (could not stamp) or "skipped" (a flow failed). */
    action: string;
    entry?: unknown;
    /** `checkCachedFlowOutputs` against the written outputs, then against altered stamps. */
    checks?: Array<{ case: string; result: unknown }>;
  };
  /** The mod list text after flow replacements, with the flow pack lines. */
  modList?: string;
}

export interface FlowParityEnvironment {
  /** Names of the files under the fixture's `packs/` folder, copied to `<TMP>\mods\`. */
  modPacks: string[];
  /** Mods that live in `<GAME>\data\` (fixture files under `data/`) instead of `<TMP>\mods\`; listed in `enabledMods`/`allMods` by name. */
  dataModPacks?: string[];
  /** Names (from `modPacks` and `dataModPacks`) of `appData.enabledMods`, in this order. Default: all of `modPacks`. */
  enabledMods?: string[];
  /** `appData.allMods`. Default: all of `modPacks`. */
  allMods?: string[];
  /** Files under the fixture's `data/` folder, copied to `<GAME>\data\` (vanilla stand-ins). */
  dataPacks?: string[];
  /** `appData.allVanillaPackNames`. */
  vanillaPackNames?: string[];
  /** Registered into the schema table for the current game, by table name. */
  schemas: Record<string, DBVersion[]>;
  moddersPrefix?: string;
  /** Loose text files written under the game folder before the run, by relative path (utf8). */
  gameFiles?: Record<string, string>;
  /** Binary files copied into the game folder before the run: game-relative path -> fixture file under `seed/`. */
  seedFiles?: Record<string, string>;
}

/** Which node types and executor rules (audit section 1: E1..E17) a fixture is there to pin. */
export interface FlowParityCoverage {
  nodes: string[];
  rules?: string[];
  /** Audit bug ids (B1, B5...) the golden pins. */
  bugs?: string[];
}

export interface FlowParityInput {
  description: string;
  context: FlowRunContext;
  environment: FlowParityEnvironment;
  runs: FlowParityRun[];
  /**
   * Launch-section fixture (Step 2): the `runs` are empty and the flows are the `whmmflows\\` entries of the mod packs.
   * The harness drives the launch section the way `startGame` does, in `enabledMods` order.
   */
  launch?: FlowLaunchSpec;
  coverage: FlowParityCoverage;
  /** Ids from `acceptedDifferences.ts` that affect this fixture. */
  acceptedDifferences?: string[];
  /**
   * Error or warning texts that come from the JS engine (D-ENGINE-TEXT). The golden keeps today's text; a Rust run
   * only has to fail or warn at the same place with a text that starts with `prefix` (any non-empty text when `prefix`
   * is empty).
   */
  engineText?: EngineTextSpot[];
  /**
   * Where Rust is expected to differ from today's TS golden (differences of kind `expect-different`). The expected Rust
   * observation is built when the goldens are written (`WHMM_WRITE_FLOW_GOLDENS=1`) and stored in `golden.json` as
   * `rustObservation`; a Rust run is compared with that instead of `observation`.
   */
  rustExpected?: RustExpectation;
}

export interface RustExpectation {
  /** Ids in `acceptedDifferences.ts` that explain the change. */
  differences: string[];
  note: string;
  /** Start from the TS observation of this other fixture (same node ids) instead of this fixture's own. */
  equivalentFixture?: string;
  /** Edits applied to the starting observation. Paths are `/` separated keys into the observation. */
  edits?: ObservationEdit[];
}

export interface EngineTextSpot {
  /** `/` separated path into the observation, ending at the error string or a warnings index. */
  path: string;
  /** The stable start of the text. Empty: no stable part, any non-empty text matches. */
  prefix: string;
  /** Where the wording comes from. */
  source: string;
}

/** `"<any>"` as a value in an expected observation matches any value at that place (texts Rust has not fixed yet). */
export const ANY_VALUE = "<any>";

export type ObservationEdit =
  | { op: "set"; path: string; value: unknown }
  /** Removes an object key. */
  | { op: "delete"; path: string }
  /** Removes the elements of the array at `path` whose fields equal `where`. */
  | { op: "deleteWhere"; path: string; where: Record<string, unknown> };

/** One in-memory fixture: the graph JSON plus the binary input files, keyed by path relative to the fixture folder. */
export interface FlowParityFixture {
  name: string;
  input: FlowParityInput;
  files: Record<string, Buffer>;
}

/** The pinned sources of randomness and time. The Rust side receives the same values (`deterministic`). */
export interface FlowDeterminism {
  /** `Date.now()` and `new Date()` during the run, UTC. */
  nowIso: string;
  /** mulberry32 seed; every `Math.random()` of the run draws from one stream. */
  randomSeed: number;
  /** The process timezone during the run (`new Date()` formatting with date-fns is local time). */
  timeZone: string;
}

/** What each engine returns per run. Slim on purpose (accepted difference D-SLIM): no node data. */
export interface FlowRunResult {
  success: boolean;
  error?: string;
  totalExecuted: number;
  successCount: number;
  failureCount: number;
  /** Pruned and disabled nodes, sorted. */
  skippedNodeIds: string[];
  /** Node ids in the order their results were recorded: pins the executor's queue order (rule E5). */
  executionOrder: string[];
  /** Keys sorted. */
  nodes: Record<string, FlowNodeResult>;
  /** Runs with `prepare` only: the graph as prepared, which is what executed. */
  prepared?: { nodes: unknown; connections: unknown; nodeConfigs: unknown };
}

export interface FlowNodeResult {
  success: boolean;
  error?: string;
  warnings?: string[];
  /** The node's `ResultTaint` (partialFlowTaint), JSON shaped. */
  taint?: unknown;
  /** The failure was a partial-save refusal. */
  partialSaveRefusal?: boolean;
  /** `noteFailedReplacementSave`: a Save Changes failed after it started writing a replacement pack. */
  failedReplacementSave?: { outputPath: string; replacedPackPaths: string[] };
}

/** Request the Rust command receives. S7-1 maps it to `flows_execute_graph`; the shape is the harness contract. */
export interface RustExecuteGraphRequest {
  context: FlowRunContext;
  gamePath: string;
  dataFolder: string;
  /** Temp folder holding the copied mod packs. */
  modsFolder: string;
  appData: {
    currentGame: "wh3";
    enabledMods: Array<{ name: string; path: string }>;
    allMods: Array<{ name: string; path: string }>;
    allVanillaPackNames: string[];
    moddersPrefix: string;
  };
  nodeDataIds?: string[];
  defaultTableVersions?: Record<string, number>;
  /** The enabled mods' paths in load order, lowest priority first (`sortByNameAndLoadOrder`). */
  modLoadOrder?: string[];
  /** The packs a selected Native Patch template pack is looked up in. */
  nativePatchPacks?: Array<{ name: string; path: string }>;
  /** Deep Clone's reference data as TypeScript computes it (only for a graph with a Deep Clone node). */
  deepCloneReferences?: unknown;
  schemas: Record<string, DBVersion[]>;
  deterministic: FlowDeterminism;
  /** `-new Date(now).getTimezoneOffset()` of the pinned clock under its zone (0 under UTC); Rust formats local time with it. */
  utcOffsetMinutes?: number;
  /** Test only: the response carries every node's `data`, `elseData`, `multiOutputs` and `activeOutputHandles`. */
  includeNodeData?: boolean;
  /** The vanilla DB cache file and the cached vanilla pack index file TS ensured (absent: Rust reads the packs). */
  vanillaDbCachePath?: string;
  vanillaPackIndex?: FlowsExecuteGraphArgs["vanillaPackIndex"];
  onnxRuntimePath?: string;
  runs: Array<{
    nodes: SerializedNode[];
    connections: SerializedConnection[];
    nodeConfigs?: Record<string, unknown>;
    resetCounters: boolean;
    /** New per-mod output context for this run (always true for the first run). */
    freshContext: boolean;
    /** Raw flow: Rust prepares it itself (a port of `prepareFlow`) and returns it as `prepared`. */
    prepare?: FlowPrepareOptions;
    flowFileName: string;
    flowSourcePackPath?: string;
    flowSourcePackName?: string;
  }>;
}

/**
 * Response contract. `engine: "rust"` is mandatory: the parity test fails a Rust run whose response lacks it, so a
 * node type routed to the TS executor (temporary S7-1..S7-6 routing) can never pass as covered.
 */
export interface RustExecuteGraphResponse {
  engine: "rust";
  runs: FlowRunResult[];
}

/** Launch-section request: the same facts as `RustExecuteGraphRequest`, minus `runs`, plus the launch spec. */
export interface LaunchCacheOptions {
  userDataPath: string;
  appVersion: string;
  schemaPath: string;
  diagnostics?: boolean;
}

export interface RustRunLaunchRequest extends Omit<RustExecuteGraphRequest, "runs"> {
  cache?: LaunchCacheOptions;
  launch: FlowLaunchSpec;
  /** Mods in load order. */
  mods: Array<{ name: string; path: string }>;
}

export interface RustRunLaunchResponse {
  engine: "rust";
  launch: FlowLaunchObservation;
}

/** The injectable command function, like `launchIoNative.ts`'s `.commands`. */
export interface RustFlowCommands {
  flows_execute_graph: (request: RustExecuteGraphRequest) => Promise<RustExecuteGraphResponse>;
  flows_run_launch: (request: RustRunLaunchRequest) => Promise<RustRunLaunchResponse>;
}

/** S7-6 step 1 verifies the launch decisions and output files before adding the cache. */
export const withoutLaunchCache = (observation: FlowParityObservation): FlowParityObservation => {
  if (!observation.launch) return observation;
  const { cache: _cache, ...launch } = observation.launch;
  return { ...observation, launch };
};

/** The normalized output of one fixture under one engine; this is what `golden.json` stores. */
export interface FlowParityObservation {
  runs: FlowRunResult[];
  /** Launch fixtures only. */
  launch?: FlowLaunchObservation;
  files: FlowOutputFile[];
}

export interface FlowOutputFile {
  /** Relative to `<TMP>` (the game folder is `game/`, the copied mods `mods/`), forward slashes. */
  path: string;
  /** `added`, `changed` or `removed` against the folder before the run. */
  change: "added" | "changed" | "removed";
  size?: number;
  sha256?: string;
  /** Packs only: entries with their payload hash, and decoded rows for DB and LOC tables. */
  pack?: FlowOutputPack;
  /** Text files up to 4 KiB, so a golden diff is readable. */
  text?: string;
}

export interface FlowOutputPack {
  /** "decoded" or an error text when the pack could not be read. */
  entries: Array<{
    name: string;
    size: number;
    sha256: string;
    rows?: unknown[][];
    /** Other entries up to 2 KiB: the text, so a golden diff is readable. */
    text?: string;
    /** Real-corpus goldens only (no mod data stored): the number of decoded rows and a SHA-256 of their values. */
    rowCount?: number;
    rowsSha256?: string;
    decodeError?: string;
  }>;
  error?: string;
}
