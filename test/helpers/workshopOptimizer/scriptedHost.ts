import * as fs from "node:fs";
import * as path from "node:path";

import type { HostRunOutcome, runHost } from "../../../src/workshopModOptimizer/hostRunner";
import type { OptimizerModules } from "./modules";

/**
 * The data form of `makeFakeHost`: a script of responses per kind of host call. A response is what the
 * process would print and how it would end, so the TS fake feeds the lines through the module's own
 * `HostRunCollector`, and the Rust fake can emit the same lines and exit code.
 *
 * Auto lines are expanded from the request the host received:
 * - `probe`: for a batch probe, `sources` = every `probeSources` entry (minus `omitSources`) with the
 *   request's consumers (the source excluded); a consumer is relevant when its file name is in `relevant`.
 *   Without `probeSources` the line carries the plain `consumers` list. `noSources` drops `sources`.
 * - `result`: `consumerPacks` = the request's consumers with the same relevance rule, `outputPackPath` and
 *   `reportPath` from the request, `status` "succeeded".
 */

export type AutoLine =
  | {
      auto: "probe";
      relevant?: string[];
      noSources?: boolean;
      omitSources?: string[];
      packsScanned?: number;
      scanCacheHits?: number;
    }
  | {
      auto: "result";
      relevant?: string[];
      /** File names reported relevant although they are not consumers of the request. */
      extraRelevantPaths?: string[];
      warnings?: string[] | null;
      summary?: Record<string, number> | null;
      hostVersion?: string | null;
      outputVersion?: number | null;
      status?: string;
    };

export interface HostResponse {
  lines?: (string | AutoLine)[];
  /** Default 0; `null` = the process was killed (no exit code). */
  exitCode?: number | null;
  stderr?: string;
  /** What `--version` printed. */
  versionText?: string;
  /** The process could not be started. */
  spawnError?: string;
  /** The runner itself threw. */
  throws?: string;
  /** Clock time passing during the call. */
  advanceMs?: number;
  /** Abort this controller of the step while the call runs; the call then ends as canceled. */
  abort?: "signal" | "skip";
  /** Text of the output pack written before the lines (default `optimized:<source file name>`); false = none. */
  writeOutput?: string | false;
  writeReport?: string | false;
  /** Leave `<output>.optimizing` behind when canceled (as the real host does). */
  leaveOptimizing?: boolean;
}

export interface HostScript {
  checkDds?: HostResponse;
  version?: HostResponse;
  probe?: HostResponse | HostResponse[];
  optimize?: HostResponse | HostResponse[];
  check?: HostResponse | HostResponse[];
}

export type HostCallKind = "check-dds" | "version" | "probe" | "optimize" | "check";

export interface HostCallRecord {
  kind: HostCallKind;
  args: unknown[];
  lowPriority: boolean;
  signalAborted: boolean;
  request?: unknown;
  requestText?: string;
  lines?: string[];
  outcome: string;
}

export const DEFAULT_VERSION_TEXT = "0.6.0+a output=1 scan=1";

const baseName = (file: string) => path.win32.basename(file);

export const defaultResponses = {
  checkDds: { lines: [] } as HostResponse,
  version: { lines: [], versionText: DEFAULT_VERSION_TEXT } as HostResponse,
  probe: { lines: [{ auto: "probe" }] } as HostResponse,
  check: { lines: [] } as HostResponse,
  optimize: {
    lines: [JSON.stringify({ type: "progress", stage: "Loading source pack", item: null, current: 0, total: 0 }), { auto: "result" }],
  } as HostResponse,
};

const pick = (value: HostResponse | HostResponse[] | undefined, index: number, fallback: HostResponse) => {
  if (value === undefined) return fallback;
  if (!Array.isArray(value)) return value;
  return value[Math.min(index, value.length - 1)] ?? fallback;
};

export const expandAutoLine = (line: AutoLine, request: Record<string, unknown>): string => {
  const consumers = (request.consumerPackPaths as string[] | undefined) ?? [];
  const relevant = new Set(line.relevant ?? []);
  const describe = (list: string[]) =>
    list.map((consumerPath) => ({
      path: consumerPath,
      relevant: relevant.has(baseName(consumerPath)),
      reasons: { frozenFiles: 0, usedFiles: 0, dbMentions: 0, undecodableTables: 0, vanillaOverridesReached: 0 },
    }));
  if (line.auto === "probe") {
    const sources = request.probeSources as string[] | undefined;
    const body: Record<string, unknown> = { type: "probe", hostVersion: "t", consumers: sources ? [] : describe(consumers) };
    if (sources && !line.noSources) {
      body.sources = sources
        .filter((source) => !(line.omitSources ?? []).includes(source))
        .map((source) => ({ sourcePackPath: source, consumers: describe(consumers.filter((item) => item !== source)) }));
    }
    if (line.packsScanned !== undefined) body.packsScanned = line.packsScanned;
    if (line.scanCacheHits !== undefined) body.scanCacheHits = line.scanCacheHits;
    return JSON.stringify(body);
  }
  const packs = describe(consumers);
  for (const extra of line.extraRelevantPaths ?? []) {
    packs.push({ path: extra, relevant: true, reasons: describe([extra])[0].reasons });
  }
  const body: Record<string, unknown> = {
    type: "result",
    status: line.status ?? "succeeded",
    outputPackPath: request.outputPackPath,
    reportPath: request.reportPath,
    consumerPacks: packs,
  };
  if (line.warnings !== null) body.warnings = line.warnings ?? [];
  if (line.hostVersion !== null) body.hostVersion = line.hostVersion ?? "t";
  if (line.outputVersion !== null) body.outputVersion = line.outputVersion ?? 1;
  if (line.summary !== null) {
    body.summary = line.summary ?? {
      sourceBytes: 1000,
      outputBytes: 400,
      textureBytesSaved: 100,
      drawCallsEliminated: 12.4,
      mergedModelsGenerated: 3,
    };
  }
  return JSON.stringify(body);
};

