import { bytesOf } from "../bytes";
import { encode, FAKE_TARGET, manifest, TARGET_SHA256 } from "../manifests";
import type {
  HelperEnsureInput,
  HelperInput,
  HelperInvocationInput,
  HelperLifecycleInput,
  HelperPlanFilesInput,
  HelperPlanSpec,
  HelperStep,
  MessagesInput,
  ParityFixtureBase,
} from "../types";
import { e, mf, ok, pk, RUN_ID, warn, type PackDraft } from "./plannerKit";

const out: HelperInput[] = [];
const base = (
  name: string,
  covers: string[],
  description: string,
  extra: Partial<ParityFixtureBase> = {},
): ParityFixtureBase => ({
  name: `helper-${name}`,
  description,
  covers: [...covers],
  ...extra,
});

const spec = (packs: PackDraft[], options: { runId?: string; target?: boolean } = {}): HelperPlanSpec => ({
  runId: options.runId ?? RUN_ID,
  ...(options.target === false ? {} : { target: bytesOf(FAKE_TARGET) }),
  packs: packs.map((pack, index) => ({ ...pack, priority: pack.priority ?? index })),
  enabled: packs.map((pack) => pack.id),
});
const silent = (id: string) => manifest(id, "1.0.0", { on_failure: "silent" });
const hexBlock = (id: string, hex: string, extra = {}) => ({
  id,
  size: hex.length / 2,
  alignment: 4,
  protection: "r",
  source: { hex },
  ...extra,
});

/** a (abort), w (warn), s (silent): three packages sorted by id. */
const threePackages = () =>
  spec([pk("a", [mf("a", ok("proto.a")), mf("s", silent("proto.s")), mf("w", warn("proto.w"))])]);
const abortOnly = () => spec([pk("a", [mf("a", ok("proto.a")), mf("b", ok("proto.b"))])]);
const warnOnly = () => spec([pk("a", [mf("w", warn("proto.w")), mf("x", warn("proto.x"))])]);

// ---- plan.json and payload files -------------------------------------------------------------------------------------
const planFiles = (
  name: string,
  covers: string[],
  description: string,
  planner: HelperPlanSpec,
  extra: Partial<HelperPlanFilesInput> = {},
) =>
  out.push({
    ...base(`plan-files-${name}`, ["fn:writeNativePatchLaunchFiles", ...covers], description, { windowsOnly: true }),
    kind: "helper-plan-files",
    planner,
    platform: "win32",
    gameArguments: ["used_mod_list.txt;"],
    gameWorkingDirectory: "<GAME>",
    ...extra,
  } as HelperPlanFilesInput);

