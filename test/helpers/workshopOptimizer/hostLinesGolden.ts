import * as fs from "node:fs";
import * as path from "node:path";

import type { HostRunOutcome } from "../../../src/workshopModOptimizer/hostRunner";
import type { OptimizerModules } from "./modules";

const FIXTURE_JSONL = path.join(__dirname, "..", "..", "fixtures", "optimizerHostStdout.jsonl");
const text = (value: number) => String(value);

const versionRows = [
  "0.6.0+abc123 output=1 scan=1 check=1",
  "0.6.0+abc123 output=1 scan=1",
  "  0.7.1  output=12   scan=3 check=2  ",
  "output=5 scan=6",
  "0.6.0 scan=1",
  "0.6.0 output=1",
  "0.6.0 xoutput=1 scan=1",
  "0.6.0 output=1 xscan=1",
  "0.6.0 output=1 scan=1 check=",
  "0.6.0 output=1 scan=1 check=x",
  "0.6.0 output=007 scan=0 check=00",
  "0.6.0 output=99999999999999999999 scan=1",
  "0.6.0 output=1 scan=2 output=9",
  "0.6.0+abc\toutput=1\tscan=1",
  "",
  "   ",
  "WH3AssetHost 0.6.0 output=1 scan=1 check=3",
  "version: output=1,scan=1",
  "üñî output=2 scan=2",
];

const progressLine = (extra: Record<string, unknown>) => JSON.stringify({ type: "progress", ...extra });

const lineRows: string[] = [
  progressLine({ stage: "Loading source pack", item: "a.pack", current: 1, total: 2 }),
  progressLine({ stage: "S", item: null, current: 0, total: 0 }),
  progressLine({ stage: "S", item: 5, current: "7", total: "9" }),
  progressLine({ stage: "S", current: "abc", total: null }),
  progressLine({ item: "no stage" }),
  progressLine({ stage: 42, current: -3, total: 1.5 }),
  progressLine({ stage: "S", current: 1e21, total: 1e21 }),
  progressLine({ stage: "S", current: true, total: [] }),
  `  ${progressLine({ stage: "padded" })}\r`,
  `\t${progressLine({ stage: "tabbed" })}  `,
  JSON.stringify({ type: "result", status: "succeeded", outputPackPath: "o.pack", reportPath: "r.txt" }),
  JSON.stringify({
    type: "result",
    status: "succeeded",
    outputPackPath: "o.pack",
    reportPath: "r.txt",
    elapsedSeconds: 1.25,
    warnings: ["w1", "w2"],
    hostVersion: "0.6.0+x",
    outputVersion: 3,
    consumerPacks: [{ path: "c.pack", relevant: true, reasons: { frozenFiles: 1, usedFiles: 2, dbMentions: 3, undecodableTables: 0, vanillaOverridesReached: 4 } }],
    summary: { sourceBytes: 1000, outputBytes: 400, textureBytesSaved: 100, drawCallsEliminated: 12.4, mergedModelsGenerated: 3 },
  }),
  JSON.stringify({ type: "result", status: "cancelled" }),
  JSON.stringify({ type: "result", extra: { nested: [1, 2, { a: null }] } }),
  JSON.stringify({ type: "probe", hostVersion: "t", consumers: [{ path: "a.pack", relevant: false, reasons: {} }] }),
  JSON.stringify({
    type: "probe",
    hostVersion: "t",
    consumers: [],
    sources: [{ sourcePackPath: "s.pack", consumers: [{ path: "a.pack", relevant: true, reasons: {} }] }],
    packsScanned: 4,
    scanCacheHits: 2,
    scanSeconds: 0.5,
    outputVersion: 3,
    scanVersion: 2,
  }),
  JSON.stringify({ type: "error", message: "boom", exceptionType: "System.Exception" }),
  JSON.stringify({ type: "error" }),
  JSON.stringify({
    type: "check",
    status: "succeeded",
    hostVersion: "0.6.0",
    findings: [
      {
        severity: "error",
        code: "MissingTexture",
        category: "Textures",
        message: "m",
        path: "p",
        relatedPaths: ["a", 2, null],
        relatedCount: 9,
        details: "d",
        usedByGame: true,
      },
      { severity: "fatal", code: 1, category: null, message: undefined, path: false, relatedPaths: "x", relatedCount: "3", details: 5, usedByGame: "yes" },
      { severity: "warning" },
    ],
    summary: {
      errors: 1,
      warnings: "2",
      infos: Number.MAX_SAFE_INTEGER,
      byCode: { A: 1, B: "x", C: null },
      byCategory: [1, 2],
      findingsUsed: 1,
      usageKnown: true,
      vmdsUsed: 2,
    },
    reportPath: "c.txt",
    elapsedSeconds: 2.5,
    vmdCount: 1,
    wsModelCount: "2",
    rigidCount: 3,
    materialCount: null,
  }),
  JSON.stringify({ type: "check" }),
  JSON.stringify({ type: "check", status: "cancelled", findings: "none", summary: null, elapsedSeconds: "2", usageKnown: 1 }),
  JSON.stringify({ type: "check", summary: { usageKnown: "true", byCode: "x" }, reportPath: 12 }),
  JSON.stringify({ type: "mystery", a: 1 }),
  JSON.stringify({ stage: "no type" }),
  JSON.stringify({ type: null }),
  "{not json",
  '{"type":"progress","stage":"cut',
  "[]",
  "[1,2]",
  '"string"',
  "42",
  "plain text line",
  "0.6.0+abc output=1 scan=1",
  "",
  "   ",
  "{}",
  `{"type":"progress","stage":"dup","stage":"last"}`,
  `{"type":"result","outputPackPath":"\\u00fc\\ud83d\\ude00.pack","reportPath":"r"}`,
];

