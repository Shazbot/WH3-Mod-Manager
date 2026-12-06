import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { createMainCommands } from "../../../src/backend/main";
import { getNativeBinding } from "../../../src/native/loader";
import { runLaunchSection } from "./launchDriver";
import { createFlowExecutionContext } from "../../../src/flowExecutionSupport";
import { prepareFlow } from "../../../src/launchFlows";
import { executeNodeGraph } from "../../../src/nodeGraphExecutor";
import { resetCounterTracking } from "../../../src/nodeExecutor";
import { flowsNative, modLoadOrderPaths, nativePatchPacks } from "../../../src/utility/flowsNative";
import { DEFAULT_DETERMINISM, installDeterminism } from "./determinism";
import { createFlowRoots } from "./env";
import { createPathNormalizer, describeOutputFiles, normalizeTsRunResult, snapshotFolder } from "./normalize";
import { writeRustSchemaFixture } from "./rustSchema";
import {
  type FlowDeterminism,
  type FlowEngineName,
  type FlowParityFixture,
  type FlowParityObservation,
  type RustExecuteGraphRequest,
  type RustExecuteGraphResponse,
  type RustFlowCommands,
  type RustRunLaunchRequest,
  type RustRunLaunchResponse,
} from "./types";

export interface RunFlowEngineOptions {
  determinism?: FlowDeterminism;
  /** The command functions the Rust engine is reached through; tests can inject their own. */
  rustCommands?: RustFlowCommands;
  /** Receives the files a Rust run asked the adapter to open (`opens` of each run), paths normalized. */
  captureOpens?: (opens: unknown[]) => void;
  checkLaunchCache?: (request: RustRunLaunchRequest, first: RustRunLaunchResponse) => Promise<void>;
}

/**
 * The Rust engine as the app reaches it: the real `flows_execute_graph` command through the adapter
 * (`src/utility/flowsNative.ts`, the pattern `launchIoNative.ts` uses). It rejects with `UNSUPPORTED_NODE_TYPES` while a
 * graph holds a node type Rust does not cover yet. Launch fixtures also exercise the native cache.
 */
export const defaultRustFlowCommands: RustFlowCommands = {
  flows_execute_graph: async (request) => {
    const commands = flowsNative.commands();
    if (!commands) throw new Error("The Rust flow engine needs the WHMM native addon");
    return (await commands.flowsExecuteGraph(request)) as unknown as RustExecuteGraphResponse;
  },
  flows_run_launch: async ({ launch, mods, cache, ...environment }) => {
    if (!getNativeBinding()) throw new Error("The Rust flow engine needs the WHMM native addon");
    const packPathSubstitutes = Object.fromEntries(
      mods.flatMap((mod) =>
        launch.overwrites?.[mod.name] ? [[mod.path, path.join(environment.gamePath, launch.overwrites[mod.name])]] : [],
      ),
    );
    return (await createMainCommands().flowsRunLaunch({
      environment: { ...environment, runs: [] },
      mods,
      launch: { userFlowOptions: launch.userFlowOptions ?? {}, packPathSubstitutes, cache },
      testFailures: { unremovable: launch.unremovable ?? [], setAsideFails: launch.setAsideFails ?? [] },
    })) as RustRunLaunchResponse;
  },
};

/** Thrown when a Rust response does not carry `engine: "rust"`: the flow ran somewhere else (silent routing). */
export class RustEngineMarkerError extends Error {
  constructor() {
    super('Rust flow command did not report engine: "rust" (the flow was routed to another engine)');
  }
}

/**
 * Runs one fixture through one engine in a fresh temp game folder and returns the normalized observation.
 * `"ts"` calls today's `executeNodeGraph` directly. `"rust"` goes through `options.rustCommands`.
 */
