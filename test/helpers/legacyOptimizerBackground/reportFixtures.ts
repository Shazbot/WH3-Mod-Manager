import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import {
  buildOptimizerRunReport,
  type BuildOptimizerRunReportOptions,
} from "./runReport";
import {
  loadOptimizerRunReport,
  saveOptimizerRunReport,
  OPTIMIZER_RUN_REPORT_FILE,
  clearOptimizerRunReport,
} from "./runReportStore";
import {
  buildOptimizerLaunchLog,
  formatOptimizerLogLine,
  type OptimizerModRecord,
} from "./logFormat";
import {
  comparableDirectory,
  selectCustomFolderStaging,
} from "./stagingSelection";
import { formatOptimizerHousekeepingLine } from "./housekeepingLine";

export const buildReportFixtures = async () => {
  const out: Record<string, unknown> = {};

  // ---- report bytes
  const mods = [
    {
      name: "data.pack",
      path: "K:\\g\\data\\data.pack",
      modDirectory: "K:\\g\\data",
      sourceKind: "data" as const,
    },
    {
      name: "modding.pack",
      path: "K:\\g\\data\\modding\\modding.pack",
      modDirectory: "K:\\g\\data\\modding",
      sourceKind: "custom" as const,
      isInModding: true,
    },
    {
      name: "Shadowed.pack",
      path: "K:\\ws\\1\\Shadowed.pack",
      modDirectory: "K:\\ws\\1",
      sourceKind: "workshop" as const,
    },
    {
      name: "Opt.pack",
      path: "K:\\ws\\2\\Opt.pack",
      modDirectory: "K:\\ws\\2",
      sourceKind: "workshop" as const,
      humanName: 'Optimized \u00e9 "Mod"',
    },
    {
      name: "Restored.pack",
      path: "K:\\ws\\3\\Restored.pack",
      modDirectory: "K:\\ws\\3",
      sourceKind: "workshop" as const,
      humanName: "",
    },
    {
      name: "Optimal.pack",
      path: "K:\\ws\\4\\Optimal.pack",
      modDirectory: "K:\\ws\\4",
      sourceKind: "workshop" as const,
    },
    {
      name: "NoSummary.pack",
      path: "K:\\ws\\5\\NoSummary.pack",
      modDirectory: "K:\\ws\\5",
      sourceKind: "workshop" as const,
    },
    {
      name: "Failed.pack",
      path: "K:\\ws\\6\\Failed.pack",
      modDirectory: "K:\\ws\\6",
      sourceKind: "workshop" as const,
    },
    {
      name: "FailedNoMsg.pack",
      path: "K:\\ws\\7\\FailedNoMsg.pack",
      modDirectory: "K:\\ws\\7",
      sourceKind: "workshop" as const,
    },
    {
      name: "Custom.pack",
      path: "K:\\custom\\a\\Custom.pack",
      modDirectory: "K:\\custom\\a",
      sourceKind: "custom" as const,
    },
    {
      name: "NotStaged.pack",
      path: "K:\\custom\\b\\NotStaged.pack",
      modDirectory: "K:\\custom\\b",
      sourceKind: "custom" as const,
    },
    {
      name: "HostUnavail.pack",
      path: "K:\\ws\\8\\HostUnavail.pack",
      modDirectory: "K:\\ws\\8",
      sourceKind: "workshop" as const,
    },
    {
      name: "PrevFailed.pack",
      path: "K:\\ws\\9\\PrevFailed.pack",
      modDirectory: "K:\\ws\\9",
      sourceKind: "workshop" as const,
    },
    {
      name: "PrevFailedNoMarker.pack",
      path: "K:\\ws\\10\\PrevFailedNoMarker.pack",
      modDirectory: "K:\\ws\\10",
      sourceKind: "workshop" as const,
    },
    {
      name: "UserSkip.pack",
      path: "K:\\ws\\11\\UserSkip.pack",
      modDirectory: "K:\\ws\\11",
      sourceKind: "workshop" as const,
    },
    {
      name: "NoVisual.pack",
      path: "K:\\ws\\12\\NoVisual.pack",
      modDirectory: "K:\\ws\\12",
      sourceKind: "workshop" as const,
    },
    {
      name: "SkippedOutcome.pack",
      path: "K:\\ws\\13\\SkippedOutcome.pack",
      modDirectory: "K:\\ws\\13",
      sourceKind: "workshop" as const,
    },
    {
      name: "NoRecord.pack",
      path: "K:\\ws\\14\\NoRecord.pack",
      modDirectory: "K:\\ws\\14",
      sourceKind: "workshop" as const,
    },
  ];
  const records: Record<string, OptimizerModRecord> = {
    "K:\\ws\\8\\HostUnavail.pack": { skipReason: "host-unavailable" },
    "K:\\ws\\9\\PrevFailed.pack": {
      skipReason: "cached-failure",
      failureMarker: { message: "bad vmd", createdAt: 1700000000000 },
    },
    "K:\\ws\\10\\PrevFailedNoMarker.pack": { skipReason: "cached-failure" },
    "K:\\ws\\11\\UserSkip.pack": { skipReason: "user-skipped" },
    "K:\\ws\\12\\NoVisual.pack": { skipReason: "no-visual-assets" },
  };
  const outcomes: BuildOptimizerRunReportOptions["outcomes"] = [
    {
      name: "opt.pack",
      status: "optimized",
      summary: {
        sourceBytes: 5_000_000_000,
        outputBytes: 1234567,
        textureBytesSaved: 100.5,
        drawCallsEliminated: 12.4,
        mergedModelsGenerated: 3,
      },
    },
    {
      name: "Restored.pack",
      status: "restored",
      summary: {
        sourceBytes: 1000,
        outputBytes: 400,
        textureBytesSaved: 0,
        drawCallsEliminated: 1e-7,
        mergedModelsGenerated: 0,
      },
    },
    {
      name: "Optimal.pack",
      status: "restored",
      summary: {
        sourceBytes: 1000,
        outputBytes: 1000,
        textureBytesSaved: 0,
        drawCallsEliminated: 0,
        mergedModelsGenerated: 0,
      },
    },
    { name: "NoSummary.pack", status: "optimized" },
    {
      name: "Failed.pack",
      status: "failed",
      message: 'host exited with "code" 1\n\tstack \u2028 \ud83d\ude00 \u0001',
    },
    { name: "FailedNoMsg.pack", status: "failed" },
    { name: "SkippedOutcome.pack", status: "skipped" },
  ];
  const reportArgs = (userSkipped: boolean) => ({
    game: "wh3",
    now: 1765000000123,
    mods,
    dataPackNames: new Set(["shadowed.pack"]),
    stagedDirectories: new Set([comparableDirectory("K:\\custom\\a")]),
    comparableDirectory,
    recordFor: (p: string) => records[p],
    outcomes,
    userSkipped,
  });
  const report = buildOptimizerRunReport(reportArgs(false));
  const reportText = JSON.stringify(report);
  out.reportBytes = reportText;
  out.reportKeyOrders = report.mods.map(
    (m) => `${m.packName}: ${Object.keys(m).join(",")}`,
  );
  out.reportUserSkippedVariant = buildOptimizerRunReport(reportArgs(true))
    .mods.filter((m) =>
      ["NoRecord.pack", "SkippedOutcome.pack"].includes(m.packName),
    )
    .map((m) => JSON.stringify(m));
  out.reportTopKeys = Object.keys(report).join(",");
  // number format probes
  out.numberProbes = JSON.stringify([
    0,
    -0,
    1.5,
    12.4,
    1e21,
    1e-7,
    123456789012345680000,
    0.1 + 0.2,
    NaN,
    Infinity,
    5e-324,
    2 ** 53,
  ]);
  // lone surrogate
  out.loneSurrogate = JSON.stringify({ m: "a\ud800b" });

  // ---- store
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "whmm-s23-a-report-"));
  const originalRename = fs.promises.rename;
  try {
    const dir = path.join(tmp, "userData");
    fs.mkdirSync(dir);
    const store: Record<string, unknown> = {};

    const seen: string[] = [];
    fs.promises.rename = async (a, b) => {
      seen.push(path.basename(String(a)) + " -> " + path.basename(String(b)));
      return originalRename(a, b);
    };
    await saveOptimizerRunReport(dir, report);
    store.renameSeen = seen.map((s) =>
      s.replace(
        /[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/,
        "<uuid>",
      ),
    );
    store.filesAfterSave = fs.readdirSync(dir);
    store.fileEqualsStringify =
      fs.readFileSync(path.join(dir, OPTIMIZER_RUN_REPORT_FILE), "utf8") ===
      reportText;
    store.hasBomOrNewline =
      reportText.startsWith("\ufeff") || reportText.endsWith("\n");
    fs.promises.rename = originalRename;
    // load returns extra fields unchanged
    const extra = {
      version: 1,
      createdAt: 5,
      game: "wh3",
      mods: [],
      futureField: { z: 1, a: [1, 2] },
      "10": "x",
      "2": "y",
    };
    fs.writeFileSync(
      path.join(dir, OPTIMIZER_RUN_REPORT_FILE),
      JSON.stringify(extra),
    );
    const loaded: any = await loadOptimizerRunReport(dir);
    store.loadKeepsExtra = JSON.stringify(loaded);
    const cases: Record<string, string | Buffer | null> = {
      missing: null,
      version2: JSON.stringify({ version: 2, mods: [] }),
      versionStr: JSON.stringify({ version: "1", mods: [] }),
      noMods: JSON.stringify({ version: 1 }),
      modsObj: JSON.stringify({ version: 1, mods: {} }),
      jsonNull: "null",
      jsonArray: "[]",
      jsonNumber: "1",
      garbage: "{",
      empty: "",
      bom: "\ufeff" + JSON.stringify({ version: 1, mods: [] }),
      version1point0: '{"version":1.0,"mods":[]}',
      dupKey: '{"version":1,"mods":[],"mods":[1]}',
      invalidUtf8InString: Buffer.concat([
        Buffer.from('{"version":1,"mods":[],"x":"'),
        Buffer.from([0xff]),
        Buffer.from('"}'),
      ]),
    };
    store.loadCases = {} as Record<string, unknown>;
    for (const [k, v] of Object.entries(cases)) {
      const f = path.join(dir, OPTIMIZER_RUN_REPORT_FILE);
      fs.rmSync(f, { force: true });
      if (v !== null) fs.writeFileSync(f, v);
      (store.loadCases as any)[k] =
        JSON.stringify(await loadOptimizerRunReport(dir)) ?? "undefined";
    }
    // failure: target is a directory -> rename fails, temp cleaned
    const blocked = path.join(tmp, "blocked");
    fs.mkdirSync(blocked);
    fs.mkdirSync(path.join(blocked, OPTIMIZER_RUN_REPORT_FILE));
    try {
      await saveOptimizerRunReport(blocked, report);
      store.saveToBlocked = "no error";
    } catch (e: any) {
      store.saveToBlocked = `throws ${e.code}`;
    }
    store.blockedLeftovers = fs.readdirSync(blocked);
    // failure: directory missing
    try {
      await saveOptimizerRunReport(path.join(tmp, "nope"), report);
      store.saveMissingDir = "no error";
    } catch (e: any) {
      store.saveMissingDir = `throws ${e.code}`;
    }
    // overwrite existing
    await saveOptimizerRunReport(dir, report);
    await saveOptimizerRunReport(dir, { ...report, createdAt: 2 });
    store.afterOverwrite = fs.readdirSync(dir);
    await clearOptimizerRunReport(dir);
    store.afterClear = fs.readdirSync(dir);
    out.store = store;

    // ---- log line matrix
    const fl = formatOptimizerLogLine;
    const rec = (record: OptimizerModRecord) => record;
    out.logLines = {
      optimized: fl({
        pack: "a.pack",
        source: "workshop",
        status: "optimized",
        record: {
          seconds: 12.5,
          keyKind: "narrow (probed)",
          probeSeconds: 1.25,
          probeBatchSize: 3,
          relevantConsumers: ["x.pack", "y.pack"],
          exitCode: 0,
        },
      }),
      optimizedRounding: [0.5, 1.5, 2.5, 12.4999, undefined].map((s) =>
        fl({
          pack: "a.pack",
          source: "workshop",
          status: "optimized",
          record: { seconds: s as number },
        }),
      ),
      optimizedPlaced: fl({
        pack: "a.pack",
        source: "custom folder",
        status: "optimized",
        placement: "copy",
        placementReason: "EXDEV",
        record: { seconds: 3 },
      }),
      optimizedHardLink: fl({
        pack: "a.pack",
        source: "workshop",
        status: "optimized",
        placement: "hard link",
        record: { seconds: 3 },
      }),
      restoredJoined: fl({
        pack: "a.pack",
        source: "workshop",
        status: "restored",
        record: { joinedBackground: true, keyKind: "narrow (alias hit)" },
      }),
      restoredPlain: fl({
        pack: "a.pack",
        source: "workshop",
        status: "restored",
      }),
      failed: fl({
        pack: "a.pack",
        source: "workshop",
        status: "failed",
        failureMessage: "boom",
        record: { exitCode: 1, hostLogPath: "C:\\l.log" },
      }),
      failedNoMsg: fl({ pack: "a.pack", source: "workshop", status: "failed" }),
      failedExitNull: fl({
        pack: "a.pack",
        source: "workshop",
        status: "failed",
        failureMessage: "m",
        record: { exitCode: null },
      }),
      skippedNoReason: fl({
        pack: "a.pack",
        source: "workshop",
        status: "skipped",
      }),
      skipReasons: Object.fromEntries(
        [
          "data-folder",
          "host-unavailable",
          "user-skipped",
          "cached-failure",
          "not-staged",
          "no-visual-assets",
        ].map((r) => [
          r,
          fl({
            pack: "a.pack",
            source: "workshop",
            record: {
              skipReason: r as any,
              failureMarker:
                r === "cached-failure"
                  ? { message: "bad", createdAt: 1700000000000 }
                  : undefined,
            },
          }),
        ]),
      ),
      skipFolder: fl({
        pack: "a.pack",
        source: "custom folder",
        stagedWithFolder: true,
        record: { skipReason: "no-visual-assets" },
      }),
      cachedFailureNoMarker: fl({
        pack: "a.pack",
        source: "workshop",
        record: { skipReason: "cached-failure" },
      }),
      probeLine: [0, 0.04, 0.05, 1.005, 2.5, 123.456].map((p) =>
        fl({
          pack: "a.pack",
          source: "workshop",
          status: "restored",
          record: { probeSeconds: p, probeBatchSize: 1 },
        }),
      ),
      probeBatch1: fl({
        pack: "a.pack",
        source: "workshop",
        status: "restored",
        record: { probeSeconds: 1, probeBatchSize: 1, relevantConsumers: [] },
      }),
      probeErr: fl({
        pack: "a.pack",
        source: "workshop",
        status: "restored",
        record: { probeError: "timeout" },
      }),
      hostExitOnOptimized: fl({
        pack: "a.pack",
        source: "workshop",
        status: "optimized",
        record: { seconds: 1, exitCode: 0 },
      }),
      hostExitNonZeroOptimized: fl({
        pack: "a.pack",
        source: "workshop",
        status: "optimized",
        record: { seconds: 1, exitCode: 3 },
      }),
      dateEdge: fl({
        pack: "a.pack",
        source: "workshop",
        record: {
          skipReason: "cached-failure",
          failureMarker: { message: "m", createdAt: 0 },
        },
      }),
    };
    out.launchLog = buildOptimizerLaunchLog({
      mods: mods.map((m) => ({
        name: m.name,
        path: m.path,
        modDirectory: m.modDirectory,
        sourceKind: m.sourceKind,
        isInModding: m.isInModding,
      })),
      dataPackNames: new Set(["shadowed.pack"]),
      stagedDirectories: new Set([comparableDirectory("K:\\custom\\a")]),
      comparableDirectory,
      recordFor: (p) => records[p],
      outcomes: outcomes.map((o) => ({ ...o, placement: "hard link" })),
      userSkipped: false,
    });
    out.housekeepingLines = [
      {
        removed: {
          "missing source": { count: 2, bytes: 1536 },
          expired: { count: 0, bytes: 0 },
          "over budget": { count: 1, bytes: 3 * 1024 ** 3 },
          "per-source cap": { count: 0, bytes: 0 },
          "orphan files": { count: 4, bytes: 2 * 1024 ** 2 },
        },
        skipped: 2,
      },
      {
        removed: {
          "missing source": { count: 0, bytes: 0 },
          expired: { count: 0, bytes: 0 },
          "over budget": { count: 0, bytes: 0 },
          "per-source cap": { count: 0, bytes: 0 },
          "orphan files": { count: 0, bytes: 0 },
        },
        skipped: 5,
      },
      { removed: { expired: { count: 1, bytes: 100 } }, skipped: 0 },
      {
        removed: {
          expired: { count: 1, bytes: 1536 },
          "orphan files": { count: 1, bytes: 1024 ** 2 * 1.5 },
        },
      },
      { removed: { expired: { count: 1, bytes: 1024 ** 3 * 1.25 } } },
      { removed: { expired: { count: 1, bytes: 1024 ** 2 * 2.5 } } },
      { removed: { expired: { count: 1, bytes: 1024 ** 3 * 1.05 } } },
      { removed: { expired: { count: 1, bytes: 0 } } },
      {
        removed: {
          expired: { count: 1, bytes: 512 },
          weird: { count: 3, bytes: 1024 },
        },
      },
    ].map((r: any) => {
      const full = {
        "missing source": { count: 0, bytes: 0 },
        expired: { count: 0, bytes: 0 },
        "over budget": { count: 0, bytes: 0 },
        "per-source cap": { count: 0, bytes: 0 },
        "orphan files": { count: 0, bytes: 0 },
        ...r.removed,
      };
      return (
        formatOptimizerHousekeepingLine({ ...r, removed: full }) ?? "undefined"
      );
    });

    // ---- selection
    const sel: Record<string, unknown> = {};
    const root = path.join(tmp, "sel");
    fs.mkdirSync(root);
    const mk = (n: string, files: string[]) => {
      const d = path.join(root, n);
      fs.mkdirSync(d, { recursive: true });
      files.forEach((f) => fs.writeFileSync(path.join(d, f), "x"));
      return d;
    };
    const A = mk("A", ["opt.pack", "plain.pack", "Dup.PACK", "readme.txt"]);
    const B = mk("B", ["dup.pack", "other.pack"]);
    const C = mk("C", ["solo.pack"]);
    const D = mk("D", ["x.pack", "clash2.pack"]);
    const E = mk("E", ["clash2.pack"]);
    const B2 = mk("B2", ["other2.pack", "opt.pack", "ws.pack"]);
    const F = mk("F", ["f.pack", "other2.pack"]);
    const G = mk("G", ["g.pack", "ws.pack", "data.pack"]);
    const cm = (name: string, dir: string, extra: object = {}) => ({
      name,
      path: path.join(dir, name),
      modDirectory: dir,
      sourceKind: "custom" as const,
      ...extra,
    });
    const visual = new Set([
      path.join(A, "opt.pack").toLowerCase(),
      path.join(D, "x.pack").toLowerCase(),
    ]);
    const calls: string[] = [];
    const list = async (directory: string) => {
      calls.push("list " + path.basename(directory));
      try {
        return new Set(
          (await fs.promises.readdir(directory))
            .filter((n) => n.toLowerCase().endsWith(".pack"))
            .map((n) => n.toLowerCase()),
        );
      } catch {
        return new Set<string>();
      }
    };
    const sm = [
      {
        name: "ws.pack",
        path: "K:\\ws\\ws.pack",
        modDirectory: "K:\\ws",
        sourceKind: "workshop" as const,
      },
      cm("plain.pack", A),
      cm("opt.pack", A),
      cm("dup.pack", B),
      cm("other.pack", B),
      cm("solo.pack", C),
      cm("x.pack", D),
      cm("clash2.pack", E),
      {
        name: "inmodding.pack",
        path: path.join(root, "modding", "inmodding.pack"),
        modDirectory: path.join(root, "modding"),
        sourceKind: "custom" as const,
        isInModding: true,
      },
      cm("gone.pack", path.join(root, "missingdir")),
      cm("other2.pack", B2),
      cm("f.pack", F),
      cm("g.pack", G),
      cm("data.pack", G),
    ];
    const res = await selectCustomFolderStaging({
      mods: sm,
      dataPackNames: new Set(["data.pack"]),
      hasVisualAssets: async (p) => {
        calls.push("visual " + path.basename(p));
        return visual.has(p.toLowerCase());
      },
      listPackNames: list,
    });
    sel.mods = res.mods.map((m) => m.name);
    sel.stagedDirectories = [...res.stagedDirectories].map((d) =>
      path.relative(root, d),
    );
    sel.folderReasons = [...res.folderReasons].map(([k, v]) => [
      path.relative(root, k),
      v.replace(root.toLowerCase(), "<root>"),
    ]);
    sel.calls = calls;
    sel.comparable = {
      relative: path.relative(process.cwd(), comparableDirectory("rel\\Dir")),
      trailingSlash: comparableDirectory("K:\\A\\B\\"),
      dots: comparableDirectory("K:\\A\\.\\B\\..\\C"),
      mixedSlash: comparableDirectory("K:/A/B"),
      unicode: comparableDirectory("K:\\\u00c9cole\\\u0130stanbul\\\u03a3"),
    };
    out.selection = sel;
    return out;
  } finally {
    fs.promises.rename = originalRename;
    fs.rmSync(tmp, { recursive: true, force: true });
  }
};