planFiles(
  "basic-no-target-hash",
  ["p2.plan-json", "p2.plan-json-dropped-keys"],
  "two packages without a target hash: targetSha256 keys are dropped, signatures default to []",
  spec([
    pk("a", [
      mf(
        "a",
        ok("proto.a", {
          blocks: [
            { id: "state", size: 32, alignment: 16, protection: "rw", source: { zero: true } },
            hexBlock("code", "9090cc"),
          ],
        }),
      ),
      mf("b", ok("proto.b")),
    ]),
  ]),
  {},
);
planFiles(
  "target-hash-present",
  ["p2.plan-json", "p2.plan-json-hash"],
  "the plan and the package carry the target hash; one package lacks it",
  spec([pk("a", [mf("a", manifest("proto.a", "1.0.0", {}, 1)), mf("b", ok("proto.b"))])]),
);
planFiles(
  "manifest-mutations",
  ["p2.plan-json", "p2.plan-json-key-order", "p2.plan-json-mutations"],
  "integer-like symbol names sort first in JS key order; hashes are lower-cased, RVAs normalized, the signature scope defaulted",
  spec([
    pk("a", [
      mf(
        "a",
        manifest("proto.a", "1.0.0", {
          target: { id: "game", filename: "Warhammer3.exe", machine: "amd64", sha256: TARGET_SHA256.toUpperCase() },
          allocation_policy: {
            type: "module_window",
            module: "game",
            min_rva: "after_image",
            max_rva_exclusive: "0x080000000",
          },
          signatures: [{ id: "sigA", module: "game", pattern: "48 8B ?? 90" }],
          symbols: {
            zeta: { module: "game", rva: "0x0ABC" },
            "10": { block: "state", offset: 4 },
            alpha: { signature: "sigA", offset: -3 },
            "2": { symbol: "alpha" },
          },
          guards: [{ id: "g1", at: { module: "game", rva: "0x1000" }, expected: "4889" }],
          writes: [{ id: "w1", at: { symbol: "zeta" }, expected: "90909090", bytes: "e900000000".slice(0, 8) }],
          runtime_functions: [],
          fixups: [{ kind: "abs64", at: { block: "state", offset: 8 }, target: { symbol: "10" }, addend: -1 }],
        }),
      ),
    ]),
  ]),
);
planFiles(
  "non-ascii-and-lone-surrogate-arguments",
  ["p2.plan-json", "p2.plan-json-unicode"],
  "non-ASCII and a lone surrogate in the game arguments: raw UTF-8, lone surrogate as \\udXXX",
  spec([pk("a", [mf("a", ok("proto.a"))])]),
  {
    gameArguments: ["Ünïcode 日本語 😀.txt", "lone\ud800surrogate", 'quote"back\\slash', ""],
    gameWorkingDirectory: "K:\\Games\\Wärhammer III",
  },
);
planFiles(
  "linux-platform-wine-paths",
  ["p2.plan-json", "p2.to-helper-path"],
  "platform linux on a win32 host: paths go through toWinePath ('Z:' + the resolved path); the true Linux form (Z:\\home\\...) needs a Linux run",
  spec([pk("a", [mf("a", ok("proto.a"))])]),
  { platform: "linux", gameArguments: [] },
);
planFiles(
  "block-size-changed",
  ["p2.block-size-changed", "p2.run-folder-orphan"],
  "a prepared block whose bytes differ from its size: the error is thrown after earlier payloads were written, the folder stays",
  spec([pk("a", [mf("a", ok("proto.a", { blocks: [hexBlock("one", "01020304"), hexBlock("two", "0506")] }))])]),
  { corruptBlock: { package: 0, block: 1 } },
);
planFiles(
  "run-folder-exists",
  ["p2.run-folder-exists"],
  "the run folder already exists: mkdir (non-recursive) fails with EEXIST",
  spec([pk("a", [mf("a", ok("proto.a"))])]),
  { preexistingRunFolder: true },
);
planFiles(
  "several-packages-and-blocks",
  ["p2.plan-json", "p2.payload-names"],
  "payload files are named p<package>_b<block>.bin",
  spec([
    pk("a", [
      mf("a", ok("proto.a", { blocks: [hexBlock("one", "01"), hexBlock("two", "0203"), hexBlock("three", "040506")] })),
      mf("b", ok("proto.b", { blocks: [hexBlock("only", "ff00")] })),
    ]),
  ]),
);

// ---- invocation -----------------------------------------------------------------------------------------------------
const invocation = (name: string, covers: string[], description: string, extra: Partial<HelperInvocationInput>) =>
  out.push({
    ...base(`invocation-${name}`, ["fn:resolveNativePatchLaunchInvocation", ...covers], description, {
      windowsOnly: true,
    }),
    kind: "helper-invocation",
    platform: "win32",
    helperSource: "present",
    finder: {},
    steamId: "1142710",
    ...extra,
  } as HelperInvocationInput);
invocation("windows", ["p2.invocation"], "Windows: the copied helper with five path arguments", {});
invocation(
  "linux-native-protontricks",
  ["p2.invocation"],
  "Linux with protontricks-launch on PATH: the finder is asked once; only the five file arguments are Wine paths",
  { platform: "linux", finder: { "protontricks-launch": "/usr/bin/protontricks-launch" } },
);
invocation("linux-native-preferred-over-flatpak", ["p2.invocation"], "both found: flatpak is never looked up", {
  platform: "linux",
  finder: { "protontricks-launch": "/usr/bin/protontricks-launch", flatpak: "/usr/bin/flatpak" },
});
invocation(
  "linux-flatpak-probe-ok",
  ["p2.invocation"],
  "flatpak with the protontricks app installed (the probe succeeds)",
  { platform: "linux", finder: { flatpak: "/usr/bin/flatpak" }, flatpakProbe: "ok" },
);
invocation(
  "linux-flatpak-probe-fails",
  ["p2.invocation"],
  "flatpak found but the probe throws: the same text as no protontricks",
  { platform: "linux", finder: { flatpak: "/usr/bin/flatpak" }, flatpakProbe: "throws" },
);
invocation("linux-nothing-found", ["p2.invocation"], "neither protontricks-launch nor flatpak", { platform: "linux" });
invocation("unsupported-platform-darwin", ["p2.invocation"], "macOS is refused before the helper is copied", {
  platform: "darwin",
  helperSource: "missing",
});
invocation("unsupported-platform-freebsd", ["p2.invocation"], "another unsupported platform name", {
  platform: "freebsd",
});
invocation("windows-helper-missing", ["p2.invocation", "p2.ensure-helper"], "the helper source is missing", {
  helperSource: "missing",
});
invocation(
  "linux-helper-missing-before-finder",
  ["p2.invocation", "p2.ensure-helper"],
  "the helper copy happens before the finder runs",
  { platform: "linux", helperSource: "missing", finder: { "protontricks-launch": "/usr/bin/protontricks-launch" } },
);

