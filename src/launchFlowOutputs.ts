/**
 * Which flow outputs a launch may load, once some flow failed (a save refused for partial data, a node
 * error, a graph-level or thrown error). No Electron imports: the launch handler and the tests both call
 * these.
 *
 * A Save Changes that replaces a pack (`replacedPackPaths`) makes the launch drop the original. If its
 * flow failed, that output may hold only part of the original, so it is withheld and the original stays.
 * Outputs can be shared (several saves, flows or mods merge into one file) and a pack can be replaced by
 * several saves, so withholding spreads until nothing changes:
 *
 * - an output path of a withheld save is withheld for every save that wrote it;
 * - an original kept for a withheld replacement is kept for every save that replaces it, because that
 *   output may not be loaded beside the original either.
 *
 * Saves of a `failed` flow never load and never drop an original. Its ordinary (non-replacement) outputs
 * are only collected so another flow writing the same file still loads it.
 */
import * as fs from "fs";
import * as nodePath from "path";

export interface FlowSaveRecord {
  outputPath: string;
  replacedPackPaths: string[];
}

/**
 * `refused`: every failure was a partial-save refusal, so the flow's other saves still load.
 * `failed`: any other failure (also a mix with refusals): none of its saves load.
 */
export type FlowStatus = "ok" | "refused" | "failed";

/** One executed flow whose saves were collected. */
export interface FlowOutcome {
  modName: string;
  flowFileName: string;
  status: FlowStatus;
  saves: FlowSaveRecord[];
}

export interface FlowOutputResolution {
  /** Original spellings, one per distinct output. */
  withheldOutputPaths: string[];
  /** Originals that stay in the mod list because a replacement of them was withheld. */
  keptOriginalPaths: string[];
  /** Union of `replacedPackPaths` of the saves that are loaded. */
  replacedPackPaths: Set<string>;
  isOutputWithheld: (outputPath: string) => boolean;
  /** Written by an `ok` or `refused` flow and not withheld. */
  isOutputLoadable: (outputPath: string) => boolean;
  notices: string[];
}

/** Case-insensitive, separator-normalised path identity for the Windows paths flows report. */
export const flowPathKey = (path: string): string =>
  nodePath.win32
    .normalize(path)
    .replace(/[\\/]+$/, "")
    .toLowerCase();

const fileNameOf = (path: string) => path.replace(/^.*[\\/]/, "");

type WithholdReason = "refused" | "failed" | "shared";

export const resolveFlowOutputs = (outcomes: readonly FlowOutcome[]): FlowOutputResolution => {
  const entries = outcomes.flatMap((outcome) => outcome.saves.map((save) => ({ outcome, save })));
  const withheld = new Map<(typeof entries)[number], WithholdReason>();
  for (const entry of entries) {
    if (entry.outcome.status !== "ok" && entry.save.replacedPackPaths.length > 0) {
      withheld.set(entry, entry.outcome.status);
    }
  }
  const withheldOutputKeys = new Set<string>();
  const keptOriginalKeys = new Set<string>();
  const sync = () => {
    withheldOutputKeys.clear();
    keptOriginalKeys.clear();
    for (const entry of withheld.keys()) {
      if (entry.save.outputPath) withheldOutputKeys.add(flowPathKey(entry.save.outputPath));
      for (const original of entry.save.replacedPackPaths) keptOriginalKeys.add(flowPathKey(original));
    }
  };
  sync();
  for (let changed = withheld.size > 0; changed;) {
    changed = false;
    for (const entry of entries) {
      if (withheld.has(entry)) continue;
      const sharesOutput = !!entry.save.outputPath && withheldOutputKeys.has(flowPathKey(entry.save.outputPath));
      const replacesKept = entry.save.replacedPackPaths.some((original) => keptOriginalKeys.has(flowPathKey(original)));
      if (!sharesOutput && !replacesKept) continue;
      withheld.set(entry, "shared");
      changed = true;
    }
    if (changed) sync();
  }

  const replacedPackPaths = new Set<string>();
  const loadableOutputKeys = new Set<string>();
  for (const entry of entries) {
    if (withheld.has(entry) || entry.outcome.status === "failed") continue;
    for (const original of entry.save.replacedPackPaths) replacedPackPaths.add(original);
    if (entry.save.outputPath) loadableOutputKeys.add(flowPathKey(entry.save.outputPath));
  }
  const outputsByKey = new Map<string, string>();
  const originalsByKey = new Map<string, string>();
  const notices: string[] = [];
  for (const [entry, reason] of withheld) {
    const where = `${entry.outcome.modName} :: ${entry.outcome.flowFileName}`;
    const output = fileNameOf(entry.save.outputPath);
    if (entry.save.outputPath) outputsByKey.set(flowPathKey(entry.save.outputPath), entry.save.outputPath);
    if (entry.save.replacedPackPaths.length > 0) {
      for (const original of entry.save.replacedPackPaths) originalsByKey.set(flowPathKey(original), original);
      const because =
        reason === "refused"
          ? "a save in this flow was refused for partial data"
          : reason === "failed"
            ? "this flow failed"
            : "it shares its output file with, or replaces the same original as, another withheld replacement";
      notices.push(
        `${where}: the replacement ${output || "output"} for ${entry.save.replacedPackPaths.map(fileNameOf).join(", ")} was withheld because ${because}. The original pack is loaded instead.`,
      );
    } else if (entry.outcome.status !== "failed") {
      // A failed flow's ordinary outputs were never going to load, so they need no notice.
      notices.push(
        `${where}: the output ${output} was withheld because it shares its file with a withheld replacement.`,
      );
    }
  }
  return {
    withheldOutputPaths: [...outputsByKey.values()],
    keptOriginalPaths: [...originalsByKey.values()],
    replacedPackPaths,
    isOutputWithheld: (outputPath) => withheldOutputKeys.has(flowPathKey(outputPath)),
    isOutputLoadable: (outputPath) => loadableOutputKeys.has(flowPathKey(outputPath)),
    notices,
  };
};

