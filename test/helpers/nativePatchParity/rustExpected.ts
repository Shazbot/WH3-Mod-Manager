import type { NativePatchGolden } from "./fixtures";
import type { ParityInput, PlannerObservation } from "./types";

/**
 * The expected Rust outcome of fixtures that record an `expect-different` accepted difference. The golden keeps today's
 * TS result; the Rust comparison (S8-1 and later) uses `rustExpected` in its place.
 */
export const rustExpectedFor = (
  input: ParityInput,
  observation: NativePatchGolden["observation"],
): Record<string, unknown> | undefined => {
  const ids = input.acceptedDifferences ?? [];
  if (input.kind === "helper-lifecycle") {
    if (ids.includes("D-NP-ORPHAN")) {
      return {
        difference: "D-NP-ORPHAN",
        expect: {
          runFolders: "none exists after the call (the folder created before the failure is removed)",
          otherwise: "same result as TS",
        },
      };
    }
    if (ids.includes("D-NP-CANCEL-RELEASED")) {
      return {
        difference: "D-NP-CANCEL-RELEASED",
        expect: { result: { started: true }, note: "released during the plain-cancel wait is a start" },
      };
    }
    if (ids.includes("D-NP-LINUX-EXIT")) {
      return {
        difference: "D-NP-LINUX-EXIT",
        expect: {
          result: { started: false, cancellationAcknowledged: true },
          after:
            "a short grace (set in S8-2) instead of the 120 s activation timeout, when the launcher exited before any status of this run; once a status of this run was seen the exit stays ignored",
        },
      };
    }
    return undefined;
  }
  if (input.kind !== "planner") return undefined;
  if (ids.includes("D-NP-INDEX-ERROR")) {
    return {
      difference: "D-NP-INDEX-ERROR",
      expect: {
        outcome: "error",
        error: { class: "Error", stage: "index", packageIds: null, packages: null },
        message:
          "the pack error text is set in the S8-3 spec; compare class, stage and the absence of package identities only",
      },
    };
  }
  if (ids.includes("D-NP-SOURCE-PATH")) {
    const plan = JSON.parse(JSON.stringify((observation as PlannerObservation).plan)) as NonNullable<
      PlannerObservation["plan"]
    >;
    // The contribution is keyed by the pack path the launch uses: the enabled pack of the fixture.
    const enabledPath = `<TMP>/${input.packs[0].fileName}`;
    for (const item of plan.packages) {
      item.sourcePackPath = enabledPath;
      if (item.sourcePackPaths) item.sourcePackPaths = [enabledPath];
    }
    return {
      difference: "D-NP-SOURCE-PATH",
      expect: { ...observation, plan, engine: "rust" },
      runtimeSourcePriority: { ts: "packs.length", rust: "priority of the enabled pack" },
    };
  }
  return undefined;
};