// ---- ensureHelperInAppData ------------------------------------------------------------------------------------------
const ensure = (name: string, description: string, extra: Partial<HelperEnsureInput>) =>
  out.push({
    ...base(`ensure-${name}`, ["fn:ensureHelperInAppData", "p2.ensure-helper"], description, { windowsOnly: true }),
    kind: "helper-ensure",
    existing: "none",
    source: "present",
    ...extra,
  } as HelperEnsureInput);
ensure("missing-source", "the source file does not exist", { source: "missing" });
ensure("source-is-directory", "the source is a directory", { source: "directory" });
ensure("first-copy", "no copy yet: the file is copied", {});
ensure("identical-no-copy", "an identical copy exists: nothing is written and its mtime is unchanged", {
  existing: "identical",
});
ensure("different-overwritten", "a different copy is overwritten", { existing: "different" });
ensure("existing-copy-is-directory", "the copy path is a directory: the hash read fails with an OS error", {
  existing: "directory",
});

// ---- lifecycle -------------------------------------------------------------------------------------------------------
const status = (
  state: Extract<HelperStep, { op: "status" }>["state"],
  extra: Partial<Extract<HelperStep, { op: "status" }>> = {},
): HelperStep => ({ op: "status", state, ...extra });
const wait = (file: "release" | "cancel" | "decision"): HelperStep => ({ op: "waitFor", file });
const FULL: HelperStep[] = [
  status("activated"),
  wait("release"),
  status("release_ready"),
  wait("decision"),
  status("released"),
];

const helperCase = (
  name: string,
  covers: string[],
  description: string,
  steps: HelperStep[],
  extra: Partial<HelperLifecycleInput> = {},
) =>
  out.push({
    ...base(`lifecycle-helper-${name}`, ["fn:launchNativePatchHelper", ...covers], description, { windowsOnly: true }),
    kind: "helper-lifecycle",
    driver: "helper",
    planner: abortOnly(),
    platform: "win32",
    attempts: [steps],
    timeoutMs: 4000,
    timeScale: 20,
    ...extra,
  } as HelperLifecycleInput);
const planCase = (
  name: string,
  covers: string[],
  description: string,
  planner: HelperPlanSpec,
  attempts: HelperStep[][],
  extra: Partial<HelperLifecycleInput> = {},
) =>
  out.push({
    ...base(`lifecycle-plan-${name}`, ["fn:launchNativePatchPlan", ...covers], description, { windowsOnly: true }),
    kind: "helper-lifecycle",
    driver: "plan",
    planner,
    platform: "win32",
    attempts,
    timeScale: 20,
    ...extra,
  } as HelperLifecycleInput);