export const runFlowEngine = async (
  engine: FlowEngineName,
  fixture: FlowParityFixture,
  options: RunFlowEngineOptions = {},
): Promise<FlowParityObservation> => {
  const determinism = options.determinism ?? DEFAULT_DETERMINISM;
  const { input } = fixture;
  const roots = await createFlowRoots(input.environment, fixture.files);
  const restoreDeterminism = installDeterminism(determinism);
  let cacheRoot: string | undefined;
  let rustSchemaPath: string | undefined;
  try {
    let cache: RustRunLaunchRequest["cache"];
    if (engine === "rust") {
      cacheRoot = await mkdtemp(path.join(tmpdir(), "whmm-flow-cache-"));
      rustSchemaPath = path.join(cacheRoot, "schema.json.zst");
      await writeRustSchemaFixture(rustSchemaPath, input.environment.schemas);
      await writeFile(
        path.join(roots.dataFolder, "manifest.txt"),
        (input.environment.vanillaPackNames ?? []).join("\n"),
        { flag: "wx" },
      ).catch((error: NodeJS.ErrnoException) => {
        if (error.code !== "EEXIST") throw error;
      });
      if (input.launch) {
        cache = {
          userDataPath: cacheRoot,
          appVersion: "0.0.0-parity",
          schemaPath: rustSchemaPath,
          diagnostics: true,
        };
      }
    }
    const normalizer = createPathNormalizer(roots);
    const before = await snapshotFolder(roots.root);
    const isManual = input.context === "manual";
    const flowSourcePackPath = (name?: string) => (name ? roots.modPath(name) : undefined);

    let runs: FlowParityObservation["runs"] = [];
    let launch: FlowParityObservation["launch"];
    if (input.launch) {
      const mods = (
        input.environment.enabledMods ?? [...input.environment.modPacks, ...(input.environment.dataModPacks ?? [])]
      ).map((name) => ({ name, path: roots.modPath(name) }));
      if (engine === "ts") {
        launch = await runLaunchSection(input.launch, mods, roots, normalizer);
      } else {
        const commands = options.rustCommands ?? defaultRustFlowCommands;
        const request: RustRunLaunchRequest = {
          context: "launch",
          gamePath: roots.gamePath,
          dataFolder: roots.dataFolder,
          modsFolder: roots.modsFolder,
          appData: {
            currentGame: "wh3",
            enabledMods: mods,
            allMods: (
              input.environment.allMods ?? [...input.environment.modPacks, ...(input.environment.dataModPacks ?? [])]
            ).map((name) => ({ name, path: roots.modPath(name) })),
            allVanillaPackNames: input.environment.vanillaPackNames ?? [],
            moddersPrefix: input.environment.moddersPrefix ?? "",
          },
          schemaPath: rustSchemaPath!,
          userDataPath: cacheRoot!,
          includeDefaultTableVersions: true,
          includeDeepCloneReferences: true,
          modLoadOrder: modLoadOrderPaths(mods),
          onnxRuntimePath: flowsNative.onnxRuntimePath(),
          nativePatchPacks: nativePatchPacks(),
          deterministic: determinism,
          utcOffsetMinutes: -new Date(determinism.nowIso).getTimezoneOffset(),
          launch: input.launch,
          mods,
          ...(cache ? { cache } : {}),
        };
        const response = await commands.flows_run_launch(request);
        if ((response as { engine?: string }).engine !== "rust") throw new RustEngineMarkerError();
        await options.checkLaunchCache?.(request, response);
        launch = normalizer.normalizeJson(response.launch);
        if (launch.cache) {
          // D-CACHE-KEY: SHA-256 replaces the previous signature, while shape and stamp checks stay exact.
          launch.cache = JSON.parse(
            JSON.stringify(launch.cache, (key, value: unknown) => {
              if (key === "signatureHash" && typeof value === "string" && /^[0-9a-f]{64}$/.test(value)) {
                return "<signature>";
              }
              if (key === "mtimeMs" && typeof value === "number") return "<mtime>";
              return value;
            }),
          ) as typeof launch.cache;
        }
      }
    } else if (engine === "ts") {
      runs = [];
      let executionContext = createFlowExecutionContext();
      if (isManual) executionContext.isManualRun = true;
      // A launch resets the counters once, before the first pack; the runs after that keep them (`resetCounters: false`).
      if (!isManual) resetCounterTracking();
      for (const [runIndex, run] of input.runs.entries()) {
        if (runIndex > 0 && run.freshContext) {
          executionContext = createFlowExecutionContext();
          if (isManual) executionContext.isManualRun = true;
        }
        executionContext.flowFileName = run.flowFileName ?? (isManual ? "manual-flow" : "flow");
        executionContext.flowSourcePackName = run.flowSourcePackName;
        executionContext.flowSourcePackPath = flowSourcePackPath(run.flowSourcePackName);
        let nodes = structuredClone(run.nodes);
        let connections = structuredClone(run.connections);
        let nodeConfigs = run.nodeConfigs ? structuredClone(run.nodeConfigs) : undefined;
        if (run.prepare) {
          const prepared = prepareFlow(
            executionContext.flowFileName,
            { nodes, connections, options: run.prepare.options } as any,
            run.prepare.packName,
            { optionValues: run.prepare.optionValues } as any,
            false,
          );
          ({ nodes, connections, nodeConfigs } = prepared as any);
        }
        const result = await executeNodeGraph({
          nodes,
          connections,
          nodeConfigs,
          executionContext,
          resetCounters: run.resetCounters ?? isManual,
        });
        const normalized = normalizeTsRunResult(result, normalizer);
        if (run.prepare) normalized.prepared = normalizer.normalizeJson({ nodes, connections, nodeConfigs });
        runs.push(normalized);
      }
    } else {
      const commands = options.rustCommands ?? defaultRustFlowCommands;
      const modsOf = (names: string[]) => names.map((name) => ({ name, path: roots.modPath(name) }));
      const request: RustExecuteGraphRequest = {
        context: input.context,
        gamePath: roots.gamePath,
        dataFolder: roots.dataFolder,
        modsFolder: roots.modsFolder,
        appData: {
          currentGame: "wh3",
          enabledMods: modsOf(
            input.environment.enabledMods ?? [...input.environment.modPacks, ...(input.environment.dataModPacks ?? [])],
          ),
          allMods: modsOf(
            input.environment.allMods ?? [...input.environment.modPacks, ...(input.environment.dataModPacks ?? [])],
          ),
          allVanillaPackNames: input.environment.vanillaPackNames ?? [],
          moddersPrefix: input.environment.moddersPrefix ?? "",
        },
        schemaPath: rustSchemaPath!,
        userDataPath: cacheRoot!,
        includeDefaultTableVersions: input.runs.some((run) =>
          run.nodes.some((graphNode) => ["generaterows", "generaterowsschema", "onnx"].includes(graphNode.type)),
        ),
        includeDeepCloneReferences: input.runs.some((run) =>
          run.nodes.some((graphNode) => graphNode.type === "deepclone"),
        ),
        modLoadOrder: modLoadOrderPaths(
          modsOf(
            input.environment.enabledMods ?? [...input.environment.modPacks, ...(input.environment.dataModPacks ?? [])],
          ),
        ),
        ...(input.runs.some((run) => run.nodes.some((graphNode) => graphNode.type === "onnx"))
          ? { onnxRuntimePath: flowsNative.onnxRuntimePath() }
          : {}),
        ...(input.runs.some((run) =>
          run.nodes.some((graphNode) => graphNode.type === "nativepatch" || graphNode.type === "onnx"),
        )
          ? { nativePatchPacks: nativePatchPacks() }
          : {}),
        deterministic: determinism,
        utcOffsetMinutes: -new Date(determinism.nowIso).getTimezoneOffset(),
        runs: input.runs.map((run, runIndex) => ({
          nodes: structuredClone(run.nodes),
          connections: structuredClone(run.connections),
          nodeConfigs: run.nodeConfigs ? structuredClone(run.nodeConfigs) : undefined,
          resetCounters: run.resetCounters ?? isManual,
          freshContext: runIndex === 0 || run.freshContext === true,
          ...(run.prepare ? { prepare: structuredClone(run.prepare) } : {}),
          flowFileName: run.flowFileName ?? (isManual ? "manual-flow" : "flow"),
          flowSourcePackPath: flowSourcePackPath(run.flowSourcePackName),
          flowSourcePackName: run.flowSourcePackName,
        })),
      };
      const response: RustExecuteGraphResponse = await commands.flows_execute_graph(request);
      if ((response as { engine?: string }).engine !== "rust") throw new RustEngineMarkerError();
      // `opens` (the files a manual save asks the adapter to open) is not part of the observation: the TypeScript opens
      // them itself. `flowsNative.node.test.ts` checks it.
      options.captureOpens?.(
        normalizer.normalizeJson(response.runs.flatMap((run) => (run as { opens?: unknown[] }).opens ?? [])),
      );
      runs = response.runs.map(({ opens: _opens, ...run }: (typeof response.runs)[number] & { opens?: unknown }) =>
        normalizer.normalizeJson(run),
      );
    }

    const after = await snapshotFolder(roots.root);
    const files = await describeOutputFiles(roots, before, after, normalizer);
    return { runs, ...(launch ? { launch } : {}), files };
  } finally {
    restoreDeterminism();
    try {
      if (cacheRoot) await rm(cacheRoot, { recursive: true, force: true });
    } finally {
      await roots.dispose();
    }
  }
};
