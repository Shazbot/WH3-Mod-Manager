import * as fs from "node:fs";
import path from "node:path";
import fsExtra from "fs-extra";

import {
  applyFlowReplacements,
  captureFlowOutputStamps,
  checkCachedFlowOutputs,
  finalizeFlowLaunchOutputs,
  storeFlowCacheEntry,
  type FlowOutcome,
  type SetAsideOps,
} from "../../../src/launchFlowOutputs";
import { executeFlowsForPack } from "../../../src/launchFlows";
import { resetCounterTracking } from "../../../src/nodeExecutor";
import { readPackIndex } from "../../../src/packCore";
import { buildExtraModLine, buildExtraWorkingDirectoryLine, buildModListText } from "../../../src/utility/gameLaunch";
import type { FlowParityRoots } from "./env";
import type { PathNormalizer } from "./normalize";
import type { FlowLaunchObservation, FlowLaunchSpec } from "./types";

/**
 * Drives the flow part of `startGame` (ipcMainListeners ~11000-11190: clear whmm_flows, reset counters once, run each
 * mod's flows in load order, finalize outputs, store the cache entry, build the mod list lines) with the same exported
 * functions the closure calls: `executeFlowsForPack`, `finalizeFlowLaunchOutputs`, `storeFlowCacheEntry`,
 * `captureFlowOutputStamps`, `checkCachedFlowOutputs`, `applyFlowReplacements` and the line builders.
 *
 * NOT driven (they live inside the `startGame` closure): the cache signature and its hit decision, the overwrite copy
 * creation, toasts, staging cleanup and the native patch launch plan. The sequence here mirrors the closure by hand,
 * so a change to the closure is not seen by these goldens (`test/launchFlowOutputs.node.test.ts` pins its source text).
 */