// 1
helperCase(
  "activated-released",
  ["p2.life.1"],
  "activated, release_ready, released: started; the release signal holds '<runId>\\n' and the decision is release",
  FULL,
);
planCase(
  "started-first-attempt",
  ["p2.life.1", "p2.life.cleanup"],
  "scenario 1 through the retry loop: started, the run folder is removed right after",
  abortOnly(),
  [FULL],
);
// 2
planCase(
  "warn-failure-retried-new-folder",
  ["p2.life.2", "p2.retry.second-attempt"],
  "a failure before activation naming a warn package: it is skipped, a second attempt in a new run folder starts",
  threePackages(),
  [[status("failed", { message: "allocation failed", failedPackageIds: ["proto.w"], retryable: true })], FULL],
);
planCase(
  "two-skips-then-started",
  ["p2.life.2", "p2.retry.second-attempt"],
  "the warn package, then the silent one, are skipped in separate attempts",
  threePackages(),
  [
    [status("failed", { message: "first", failedPackageIds: ["proto.w"] })],
    [status("failed", { message: "second", failedPackageIds: ["proto.s"] })],
    FULL,
  ],
);
// 3
planCase(
  "empty-failed-ids-abort-only",
  ["p2.life.3"],
  "failed with no package ids (all implicated), only abort packages: the launch fails, acknowledged",
  abortOnly(),
  [[status("failed", { message: "everything failed", failedPackageIds: [] })]],
);
planCase(
  "empty-failed-ids-mixed-skips-optional",
  ["p2.life.3", "p2.retry.second-attempt"],
  "failed with no package ids and a mix: the warn and silent packages are skipped, the abort package retried",
  threePackages(),
  [[status("failed", { message: "all", failedPackageIds: [] })], FULL],
);
// 4
planCase(
  "not-retryable",
  ["p2.life.4"],
  "retryable false: failed without a retry, even for a warn package",
  threePackages(),
  [
    [
      status("failed", {
        message: "another helper owns this session",
        failedPackageIds: ["proto.w"],
        retryable: false,
      }),
    ],
  ],
);
// 5
planCase(
  "termination-unconfirmed",
  ["p2.life.5", "p2.life.folder-kept"],
  "terminationConfirmed false: unacknowledged, the run folder is kept",
  threePackages(),
  [[status("failed", { message: "game still running", failedPackageIds: ["proto.w"], terminationConfirmed: false })]],
);
helperCase(
  "failed-before-activation",
  ["p2.life.5"],
  "the helper fails before activation: message, ids and retryable are returned",
  [status("failed", { message: "boom", failedPackageIds: ["proto.a"], retryable: true })],
);
helperCase(
  "failed-termination-unconfirmed",
  ["p2.life.5"],
  "failed with terminationConfirmed false: not acknowledged",
  [status("failed", { message: "alive", terminationConfirmed: false })],
);
helperCase("failed-without-message", ["p2.life.5"], "failed with an empty message: the default text", [
  status("failed"),
]);
helperCase("failed-while-releasing", ["p2.life.5"], "the helper fails after the release signal", [
  status("activated"),
  wait("release"),
  status("failed", { message: "release blocked", failedPackageIds: ["proto.b"] }),
]);
// 6
helperCase(
  "timeout-then-cancel-acknowledged",
  ["p2.life.6"],
  "no activation before the timeout: the cancel signal and decision are written, the helper answers failed, acknowledged",
  [
    status("starting"),
    wait("cancel"),
    status("failed", { message: "cancelled by manager", terminationConfirmed: true }),
  ],
);
planCase(
  "timeout-at-plan-level",
  ["p2.life.6", "p2.retry.second-attempt"],
  "the 120 s activation timeout through the retry loop: abort package fails, acknowledged, both optional ones skipped first",
  threePackages(),
  [
    [
      status("starting"),
      wait("cancel"),
      status("failed", { message: "cancelled", failedPackageIds: [], terminationConfirmed: true }),
    ],
  ],
);
// 7
helperCase(
  "timeout-no-response-child-running",
  ["p2.life.7"],
  "no activation and no answer to the cancel: after the 12 s wait cancellation is not acknowledged (the child is still running)",
  [status("starting"), { op: "hang" }],
  { timeoutMs: 2000 },
);
helperCase(
  "timeout-no-response-child-exited-windows",
  ["p2.life.7", "p2.life.10"],
  "the windows launcher exits without a status: the exit ends the activation wait and counts as acknowledged",
  [{ op: "exit", code: 3 }],
);
helperCase(
  "exit-before-status-protontricks",
  ["p2.life.7", "p2.life.linux-exit"],
  "a non-windows launcher exiting early is ignored: TS waits out the timeout and reports not acknowledged",
  [{ op: "exit", code: 3 }],
  {
    launcher: "protontricks",
    timeoutMs: 3000,
    acceptedDifferences: ["D-NP-LINUX-EXIT"],
  } as Partial<HelperLifecycleInput>,
);
// 8
helperCase(
  "committed-release-never-acknowledged",
  ["p2.life.8"],
  "the release decision was written, the helper never answers released: the not-acknowledged text",
  [status("activated"), wait("release"), status("release_ready"), wait("decision"), { op: "hang" }],
);
helperCase(
  "committed-release-acknowledged-late",
  ["p2.life.8"],
  "the release decision was written and released appears during the cancel wait: started",
  [
    status("activated"),
    wait("release"),
    status("release_ready"),
    wait("decision"),
    { op: "sleep", ms: 1000 },
    status("released"),
  ],
);
// 9
helperCase(
  "cancel-wait-sees-released",
  ["p2.life.9", "p2.life.cancel-released"],
  "D-NP-CANCEL-RELEASED: released appears during the plain-cancel acknowledgement wait: TS reports started:false, cancellationAcknowledged:false",
  [status("activated"), wait("release"), wait("cancel"), status("released"), { op: "hang" }],
  { acceptedDifferences: ["D-NP-CANCEL-RELEASED"] } as Partial<HelperLifecycleInput>,
);
// 10
helperCase(
  "other-run-status-ignored",
  ["p2.life.10"],
  "a status with another runId is ignored until the timeout",
  [status("activated", { runId: "other" }), { op: "hang" }],
  { timeoutMs: 2000 },
);
helperCase("other-run-status-then-own", ["p2.life.10"], "an ignored foreign status, then the real sequence", [
  status("activated", { runId: "other" }),
  ...FULL,
]);
helperCase(
  "empty-run-id-failed-status-windows",
  ["p2.life.10"],
  "the helper's early failed status has an empty runId: ignored; the windows child exit is reported",
  [status("failed", { runId: "empty", message: "invalid plan" }), { op: "exit", code: 1 }],
);
planCase(
  "empty-run-id-failed-status-protontricks",
  ["p2.life.10", "p2.life.linux-exit"],
  "the same through a non-windows launcher: the exit is ignored and the 120 s timeout applies (D-NP-LINUX-EXIT: Rust fails after a short grace)",
  abortOnly(),
  [[status("failed", { runId: "empty", message: "invalid plan" }), { op: "exit", code: 1 }]],
  { platform: "linux", acceptedDifferences: ["D-NP-LINUX-EXIT"] } as Partial<HelperLifecycleInput>,
);
helperCase("spawn-throws", ["p2.life.spawn-error"], "a synchronous spawn failure is acknowledged", [], {
  spawnThrows: true,
});
// 11
planCase("all-skipped-unpatched", ["p2.life.11"], "every package fails and is optional: unpatched", warnOnly(), [
  [status("failed", { message: "none works", failedPackageIds: [] })],
]);
planCase(
  "one-warn-skipped-leaves-unpatched",
  ["p2.life.11"],
  "a single warn package skipped",
  spec([pk("a", [mf("w", warn("proto.w"))])]),
  [[status("failed", { message: "w failed", failedPackageIds: ["proto.w"] })]],
);
// 12
planCase(
  "write-files-fails-midway",
  ["p2.life.12", "p2.run-folder-orphan"],
  "D-NP-ORPHAN: writing the run files fails part-way: TS leaves the run folder (no helper is spawned)",
  spec([pk("a", [mf("a", ok("proto.a", { blocks: [hexBlock("one", "01020304"), hexBlock("two", "0506")] }))])]),
  [FULL],
  { corruptBlock: { package: 0, block: 1 }, acceptedDifferences: ["D-NP-ORPHAN"] } as Partial<HelperLifecycleInput>,
);
// 13
planCase(
  "helper-missing-warn-and-abort",
  ["p2.life.13"],
  "audit 13 #7: a missing helper skips the optional packages one attempt at a time, then fails for the abort package",
  threePackages(),
  [FULL],
  { helperMissing: true },
);
planCase(
  "helper-missing-warn-only",
  ["p2.life.13"],
  "a missing helper with only warn packages: they are skipped and the game starts unpatched",
  warnOnly(),
  [FULL],
  { helperMissing: true },
);
planCase(
  "helper-missing-abort-only",
  ["p2.life.13"],
  "a missing helper with abort packages fails the launch",
  abortOnly(),
  [FULL],
  { helperMissing: true },
);
// linux launcher through the plan loop
planCase(
  "linux-launcher-started",
  ["p2.life.1", "p2.invocation"],
  "platform linux (Wine paths, protontricks launcher on a win32 host): the normal sequence still starts",
  abortOnly(),
  [FULL],
  { platform: "linux" },
);
planCase(
  "linux-launcher-exits-before-any-status",
  ["p2.life.linux-exit"],
  "D-NP-LINUX-EXIT: the launcher exits at once and writes no status: TS waits 120 s (virtual) and reports not acknowledged; Rust fails the attempt acknowledged after a short grace",
  abortOnly(),
  [[{ op: "exit", code: 1 }]],
  { platform: "linux", acceptedDifferences: ["D-NP-LINUX-EXIT"] } as Partial<HelperLifecycleInput>,
);
planCase(
  "linux-launcher-exits-after-a-status",
  ["p2.life.linux-exit"],
  "once a status of this run was seen, the exit stays ignored (TS and Rust alike)",
  abortOnly(),
  [[status("starting"), { op: "exit", code: 1 }]],
  { platform: "linux" },
);
planCase(
  "three-attempts-third-started",
  ["p2.retry.second-attempt", "p2.life.2"],
  "a retry chain across new run folders attempt-0001..0003",
  threePackages(),
  [
    [status("failed", { message: "one", failedPackageIds: ["proto.w"] })],
    [status("failed", { message: "two", failedPackageIds: ["proto.s"] })],
    FULL,
  ],
);
planCase(
  "abort-failure-after-skips",
  ["p2.life.3", "p2.retry.second-attempt"],
  "after the optional packages are skipped, the abort package fails with no ids: the failure lists it",
  threePackages(),
  [
    [status("failed", { message: "w", failedPackageIds: ["proto.w"] })],
    [status("failed", { message: "all", failedPackageIds: [] })],
  ],
);

