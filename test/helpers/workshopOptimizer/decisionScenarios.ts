import type { DecisionMod, DecisionScenario } from "./decisionRunner";
import type { HostResponse } from "./scriptedHost";

const mod = (name: string, extra: Partial<DecisionMod> = {}): DecisionMod => ({ name, ...extra });
const plain = (name: string) => mod(name, { visual: false });

const errorLine = (message: string) => JSON.stringify({ type: "error", message, exceptionType: "System.Exception" });
const progress = (stage: string, current = 0, total = 0, item: string | null = null) =>
  JSON.stringify({ type: "progress", stage, item, current, total });

const failedRun = (extra: Partial<HostResponse> = {}): HostResponse => ({
  lines: [progress("Loading source pack"), errorLine("texture exploded")],
  exitCode: 1,
  stderr: "trace line 1\ntrace line 2",
  ...extra,
});

const three = [plain("aaa.pack"), mod("unit_one.pack"), plain("zzz.pack")];
const mixed = [plain("aaa.pack"), mod("unit_one.pack"), plain("bbb.pack"), mod("unit_two.pack"), plain("zzz.pack")];
const withConsumers = [mod("unit_one.pack"), plain("rel.pack"), plain("other.pack")];

const runOnce = (name: string) => [
  { call: "prepare" as const },
  { call: "plan" as const, mod: name },
  { call: "produce" as const, mod: name },
];

/**
 * Decision scenarios against the scripted host (see `scriptedHost.ts`). The expected values are recorded from
 * the TS code at 8c182c1a; `changesIn` marks the rows S20-1 changes on purpose.
 */