export const stageTable = (modules: OptimizerModules) => {
  // The tables are module-private (the check table is exported); read them from the module source.
  const file =
    modules.name === "production"
      ? path.join(__dirname, "..", "..", "..", "src", "workshopModOptimizer", "hostRunner.ts")
      : path.join(__dirname, "..", "legacyOptimizer", "hostRunner.ts");
  const source = fs.readFileSync(file, "utf8");
  const table = (marker: string) => {
    const start = source.indexOf(marker);
    const body = source.slice(start, source.indexOf("];", start));
    return [...body.matchAll(/\["([^"]+)", ([0-9.]+)\]/g)].map((match) => ({ name: match[1], seconds: match[2] }));
  };
  return {
    optimize: table("const STAGE_SECONDS"),
    check: table("export const CHECK_STAGE_SECONDS"),
  };
};

type Stage = [stage: string, current: number, total: number];

const progressRows: { name: string; check?: boolean; stages: Stage[] }[] = [
  {
    name: "in-order stages with partial progress",
    stages: [
      ["Loading source pack", 0, 0],
      ["Validating VMD roots", 0, 258],
      ["Validating VMD roots", 129, 258],
      ["Validating VMD roots", 258, 258],
      ["Resolving unit categories", 1, 3],
      ["Resolving unit categories", 3, 3],
    ],
  },
  {
    name: "unknown stage holds the last value",
    stages: [
      ["Loading source pack", 1, 1],
      ["Never heard of it", 5, 10],
      ["Auditing LODs", 1, 2],
    ],
  },
  {
    name: "a stage that goes back is ignored",
    stages: [
      ["Auditing LODs", 1, 2],
      ["Loading source pack", 1, 1],
      ["Auditing LODs", 2, 2],
      ["Validating VMD roots", 1, 1],
    ],
  },
  {
    name: "second occurrence uses the #2 entry",
    stages: [
      ["Pruning unused assets", 1, 2],
      ["Finding unused assets", 1, 2],
      ["Checking retained references", 1, 2],
      ["Pruning unused assets", 1, 2],
      ["Texture downscale analysis", 1, 2],
      ["Texture downscale analysis", 2, 2],
    ],
  },
  {
    name: "third occurrence has no band and holds",
    stages: [
      ["Pruning unused assets", 0, 1],
      ["Auditing LODs", 0, 1],
      ["Pruning unused assets", 0, 1],
      ["Auditing LODs", 0, 1],
      ["Pruning unused assets", 1, 1],
    ],
  },
  {
    name: "current beyond total, negative current and zero total clamp",
    stages: [
      ["Loading source pack", 9, 3],
      ["Validating VMD roots", -4, 5],
      ["Resolving unit categories", 3, 0],
      ["Selecting atlas VMD population", 1, -1],
      ["Scanning source dependencies", 0.5, 4],
    ],
  },
  {
    name: "same stage repeated keeps the highest value",
    stages: [
      ["Optimizing geometry", 3, 4],
      ["Optimizing geometry", 1, 4],
      ["Optimizing geometry", 4, 4],
    ],
  },
  {
    name: "check table in order",
    check: true,
    stages: [
      ["Loading source pack", 0, 0],
      ["Validating VMD roots", 1, 2],
      ["Indexing WSModels", 1, 1],
      ["Resolving unit categories", 1, 4],
      ["Auditing LODs", 1, 2],
      ["Auditing bone weights", 1, 1],
      ["Collecting findings", 1, 1],
      ["Pruning unused assets", 1, 1],
    ],
  },
];

export const generateHostLines = (modules: OptimizerModules) => {
  const hr = modules.hostRunner;

  const versions = versionRows.map((raw) => {
    const parsed = hr.parseHostVersionLine(raw);
    return {
      raw,
      expect: parsed
        ? {
            hostVersion: parsed.hostVersion,
            outputVersion: text(parsed.outputVersion),
            scanVersion: text(parsed.scanVersion),
            ...(parsed.checkVersion !== undefined ? { checkVersion: text(parsed.checkVersion) } : {}),
          }
        : null,
    };
  });

  const lines = lineRows.map((raw) => {
    const parsed = hr.parseHostLine(raw);
    return { raw, expect: parsed === undefined ? null : parsed };
  });

  const collectorRows: {
    name: string;
    lines: string[];
    versionText?: string;
    code: number | null;
    aborted?: boolean;
    stderrTail?: string;
    progressThrows?: boolean;
  }[] = [
    { name: "aborted wins over everything", lines: [lineRows[10]], code: 0, aborted: true },
    { name: "exit code 3 is canceled", lines: [], code: 3 },
    { name: "exit code 3 beats a result", lines: [lineRows[10]], code: 3 },
    { name: "result status cancelled with exit 0", lines: [JSON.stringify({ type: "result", status: "cancelled" })], code: 0 },
    { name: "check status cancelled with exit 0", lines: [JSON.stringify({ type: "check", status: "cancelled" })], code: 0 },
    { name: "result status cancelled with exit 1", lines: [JSON.stringify({ type: "result", status: "cancelled" })], code: 1 },
    { name: "result with exit 0", lines: [progressLine({ stage: "Loading source pack" }), lineRows[10]], code: 0 },
    { name: "full result with exit 0", lines: [lineRows[11]], code: 0 },
    { name: "probe with exit 0", lines: [lineRows[14]], code: 0 },
    { name: "check with exit 0", lines: [lineRows[19]], code: 0 },
    { name: "check beats probe beats result", lines: [lineRows[10], lineRows[14], lineRows[19]], code: 0 },
    { name: "probe beats result", lines: [lineRows[10], lineRows[14]], code: 0 },
    { name: "last result wins", lines: [JSON.stringify({ type: "result", outputPackPath: "first" }), JSON.stringify({ type: "result", outputPackPath: "second" })], code: 0 },
    { name: "version text from the runner, exit 0", lines: [], versionText: "0.6.0+abc output=1 scan=1 check=2", code: 0 },
    { name: "version text from a plain stdout line", lines: ["0.6.0+abc output=1 scan=1"], code: 0 },
    { name: "last unparsed line wins as version text", lines: ["first", "second  "], code: 0 },
    { name: "malformed json line becomes version text", lines: ["{not json"], code: 0 },
    { name: "unknown type becomes version text", lines: [JSON.stringify({ type: "mystery" })], code: 0 },
    { name: "blank lines are ignored", lines: ["", "   ", "\t"], code: 0 },
    { name: "nothing printed, exit 0", lines: [], code: 0 },
    { name: "error line with exit 0 and no result", lines: [lineRows[17]], code: 0 },
    { name: "error line with exit 1", lines: [progressLine({ stage: "Loading source pack" }), lineRows[17]], code: 1, stderrTail: "ignored stderr" },
    { name: "error line with an empty message falls back to stderr", lines: [JSON.stringify({ type: "error", message: "" })], code: 1, stderrTail: "line1\nline2\n" },
    { name: "stderr's last three lines joined by a space", lines: [], code: 1, stderrTail: "a\nb\nc\nd\ne\n" },
    { name: "stderr with two lines and surrounding whitespace", lines: [], code: 2, stderrTail: "  \nfirst\nsecond  \n\n" },
    { name: "stderr with CRLF line endings", lines: [], code: 1, stderrTail: "a\r\nb\r\nc\r\n" },
    { name: "no stderr: exit code message", lines: [], code: 7, stderrTail: "" },
    { name: "whitespace-only stderr", lines: [], code: 9, stderrTail: " \n \n" },
    { name: "killed host: no exit code", lines: [], code: null, stderrTail: "" },
    { name: "killed host with stderr", lines: [progressLine({ stage: "Loading source pack" })], code: null, stderrTail: "terminated" },
    { name: "result line but exit 1", lines: [lineRows[10]], code: 1, stderrTail: "crashed after result" },
    { name: "probe line but exit 2 (host too old style)", lines: [lineRows[14]], code: 2, stderrTail: "Unknown action 'check'. Usage: ..." },
    { name: "exit 2 with usage text", lines: [], code: 2, stderrTail: "Usage: WH3AssetHost optimize --request <file>" },
    { name: "progress consumer that throws never stops the run", lines: [progressLine({ stage: "A" }), progressLine({ stage: "B" }), lineRows[10]], code: 0, progressThrows: true },
    { name: "line with CRLF", lines: [`${lineRows[10]}\r`], code: 0 },
  ];

  const collector = collectorRows.map((row) => {
    const progress: { stage: string; item: string | null; current: string; total: string }[] = [];
    const instance = new hr.HostRunCollector((line) => {
      progress.push({ stage: line.stage, item: line.item ?? null, current: text(line.current), total: text(line.total) });
      if (row.progressThrows) throw new Error("consumer failed");
    });
    if (row.versionText) instance.setVersionText(row.versionText);
    for (const line of row.lines) instance.handleLine(line);
    const outcome: HostRunOutcome = instance.outcome(row.code, row.aborted ?? false, row.stderrTail ?? "");
    const hasErrorLine = row.lines.some((line) => hr.parseHostLine(line)?.type === "error");
    // What the optimizer does with a non-result outcome today (record a failure marker) and what D-FAILMARK makes of it.
    let markerToday: string | null = null;
    if (outcome.kind !== "result" && outcome.kind !== "canceled") {
      markerToday = outcome.kind === "failed" ? outcome.message : `unexpected host answer (${outcome.kind})`;
    }
    const changed = markerToday !== null && !hasErrorLine;
    return {
      ...row,
      expect: { outcome, progress },
      optimizerMarkerToday: markerToday,
      ...(changed ? { changesIn: "D-FAILMARK" as const } : {}),
    };
  });

  const progressCases = progressRows.map((row) => {
    const tracker = new hr.HostProgressTracker(row.check ? hr.CHECK_STAGE_SECONDS : undefined);
    const fractions = row.stages.map(([stage, current, total]) => text(tracker.update(stage, current, total)));
    return { name: row.name, check: !!row.check, stages: row.stages, expectFractions: fractions, expectFinish: text(tracker.finish()), expectAfterFinish: text(tracker.fraction) };
  });

  // The recorded real run: every line classified, the tracker fed with every progress line.
  const recorded = fs
    .readFileSync(FIXTURE_JSONL, "utf8")
    .split("\n")
    .filter((line) => line.trim())
    .map((line) => (JSON.parse(line) as { t: number; line: string }).line);
  const tracker = new hr.HostProgressTracker();
  const replayCollector = new hr.HostRunCollector();
  const kinds: Record<string, number> = {};
  const fractions: string[] = [];
  for (const raw of recorded) {
    const parsed = hr.parseHostLine(raw);
    kinds[parsed?.type ?? "unparsed"] = (kinds[parsed?.type ?? "unparsed"] ?? 0) + 1;
    if (parsed?.type === "progress") fractions.push(text(tracker.update(parsed.stage, parsed.current, parsed.total)));
    replayCollector.handleLine(raw);
  }
  const replayOutcome = replayCollector.outcome(0, false, "");

  const tables = stageTable(modules);
  const bands = (stages: { name: string }[], check: boolean) => {
    const walker = new hr.HostProgressTracker(check ? hr.CHECK_STAGE_SECONDS : undefined);
    const seen = new Map<string, number>();
    let previous: string | undefined;
    return stages.map(({ name }) => {
      const base = name.replace(/#\d+$/, "");
      // A repeated name needs another stage in between to count as a new occurrence.
      if (name.endsWith("#2") && previous === base) walker.update("Loading source pack", 0, 0);
      seen.set(base, (seen.get(base) ?? 0) + 1);
      previous = base;
      const start = text(walker.update(base, 0, 4));
      const end = text(walker.update(base, 4, 4));
      return { name, start, end };
    });
  };

  return {
    description:
      "Host line grammar. Numbers whose double matters are JS String(n) texts. `expect: null` means undefined (not a host line / no versions).",
    versions,
    lines,
    collector,
    progress: progressCases,
    stageTables: tables,
    stageBands: { optimize: bands(tables.optimize, false) },
    replay: {
      file: "test/fixtures/optimizerHostStdout.jsonl",
      lineCount: recorded.length,
      kinds,
      progressFractions: fractions,
      beforeFinish: text(tracker.fraction),
      finish: text(tracker.finish()),
      outcomeKind: replayOutcome.kind,
    },
  };
};
