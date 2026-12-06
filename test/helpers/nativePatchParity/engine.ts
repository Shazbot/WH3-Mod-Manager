import fs from "node:fs";
import { syncBuiltinESMExports } from "node:module";
import path from "node:path";

import { NativePatchPackageError } from "../../../src/nativePatches/failurePolicy";
import {
  buildNativePatchLaunchPlan,
  readNativePatchPackEntry,
  type NativePatchLaunchPlan,
  type NativePatchPack,
} from "../../../src/nativePatches/planner";
import type { NativePatchFlowRuntimeContribution } from "../../../src/nativePatches/flowTemplate";
import type { PackedFile } from "../../../src/packFileTypes";
import { readPack } from "../../../src/packFileSerializer";
import {
  listNativePatchFlowTemplatesNatively,
  requireNativePatchesCommands,
} from "../../../src/utility/nativePatchesNative";
import { buildPackFolder, disposeRoot, handLayout, type BuiltPack } from "./build";
import { resolveBytes, sha256Hex } from "./bytes";
import { blockBytesSummary, createPathNormalizer } from "./normalize";
import type {
  DecodeInput,
  DecodeObservation,
  EngineName,
  ParityError,
  ParityNotice,
  ParityPlan,
  PlannerInput,
  PlannerObservation,
  RustNativePatchCommands,
} from "./types";

/** Thrown when a Rust response does not carry `engine: "rust"`: the call ran somewhere else (silent routing). */
export class RustEngineMarkerError extends Error {
  constructor() {
    super('Rust native patch command did not report engine: "rust" (the call was routed to another engine)');
  }
}

/**
 * The Rust planner as the app will reach it (S8-1 replaces these through the adapter, the `launchIoNative.ts` and
 * flows-harness pattern). Until then both throw, and the parity test expects exactly that through its skip-list.
 */
