import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { createMainCommands } from "../../../src/backend/main";
import { flowsNative, modLoadOrderPaths, nativePatchPacks } from "../../../src/utility/flowsNative";
import { DEFAULT_DETERMINISM, installDeterminism } from "./determinism";
import { createFlowRoots } from "./env";
import { createPathNormalizer, describeOutputFiles, snapshotFolder } from "./normalize";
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
  /** The command functions Rust is reached through; tests can inject their own. */
  rustCommands?: RustFlowCommands;
  /** Receives the files a Rust run asked the adapter to open (`opens` of each run), paths normalized. */
  captureOpens?: (opens: unknown[]) => void;
  checkLaunchCache?: (request: RustRunLaunchRequest, first: RustRunLaunchResponse) => Promise<void>;
}

export const defaultRustFlowCommands: RustFlowCommands = {
  flows_execute_graph: async (request) => {
    const commands = flowsNative.commands();
    if (!commands) throw new Error("The Rust flow engine needs the WHMM native addon");
    return (await commands.flowsExecuteGraph(request)) as unknown as RustExecuteGraphResponse;
  },
  flows_run_launch: async ({ launch, mods, cache, ...environment }) => {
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

export class RustEngineMarkerError extends Error {
  constructor() {
    super('Rust flow command did not report engine: "rust"');
  }
}

/** Runs a fixture through the Rust engine in a fresh temporary game folder. */
export const runFlowEngine = async (
  engine: FlowEngineName,
  fixture: FlowParityFixture,
  options: RunFlowEngineOptions = {},
): Promise<FlowParityObservation> => {
  if (engine !== "rust") throw new Error("Flow parity fixtures run through Rust only");
  const determinism = options.determinism ?? DEFAULT_DETERMINISM;
  const { input } = fixture;
  const roots = await createFlowRoots(input.environment, fixture.files);
  const restoreDeterminism = installDeterminism(determinism);
  const cacheRoot = await mkdtemp(path.join(tmpdir(), "whmm-flow-cache-"));
  const rustSchemaPath = path.join(cacheRoot, "schema.json.zst");
  try {
    await writeRustSchemaFixture(rustSchemaPath, input.environment.schemas);
    await writeFile(
      path.join(roots.dataFolder, "manifest.txt"),
      (input.environment.vanillaPackNames ?? []).join("\n"),
      { flag: "wx" },
    ).catch((error: NodeJS.ErrnoException) => {
      if (error.code !== "EEXIST") throw error;
    });
    const cache: RustRunLaunchRequest["cache"] = input.launch
      ? {
          userDataPath: cacheRoot,
          appVersion: "0.0.0-parity",
          schemaPath: rustSchemaPath,
          diagnostics: true,
        }
      : undefined;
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
        schemaPath: rustSchemaPath,
        userDataPath: cacheRoot,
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
    } else {
      const commands = options.rustCommands ?? defaultRustFlowCommands;
      const modsOf = (names: string[]) => names.map((name) => ({ name, path: roots.modPath(name) }));
      const enabledMods = modsOf(
        input.environment.enabledMods ?? [...input.environment.modPacks, ...(input.environment.dataModPacks ?? [])],
      );
      const request: RustExecuteGraphRequest = {
        context: input.context,
        gamePath: roots.gamePath,
        dataFolder: roots.dataFolder,
        modsFolder: roots.modsFolder,
        appData: {
          currentGame: "wh3",
          enabledMods,
          allMods: modsOf(
            input.environment.allMods ?? [...input.environment.modPacks, ...(input.environment.dataModPacks ?? [])],
          ),
          allVanillaPackNames: input.environment.vanillaPackNames ?? [],
          moddersPrefix: input.environment.moddersPrefix ?? "",
        },
        schemaPath: rustSchemaPath,
        userDataPath: cacheRoot,
        includeDefaultTableVersions: input.runs.some((run) =>
          run.nodes.some((node) => ["generaterows", "generaterowsschema", "onnx"].includes(node.type)),
        ),
        includeDeepCloneReferences: input.runs.some((run) => run.nodes.some((node) => node.type === "deepclone")),
        modLoadOrder: modLoadOrderPaths(enabledMods),
        ...(input.runs.some((run) => run.nodes.some((node) => node.type === "onnx"))
          ? { onnxRuntimePath: flowsNative.onnxRuntimePath() }
          : {}),
        ...(input.runs.some((run) => run.nodes.some((node) => node.type === "nativepatch" || node.type === "onnx"))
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
      await rm(cacheRoot, { recursive: true, force: true });
    } finally {
      await roots.dispose();
    }
  }
};
