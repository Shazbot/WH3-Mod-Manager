import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";

import { dumpCacheRoot } from "./cacheScript";
import { makePathNormalizer, mapStrings } from "./goldenIo";
import type { OptimizerModules } from "./modules";
import { makeScriptedHost, type HostCallRecord, type HostResponse, type HostScript } from "./scriptedHost";

const NOW = 1_700_000_123_456;

export interface VisualCase {
  name: string;
  hostExists?: boolean;
  dbSchemaPath?: string;
  parentProcessId?: number;
  /** `--version` and `check` responses; `check` lines are raw JSON. */
  host?: Pick<HostScript, "version" | "check">;
  indexFails?: string;
  /** Abort the run's signal while the vanilla index is ensured. */
  abortDuringIndex?: boolean;
  mod: { name: string; path: string };
  dependencyPackPaths?: string[];
}

const checkLine = (extra: Record<string, unknown> = {}) =>
  JSON.stringify({
    type: "check",
    status: "succeeded",
    hostVersion: "0.6.0+c",
    findings: [
      { severity: "warning", code: "MissingTexture", category: "Textures", message: "texture missing", path: "a/b.dds", relatedPaths: ["x"], relatedCount: 1, details: "d", usedByGame: false },
    ],
    summary: { errors: 0, warnings: 1, infos: 0, byCode: { MissingTexture: 1 }, byCategory: { Textures: 1 }, findingsUsed: 0, findingsUnused: 1, findingsUnknown: 0, usageKnown: true, vmdsUsed: 1, vmdsUnused: 0 },
    reportPath: "R",
    elapsedSeconds: 4.5,
    vmdCount: 3,
    wsModelCount: 2,
    rigidCount: 5,
    materialCount: 7,
    ...extra,
  });
const progress = (stage: string, current = 0, total = 0, item: string | null = null) =>
  JSON.stringify({ type: "progress", stage, item, current, total });
const errorLine = (message: string) => JSON.stringify({ type: "error", message });
const VERSION_OK = { versionText: "0.6.0+c output=1 scan=1 check=2" };
const mod = { name: "Unit One.pack", path: "C:\\ws\\Unit One.pack" };
const failedCheck = (code: number | null, message: string, stderr = ""): Pick<HostScript, "check"> => ({
  check: { exitCode: code, lines: message ? [errorLine(message)] : [], stderr },
});