export interface ScriptedHostControl {
  /** The step's controllers, so a response can abort them. */
  signal?: AbortController;
  skip?: AbortController;
  advance: (ms: number) => void;
  /** Maps real paths to placeholders for the record. */
  normalizeText: (text: string) => string;
  normalizeValue: (value: unknown) => unknown;
}

/** Builds the `runHost` replacement. `calls` collects every invocation. */
export const makeScriptedHost = (
  modules: OptimizerModules,
  script: HostScript,
  calls: HostCallRecord[],
  control: () => ScriptedHostControl,
): typeof runHost => {
  const counts: Record<HostCallKind, number> = { "check-dds": 0, version: 0, probe: 0, optimize: 0, check: 0 };
  return (async (options) => {
    const step = control();
    const args = options.args;
    let kind: HostCallKind;
    let request: Record<string, unknown> | undefined;
    if (args.includes("--check-dds")) kind = "check-dds";
    else if (args.includes("--version")) kind = "version";
    else {
      request = JSON.parse(fs.readFileSync(args[args.indexOf("--request") + 1], "utf8")) as Record<string, unknown>;
      kind = args[0] === "check" ? "check" : request.probeOnly ? "probe" : "optimize";
    }
    const index = counts[kind]++;
    const response = pick(
      kind === "check-dds"
        ? script.checkDds
        : kind === "version"
          ? script.version
          : kind === "probe"
            ? script.probe
            : kind === "check"
              ? script.check
              : script.optimize,
      index,
      kind === "check-dds"
        ? defaultResponses.checkDds
        : kind === "version"
          ? defaultResponses.version
          : kind === "probe"
            ? defaultResponses.probe
            : kind === "check"
              ? defaultResponses.check
              : defaultResponses.optimize,
    );
    const record: HostCallRecord = {
      kind,
      args: step.normalizeValue(
        args.map((argument, position) => (args[position - 1] === "--request" ? "$REQUEST" : argument)),
      ) as unknown[],
      lowPriority: !!options.lowPriority,
      signalAborted: !!options.signal?.aborted,
      outcome: "",
    };
    if (request) {
      record.request = step.normalizeValue(request);
      record.requestText = JSON.stringify(record.request);
    }
    calls.push(record);

    if (response.advanceMs) step.advance(response.advanceMs);
    if (response.throws !== undefined) {
      record.outcome = `throws: ${response.throws}`;
      throw new Error(response.throws);
    }
    if (response.spawnError !== undefined) {
      record.outcome = "failed";
      return { kind: "failed", exitCode: null, message: response.spawnError } satisfies HostRunOutcome;
    }
    if (response.abort === "signal") step.signal?.abort();
    if (response.abort === "skip") step.skip?.abort();

    const aborted = !!options.signal?.aborted;
    if (aborted) {
      if (request?.outputPackPath && response.leaveOptimizing) {
        fs.writeFileSync(`${request.outputPackPath as string}.optimizing`, "partial");
      }
      record.outcome = "canceled";
      return { kind: "canceled" } satisfies HostRunOutcome;
    }

    if (kind === "optimize" && request) {
      if (response.writeOutput !== false) {
        const source = request.sourcePackPath as string;
        fs.writeFileSync(request.outputPackPath as string, response.writeOutput ?? `optimized:${baseName(source)}`);
      }
      if (response.writeReport !== false) fs.writeFileSync(request.reportPath as string, response.writeReport ?? "report");
    }

    if (kind === "check" && request && response.writeReport !== false) {
      fs.mkdirSync(path.dirname(request.reportPath as string), { recursive: true });
      fs.writeFileSync(request.reportPath as string, response.writeReport ?? "check report");
      if (response.leaveOptimizing) fs.writeFileSync(`${request.reportPath as string}.checking`, "partial");
    }

    const expanded = (response.lines ?? []).map((line) => (typeof line === "string" ? line : expandAutoLine(line, request ?? {})));
    record.lines = expanded.map((line) => {
      try {
        return JSON.stringify(step.normalizeValue(JSON.parse(line)));
      } catch {
        return step.normalizeText(line);
      }
    });
    const collector = new modules.hostRunner.HostRunCollector(options.onProgress);
    if (response.versionText) collector.setVersionText(response.versionText);
    for (const line of expanded) collector.handleLine(line);
    const outcome = collector.outcome(response.exitCode === undefined ? 0 : response.exitCode, false, response.stderr ?? "");
    record.outcome = outcome.kind;
    return outcome;
  }) as typeof runHost;
};
