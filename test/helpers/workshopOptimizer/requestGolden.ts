/** The probe and optimize request texts, taken from the decision scenarios that exercise every request field. */

const REQUEST_SCENARIOS = [
  "batch probe for two mods, narrow keys, results, then an alias hit without a probe",
  "options, rigid compression off, schema path, parent pid and low priority",
  "dependency packs by workshop id, by name and in reverse: requests carry them and keys include them",
  "dependency packs by pack name (case-insensitive) and the requires-source name rule",
  "a single mod has no other mods: narrow key without a probe, then restored from the cache",
  "paths with forward slashes and upper case keep the sent path but share the key",
  "a mod outside the load order: every enabled pack loads before it",
  "an unreadable pack is not a consumer",
  "unicode mod names and hash-sensitive characters in the host log",
];

interface DecisionRun {
  name: string;
  expect: { hostCalls: { kind: string; args: unknown[]; lowPriority: boolean; requestText?: string }[] };
}

export const generateRequestCases = (
  decisions: unknown[],
  visual: { requests: { input: unknown; requestText: string }[] },
) => ({
  description:
    "Request JSON texts as written to the request file (JSON.stringify, no whitespace). Paths in $CACHE are placeholders; <uuid> is a random v4. `args` are the host arguments with the request file as $REQUEST.",
  optimizer: (decisions as DecisionRun[])
    .filter((run) => REQUEST_SCENARIOS.includes(run.name))
    .map((run) => ({
      scenario: run.name,
      calls: run.expect.hostCalls
        .filter((call) => call.requestText !== undefined)
        .map((call) => ({ kind: call.kind, args: call.args, lowPriority: call.lowPriority, requestText: call.requestText })),
    })),
  check: visual.requests,
});