export const runLaunchSection = async (
  spec: FlowLaunchSpec,
  mods: Array<{ name: string; path: string }>,
  roots: FlowParityRoots,
  normalizer: PathNormalizer,
): Promise<FlowLaunchObservation> => {
  const whmmFlowsPath = path.join(roots.gamePath, "whmm_flows");
  const norm = <T>(value: T): T => normalizer.normalizeJson(value);
  const modsWithFlows = mods.filter((mod) =>
    readPackIndex(mod.path, { game: "wh3" }).entries.some((entry) =>
      entry.name.toLowerCase().startsWith("whmmflows\\"),
    ),
  );
  const observation: FlowLaunchObservation = { modsWithFlows: modsWithFlows.map((mod) => mod.name), perMod: [] };

  const packPathSubstitutes = new Map<string, string>();
  for (const mod of mods) {
    if (spec.overwrites?.[mod.name]) {
      packPathSubstitutes.set(mod.path, path.join(roots.gamePath, "whmm_overwrites", mod.name));
    }
  }

  const createdFlowPacks: string[] = [];
  const allOutcomes: FlowOutcome[] = [];
  const refusalNotices: string[] = [];
  let hadErrors = false;
  let hasNativePatchContributions = false;

  if (modsWithFlows.length > 0) {
    try {
      if (fsExtra.existsSync(whmmFlowsPath)) {
        for (const entry of fsExtra.readdirSync(whmmFlowsPath)) {
          if (spec.unremovable?.includes(entry)) {
            throw new Error(`EBUSY: resource busy or locked, unlink '${path.join(whmmFlowsPath, entry)}'`);
          }
          fsExtra.removeSync(path.join(whmmFlowsPath, entry));
        }
      }
    } catch (error) {
      observation.clearError = norm(error instanceof Error ? error.message : "Unknown error");
    }
    if (!fsExtra.existsSync(whmmFlowsPath)) fsExtra.mkdirSync(whmmFlowsPath, { recursive: true });

    resetCounterTracking();
    for (const mod of modsWithFlows) {
      const hasOverwrite = !!spec.overwrites?.[mod.name];
      const pathUsed = hasOverwrite ? path.join(roots.gamePath, "whmm_overwrites", mod.name) : mod.path;
      const result = await executeFlowsForPack(
        pathUsed,
        "",
        (spec.userFlowOptions ?? {}) as UserFlowOptions,
        mod.name,
        undefined,
        packPathSubstitutes,
      );
      createdFlowPacks.push(...result.createdPackPaths);
      allOutcomes.push(...result.flowOutcomes);
      refusalNotices.push(...result.notices);
      hadErrors = hadErrors || result.hadErrors;
      hasNativePatchContributions = hasNativePatchContributions || result.nativePatchContributions.length > 0;
      observation.perMod.push(
        norm({
          mod: mod.name,
          pathUsed,
          hadErrors: result.hadErrors,
          createdPackPaths: result.createdPackPaths,
          replacedPackPaths: result.replacedPackPaths,
          ...(result.nativePatchFlowError ? { nativePatchFlowError: result.nativePatchFlowError } : {}),
          notices: result.notices,
          outcomes: result.flowOutcomes.map((outcome) => ({
            flowFileName: outcome.flowFileName,
            status: outcome.status,
            saves: outcome.saves,
          })),
        }),
      );
      if (result.nativePatchFlowError) {
        observation.launchError = norm(`Native Patch flow failed: ${result.nativePatchFlowError}`);
        return norm(observation);
      }
    }

    const failingRenames = new Set(spec.setAsideFails ?? []);
    const ops: SetAsideOps = {
      rename: (from, to) => {
        if (failingRenames.has(path.basename(from))) {
          throw Object.assign(new Error(`EPERM: operation not permitted, rename '${from}' -> '${to}'`), {
            code: "EPERM",
          });
        }
        fs.renameSync(from, to);
      },
      exists: (target) => {
        try {
          fs.lstatSync(target);
          return true;
        } catch (error) {
          if ((error as NodeJS.ErrnoException).code === "ENOENT") return false;
          throw error;
        }
      },
    };
    const outputs = finalizeFlowLaunchOutputs(createdFlowPacks, allOutcomes, refusalNotices, ops);
    observation.finalize = norm({
      createdFlowPacks: outputs.createdFlowPacks,
      replacedPackPaths: [...outputs.replacedPackPaths],
      withheldOutputPaths: outputs.withheldOutputPaths,
      ...(outputs.error ? { error: outputs.error } : {}),
      notices: outputs.notices,
    });
    if (outputs.error) {
      observation.launchError = norm(outputs.error);
      return norm(observation);
    }
    createdFlowPacks.splice(0, createdFlowPacks.length, ...outputs.createdFlowPacks);
    const replacedPackPaths = new Set(outputs.replacedPackPaths);

    // Cache entry, as `startGame` stores it (the signature hash and the clock are fixed placeholders).
    const byGame: Record<string, any> = { wh3: { stale: true } };
    const entryBase = {
      signatureHash: "<signature>",
      createdAt: Date.now(),
      modsWithFlows: modsWithFlows.map((mod) => ({ path: mod.path, name: mod.name })),
      replacedPackPaths: [...replacedPackPaths],
      hasRuntimeNativePatchContributions: hasNativePatchContributions,
    };
    if (!hadErrors) {
      const stored = storeFlowCacheEntry(byGame, "wh3", entryBase, whmmFlowsPath, createdFlowPacks);
      const entry = stored ? structuredClone(byGame.wh3) : undefined;
      const stamps = stored
        ? (entry.createdFlowPackFiles as Array<{ fileName: string; size: number; mtimeMs: number }>)
        : [];
      const checks: Array<{ case: string; result: unknown }> = [];
      if (stored) {
        checks.push({ case: "as stored", result: checkCachedFlowOutputs(whmmFlowsPath, stamps) });
        if (stamps.length > 0) {
          checks.push({
            case: "size changed",
            result: checkCachedFlowOutputs(whmmFlowsPath, [
              { ...stamps[0], size: stamps[0].size + 1 },
              ...stamps.slice(1),
            ]),
          });
          checks.push({
            case: "mtime changed",
            result: checkCachedFlowOutputs(whmmFlowsPath, [
              { ...stamps[0], mtimeMs: stamps[0].mtimeMs + 1 },
              ...stamps.slice(1),
            ]),
          });
        }
        checks.push({
          case: "output missing",
          result: checkCachedFlowOutputs(whmmFlowsPath, [...stamps, { fileName: "gone.pack", size: 1, mtimeMs: 1 }]),
        });
        checks.push({
          case: "path in file name",
          result: checkCachedFlowOutputs(whmmFlowsPath, [{ fileName: "..\\x.pack", size: 1, mtimeMs: 1 }]),
        });
        checks.push({ case: "no stamps", result: checkCachedFlowOutputs(whmmFlowsPath, undefined) });
      }
      observation.cache = {
        action: stored ? "stored" : "removed",
        ...(entry
          ? {
              entry: {
                ...entry,
                createdFlowPackFiles: stamps.map((stamp) => ({
                  ...stamp,
                  mtimeMs: typeof stamp.mtimeMs === "number" ? "<mtime>" : stamp.mtimeMs,
                })),
              },
            }
          : {}),
        checks: norm(JSON.parse(JSON.stringify(checks).replace(/"mtimeMs":[0-9.e+]+/g, '"mtimeMs":"<mtime>"'))),
      };
      // The unstampable case: an output that vanished before stamping removes the old entry.
      const vanished = { wh3: { stale: true } } as Record<string, any>;
      const removed = storeFlowCacheEntry(vanished, "wh3", entryBase, whmmFlowsPath, [
        ...createdFlowPacks,
        path.join(whmmFlowsPath, "vanished.pack"),
      ]);
      observation.cache.checks!.push({
        case: "stamping an output that vanished",
        result: { stored: removed, entryKept: "wh3" in vanished },
      });
      if (stored) {
        const sameStamps = captureFlowOutputStamps(whmmFlowsPath, createdFlowPacks);
        observation.cache.checks!.push({
          case: "stamps are repeatable",
          result: JSON.stringify(sameStamps) === JSON.stringify(stamps),
        });
      }
    } else {
      observation.cache = { action: "skipped" };
    }

    const afterReplacements = applyFlowReplacements(mods, [], replacedPackPaths);
    let extra = "";
    if (createdFlowPacks.length > 0) {
      extra += buildExtraWorkingDirectoryLine(whmmFlowsPath, "");
      for (const flowPackPath of createdFlowPacks) extra += buildExtraModLine(path.basename(flowPackPath));
    }
    observation.modList = norm(
      buildModListText(
        [],
        afterReplacements.mods.map((mod) => mod.name),
        extra,
      ),
    );
  } else {
    observation.cache = {
      action: "no-flow-mods",
      entry: { signatureHash: "<signature>", createdAt: Date.now(), modsWithFlows: [], createdFlowPackFiles: [] },
    };
    observation.modList = norm(
      buildModListText(
        [],
        mods.map((mod) => mod.name),
        "",
      ),
    );
  }
  return norm(observation);
};