export const defaultRustNativePatchCommands: RustNativePatchCommands = {
  // `native_patches_inspect_plan` through the adapter; paths are normalized in `runNativePatchPlanner`.
  native_patches_plan: async (request) => {
    const commands = requireNativePatchesCommands();
    const packs = request.packs as PlanRequestPack[];
    const byId = (id: string) => packs.find((pack) => pack.id === id)!;
    const toArgs = (pack: PlanRequestPack, priority: number) => ({
      path: pack.path,
      priority,
      displayName: pack.displayName,
      entries: pack.handIndex,
    });
    const enabledArgs = (request.enabled as string[]).map((id, position) => ({
      ...toArgs(byId(id), byId(id).priority ?? position),
      sourcePaths: [] as string[],
    }));
    const contributions = request.runtimeContributions as Array<{
      sourcePackPath: string;
      sourceModName: string;
      fileName: string;
      bytesBase64: string;
    }>;
    // D-NP-SOURCE-PATH: the launch tells the planner which original mod paths an enabled pack stands for. The fixtures
    // only name them through the contribution's own path, so the pack with the same file name takes it.
    for (const contribution of contributions) {
      if (enabledArgs.some((pack) => pack.path === contribution.sourcePackPath)) continue;
      const fileName = path.basename(contribution.sourcePackPath).toLowerCase();
      const owner = enabledArgs.find((pack) => path.basename(pack.path).toLowerCase() === fileName);
      owner?.sourcePaths.push(contribution.sourcePackPath);
    }
    const effectiveArgs = (request.effective as Array<{ pack: string; priority: number }>).map((item) =>
      toArgs(byId(item.pack), item.priority),
    );
    const result = await commands.nativePatchesInspectPlan({
      runId: request.runId as string,
      targetPath: request.targetPath as string,
      packs: enabledArgs,
      effective: effectiveArgs,
      runtimeContributions: contributions,
    });
    const error = result.error;
    const observation: PlannerObservation = {
      engine: "rust",
      outcome: error ? "error" : result.plan ? "plan" : "undefined",
      // The generated types spell an omitted optional as `| null`; the Rust side never serialises one.
      plan: (result.plan
        ? {
            protocol: result.plan.protocol,
            runId: result.plan.runId,
            targetPath: result.plan.targetPath,
            targetSha256: result.plan.targetSha256,
            packages: result.plan.packages.map((item) => ({
              manifestPath: item.manifestPath,
              sourcePackPath: item.sourcePackPath,
              sourceModName: item.sourceModName,
              sourcePackPaths: item.sourcePackPaths,
              contentHash: item.contentHash,
              manifest: JSON.parse(item.manifestJson),
              manifestJsonSha256: item.manifestJsonSha256,
              blocks: item.blocks,
            })),
          }
        : undefined) as PlannerObservation["plan"],
      skipped: result.notices as PlannerObservation["skipped"],
      error: error
        ? error.kind === "package"
          ? {
              class: "NativePatchPackageError",
              message: error.message,
              packageIds: error.packageIds,
              packages: error.packages,
              stage: "plan",
            }
          : { class: "Error", message: error.message, stage: error.kind === "pack" ? "index" : "plan" }
        : undefined,
      packsRead: result.packsRead,
      effectiveContentCalls: result.effectiveContentCalls ?? undefined,
    };
    return { engine: result.engine, observation };
  },
  native_patches_list_flow_templates: async ({ packPath }) => {
    const response = await listNativePatchFlowTemplatesNatively(String(packPath), "wh3");
    if (!response) throw new Error("The Rust native patch code needs the WHMM native addon");
    return response;
  },

  // One step of the helper protocol through `native_patches_protocol_run`; `runNativePatchHelperProtocol` builds the observation.
  native_patches_helper_protocol: async (request) => {
    const result = await requireNativePatchesCommands().nativePatchesProtocolRun(request as never);
    return { engine: result.engine, result: JSON.parse(result.resultJson) as Record<string, unknown> };
  },
  // `native_patches_decode_entry` through the adapter; the path normalization happens in `runNativePatchDecode`.
  native_patches_decode: async (request) => {
    const entry = request.entry as DecodeInput["entry"];
    const result = await requireNativePatchesCommands().nativePatchesDecodeEntry({
      packPath: request.packPath as string,
      entry,
      maxDecodedBytes: request.maxDecodedBytes as number | undefined,
      expectedDecodedBytes: request.expectedDecodedBytes as number | undefined,
      simulateShortReadBy: request.shortRead ? 1 : undefined,
    });
    const observation: DecodeObservation = result.ok
      ? { engine: "rust", outcome: "ok", ok: { length: result.length!, sha256: result.sha256! } }
      : { engine: "rust", outcome: "error", error: { class: "Error", message: result.error! } };
    return { engine: result.engine, observation };
  },
};

interface PlanRequestPack {
  id: string;
  path: string;
  priority: number;
  displayName?: string;
  handIndex?: Array<{ name: string; file_size: number; start_pos: number; is_compressed: boolean }>;
}

export interface RunOptions {
  rustCommands?: RustNativePatchCommands;
  /** TS planner only: receives the raw plan (before normalization) and the temp root spellings, before the folder is removed. */
  capture?: (raw: { plan: NativePatchLaunchPlan | undefined; rootVariants: string[] }) => void;
}

/**
 * Every random or time spot the native patch planner and decoder read (S8-0, HEAD 8ae999e3): none. `runId` comes from
 * the input, nothing in `planner.ts`, `failurePolicy.ts` or `messages.ts` reads `Date`, `Math.random` or `randomUUID`
 * (`launchNativePatchPlan` does: step 2 pins it). The planner reads `process.platform` (win32-only tie-break, see
 * `windowsOnly` fixtures) and the live file size of each pack (`fstat`).
 */
export const PLANNER_NONDETERMINISM: readonly string[] = [];

const errorOf = (
  error: unknown,
  stage: ParityError["stage"],
  normalize: ReturnType<typeof createPathNormalizer>,
): ParityError => {
  const message = error instanceof Error ? error.message : String(error);
  if (error instanceof NativePatchPackageError) {
    return normalize.deep({
      class: "NativePatchPackageError",
      message,
      packageIds: error.packageIds,
      packages: JSON.parse(JSON.stringify(error.packages)),
      stage,
    });
  }
  return normalize.deep({ class: error instanceof Error ? error.constructor.name : "non-error", message, stage });
};

