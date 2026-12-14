import { vi } from "vitest";

import { parseCampaignLoadTime, waitForCampaignLoadTime } from "../../../src/appControl/campaignLoadTiming";
import type { ContentSpec } from "./content";
import { START_MS, VIRTUAL_GAME_PATH, elapsed, setWorld, stats, type Scenario } from "./campaignLoadWorld";

// Virtual-clock harness for waitForCampaignLoadTime. The test file mocks listGameLogs and fs.promises.readFile
// with the functions below so the poll loop runs on fake timers with no real I/O.

const text = (s: string): ContentSpec => s;
const took = (n: string) => `[out] <1.0s>  \tWHMM: campaign load took ${n} seconds\n`;

const SCENARIOS: Scenario[] = [
  {
    id: "found-after-delay",
    note: "Log appears at 2500; the next poll at 3000 finds it.",
    sinceOffsetMs: 0,
    timeoutMs: 60_000,
    files: [{ name: "script_log_181126_1128.txt", events: [{ atMs: 2500, content: took("65.40") }] }],
  },
  {
    id: "found-on-first-poll",
    sinceOffsetMs: 0,
    timeoutMs: 60_000,
    files: [{ name: "script_log_181126_1128.txt", events: [{ atMs: 0, content: took("12.5") }] }],
  },
  {
    id: "log-older-than-since-is-ignored",
    note: "mtime 1 ms before sinceMs: skipped; the wait times out.",
    sinceOffsetMs: 1000,
    timeoutMs: 2500,
    files: [
      { name: "script_log_181126_1100.txt", events: [{ atMs: 0, content: took("10.00"), mtimeMs: START_MS + 999 }] },
    ],
  },
  {
    id: "log-exactly-at-since-is-read",
    sinceOffsetMs: 1000,
    timeoutMs: 2500,
    files: [
      { name: "script_log_181126_1100.txt", events: [{ atMs: 0, content: took("10.00"), mtimeMs: START_MS + 1000 }] },
    ],
  },
  {
    id: "timeout-after-polls",
    sinceOffsetMs: 0,
    timeoutMs: 3500,
    files: [],
  },
  {
    id: "timeout-shorter-than-poll-interval",
    note: "The delay is min(poll, remaining) so the final poll happens exactly at the deadline.",
    sinceOffsetMs: 0,
    timeoutMs: 400,
    files: [],
  },
  {
    id: "timeout-zero-polls-once",
    sinceOffsetMs: 0,
    timeoutMs: 0,
    files: [],
  },
  {
    id: "timeout-zero-still-reads-existing-result",
    sinceOffsetMs: 0,
    timeoutMs: 0,
    files: [{ name: "script_log_181126_1128.txt", events: [{ atMs: 0, content: took("7") }] }],
  },
  {
    id: "timeout-negative",
    sinceOffsetMs: 0,
    timeoutMs: -50,
    files: [],
  },
  {
    id: "game-exit-grace-from-start",
    note: "isGameRunning false from t=0: the first poll starts the grace clock, 5000 ms default grace.",
    sinceOffsetMs: 0,
    timeoutMs: 600_000,
    running: [{ fromMs: 0, running: false }],
    files: [],
  },
  {
    id: "game-exit-custom-grace-and-poll",
    sinceOffsetMs: 0,
    timeoutMs: 600_000,
    pollIntervalMs: 20,
    exitGraceMs: 60,
    running: [{ fromMs: 0, running: false }],
    files: [],
  },
  {
    id: "game-flaps-resets-exit-grace",
    note: "Stopped 1000-3500 then running again; the grace clock restarts at the next stop (7000) and fires at 12000.",
    sinceOffsetMs: 0,
    timeoutMs: 600_000,
    running: [
      { fromMs: 1000, running: false },
      { fromMs: 3500, running: true },
      { fromMs: 7000, running: false },
    ],
    files: [],
  },
  {
    id: "game-exit-wins-over-timeout-order",
    note: "Exit check runs before the deadline check: both due at the same poll reports the exit.",
    sinceOffsetMs: 0,
    timeoutMs: 5000,
    running: [{ fromMs: 0, running: false }],
    files: [],
  },
  {
    id: "result-found-even-after-game-stopped",
    sinceOffsetMs: 0,
    timeoutMs: 600_000,
    running: [{ fromMs: 0, running: false }],
    files: [{ name: "script_log_181126_1128.txt", events: [{ atMs: 3000, content: took("44.0") }] }],
  },
  {
    id: "missing-start-line",
    sinceOffsetMs: 0,
    timeoutMs: 60_000,
    files: [
      {
        name: "script_log_181126_1129.txt",
        events: [{ atMs: 0, content: text("WHMM: campaign load start time missing\n") }],
      },
    ],
  },
  {
    id: "continue-not-found-line",
    sinceOffsetMs: 0,
    timeoutMs: 60_000,
    files: [
      {
        name: "script_log_181126_1129.txt",
        events: [{ atMs: 0, content: text("WHMM: loading screen continue button not found\n") }],
      },
    ],
  },
  {
    id: "both-failure-lines-missing-start-wins",
    sinceOffsetMs: 0,
    timeoutMs: 60_000,
    files: [
      {
        name: "script_log_181126_1129.txt",
        events: [
          {
            atMs: 0,
            content: text("WHMM: loading screen continue button not found\nWHMM: campaign load start time missing\n"),
          },
        ],
      },
    ],
  },
  {
    id: "measurement-beats-failure-lines",
    sinceOffsetMs: 0,
    timeoutMs: 60_000,
    files: [
      {
        name: "script_log_181126_1129.txt",
        events: [{ atMs: 0, content: text(`WHMM: campaign load start time missing\n${took("3.5")}`) }],
      },
    ],
  },
  {
    id: "growing-file-first-result-then-later-line",
    note:
      "Poll at 3000 reads the whole file (first line only); a later measurement would be ignored because the wait already returned. " +
      "Every poll re-reads the full text.",
    sinceOffsetMs: 0,
    timeoutMs: 60_000,
    files: [
      {
        name: "script_log_181126_1128.txt",
        events: [
          { atMs: 0, content: text("starting up\n") },
          { atMs: 1500, content: { concat: [{ repeat: "filler line\n", count: 50 }] } },
          { atMs: 2200, content: { concat: [{ repeat: "filler line\n", count: 50 }, took("3.0")] } },
          { atMs: 4000, content: { concat: [{ repeat: "filler line\n", count: 50 }, took("3.0"), took("9.5")] } },
        ],
      },
    ],
    changes: [{ field: "expect.reads", decision: "D-CAMPAIGN-INCREMENTAL" }],
  },
  {
    id: "growing-file-two-results-in-one-read",
    sinceOffsetMs: 0,
    timeoutMs: 60_000,
    files: [
      {
        name: "script_log_181126_1128.txt",
        events: [{ atMs: 500, content: { concat: [took("3.0"), "mid\n", took("9.5")] } }],
      },
    ],
  },
  {
    id: "result-split-across-polls-never-matches-partial",
    note: "A half-written marker line in one poll and the whole line in the next: only the complete line matches.",
    sinceOffsetMs: 0,
    timeoutMs: 60_000,
    files: [
      {
        name: "script_log_181126_1128.txt",
        events: [
          { atMs: 0, content: text("[out] WHMM: campaign load took 12.") },
          { atMs: 1500, content: text("[out] WHMM: campaign load took 12.5 seconds\n") },
        ],
      },
    ],
  },
  {
    id: "newest-log-without-result-falls-back-to-older-log",
    note: "Logs newer than since are read newest mtime first until one parses; scriptLog names the one that did.",
    sinceOffsetMs: 0,
    timeoutMs: 60_000,
    files: [
      { name: "script_log_181126_1000.txt", events: [{ atMs: 0, content: took("20.0"), mtimeMs: START_MS + 100 }] },
      {
        name: "script_log_181126_1100.txt",
        events: [{ atMs: 0, content: text("nothing yet\n"), mtimeMs: START_MS + 900 }],
      },
    ],
  },
  {
    id: "newest-log-with-result-wins-over-older",
    sinceOffsetMs: 0,
    timeoutMs: 60_000,
    files: [
      { name: "script_log_181126_1000.txt", events: [{ atMs: 0, content: took("20.0"), mtimeMs: START_MS + 100 }] },
      { name: "script_log_181126_1100.txt", events: [{ atMs: 0, content: took("30.0"), mtimeMs: START_MS + 900 }] },
    ],
  },
  {
    id: "lua-mod-log-is-not-a-script-log",
    sinceOffsetMs: 0,
    timeoutMs: 1500,
    files: [{ name: "lua_mod_log.txt", events: [{ atMs: 0, content: took("5.0") }] }],
  },
  {
    id: "listing-error-is-swallowed-then-retried",
    note: "listGameLogs throws for polls at 0 and 1000; the poll at 2000 succeeds.",
    sinceOffsetMs: 0,
    timeoutMs: 60_000,
    listFailsBetweenMs: [0, 1500],
    files: [{ name: "script_log_181126_1128.txt", events: [{ atMs: 0, content: took("8.0") }] }],
  },
  {
    id: "read-error-aborts-the-whole-poll",
    note:
      "Newest log (read first) throws on read: the catch is outside the per-log loop, so the older parseable log is not tried " +
      "until the next poll, and the same error repeats while the newest log is unreadable.",
    sinceOffsetMs: 0,
    timeoutMs: 60_000,
    files: [
      { name: "script_log_181126_1000.txt", events: [{ atMs: 0, content: took("20.0"), mtimeMs: START_MS + 100 }] },
      {
        name: "script_log_181126_1100.txt",
        events: [{ atMs: 0, content: text("nothing\n"), mtimeMs: START_MS + 900 }],
        readFailsBetweenMs: [0, 2500],
      },
    ],
  },
  {
    id: "invalid-utf8-is-replaced-not-fatal",
    sinceOffsetMs: 0,
    timeoutMs: 60_000,
    files: [
      {
        name: "script_log_181126_1128.txt",
        events: [
          {
            atMs: 0,
            content: {
              concat: [{ base64: Buffer.from([0xff, 0xfe, 0xc3, 0x28]).toString("base64") }, "\n", took("2.25")],
            },
          },
        ],
      },
    ],
  },
  {
    id: "default-poll-and-grace",
    note: "No pollIntervalMs/exitGraceMs given: 1000 ms and 5000 ms.",
    sinceOffsetMs: 0,
    timeoutMs: 10_000,
    files: [{ name: "script_log_181126_1128.txt", events: [{ atMs: 5400, content: took("1") }] }],
  },
  {
    id: "non-finite-timeout-never-expires",
    note: "timeoutMs Infinity (a 1e999 seconds request): only a result or the game exiting ends the wait.",
    sinceOffsetMs: 0,
    timeoutMs: "Infinity",
    running: [{ fromMs: 20_000, running: false }],
    files: [],
    changes: [{ field: "timeoutMs", decision: "D-NUMERIC-EDGE" }],
  },
];