export interface SetAsideOps {
  rename: (from: string, to: string) => void;
  /** True if anything (file, directory, link) exists; false only for ENOENT, any other error throws. */
  exists: (path: string) => boolean;
}

const defaultSetAsideOps: SetAsideOps = {
  rename: (from, to) => fs.renameSync(from, to),
  exists: (path) => {
    try {
      fs.lstatSync(path);
      return true;
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code === "ENOENT") return false;
      throw error;
    }
  },
};

export interface SetAsideFailure {
  outputPath: string;
  reason: string;
}

/**
 * Moves withheld outputs aside (never deletes them, never overwrites an earlier `.withheld` file). A
 * withheld replacement keeps the original pack's file name, and the launch lists whmm_flows as a working
 * directory, so the game could otherwise resolve that name to the incomplete output instead of the
 * original. Only a missing file counts as "nothing to move"; every other error is a failure.
 */
export const setAsideWithheldOutputs = (
  outputPaths: readonly string[],
  ops: SetAsideOps = defaultSetAsideOps,
): SetAsideFailure[] => {
  const failures: SetAsideFailure[] = [];
  for (const outputPath of outputPaths) {
    try {
      // Windows rename replaces an existing file, so find a free name first.
      let target = `${outputPath}.withheld`;
      for (let index = 1; ops.exists(target); index++) target = `${outputPath}.withheld${index}`;
      try {
        ops.rename(outputPath, target);
      } catch (error) {
        if ((error as NodeJS.ErrnoException).code !== "ENOENT") throw error;
      }
    } catch (error) {
      console.error(`Could not set aside withheld flow output ${outputPath}:`, error);
      failures.push({ outputPath, reason: error instanceof Error ? error.message : String(error) });
    }
  }
  return failures;
};

/** The flow execution cache file is only usable when written by the same cache version. */
export const isCurrentFlowExecutionCache = (parsed: unknown, version: number): boolean => {
  const cache = parsed as { version?: unknown; byGame?: unknown } | null | undefined;
  return !!cache && cache.version === version && !!cache.byGame && typeof cache.byGame === "object";
};

/**
 * The launch's decision after every flow ran: which flow outputs load, which packs they replace, and
 * what to tell the user. Withheld outputs are moved aside, never deleted. `error` is set when one could
 * not be moved while flow packs still load: whmm_flows is then a working directory and the game could
 * pick the incomplete file up, so the launch must stop. Without loaded flow packs it is only a warning.
 */
export const finalizeFlowLaunchOutputs = (
  createdFlowPacks: readonly string[],
  outcomes: readonly FlowOutcome[],
  refusalNotices: readonly string[],
  ops?: SetAsideOps,
) => {
  const resolution = resolveFlowOutputs(outcomes);
  const loadedPacks = createdFlowPacks.filter((flowPackPath) => resolution.isOutputLoadable(flowPackPath));
  const failures = setAsideWithheldOutputs(resolution.withheldOutputPaths, ops);
  const describeFailure = (failure: SetAsideFailure) => `${failure.outputPath} (${failure.reason})`;
  const stuck = failures.map(describeFailure).join("; ");
  const error =
    failures.length > 0 && loadedPacks.length > 0
      ? `The launch was stopped: the withheld flow output could not be moved out of whmm_flows, and the game could load it instead of the original pack: ${stuck}`
      : undefined;
  return {
    createdFlowPacks: loadedPacks,
    replacedPackPaths: resolution.replacedPackPaths,
    withheldOutputPaths: resolution.withheldOutputPaths,
    error,
    notices: [
      ...refusalNotices,
      ...resolution.notices,
      ...(failures.length > 0 && !error
        ? [`Could not move the withheld flow output aside (no flow pack loads, so the game does not see it): ${stuck}`]
        : []),
    ],
  };
};

/**
 * Drops the originals a loaded flow output replaces from the mod list, and their overwrite copies
 * with them. A pack whose replacement was withheld is not in `replacedPackPaths`, so it stays, and
 * so does its overwrite copy.
 */
export const applyFlowReplacements = <Mod extends { path: string }, Entry extends { sourcePath: string }>(
  mods: readonly Mod[],
  overwriteEntries: readonly Entry[],
  replacedPackPaths: ReadonlySet<string>,
) => ({
  mods: replacedPackPaths.size > 0 ? mods.filter((mod) => !replacedPackPaths.has(mod.path)) : [...mods],
  overwriteEntries: overwriteEntries.filter((entry) => !replacedPackPaths.has(entry.sourcePath)),
});