/** Observes which pack files `planner.ts` opens (`fs.openSync`), first open first, each once. */
const watchOpens = (root: string, isRecording: () => boolean) => {
  const opened: string[] = [];
  const original = fs.openSync;
  const patched = function (this: unknown, ...args: Parameters<typeof fs.openSync>) {
    const target = args[0];
    if (isRecording() && typeof target === "string" && target.toLowerCase().startsWith(root.toLowerCase())) {
      if (!opened.includes(target)) opened.push(target);
    }
    return original.apply(fs, args);
  } as typeof fs.openSync;
  fs.openSync = patched;
  syncBuiltinESMExports();
  return {
    opened,
    restore: () => {
      fs.openSync = original;
      syncBuiltinESMExports();
    },
  };
};

const pathIdentity = (packPath: string) => {
  const resolved = path.resolve(packPath);
  return process.platform === "win32" ? resolved.toLowerCase() : resolved;
};

export const buildRequest = (input: PlannerInput, built: Map<string, BuiltPack>, targetPath: string) => ({
  runId: input.runId,
  targetPath,
  packs: input.packs.map((spec) => ({
    id: spec.id,
    path: built.get(spec.id)!.path,
    priority: spec.priority,
    displayName: spec.displayName,
    handIndex: built.get(spec.id)!.handIndex,
  })),
  enabled: input.enabled,
  effective:
    input.effective ??
    input.enabled.map((id) => ({ pack: id, priority: input.packs.find((p) => p.id === id)!.priority })),
  runtimeContributions: (input.runtimeContributions ?? []).map((item) => ({
    sourcePackPath: "ref" in item.sourcePack ? built.get(item.sourcePack.ref)!.path : item.sourcePack.path,
    sourceModName: item.sourceModName,
    fileName: item.fileName,
    bytesBase64: resolveBytes(item.data).toString("base64"),
  })),
});

/** The comparison form of a Rust planner observation: the TS normalization (paths, run id, large plans) and JSON dropping `undefined`. */
const finalizeRustPlanner = (
  observation: PlannerObservation,
  runId: string,
  normalize: ReturnType<typeof createPathNormalizer>,
): PlannerObservation => {
  const plan = observation.plan;
  const normalized = normalize.deep({
    ...observation,
    engine: "rust" as const,
    plan: plan
      ? {
          ...plan,
          runId: plan.runId === runId ? "<RUN>" : plan.runId,
          // Large plans (the 256 package boundary) keep the hash of the manifest JSON and drop its body, as the TS side does.
          packages: plan.packages.map((item) => ({
            ...item,
            manifest: plan.packages.length > 16 ? undefined : item.manifest,
          })),
        }
      : undefined,
  });
  return JSON.parse(JSON.stringify(normalized)) as PlannerObservation;
};

/**
 * Runs a planner fixture through one engine. `"ts"` indexes the packs the way `startGame` does (`indexNativePatchPack`,
 * ipcMainListeners.ts 11384-11424, replicated below and pinned against the source text by the parity test), then calls
 * `buildNativePatchLaunchPlan`. `"rust"` goes through `options.rustCommands`.
 */