const PARSE_CASES: string[] = [
  "[out] <74.2s>    \tWHMM: campaign load took 12.50 seconds\nWHMM: campaign load took 61.25 seconds\n",
  "WHMM: campaign load took 61.25 seconds",
  "WHMM: campaign load took 0 seconds",
  "WHMM: campaign load took 0.0 seconds",
  "WHMM: campaign load took .5 seconds",
  "WHMM: campaign load took 5. seconds",
  "WHMM: campaign load took 1.2.3 seconds",
  "WHMM: campaign load took 1.2.3 seconds\nWHMM: campaign load took 7.5 seconds",
  "WHMM: campaign load took 7.5 seconds\nWHMM: campaign load took 1.2.3 seconds",
  "WHMM: campaign load took 7.5 seconds\nWHMM: campaign load took .. seconds",
  "WHMM: campaign load took ... seconds\nWHMM: campaign load start time missing",
  "WHMM: campaign load took 1e3 seconds",
  "WHMM: campaign load took -3 seconds",
  "WHMM: campaign load took  3 seconds",
  "WHMM: campaign load took 3 second",
  "WHMM: campaign load took 3 Seconds",
  "whmm: campaign load took 3 seconds",
  `WHMM: campaign load took ${"9".repeat(400)} seconds`,
  `WHMM: campaign load took ${"9".repeat(400)} seconds\nWHMM: campaign load start time missing`,
  "WHMM: campaign load start time missing",
  "WHMM: loading screen continue button not found",
  "WHMM: loading screen continue button not found\nWHMM: campaign load start time missing",
  "WHMM: campaign load start time missing\nWHMM: loading screen continue button not found",
  "WHMM: campaign load took 5 seconds\nWHMM: campaign load start time missing",
  "WHMM: pressed loading screen continue button",
  "",
  "nothing relevant\n",
  "prefix WHMM: campaign load took 8.25 seconds suffix",
  "WHMM: campaign load took 8.25 seconds\r\nWHMM: campaign load took 9.75 seconds\r\n",
];

