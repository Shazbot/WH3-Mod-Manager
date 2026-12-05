/**
 * Accepted differences between today's TS native patch code and the Rust port (user decisions, 2026-12-05; plan 8, audit
 * sections 7 and 13). Same shape as `test/helpers/flowParity/acceptedDifferences.ts`.
 *
 * `normalize`: the comparison hides the difference, so TS and Rust results compare equal.
 * `expect-different`: Rust is expected to produce another result. Every affected fixture records today's TS output as its
 * golden plus the expected Rust outcome (`rustExpected` in `golden.json`), which the Rust comparison uses instead.
 */
export interface AcceptedDifference {
  id: string;
  description: string;
  /** Fixtures that record this difference (checked by the parity test; step 2 and 3 fixtures are added later). */
  fixtures: string[];
  comparison: "normalize" | "expect-different";
  /** How the comparison treats it, in words. */
  treatment: string;
}

export const acceptedDifferences: AcceptedDifference[] = [
  {
    id: "D-NP-INDEX-ERROR",
    description:
      "A missing or unreadable final pack, or an index-validation error, during native-patch indexing is reported as that pack error, not as a patch failure (`startGame` shows 'a game patch couldn't be applied' for these today).",
    fixtures: [
      "planner-index-error-missing-pack",
      "planner-index-error-not-a-pack",
      "planner-index-error-truncated-pack",
      "planner-index-error-effective-pack-missing",
    ],
    comparison: "expect-different",
    treatment:
      "TS golden: the plain `Error` the indexing code throws (stage `index`, no package identities). Expected Rust: a plain pack error, no package identities, not a `NativePatchPackageError`; the exact text comes with the S8-3 spec, so the comparison checks class and stage only. The `startGame` block itself is not driven; the user-facing message mapping is step 2/S8-3.",
  },
  {
    id: "D-NP-SOURCE-PATH",
    description:
      "A terminal contribution is keyed by the pack path the launch actually uses (staged, `data` or `modding` mapping), not the mod's original path.",
    fixtures: ["planner-source-path-differs-from-enabled-pack"],
    comparison: "expect-different",
    treatment:
      "TS golden: `sourcePackPath` is the contribution's own path and the runtime source gets priority `packs.length` (the priority is not observable in the plan; it is derived from the source rule `packs.find(path ===)?.priority ?? packs.length`, recorded in the fixture notes). Expected Rust: `sourcePackPath` and `sourcePackPaths` use the enabled pack's path, and the priority is the enabled pack's.",
  },
  {
    id: "D-NP-ORPHAN",
    description:
      "A failure while writing the run files removes the run folder it created (TS leaves it). Step 2 fixtures.",
    fixtures: ["helper-plan-files-block-size-changed", "helper-lifecycle-plan-write-files-fails-midway"],
    comparison: "expect-different",
    treatment:
      "TS golden: the folder stays. Expected Rust: the folder this call created is removed (only that exact folder; an existing run folder, EEXIST, is left alone). The lifecycle fixture records `rustExpected`; the plan-files fixture is checked by the parity test (error as TS, no folder).",
  },
  {
    id: "D-NP-LINUX-EXIT",
    description:
      "On Linux a launcher that exits before any status.json of this run fails the attempt with cancellation acknowledged after a short grace (set in S8-2).",
    fixtures: [
      "helper-lifecycle-helper-exit-before-status-protontricks",
      "helper-lifecycle-plan-empty-run-id-failed-status-protontricks",
      "helper-lifecycle-plan-linux-launcher-exits-before-any-status",
    ],
    comparison: "expect-different",
    treatment:
      "TS golden: what the harness reaches on win32 with a non-windows launcher (the fake helper is a Node process; the launch code treats the launcher kind, not the OS): the exit is ignored, the 120 s (virtual) timeout fails the attempt, cancellationAcknowledged false. Expected Rust: failed with cancellation acknowledged after a short grace. The real Linux launchers (protontricks, flatpak) and their detached-exit behaviour are not run; the 'status of this run seen, then exit' fixture (helper-lifecycle-plan-linux-launcher-exits-after-a-status) is the same on both sides.",
  },
  {
    id: "D-NP-CANCEL-RELEASED",
    description:
      "A `released` status seen during the plain-cancel acknowledgement wait is reported by TS as `started:false, cancellationAcknowledged:false`; Rust reports started.",
    fixtures: ["helper-lifecycle-helper-cancel-wait-sees-released"],
    comparison: "expect-different",
    treatment: "TS golden records the failure; expected Rust outcome is `started`.",
  },
  {
    id: "D-NP-ENGINE-TEXT",
    description:
      "Messages that come from a codec library (a Node zlib inflate error, a zstd library error, a Node RangeError text) differ. Structural texts around them are compared exactly.",
    fixtures: [
      "(every fixture whose golden holds a `failed to decode packed payload` message or an OS error text)",
      "planner-target-hash-with-target-missing",
      "decode-missing-pack-file",
      "helper-plan-files-run-folder-exists",
      "helper-ensure-existing-copy-is-directory",
    ],
    comparison: "normalize",
    treatment:
      "(1) Inside `failed to decode packed payload <path>:<name> within <max> bytes: <messages joined '; '>` each message that is not one of the structural texts of `planner.ts` becomes `<engine-text>` (see `STRUCTURAL_DECODE_MESSAGES` in normalize.ts, the complete list). The 3+3 selection of messages and their count stay exact. (2) OS errors: a Node fs error text `<CODE>: <description>, <syscall> '<path>'[ -> '<path2>']` is compared as `<CODE> <path>[ -> <path2>]`, and a text without a path as the code alone (`OS_ERROR_PATTERN` in normalize.ts, the only pattern). Examples: ENOENT for a missing target exe or pack, EEXIST for an existing run folder, EISDIR for a hash read of a directory. Both the golden and the Rust result go through both rules.",
  },
];

export const acceptedDifferenceIds = acceptedDifferences.map((difference) => difference.id);