export const runNativePatchPlanner = async (
  engine: EngineName,
  input: PlannerInput,
  options: RunOptions = {},
): Promise<PlannerObservation> => {
  const { folder, built } = await buildPackFolder(input.packs);
  const normalize = createPathNormalizer(folder.variants);
  const targetPath = path.join(folder.root, "Warhammer3.exe");
  try {
    if (input.target) fs.writeFileSync(targetPath, resolveBytes(input.target));
    if (engine === "rust") {
      const commands = options.rustCommands ?? defaultRustNativePatchCommands;
      const response = await commands.native_patches_plan(buildRequest(input, built, targetPath));
      if (response.engine !== "rust") throw new RustEngineMarkerError();
      return finalizeRustPlanner(response.observation as PlannerObservation, input.runId, normalize);
    }
    const byPath = new Map<string, NativePatchPack>();
    let recording = true;
    const skipped: ParityNotice[] = [];
    // --- replica of `indexNativePatchPack` in `startGame` (pinned by source text) ---
    const indexNativePatchPack = async (id: string, priority: number): Promise<NativePatchPack> => {
      const item = built.get(id)!;
      const packPath = item.path;
      const key = pathIdentity(packPath);
      const existing = byPath.get(key);
      if (existing) {
        existing.priority = Math.max(existing.priority, priority);
        return existing;
      }
      if (!fs.existsSync(packPath) || !fs.statSync(packPath).isFile()) {
        throw new Error(`Final WH3 pack is missing: ${packPath}`);
      }
      let packedFiles: PackedFile[];
      if (item.handIndex) {
        packedFiles = item.handIndex.map((entry) => ({ ...entry })) as PackedFile[];
      } else {
        recording = false;
        let packIndex: Awaited<ReturnType<typeof readPack>>;
        try {
          packIndex = await readPack(packPath, { skipParsingTables: true, skipSorting: true });
        } finally {
          recording = true;
        }
        const stats = fs.statSync(packPath);
        if (!packIndex.packHeader || packIndex.packHeader.pack_file_count !== packIndex.packedFiles.length) {
          throw new Error(`Could not read the complete pack index for ${packPath}`);
        }
        for (const entry of packIndex.packedFiles) {
          if (
            !Number.isSafeInteger(entry.file_size) ||
            entry.file_size < 0 ||
            !Number.isSafeInteger(entry.start_pos) ||
            entry.start_pos < 0 ||
            entry.start_pos + entry.file_size > stats.size
          ) {
            throw new Error(`Invalid packed-file index range for ${entry.name} in ${packPath}`);
          }
        }
        packedFiles = packIndex.packedFiles;
      }
      const spec = item.spec;
      const indexed: NativePatchPack = {
        path: packPath,
        pack: { path: packPath, packedFiles } as NativePatchPack["pack"],
        priority,
        displayName: spec.displayName,
      };
      byPath.set(key, indexed);
      return indexed;
    };
    // --- end of replica ---
    const watch = watchOpens(folder.root, () => recording);
    let stage: ParityError["stage"] = "index";
    let effectiveCalls = 0;
    try {
      const enabledPacks: NativePatchPack[] = [];
      for (const [position, id] of input.enabled.entries()) {
        const spec = input.packs.find((candidate) => candidate.id === id)!;
        const indexed = await indexNativePatchPack(id, spec.priority ?? position);
        if (!enabledPacks.includes(indexed)) enabledPacks.push(indexed);
      }
      const runtimeContributions: NativePatchFlowRuntimeContribution[] = (input.runtimeContributions ?? []).map(
        (item) => ({
          sourcePackPath: "ref" in item.sourcePack ? built.get(item.sourcePack.ref)!.path : item.sourcePack.path,
          sourceModName: item.sourceModName,
          fileName: item.fileName,
          bytes: resolveBytes(item.data),
        }),
      );
      const effective =
        input.effective ??
        input.enabled.map((id) => ({ pack: id, priority: input.packs.find((p) => p.id === id)!.priority }));
      stage = "plan";
      const plan = await buildNativePatchLaunchPlan({
        runId: input.runId,
        targetPath,
        enabledPacks,
        runtimeContributions,
        onSkippedPackage: (notice) => skipped.push(normalize.deep(JSON.parse(JSON.stringify(notice))) as ParityNotice),
        effectiveContentPacks: async () => {
          effectiveCalls++;
          try {
            const packs: NativePatchPack[] = [];
            for (const item of effective) packs.push(await indexNativePatchPack(item.pack, item.priority));
            return packs;
          } catch (error) {
            // `startGame` indexes the effective packs inside the planner call; a failure here reaches the planner's retry loop.
            stage = "index";
            throw error;
          }
        },
      });
      options.capture?.({ plan, rootVariants: folder.variants });
      const packsRead = watch.opened.map((opened) => normalize.text(opened));
      if (!plan)
        return { engine: "ts", outcome: "undefined", skipped, packsRead, effectiveContentCalls: effectiveCalls };
      const normalizedPlan: ParityPlan = JSON.parse(
        JSON.stringify({
          protocol: plan.protocol,
          runId: plan.runId === input.runId ? "<RUN>" : plan.runId,
          targetPath: normalize.text(plan.targetPath),
          targetSha256: plan.targetSha256,
          packages: plan.packages.map((item) => ({
            manifestPath: item.manifestPath,
            sourcePackPath: normalize.text(item.sourcePackPath),
            sourceModName: item.sourceModName,
            sourcePackPaths: item.sourcePackPaths?.map((value) => normalize.text(value)),
            contentHash: item.contentHash,
            // Large plans (the 256 package boundary) keep the hash of the manifest JSON and drop its body to keep goldens small.
            manifest: plan.packages.length > 16 ? undefined : item.manifest,
            manifestJsonSha256: sha256Hex(JSON.stringify(item.manifest)),
            blocks: item.blocks.map((block) => ({
              id: block.id,
              size: block.size,
              alignment: block.alignment,
              protection: block.protection,
              bytes: blockBytesSummary(block.bytesBase64),
            })),
          })),
        }),
      );
      return {
        engine: "ts",
        outcome: "plan",
        plan: normalizedPlan,
        skipped,
        packsRead,
        effectiveContentCalls: effectiveCalls,
      };
    } catch (error) {
      const packsRead = watch.opened.map((opened) => normalize.text(opened));
      return {
        engine: "ts",
        outcome: "error",
        skipped,
        error: errorOf(error, stage, normalize),
        packsRead,
        effectiveContentCalls: effectiveCalls,
      };
    } finally {
      watch.restore();
    }
  } finally {
    disposeRoot(folder.root);
  }
};