export const visualCases: VisualCase[] = [
  { name: "host missing: HOST_MISSING with the path", hostExists: false, mod },
  { name: "version canceled", host: { version: { abort: "signal" } }, mod },
  { name: "version query fails: could not be queried", host: { version: { exitCode: 1, lines: [errorLine("no")] } }, mod },
  { name: "version without output=/scan=: could not be queried", host: { version: { versionText: "0.6.0 nothing" } }, mod },
  { name: "version without check=: does not support", host: { version: { versionText: "0.6.0+old output=1 scan=1" } }, mod },
  { name: "check=1 is too old", host: { version: { versionText: "0.6.0+old output=1 scan=1 check=1" } }, mod },
  { name: "check=3 is accepted", host: { version: { versionText: "0.7.0 output=2 scan=2 check=3" }, check: { lines: [checkLine()] } }, mod },
  { name: "vanilla index fails: INDEX_FAILED", host: { version: VERSION_OK }, indexFails: "vanilla index failed", mod },
  { name: "aborted while the index was ensured", host: { version: VERSION_OK }, abortDuringIndex: true, mod },
  {
    name: "done: full report, progress events, request without schema or dependencies",
    host: {
      version: VERSION_OK,
      check: {
        lines: [
          progress("Loading source pack", 0, 0, "Unit One.pack"),
          progress("Validating VMD roots", 1, 2),
          progress("Resolving unit categories", 2, 4),
          progress("Collecting findings", 1, 1),
          progress("Unknown check stage", 1, 1),
          checkLine(),
        ],
        leaveOptimizing: true,
      },
    },
    mod,
  },
  {
    name: "done: schema, parent pid and dependency packs are sent; missing optional fields default",
    dbSchemaPath: "K:\\app\\schema\\schema_wh3.json.zst",
    parentProcessId: 777,
    host: {
      version: VERSION_OK,
      check: {
        lines: [
          JSON.stringify({ type: "check", status: "succeeded", findings: [], summary: { usageKnown: false } }),
        ],
      },
    },
    mod,
    dependencyPackPaths: ["C:\\ws\\base.pack", "C:/ws/other.pack"],
  },
  { name: "done: check line with odd values is normalised", host: { version: VERSION_OK, check: { lines: [JSON.stringify({ type: "check", status: 5, findings: [{ severity: "x", relatedPaths: "no" }, "junk"], summary: { warnings: "3", byCode: [1] }, elapsedSeconds: "1", vmdCount: null })] } }, mod },
  { name: "exit 1 with an error line: HOST_FAILED and a log line", host: { version: VERSION_OK, ...failedCheck(1, "check exploded", "stderr text") }, mod },
  { name: "exit 1 without any message: exit code message", host: { version: VERSION_OK, ...failedCheck(1, "") }, mod },
  { name: "killed host (no exit code): HOST_FAILED", host: { version: VERSION_OK, ...failedCheck(null, "") }, mod },
  { name: "exit 2 with a usage message: HOST_TOO_OLD", host: { version: VERSION_OK, ...failedCheck(2, "Usage: WH3AssetHost optimize ...") }, mod },
  { name: "exit 2 unknown action: HOST_TOO_OLD", host: { version: VERSION_OK, ...failedCheck(2, "Unknown action 'check'") }, mod },
  { name: "exit 2 invalid arguments: HOST_TOO_OLD", host: { version: VERSION_OK, ...failedCheck(2, "Invalid arguments") }, mod },
  { name: "exit 2 invalidarguments (no space): HOST_TOO_OLD", host: { version: VERSION_OK, ...failedCheck(2, "invalidarguments") }, mod },
  { name: "exit 2 with --pack in stderr only: HOST_TOO_OLD", host: { version: VERSION_OK, ...failedCheck(2, "bad", "expected --pack <file>") }, mod },
  { name: "exit 2 with an unrelated message: HOST_FAILED", host: { version: VERSION_OK, ...failedCheck(2, "request file missing") }, mod },
  { name: "exit 1 with a usage message: HOST_FAILED", host: { version: VERSION_OK, ...failedCheck(1, "usage: something") }, mod },
  { name: "exit 3: canceled", host: { version: VERSION_OK, check: { exitCode: 3 } }, mod },
  { name: "check status cancelled with exit 0: canceled", host: { version: VERSION_OK, check: { lines: [checkLine({ status: "cancelled" })] } }, mod },
  { name: "aborted during the check: canceled", host: { version: VERSION_OK, check: { abort: "signal" } }, mod },
  { name: "exit 0 with a result line only: no check result", host: { version: VERSION_OK, check: { lines: [JSON.stringify({ type: "result", status: "succeeded" })] } }, mod },
  { name: "exit 0 with nothing printed: no check result", host: { version: VERSION_OK }, mod },
  { name: "the runner throws: HOST_FAILED", host: { version: VERSION_OK, check: { throws: "runner exploded" } }, mod },
  { name: "spawn error: HOST_FAILED", host: { version: VERSION_OK, check: { spawnError: "spawn WH3AssetHost.exe ENOENT" } }, mod },
  { name: "version runner throws: HOST_FAILED", host: { version: { throws: "version runner exploded" } }, mod },
];

export const reportNameInputs = [
  "C:\\Mods\\Foo.pack",
  "C:\\Mods\\Foo.PACK",
  "c:/mods/foo.pack",
  "C:\\Mods\\..\\Mods\\Foo.pack",
  "C:\\Mods\\Sub\\Foo.pack",
  "C:\\Mods\\no_extension",
  "C:\\Mods\\a<b>c:d\"e|f?g*h.pack",
  "C:\\Mods\\tab\there\u0001ctl.pack",
  "C:\\Mods\\Ünï Çödé.pack",
  "C:\\Mods\\日本語.pack",
  "C:\\Mods\\dots...pack",
  "C:\\Mods\\.pack",
  "C:\\Mods\\a.pack.pack",
  "\\\\server\\share\\mod.pack",
  "D:\\x\\UPPER.Pack",
  "rel\\path\\mod.pack",
  "mod.pack",
];