const runScenario = async (scenario: Scenario) => {
  stats.lists = [];
  stats.reads = [];
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
  vi.setSystemTime(START_MS);
  const runningAt = (t: number) => {
    let running = true;
    for (const change of scenario.running ?? []) if (change.fromMs <= t) running = change.running;
    return running;
  };
  setWorld({ scenario, now: elapsed });
  try {
    let settled: unknown;
    let done = false;
    const promise = waitForCampaignLoadTime({
      gamePath: VIRTUAL_GAME_PATH,
      sinceMs: START_MS + scenario.sinceOffsetMs,
      timeoutMs: scenario.timeoutMs === "Infinity" ? Infinity : scenario.timeoutMs,
      isGameRunning: () => runningAt(elapsed()),
      ...(scenario.pollIntervalMs === undefined ? {} : { pollIntervalMs: scenario.pollIntervalMs }),
      ...(scenario.exitGraceMs === undefined ? {} : { exitGraceMs: scenario.exitGraceMs }),
    }).then((value) => {
      settled = value;
      done = true;
    });
    await vi.advanceTimersByTimeAsync(0);
    for (let guard = 0; !done && guard < 1_000_000; guard++) await vi.advanceTimersToNextTimerAsync();
    await promise;
    return { result: settled, elapsedMs: elapsed(), polls: stats.lists.slice(), reads: stats.reads.slice() };
  } finally {
    vi.useRealTimers();
    setWorld(undefined);
  }
};

export const buildCampaignLoadFixture = async () => {
  const scenarios = [];
  for (const scenario of SCENARIOS) scenarios.push({ ...scenario, expect: await runScenario(scenario) });
  return {
    schema: "s24-campaign-load/1",
    notes: [
      "Parse cases: text -> CampaignLoadParse (number | 'missing-start' | 'continue-not-found' | null for undefined).",
      "Scenarios run on a virtual clock starting at startMs. Files exist from their first event; sinceMs = startMs + sinceOffsetMs.",
      "expect.polls lists the elapsed ms of each listGameLogs call; expect.reads each full-file read (atMs, name, bytes).",
      "running defaults to true; timeoutMs 'Infinity' means Number.POSITIVE_INFINITY. scenario.changes lists fields that a later decision alters.",
    ],
    startMs: START_MS,
    parseCases: PARSE_CASES.map((input) => ({ input, result: parseCampaignLoadTime(input) ?? null })),
    scenarios,
  };
};