// ---- messages --------------------------------------------------------------------------------------------------------
const identity = (packageId: string, extra: Record<string, string> = {}) => ({ packageId, ...extra });
out.push({
  ...base(
    "messages-table",
    ["fn:nativePatchUserMessage", "p2.messages"],
    "nativePatchUserMessage for every outcome with 0, 1, 2 and 3 names, trimmed and basename fallbacks, duplicates and curly quotes; reportNativePatchSkip texts",
  ),
  kind: "helper-messages",
  userMessages: (["skipped", "stopped", "unknown"] as const).flatMap((outcome) => [
    { outcome, packages: [] },
    { outcome, packages: [identity("a", { sourceModName: "Alpha" })] },
    { outcome, packages: [identity("a", { sourceModName: "Alpha" }), identity("b", { sourceModName: "Beta" })] },
    {
      outcome,
      packages: [
        identity("a", { sourceModName: "Alpha" }),
        identity("b", { sourceModName: "Beta" }),
        identity("c", { sourceModName: "Gamma" }),
      ],
    },
    { outcome, packages: [identity("a", { sourceModName: "Alpha" }), identity("b", { sourceModName: "Alpha" })] },
    { outcome, packages: [identity("a", { sourceModName: "  Padded  " })] },
    { outcome, packages: [identity("a", { sourceModName: "   ", sourcePackPath: "C:\\mods\\folder\\file.pack" })] },
    { outcome, packages: [identity("a", { sourcePackPath: "/home/user/mods/linux.pack" })] },
    { outcome, packages: [identity("a", { sourcePackPath: "trailing\\", packageName: " Named " })] },
    { outcome, packages: [identity("a", { packageName: " Only A Name " })] },
    { outcome, packages: [identity("a")] },
    { outcome, packages: [identity("a", { sourceModName: "\u201cQuoted\u201d \u2018x\u2019" })] },
  ]),
  skipNotices: [
    { packageId: "pkg.a", sourceModName: "Alpha", sourcePackPath: "C:\\a.pack", policy: "warn", message: "it broke" },
    { packageId: "pkg.b", sourcePackPath: "C:\\b.pack", policy: "warn", message: "no mod name" },
    { packageId: "pkg.c", policy: "silent", message: "nothing known" },
    { packageId: "pkg.d", sourceModName: "", sourcePackPath: "", policy: "warn", message: "" },
  ],
} as MessagesInput);

export const protocolFixtures = (): HelperInput[] => out;