export const generateVisualCheck = async (modules: OptimizerModules) => {
  const names = reportNameInputs.map((input) => ({ input, name: modules.visualCheck.checkReportFileNameFor(input) }));
  const requests = [
    { schema: undefined, deps: undefined },
    { schema: "K:\\s\\schema.zst", deps: ["C:\\a.pack", "C:/b.pack"] },
    { schema: undefined, deps: [] as string[] },
  ].map((input) => {
    const request = modules.visualCheck.buildCheckRequest(
      {
        gameDataFolder: "K:\\game\\data",
        vanillaFileIndexPath: "K:\\ud\\vanilla.bin",
        hostCacheDirectory: "K:\\ud\\host-cache",
        dbSchemaPath: input.schema,
      },
      "C:\\ws\\x.pack",
      "K:\\ud\\reports\\x.check.txt",
      input.deps,
    );
    return { input, requestText: JSON.stringify(request) };
  });

  const cases = [];
  for (const scenario of visualCases) {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "whmm-s20-visual-"));
    const hostPath = path.join(root, "host", "WH3AssetHost.exe");
    const reports = path.join(root, "reports");
    const temp = path.join(root, "temp");
    const hostCache = path.join(root, "host-cache");
    fs.mkdirSync(path.dirname(hostPath), { recursive: true });
    if (scenario.hostExists !== false) fs.writeFileSync(hostPath, "host");
    const normalizeText = makePathNormalizer([
      [path.join(root, "host"), "$HOST"],
      [reports, "$REPORTS"],
      [temp, "$TEMP"],
      [hostCache, "$HOSTCACHE"],
    ]);
    const normalizeValue = (value: unknown) => mapStrings(value, normalizeText);
    const controller = new AbortController();
    const calls: HostCallRecord[] = [];
    const log: string[] = [];
    const events: unknown[] = [];
    const runHost = makeScriptedHost(modules, scenario.host ?? {}, calls, () => ({
      signal: controller,
      advance: () => undefined,
      normalizeText,
      normalizeValue,
    }));
    try {
      const outcome = await modules.visualCheck.runVisualAssetCheck(
        {
          hostExecutablePath: hostPath,
          vanillaFileIndexPath: "K:\\ud\\vanilla.bin",
          gameDataFolder: "K:\\game\\data",
          reportsDirectory: reports,
          tempDirectory: temp,
          hostCacheDirectory: hostCache,
          ...(scenario.dbSchemaPath ? { dbSchemaPath: scenario.dbSchemaPath } : {}),
          ensureVanillaIndex: async () => {
            if (scenario.abortDuringIndex) controller.abort();
            if (scenario.indexFails) throw new Error(scenario.indexFails);
          },
          parentProcessId: scenario.parentProcessId,
          runHost,
          now: () => NOW,
          log: (message) => log.push(message),
        },
        scenario.mod,
        {
          dependencyPackPaths: scenario.dependencyPackPaths,
          signal: controller.signal,
          onProgress: (progress) =>
            events.push({ stage: progress.stage, item: progress.item ?? null, fraction: String(progress.fraction) }),
        },
      );
      cases.push({
        ...scenario,
        expect: {
          outcome: normalizeValue(outcome),
          progress: events,
          log: normalizeValue(log),
          hostCalls: calls,
          tree: dumpCacheRoot(root, normalizeText, normalizeValue).filter((file) => !String(file.path).startsWith("host/")),
        },
      });
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
    }
  }
  return {
    description:
      "Visual asset check. `generatedAt` is the injected clock. Report file names, request texts and every failure code. HOST_MISSING for an off addon is TS wiring (S20-2), not a host case.",
    requiredHostCheckVersion: modules.visualCheck.REQUIRED_HOST_CHECK_VERSION,
    reportNames: names,
    requests,
    cases,
  };
};

/** The addon-off row of audit section 7: wired in S20-2, so it is a specification, not a recorded TS run. */
export const visualCheckAddonOff = {
  source: "audit section 7 / plan-16 decision 4 (S20-2 wiring); the TS code at 8c182c1a has no addon-off path",
  response: { success: false, code: "HOST_MISSING" },
  state: {
    state: "failed",
    code: "HOST_MISSING",
    message: "The native backend is unavailable (<reason>); the visual asset check needs it.",
  },
};