export const decisionScenarios: DecisionScenario[] = [
  {
    name: "no visual assets: plain copy, no host call",
    setup: { mods: [plain("aaa.pack"), plain("zzz.pack")] },
    steps: [{ call: "prepare" }, { call: "plan", mod: "aaa.pack" }],
  },
  {
    name: "host missing: warning once, host-unavailable",
    setup: { mods: three, hostExists: false },
    steps: [{ call: "prepare" }, { call: "plan", mod: "unit_one.pack" }, { call: "plan", mod: "unit_one.pack" }],
  },
  {
    name: "host without output= in --version: unsupported warning",
    setup: { mods: three, host: { version: { versionText: "0.6.0 something else" } } },
    steps: [{ call: "plan", mod: "unit_one.pack" }],
  },
  {
    name: "host --version prints scan= only",
    setup: { mods: three, host: { version: { versionText: "0.6.0 scan=1" } } },
    steps: [{ call: "plan", mod: "unit_one.pack" }],
  },
  {
    name: "host --check-dds fails (native library did not load)",
    setup: { mods: three, host: { checkDds: { exitCode: 1, lines: [errorLine("dll missing")], stderr: "boom" } } },
    steps: [{ call: "plan", mod: "unit_one.pack" }],
  },
  {
    name: "host --version fails",
    setup: { mods: three, host: { version: { exitCode: 1, lines: [errorLine("no version")] } } },
    steps: [{ call: "prepare" }, { call: "plan", mod: "unit_one.pack" }],
  },
  {
    name: "host --check-dds answers with a result line (counts as supported)",
    setup: { mods: three, host: { checkDds: { lines: [JSON.stringify({ type: "result", status: "succeeded" })] } } },
    steps: [{ call: "plan", mod: "unit_one.pack" }],
  },
  {
    name: "host spawn error on --check-dds",
    setup: { mods: three, host: { checkDds: { spawnError: "spawn WH3AssetHost.exe ENOENT" } } },
    steps: [{ call: "plan", mod: "unit_one.pack" }],
  },
  {
    name: "host check is canceled",
    setup: { mods: three, host: { checkDds: { abort: "signal" } } },
    steps: [{ call: "plan", mod: "unit_one.pack" }],
  },
  {
    name: "host --version is canceled",
    setup: { mods: three, host: { version: { abort: "signal" } } },
    steps: [{ call: "prepare" }],
  },
  {
    name: "a single mod has no other mods: narrow key without a probe, then restored from the cache",
    setup: { mods: [mod("unit_one.pack")] },
    steps: [
      { call: "prepare" },
      { call: "plan", mod: "unit_one.pack" },
      { call: "produce", mod: "unit_one.pack" },
      { call: "newOptimizer" },
      { call: "plan", mod: "unit_one.pack" },
      { call: "produce", mod: "unit_one.pack" },
    ],
  },
  {
    name: "batch probe for two mods, narrow keys, results, then an alias hit without a probe",
    setup: { mods: mixed, host: { probe: { lines: [{ auto: "probe", relevant: ["bbb.pack"], packsScanned: 5, scanCacheHits: 2 }] } } },
    steps: [
      { call: "prepare" },
      { call: "plan", mod: "unit_one.pack" },
      { call: "plan", mod: "unit_two.pack" },
      { call: "produce", mod: "unit_one.pack" },
      { call: "produce", mod: "unit_two.pack" },
      { call: "unpinAll" },
      { call: "newOptimizer" },
      { call: "prepare" },
      { call: "plan", mod: "unit_one.pack" },
      { call: "produce", mod: "unit_one.pack" },
    ],
  },
  {
    name: "plan without prepare probes the single mod; probe and run take time",
    setup: {
      mods: withConsumers,
      host: {
        probe: { lines: [{ auto: "probe", relevant: ["rel.pack"] }], advanceMs: 3000 },
        optimize: { lines: [{ auto: "result", relevant: ["rel.pack"] }], advanceMs: 12500 },
      },
    },
    steps: [{ call: "plan", mod: "unit_one.pack" }, { call: "produce", mod: "unit_one.pack" }],
  },
  {
    name: "probe exits 1: records the error and keys on every mod",
    setup: { mods: withConsumers, host: { probe: { exitCode: 1, lines: [errorLine("probe exploded")] } } },
    steps: [...runOnce("unit_one.pack")],
  },
  {
    name: "probe prints nothing and exits 0: unexpected host answer (ok)",
    setup: { mods: withConsumers, host: { probe: { lines: [] } } },
    steps: [{ call: "prepare" }, { call: "plan", mod: "unit_one.pack" }],
  },
  {
    name: "probe answers without sources: unexpected host answer (probe)",
    setup: { mods: withConsumers, host: { probe: { lines: [{ auto: "probe", noSources: true }] } } },
    steps: [{ call: "prepare" }, { call: "plan", mod: "unit_one.pack" }],
  },
  {
    name: "probe canceled while preparing",
    setup: { mods: withConsumers, host: { probe: { abort: "signal" } } },
    steps: [{ call: "prepare" }],
  },
  {
    name: "probe spawn error and a runner that throws",
    setup: { mods: withConsumers, host: { probe: [{ spawnError: "spawn failed" }, { throws: "runner exploded" }] } },
    steps: [{ call: "prepare" }, { call: "newOptimizer" }, { call: "prepare" }],
  },
  {
    name: "probe leaves out one source: plan probes it again",
    setup: {
      mods: [mod("unit_one.pack"), mod("unit_two.pack"), plain("rel.pack")],
      host: { probe: { lines: [{ auto: "probe", relevant: ["rel.pack"], omitSources: ["C:\\ws\\unit_two.pack"] }] } },
    },
    steps: [{ call: "prepare" }, { call: "plan", mod: "unit_one.pack" }, { call: "plan", mod: "unit_two.pack" }],
  },
  {
    name: "vanilla index fails while probing: probe failed message, exact keys, produce works",
    setup: { mods: withConsumers, vanillaIndexFails: [1] },
    steps: [...runOnce("unit_one.pack")],
  },
  {
    name: "vanilla index fails in produce (no probe needed): today it throws",
    setup: { mods: [mod("unit_one.pack")], vanillaIndexFails: "always" },
    steps: [{ call: "plan", mod: "unit_one.pack" }, { call: "produce", mod: "unit_one.pack" }],
    changesIn: [{ decision: "D-PRODUCE-FAILED", step: 1, note: "produce returns failed for this mod instead of throwing" }],
  },
  {
    name: "failed host run: marker, host log, then cached-failure skips",
    setup: { mods: withConsumers, host: { optimize: failedRun() } },
    steps: [...runOnce("unit_one.pack"), { call: "newOptimizer" }, { call: "prepare" }, { call: "plan", mod: "unit_one.pack" }],
  },
  {
    name: "failure marker of the alias target stops the probe",
    setup: { mods: withConsumers, host: { optimize: failedRun({ lines: [errorLine("bad input")], stderr: "" }) } },
    steps: [...runOnce("unit_one.pack"), { call: "newOptimizer" }, { call: "prepare" }, { call: "plan", mod: "unit_one.pack" }],
  },
  {
    name: "killed host (no exit code): marker today",
    setup: { mods: withConsumers, host: { optimize: { exitCode: null, lines: [progress("Loading source pack")] } } },
    steps: [...runOnce("unit_one.pack"), { call: "newOptimizer" }, { call: "plan", mod: "unit_one.pack" }],
    changesIn: [
      { decision: "D-FAILMARK", step: 2, note: "no marker is written: the next plan is not skipped" },
      { decision: "D-FAILMARK", step: 4, note: "plans normally (cached false) instead of cached-failure" },
    ],
  },
  {
    name: "host exits 0 without a result: marker today",
    setup: { mods: withConsumers, host: { optimize: { lines: [progress("Loading source pack")] } } },
    steps: [...runOnce("unit_one.pack"), { call: "newOptimizer" }, { call: "plan", mod: "unit_one.pack" }],
    changesIn: [
      { decision: "D-FAILMARK", step: 2, note: "no marker is written" },
      { decision: "D-FAILMARK", step: 4, note: "plans normally instead of cached-failure" },
    ],
  },
  {
    name: "host fails with stderr only (no error line): marker today",
    setup: { mods: withConsumers, host: { optimize: { exitCode: 134, stderr: "Fatal error.\n  at Foo\n  at Bar\n  at Baz" } } },
    steps: [...runOnce("unit_one.pack"), { call: "newOptimizer" }, { call: "plan", mod: "unit_one.pack" }],
    changesIn: [
      { decision: "D-FAILMARK", step: 2, note: "no marker is written (no error line)" },
      { decision: "D-FAILMARK", step: 4, note: "plans normally instead of cached-failure" },
    ],
  },
  {
    name: "host exits 2 with an error line (invalid request): marker stays",
    setup: { mods: withConsumers, host: { optimize: { exitCode: 2, lines: [errorLine("invalid request")] } } },
    steps: [...runOnce("unit_one.pack"), { call: "newOptimizer" }, { call: "plan", mod: "unit_one.pack" }],
  },
  {
    name: "the runner throws during the run: failed with exit code none",
    setup: { mods: withConsumers, host: { optimize: { throws: "runner exploded" } } },
    steps: [...runOnce("unit_one.pack")],
  },
  {
    name: "spawn error during the run",
    setup: { mods: withConsumers, host: { optimize: { spawnError: "spawn WH3AssetHost.exe ENOENT" } } },
    steps: [...runOnce("unit_one.pack")],
  },
  {
    name: "result status cancelled with exit 0 is a skip, no marker",
    setup: { mods: withConsumers, host: { optimize: { lines: [{ auto: "result", status: "cancelled" }] } } },
    steps: [...runOnce("unit_one.pack"), { call: "newOptimizer" }, { call: "plan", mod: "unit_one.pack" }],
  },
  {
    name: "cancel during the run: AbortError, nothing left behind",
    setup: { mods: withConsumers, host: { optimize: { abort: "signal", leaveOptimizing: true, writeOutput: "partial output" } } },
    steps: [...runOnce("unit_one.pack")],
  },
  {
    name: "skip during the run: skipped, no marker, nothing left behind",
    setup: { mods: withConsumers, host: { optimize: { abort: "skip", leaveOptimizing: true } } },
    steps: [...runOnce("unit_one.pack"), { call: "newOptimizer" }, { call: "plan", mod: "unit_one.pack" }],
  },
  {
    name: "signal already aborted when produce starts",
    setup: { mods: withConsumers },
    steps: [{ call: "plan", mod: "unit_one.pack" }, { call: "produce", mod: "unit_one.pack", preAbort: "signal" }],
  },
  {
    name: "skip already requested when produce starts",
    setup: { mods: withConsumers },
    steps: [{ call: "plan", mod: "unit_one.pack" }, { call: "produce", mod: "unit_one.pack", preAbort: "skip" }],
  },
  {
    name: "plan with an aborted signal",
    setup: { mods: withConsumers },
    steps: [{ call: "plan", mod: "unit_one.pack", preAbort: "signal" }],
  },
  {
    name: "probe missed a relevant consumer: result stored under a wider key",
    setup: {
      mods: [mod("unit_one.pack"), plain("a.pack"), plain("b.pack"), plain("c.pack")],
      host: {
        probe: { lines: [{ auto: "probe", relevant: ["a.pack"] }] },
        optimize: { lines: [{ auto: "result", relevant: ["a.pack", "c.pack"] }] },
      },
    },
    steps: [...runOnce("unit_one.pack"), { call: "unpinAll" }, { call: "newOptimizer" }, { call: "prepare" }, { call: "plan", mod: "unit_one.pack" }],
  },
  {
    name: "exact key fallback never widens even when the result reports relevant packs",
    setup: {
      mods: withConsumers,
      host: { probe: { exitCode: 1, lines: [errorLine("nope")] }, optimize: { lines: [{ auto: "result", relevant: ["rel.pack"] }] } },
    },
    steps: [...runOnce("unit_one.pack")],
  },
  {
    name: "result without warnings, summary, hostVersion or outputVersion; no report written; warnings copied otherwise",
    setup: {
      mods: [mod("unit_one.pack"), mod("unit_two.pack")],
      host: {
        optimize: [
          { lines: [{ auto: "result", warnings: null, summary: null, hostVersion: null, outputVersion: null }], writeReport: false },
          { lines: [{ auto: "result", warnings: ["w one", "w two"] }] },
        ],
      },
    },
    steps: [
      { call: "prepare" },
      { call: "plan", mod: "unit_one.pack" },
      { call: "produce", mod: "unit_one.pack" },
      { call: "plan", mod: "unit_two.pack" },
      { call: "produce", mod: "unit_two.pack" },
    ],
  },
  {
    name: "progress events from the host lines and the saving step",
    setup: {
      mods: [mod("unit_one.pack")],
      host: {
        optimize: {
          lines: [
            progress("Loading source pack", 0, 0, "unit_one.pack"),
            progress("Validating VMD roots", 0, 258),
            progress("Validating VMD roots", 129, 258, "a.variantmeshdefinition"),
            progress("Totally unknown stage", 3, 4),
            progress("Auditing LODs", 1, 2),
            progress("Loading source pack", 1, 1),
            { auto: "result" },
          ],
        },
      },
    },
    steps: [{ call: "plan", mod: "unit_one.pack" }, { call: "produce", mod: "unit_one.pack" }],
  },
  {
    name: "join: the background job finished the result",
    setup: { mods: [mod("unit_one.pack")] },
    steps: [
      { call: "plan", mod: "unit_one.pack" },
      {
        call: "produce",
        mod: "unit_one.pack",
        background: { answer: "joined", commits: { bytes: 33 }, progress: [{ stage: "Optimizing (background)", fraction: 0.5 }] },
      },
    ],
  },
  {
    name: "join: joined but nothing was committed, so the launch runs it",
    setup: { mods: [mod("unit_one.pack")] },
    steps: [
      { call: "plan", mod: "unit_one.pack" },
      { call: "produce", mod: "unit_one.pack", background: { answer: "joined" } },
    ],
  },
  {
    name: "join: another job was preempted, then the run",
    setup: { mods: [mod("unit_one.pack")] },
    steps: [
      { call: "plan", mod: "unit_one.pack" },
      { call: "produce", mod: "unit_one.pack", background: { answer: "preempted", progress: [{ stage: "Optimizing (background)", fraction: 0.25 }] } },
    ],
  },
  {
    name: "join: no job, then the run",
    setup: { mods: [mod("unit_one.pack")] },
    steps: [
      { call: "plan", mod: "unit_one.pack" },
      { call: "produce", mod: "unit_one.pack", background: { answer: "none" } },
    ],
  },
  {
    name: "join is skipped when the cache already has the result",
    setup: { mods: [mod("unit_one.pack")] },
    steps: [
      { call: "plan", mod: "unit_one.pack" },
      { call: "produce", mod: "unit_one.pack" },
      { call: "produce", mod: "unit_one.pack", background: { answer: "joined" } },
    ],
  },
  {
    name: "join: the launch is canceled while waiting",
    setup: { mods: [mod("unit_one.pack")] },
    steps: [
      { call: "plan", mod: "unit_one.pack" },
      { call: "produce", mod: "unit_one.pack", background: { answer: "none", abort: "signal" } },
    ],
  },
  {
    name: "join: skip while waiting is not honoured today",
    setup: { mods: [mod("unit_one.pack")] },
    steps: [
      { call: "plan", mod: "unit_one.pack" },
      { call: "produce", mod: "unit_one.pack", background: { answer: "none", abort: "skip" } },
    ],
    changesIn: [{ decision: "D-SKIP-JOIN", step: 1, note: "the join sees the skip, produce returns skipped without starting the host" }],
  },
  {
    name: "join: skip while waiting for a job that then finishes the result",
    setup: { mods: [mod("unit_one.pack")] },
    steps: [
      { call: "plan", mod: "unit_one.pack" },
      { call: "produce", mod: "unit_one.pack", background: { answer: "joined", commits: { bytes: 21 }, abort: "skip" } },
    ],
    changesIn: [{ decision: "D-SKIP-JOIN", step: 1, note: "skip is honoured during the join: skipped, not the joined result" }],
  },
  {
    name: "a plan this instance did not make: not prepared, or a cache hit",
    setup: { mods: [mod("unit_one.pack")] },
    steps: [
      { call: "plan", mod: "unit_one.pack" },
      { call: "produce", mod: "unit_one.pack" },
      { call: "newOptimizer", keepPlans: true },
      { call: "produce", mod: "unit_one.pack" },
      { call: "produce", mod: "unit_one.pack", plan: { key: "0123456789abcdef0123456789abcdef", cached: false } },
      { call: "produce", mod: "unit_one.pack", plan: { key: "NOT-HEX", cached: true } },
    ],
  },
  {
    name: "an evicted entry makes the old plan unusable in a new instance",
    setup: { mods: [mod("unit_one.pack")], budgetBytes: 1 },
    steps: [
      { call: "plan", mod: "unit_one.pack" },
      { call: "produce", mod: "unit_one.pack" },
      { call: "newOptimizer", keepPlans: true },
      { call: "unpinAll" },
      { call: "evict" },
      { call: "produce", mod: "unit_one.pack" },
    ],
  },
  {
    name: "dependency packs by workshop id, by name and in reverse: requests carry them and keys include them",
    setup: {
      mods: [
        mod("base.pack", { workshopId: "100" }),
        mod("unit_one.pack", { workshopId: "200", reqModIdToName: [["100", "Base"]] }),
        plain("by_name.pack"),
        mod("reverse.pack", { workshopId: "300", reqModIdToName: [["200", "Unit One"]] }),
        plain("unrelated.pack"),
        plain("disabled_dep.pack"),
      ],
      host: { probe: { lines: [{ auto: "probe", relevant: [] }] } },
    },
    steps: [{ call: "prepare", mods: ["unit_one.pack"] }, { call: "plan", mod: "unit_one.pack" }, { call: "produce", mod: "unit_one.pack" }],
  },
  {
    name: "dependency packs by pack name (case-insensitive) and the requires-source name rule",
    setup: {
      mods: [
        mod("Unit_One.pack", { dependencyPacks: ["BY_NAME.PACK", "missing.pack"] }),
        plain("by_name.pack"),
        mod("later.pack", { dependencyPacks: ["unit_one.PACK"] }),
        plain("other.pack"),
      ],
    },
    steps: [{ call: "plan", mod: "Unit_One.pack" }, { call: "produce", mod: "Unit_One.pack" }],
  },
  {
    name: "options, rigid compression off, schema path, parent pid and low priority",
    setup: {
      mods: withConsumers,
      options: { buildAtlases: true, armyScope: "culture", reportDiagnostics: true, atlasAllVmds: true },
      compressRigidModels: false,
      dbSchemaPath: "K:\\app\\schema\\schema_wh3.json.zst",
      parentProcessId: 4242,
      lowPriority: true,
    },
    steps: [...runOnce("unit_one.pack")],
  },
  {
    name: "an unreadable pack is not a consumer",
    setup: { mods: [plain("a.pack"), { ...plain("gone.pack"), unreadable: true }, mod("unit_one.pack"), plain("z.pack")] },
    steps: [...runOnce("unit_one.pack")],
  },
  {
    name: "a mod outside the load order: every enabled pack loads before it",
    setup: { mods: [plain("a.pack"), plain("b.pack")], outsideMods: [mod("unit_x.pack")] },
    steps: [{ call: "prepare", mods: ["unit_x.pack"] }, { call: "plan", mod: "unit_x.pack" }, { call: "produce", mod: "unit_x.pack" }],
  },
  {
    name: "paths with forward slashes and upper case keep the sent path but share the key",
    setup: {
      mods: [mod("Unit_One.pack", { path: "C:/WS/Unit_One.pack" }), plain("Other.pack")],
      host: { probe: { lines: [{ auto: "probe", relevant: ["Other.pack"] }] } },
    },
    steps: [{ call: "prepare" }, { call: "plan", mod: "Unit_One.pack" }, { call: "produce", mod: "Unit_One.pack" }],
  },
  {
    name: "old temp files are cleaned once before the first run",
    setup: {
      mods: [mod("unit_one.pack")],
      clock: 1_700_000_000_000,
      cacheFiles: [
        { path: "tmp/old-output.pack", text: "old", mtimeMs: 1_700_000_000_000 - 20 * 60 * 1000 },
        { path: "tmp/young-output.pack", text: "young", mtimeMs: 1_700_000_000_000 - 5 * 60 * 1000 },
      ],
    },
    steps: [{ call: "plan", mod: "unit_one.pack" }, { call: "produce", mod: "unit_one.pack" }],
  },
  {
    name: "unicode mod names and hash-sensitive characters in the host log",
    setup: {
      mods: [mod("ünï_one.pack", { path: "C:\\ws\\ünï_one.pack" }), plain("日本語.pack")],
      host: { optimize: failedRun({ stderr: "ünï stderr\n日本語" }) },
    },
    steps: [{ call: "prepare" }, { call: "plan", mod: "ünï_one.pack" }, { call: "produce", mod: "ünï_one.pack" }],
  },
  {
    name: "two mods optimized in a row: both entries stay (different sources)",
    setup: { mods: [mod("unit_one.pack"), mod("unit_two.pack")] },
    steps: [
      { call: "prepare" },
      { call: "plan", mod: "unit_one.pack" },
      { call: "plan", mod: "unit_two.pack" },
      { call: "produce", mod: "unit_one.pack" },
      { call: "produce", mod: "unit_two.pack" },
      { call: "unpinAll" },
      { call: "evict" },
    ],
  },
];