/** Runs a decoder fixture: `readNativePatchPackEntry` on a header-less pack with a hand-made index. */
export const runNativePatchDecode = async (
  engine: EngineName,
  input: DecodeInput,
  options: RunOptions = {},
): Promise<DecodeObservation> => {
  const { folder, built } = await buildPackFolder([]);
  const normalize = createPathNormalizer(folder.variants);
  const packPath = path.join(folder.root, "decode.pack");
  try {
    if (!input.missingFile) fs.writeFileSync(packPath, resolveBytes(input.file));
    if (engine === "rust") {
      const commands = options.rustCommands ?? defaultRustNativePatchCommands;
      const response = await commands.native_patches_decode({
        packPath,
        entry: input.entry,
        maxDecodedBytes: input.maxDecodedBytes,
        expectedDecodedBytes: input.expectedDecodedBytes,
        shortRead: input.shortRead,
      });
      if (response.engine !== "rust") throw new RustEngineMarkerError();
      const observation = response.observation as DecodeObservation;
      return {
        ...observation,
        engine: "rust",
        error: observation.error
          ? { ...observation.error, message: normalize.text(observation.error.message) }
          : undefined,
      };
    }
    void built;
    const pack: NativePatchPack = {
      path: packPath,
      priority: 0,
      pack: { path: packPath, packedFiles: [{ ...input.entry }] as NativePatchPack["pack"]["packedFiles"] },
    };
    const originalRead = fs.readSync;
    if (input.shortRead) {
      fs.readSync = ((...args: Parameters<typeof fs.readSync>) => {
        const read = (originalRead as (...rest: unknown[]) => number)(...args);
        return Math.max(0, read - 1);
      }) as typeof fs.readSync;
      syncBuiltinESMExports();
    }
    try {
      const bytes = await readNativePatchPackEntry(
        pack,
        pack.pack.packedFiles[0],
        input.maxDecodedBytes,
        input.expectedDecodedBytes,
      );
      return { engine: "ts", outcome: "ok", ok: { length: bytes.length, sha256: sha256Hex(bytes) } };
    } catch (error) {
      return {
        engine: "ts",
        outcome: "error",
        error: {
          class: error instanceof Error ? error.constructor.name : "non-error",
          message: normalize.text(error instanceof Error ? error.message : String(error)),
        },
      };
    } finally {
      if (input.shortRead) {
        fs.readSync = originalRead;
        syncBuiltinESMExports();
      }
    }
  } finally {
    disposeRoot(folder.root);
  }
};

export { handLayout };
