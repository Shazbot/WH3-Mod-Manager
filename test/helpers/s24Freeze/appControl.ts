import * as fs from "node:fs";
import * as nodePath from "node:path";
import * as os from "node:os";
import { vi } from "vitest";

import appData from "../../../src/appData";
import { beginGameLaunch } from "../../../src/appControl/launchOutcome";
import { appControlEndpoint, appControlPipeName } from "../../../src/appControl/endpoint";
import { startAppControlServer } from "../../../src/appControl/server";
import { APP_CONTROL_INFO_FILE_NAME, APP_CONTROL_PROTOCOL_VERSION } from "../../../src/appControl/protocol";
import { FakeSocket, W, type ListenPlan } from "./appControlWorld";
import { makeTempRoot, materialize, normalizeRoot, removeTempRoot, type ContentSpec } from "./common";

export const START_MS = 1_800_000_000_000;
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;

// ---------------------------------------------------------------------------------------------------------------------
// Case model
// ---------------------------------------------------------------------------------------------------------------------

interface ReplySpec {
  /** The response object the renderer sends back (id is added); null sends null. */
  response?: Record<string, unknown> | null;
  delayMs?: number;
  /** The renderer never answers. */
  never?: boolean;
  /** echo (default) answers with the forwarded id; unknown uses a different id; none omits it. */
  idMode?: "echo" | "unknown" | "none";
  /** Extra identical answers sent right after the first. */
  duplicates?: number;
}
type LaunchOutcomeSpec = { delayMs: number; started: boolean; message?: string } | "never" | "no-begin";

interface FlowCase {
  id: string;
  note?: string;
  clock?: "virtual" | "real";
  horizonMs?: number;
  /** Real-clock cases: wait until this many writes arrive (max 3 s). */
  expectWrites?: number;
  state?: {
    ready?: boolean;
    controlEnabled?: boolean;
    game?: string;
    isGameRunning?: boolean;
    enabledModCount?: number;
    gamePath?: string | null;
  };
  window?: "present" | "missing" | "destroyed" | "otherId";
  process?: {
    alive?: boolean;
    terminate?: "exits" | "ignored" | "throws" | "throws-sync";
    exitDelayMs?: number;
    noticeDelayMs?: number | null;
    findFails?: string;
    afterGameExit?: "ok" | "throws" | "throws-string";
    afterGameExitDelayMs?: number;
  };
  renderer?: {
    default?: ReplySpec;
    byMethod?: Record<string, ReplySpec>;
    validateOnly?: ReplySpec;
    launchOutcome?: LaunchOutcomeSpec;
  };
  campaign?: { delayMs?: number; result?: unknown; throws?: string };
  events: Ev[];
  changes?: Array<{ field: string; decision: string }>;
}

type EvBase = { atMs: number; conn?: number };
type Ev = EvBase &
  (
    | { op: "send"; chunk: ContentSpec }
    | { op: "destroy" }
    | { op: "socketError" }
    | { op: "ready"; senderId?: number }
    | { op: "nav"; senderId?: number; details: { isMainFrame: boolean; isSameDocument: boolean } }
    | { op: "gone"; senderId?: number }
    | { op: "senderDestroyed"; senderId?: number }
    | { op: "window"; mode: "present" | "missing" | "destroyed" | "otherId" }
    | { op: "state"; patch: NonNullable<FlowCase["state"]> }
    | { op: "alive"; alive: boolean }
    | { op: "beginLaunch" }
  );

const line = (value: unknown) => `${JSON.stringify(value)}\n`;
const rq = (method: string, params?: unknown, id = "r1") =>
  line({ v: 1, id, method, ...(params === undefined ? {} : { params }) });
const send = (atMs: number, chunk: ContentSpec, conn?: number): Ev => ({
  atMs,
  op: "send",
  chunk,
  ...(conn ? { conn } : {}),
});
const sendReq = (atMs: number, method: string, params?: unknown, id = "r1", conn?: number): Ev =>
  send(atMs, rq(method, params, id), conn);

const OK_LIST = { response: { v: 1, ok: true, result: { game: "wh3", enabledMods: ["a.pack", "b.pack"], mods: [] } } };
const OK_LAUNCH = {
  response: { v: 1, ok: true, result: { game: "wh3", temporary: false, enabledMods: ["a.pack"], warnings: ["w1"] } },
};
const ERR = (code: string, message: string, details?: unknown) => ({
  response: { v: 1, ok: false, error: { code, message, ...(details === undefined ? {} : { details }) } },
});

const KB = 1024;
const MAX_LINE_BYTES = 1024 * KB;
const STATUS_LINE = line({ v: 1, id: "1", method: "status" });

const flowCases = (): FlowCase[] => [
  // ---- framing ------------------------------------------------------------------------------------------------------
  { id: "frame-invalid-json", events: [send(0, "not json\n")] },
  { id: "frame-blank-and-whitespace-lines-ignored", events: [send(0, "\n   \r\n\t\n"), send(1, STATUS_LINE)] },
  { id: "frame-crlf-terminated-request", events: [send(0, `{"v":1,"id":"c","method":"status"}\r\n`)] },
  {
    id: "frame-request-split-across-chunks",
    events: [send(0, '{"v":1,"id":"s","meth'), send(5, 'od":"status"}'), send(10, "\n")],
  },
  {
    id: "frame-two-requests-one-chunk",
    events: [send(0, `${line({ v: 1, id: "a", method: "status" })}${line({ v: 1, id: "b", method: "status" })}`)],
  },
  {
    id: "frame-no-trailing-newline-never-answers",
    horizonMs: 5000,
    events: [send(0, '{"v":1,"id":"x","method":"status"}')],
  },
  {
    id: "frame-invalid-json-then-valid-in-one-chunk",
    events: [send(0, `{oops\n${line({ v: 1, id: "ok", method: "status" })}`)],
  },
  {
    id: "frame-request-surrounded-by-spaces",
    events: [send(0, `   {"v":1,"id":"sp","method":"status"}   \n`)],
  },
  { id: "frame-unicode-id-echoed", events: [sendReq(0, "status", undefined, "id-é-\u2603-\ud83d\ude00")] },
  {
    id: "frame-bad-versions",
    events: [
      send(0, line({ v: 2, id: "v2", method: "status" })),
      send(1, line({ id: "vmissing", method: "status" })),
      send(2, line({ v: "1", id: "vstring", method: "status" })),
      send(3, line({ v: null, id: "vnull", method: "status" })),
      send(4, line({ v: 1.5, id: "vfloat", method: "status" })),
      send(5, line({ v: 0, id: "vzero", method: "status" })),
      send(6, line({ v: 2, method: "status" })),
    ],
  },
  {
    id: "frame-non-object-requests",
    note: "A parsed value that is not an object reaches handleRequest; null/number/array/string all fail the version check.",
    events: [
      send(0, "null\n"),
      send(1, "5\n"),
      send(2, '"text"\n'),
      send(3, "[]\n"),
      send(4, "true\n"),
      send(5, "{}\n"),
    ],
  },
  {
    id: "frame-non-string-ids",
    events: [
      send(0, line({ v: 1, id: 7, method: "status" })),
      send(1, line({ v: 1, id: null, method: "status" })),
      send(2, line({ v: 1, method: "status" })),
      send(3, line({ v: 1, id: ["a"], method: "status" })),
      send(4, line({ v: 1, id: "", method: "status" })),
    ],
  },
  {
    id: "frame-unknown-methods",
    events: [
      sendReq(0, "bogus"),
      send(1, line({ v: 1, id: "nm" })),
      send(2, line({ v: 1, id: "nm2", method: 5 })),
      sendReq(3, "Status", undefined, "case"),
      sendReq(4, "constructor", undefined, "ctor"),
      send(5, line({ v: 1, id: "nm3", method: null })),
      send(6, line({ v: 1, id: "nm4", method: "" })),
      send(7, line({ v: 1, id: "nm5", method: ["status"] })),
    ],
  },
  {
    id: "frame-oversize-single-chunk-destroys",
    note: "The whole accumulated buffer is measured in bytes after each chunk; over 1 MiB the socket is destroyed with no reply.",
    events: [send(0, { repeat: "a", count: MAX_LINE_BYTES + 1 })],
  },
  {
    id: "frame-exactly-max-bytes-including-newline-survives",
    events: [send(0, { repeat: "a", count: MAX_LINE_BYTES - 1 }), send(1, "\n"), send(2, STATUS_LINE)],
    note: "A buffer of exactly 1 MiB is not over the limit; the newline completes a line that is invalid JSON (error reply).",
  },
  {
    id: "frame-exactly-max-bytes-then-one-more-byte-destroys",
    events: [send(0, { repeat: "a", count: MAX_LINE_BYTES }), send(1, "b"), send(2, STATUS_LINE)],
  },
  {
    id: "frame-oversize-pipelined-small-requests",
    note: "A single chunk of many complete small requests is measured whole before being split: rejected, none answered.",
    events: [send(0, { repeat: STATUS_LINE, count: 30000 })],
  },
  {
    id: "frame-oversize-counts-bytes-not-chars",
    note: "Two chunks of 300000 two-byte characters (600000 bytes each) pass as characters (600000) but not as bytes.",
    events: [send(0, { repeat: "é", count: 300000 }), send(1, { repeat: "é", count: 300000 })],
  },
  {
    id: "frame-many-small-chunks-under-limit",
    events: [
      send(0, { repeat: "x", count: 500 * KB }),
      send(1, "\n"),
      send(2, { repeat: "x", count: 100 * KB }),
      send(3, "\n"),
      send(4, STATUS_LINE),
    ],
  },
  {
    id: "frame-socket-error-event-ignored",
    events: [{ atMs: 0, op: "socketError" }, send(1, STATUS_LINE)],
  },
  {
    id: "frame-socket-closed-before-reply-skips-write",
    renderer: { default: { ...OK_LIST, delayMs: 100 } },
    events: [sendReq(0, "listMods"), { atMs: 50, op: "destroy" }],
  },
  {
    id: "frame-two-connections-independent",
    renderer: { default: { ...OK_LIST, delayMs: 20 } },
    events: [
      sendReq(0, "listMods", undefined, "c0", 0),
      sendReq(5, "listPresets", undefined, "c1", 1),
      sendReq(30, "status", undefined, "s", 1),
    ],
  },

  // ---- status -------------------------------------------------------------------------------------------------------
  { id: "status-default", events: [sendReq(0, "status", undefined, "st")] },
  {
    id: "status-ignores-params",
    events: [sendReq(0, "status", { anything: [1, 2] }, "st")],
  },
  {
    id: "status-not-ready-and-disabled-still-answers",
    state: { ready: false, controlEnabled: false, game: "wh2", isGameRunning: true, enabledModCount: 3 },
    events: [sendReq(0, "status", undefined, "st")],
  },
  {
    id: "status-reflects-state-changes",
    state: { game: "wh3", enabledModCount: 2 },
    events: [
      sendReq(0, "status", undefined, "s0"),
      { atMs: 1, op: "state", patch: { game: "threeKingdoms", isGameRunning: true, enabledModCount: 40 } },
      sendReq(2, "status", undefined, "s1"),
    ],
  },
  {
    id: "status-launch-in-progress-from-outcome-flag",
    events: [
      sendReq(0, "status", undefined, "before"),
      { atMs: 1, op: "beginLaunch" },
      sendReq(2, "status", undefined, "during"),
    ],
  },
  {
    id: "status-launch-in-progress-while-request-busy",
    note: "launchInProgress is the OR of the outcome flag and the busy flag; here the flag is set by the forwarded launch and the busy flag by the request.",
    renderer: { launchOutcome: { delayMs: 500, started: true } },
    events: [
      sendReq(0, "launch", {}, "L"),
      sendReq(100, "status", undefined, "mid"),
      sendReq(600, "status", undefined, "after"),
    ],
  },

  // ---- gates --------------------------------------------------------------------------------------------------------
  {
    id: "gate-disabled-for-every-forwarded-method",
    state: { controlEnabled: false },
    events: ["listMods", "listPresets", "setMods", "launch", "stopGame"].map((method, index) =>
      sendReq(index, method, {}, method),
    ),
  },
  {
    id: "gate-disabled-wins-over-not-ready",
    state: { controlEnabled: false, ready: false },
    events: [sendReq(0, "listMods", undefined, "a")],
  },
  {
    id: "gate-not-ready-before-renderer-reports",
    state: { ready: false },
    events: ["listMods", "listPresets", "setMods", "launch", "stopGame"].map((method, index) =>
      sendReq(index, method, {}, method),
    ),
  },
  { id: "gate-not-ready-window-missing", window: "missing", events: [sendReq(0, "listMods", undefined, "a")] },
  { id: "gate-not-ready-window-destroyed", window: "destroyed", events: [sendReq(0, "listMods", undefined, "a")] },
  { id: "gate-not-ready-other-web-contents", window: "otherId", events: [sendReq(0, "listMods", undefined, "a")] },
  {
    id: "gate-ready-survives-same-document-navigation",
    events: [
      { atMs: 0, op: "nav", details: { isMainFrame: true, isSameDocument: true } },
      sendReq(1, "status", undefined, "a"),
      { atMs: 2, op: "nav", details: { isMainFrame: false, isSameDocument: false } },
      sendReq(3, "status", undefined, "b"),
    ],
  },
  {
    id: "gate-ready-reset-by-main-frame-navigation-then-restored",
    events: [
      { atMs: 0, op: "nav", details: { isMainFrame: true, isSameDocument: false } },
      sendReq(1, "status", undefined, "reset"),
      sendReq(2, "listMods", undefined, "blocked"),
      { atMs: 3, op: "ready" },
      sendReq(4, "status", undefined, "back"),
    ],
    renderer: { default: OK_LIST },
  },
  {
    id: "gate-ready-reset-by-render-process-gone",
    events: [
      { atMs: 0, op: "gone" },
      sendReq(1, "status", undefined, "a"),
      { atMs: 2, op: "ready" },
      sendReq(3, "status", undefined, "b"),
    ],
  },
  {
    id: "gate-ready-reset-by-sender-destroyed",
    events: [{ atMs: 0, op: "senderDestroyed" }, sendReq(1, "status", undefined, "a")],
  },
  {
    id: "gate-second-sender-ready-moves-ready-id",
    note: "readyWebContentsId follows the latest sender; the window is id 1, so a ready from sender 2 makes ready false until sender 1 reports again.",
    events: [
      { atMs: 0, op: "ready", senderId: 2 },
      sendReq(1, "status", undefined, "a"),
      { atMs: 2, op: "ready", senderId: 1 },
      sendReq(3, "status", undefined, "b"),
      { atMs: 4, op: "gone", senderId: 2 },
      sendReq(5, "status", undefined, "c"),
    ],
  },

  // ---- forwarding ---------------------------------------------------------------------------------------------------
  {
    id: "forward-list-mods-passthrough",
    renderer: { default: OK_LIST },
    events: [
      sendReq(0, "listMods", { filter: "x" }, "lm"),
      sendReq(1, "listPresets", undefined, "lp"),
      sendReq(2, "setMods", { only: ["a"], dryRun: true }, "sm"),
    ],
  },
  {
    id: "forward-setmods-params-shapes",
    renderer: { default: OK_LIST },
    events: [
      sendReq(0, "setMods", null, "n"),
      sendReq(1, "setMods", [1, 2], "arr"),
      sendReq(2, "setMods", "str", "s"),
      sendReq(3, "setMods", {}, "o"),
    ],
  },
  {
    id: "forward-renderer-error-passthrough",
    renderer: { default: ERR("VALIDATION", "Could not match every mod", { unmatched: ["typo"] }) },
    events: [sendReq(0, "setMods", { only: ["typo"] }, "e")],
  },
  {
    id: "forward-renderer-version-and-extra-fields-kept",
    note: "The server replaces only id; the renderer's v and any extra fields pass through.",
    renderer: { default: { response: { v: 7, ok: true, result: { x: 1 }, extra: "kept" } } },
    events: [sendReq(0, "listMods", undefined, "p")],
  },
  {
    id: "forward-renderer-silent-times-out-after-30s",
    renderer: { default: { never: true } },
    events: [sendReq(0, "listMods", undefined, "slow")],
  },
  {
    id: "forward-late-reply-after-timeout-ignored",
    renderer: { default: { ...OK_LIST, delayMs: 31_000 } },
    events: [sendReq(0, "listMods", undefined, "late")],
  },
  {
    id: "forward-reply-just-before-timeout",
    renderer: { default: { ...OK_LIST, delayMs: 29_999 } },
    events: [sendReq(0, "listMods", undefined, "edge")],
  },
  {
    id: "forward-unknown-and-missing-ids-ignored",
    note: "A reply with another id, no id, or a null body never matches; the request then times out.",
    renderer: {
      byMethod: {
        listMods: { ...OK_LIST, idMode: "unknown" },
        listPresets: { ...OK_LIST, idMode: "none" },
        setMods: { response: null },
      },
    },
    events: [
      sendReq(0, "listMods", undefined, "u"),
      sendReq(1, "listPresets", undefined, "n"),
      sendReq(2, "setMods", undefined, "z"),
    ],
  },
  {
    id: "forward-duplicate-replies-answer-once",
    renderer: { default: { ...OK_LIST, duplicates: 2 } },
    events: [sendReq(0, "listMods", undefined, "d")],
  },
  {
    id: "forward-out-of-order-replies",
    renderer: {
      byMethod: {
        listMods: { ...OK_LIST, delayMs: 200 },
        listPresets: { response: { v: 1, ok: true, result: { presets: [] } }, delayMs: 50 },
      },
    },
    events: [sendReq(0, "listMods", undefined, "first"), sendReq(1, "listPresets", undefined, "second")],
  },
  {
    id: "forward-does-not-take-the-busy-flag",
    note: "Mod-list requests run alongside a pending game request.",
    renderer: { default: OK_LIST, launchOutcome: { delayMs: 300, started: true } },
    events: [sendReq(0, "launch", {}, "L"), sendReq(10, "listMods", undefined, "during")],
  },

  // ---- stopGame -----------------------------------------------------------------------------------------------------
  { id: "stop-not-running-no-process", events: [sendReq(0, "stopGame", {}, "s")] },
  {
    id: "stop-running-process-exits",
    state: { isGameRunning: true },
    process: { alive: true, terminate: "exits", exitDelayMs: 0, noticeDelayMs: 0 },
    events: [sendReq(0, "stopGame", {}, "s"), sendReq(10, "stopGame", {}, "again")],
  },
  {
    id: "stop-running-slow-exit-and-notice-timeline",
    note: "Process polled every 500 ms; exit at 1200 seen at 1500; flag cleared 3000 after the kill, seen at 3000.",
    state: { isGameRunning: true },
    process: { alive: true, terminate: "exits", exitDelayMs: 1200, noticeDelayMs: 3000, afterGameExitDelayMs: 250 },
    events: [sendReq(0, "stopGame", {}, "s")],
  },
  {
    id: "stop-flag-false-but-process-alive-still-kills",
    state: { isGameRunning: false },
    process: { alive: true, terminate: "exits", exitDelayMs: 0, noticeDelayMs: 0 },
    events: [sendReq(0, "stopGame", {}, "s")],
  },
  {
    id: "stop-flag-true-but-process-gone",
    note: "isWH3Running true with no process: the kill still runs; the flag is cleared 700 ms later by the (fake) poll.",
    state: { isGameRunning: true },
    process: { alive: false, terminate: "exits", exitDelayMs: 0, noticeDelayMs: 700 },
    events: [sendReq(0, "stopGame", {}, "s")],
  },
  {
    id: "stop-kill-rejects-is-logged-and-wait-decides",
    state: { isGameRunning: true },
    process: { alive: true, terminate: "throws" },
    events: [sendReq(0, "stopGame", { timeoutSeconds: 1 }, "s")],
  },
  {
    id: "stop-kill-throws-synchronously-becomes-internal",
    state: { isGameRunning: true },
    process: { alive: true, terminate: "throws-sync" },
    events: [sendReq(0, "stopGame", {}, "s"), sendReq(10, "status", undefined, "after")],
  },
  {
    id: "stop-game-never-exits-default-timeout",
    state: { isGameRunning: true },
    process: { alive: true, terminate: "ignored" },
    events: [sendReq(0, "stopGame", {}, "s")],
  },
  ...[
    ["stop-timeout-seconds-2", 2],
    ["stop-timeout-seconds-fractional", 2.5],
    ["stop-timeout-seconds-sub-poll", 0.2],
    ["stop-timeout-zero-uses-default", 0],
    ["stop-timeout-negative-uses-default", -1],
    ["stop-timeout-string-uses-default", "5"],
    ["stop-timeout-null-uses-default", null],
    ["stop-timeout-boolean-uses-default", true],
  ].map(([id, value]): FlowCase => ({
    id: id as string,
    state: { isGameRunning: true },
    process: { alive: true, terminate: "ignored" },
    events: [sendReq(0, "stopGame", { timeoutSeconds: value }, "s")],
  })),
  {
    id: "stop-params-shapes",
    state: { isGameRunning: false },
    events: [
      sendReq(0, "stopGame", null, "n"),
      sendReq(1, "stopGame", 5, "num"),
      sendReq(2, "stopGame", "x", "str"),
      sendReq(3, "stopGame", [1], "arr"),
    ],
  },
  {
    id: "stop-exit-not-noticed-by-app",
    note: "Process is gone but the app's running flag never clears: STOP_FAILED after the 15 s notice window.",
    state: { isGameRunning: true },
    process: { alive: true, terminate: "exits", exitDelayMs: 0, noticeDelayMs: null },
    events: [sendReq(0, "stopGame", {}, "s")],
  },
  {
    id: "stop-after-game-exit-rejects-is-internal",
    state: { isGameRunning: true },
    process: { alive: true, terminate: "exits", noticeDelayMs: 0, afterGameExit: "throws" },
    events: [sendReq(0, "stopGame", {}, "s"), sendReq(10, "stopGame", {}, "again")],
  },
  {
    id: "stop-after-game-exit-rejects-non-error",
    state: { isGameRunning: true },
    process: { alive: true, terminate: "exits", noticeDelayMs: 0, afterGameExit: "throws-string" },
    events: [sendReq(0, "stopGame", {}, "s")],
  },
  {
    id: "stop-conflicts-with-launch-in-progress-flag",
    state: { isGameRunning: true },
    process: { alive: true, terminate: "exits", noticeDelayMs: 0 },
    events: [{ atMs: 0, op: "beginLaunch" }, sendReq(1, "stopGame", {}, "s")],
  },
  {
    id: "stop-process-listing-failure-is-internal-and-releases-busy",
    process: { findFails: "wmic failed" },
    events: [sendReq(0, "stopGame", {}, "s"), sendReq(10, "stopGame", {}, "again")],
  },
  {
    id: "stop-uses-the-games-process-name",
    state: { game: "wh2", isGameRunning: true },
    process: { alive: true, terminate: "exits", noticeDelayMs: 0 },
    events: [sendReq(0, "stopGame", {}, "s")],
  },
  {
    id: "stop-while-stop-in-progress-conflicts",
    state: { isGameRunning: true },
    process: { alive: true, terminate: "exits", exitDelayMs: 1200, noticeDelayMs: 1500 },
    events: [
      sendReq(0, "stopGame", {}, "first", 0),
      sendReq(100, "stopGame", {}, "second", 1),
      sendReq(200, "launch", {}, "third", 1),
    ],
  },
  {
    id: "stop-infinite-timeout-with-live-process-never-answers",
    note: "timeoutSeconds 1e999 parses to Infinity and the kill wait never ends. Pending at the horizon.",
    state: { isGameRunning: true },
    process: { alive: true, terminate: "ignored" },
    horizonMs: 60_000,
    events: [send(0, '{"v":1,"id":"inf","method":"stopGame","params":{"timeoutSeconds":1e999}}\n')],
    changes: [{ field: "expect.writes", decision: "D-NUMERIC-EDGE" }],
  },

  // ---- launch -------------------------------------------------------------------------------------------------------
  {
    id: "launch-started",
    renderer: { default: OK_LAUNCH, launchOutcome: { delayMs: 10, started: true } },
    events: [sendReq(0, "launch", { only: ["a"] }, "L")],
  },
  {
    id: "launch-result-shapes",
    note: "started/restarted overwrite whatever the renderer returned; a missing or non-object result becomes just those fields.",
    renderer: {
      byMethod: {
        launch: { response: { v: 1, ok: true } },
      },
      launchOutcome: { delayMs: 0, started: true },
    },
    events: [sendReq(0, "launch", {}, "L")],
  },
  {
    id: "launch-result-null",
    renderer: { default: { response: { v: 1, ok: true, result: null } }, launchOutcome: { delayMs: 0, started: true } },
    events: [sendReq(0, "launch", {}, "L")],
  },
  {
    id: "launch-result-renderer-started-false-overwritten",
    renderer: {
      default: { response: { v: 1, ok: true, result: { started: false, restarted: true, game: "wh3" } } },
      launchOutcome: { delayMs: 0, started: true },
    },
    events: [sendReq(0, "launch", {}, "L")],
  },
  {
    id: "launch-renderer-error-passthrough-and-cancel",
    renderer: {
      default: ERR("VALIDATION", "Could not match every mod", { unmatched: ["typo"] }),
      launchOutcome: "no-begin",
    },
    events: [sendReq(0, "launch", { only: ["typo"] }, "L"), sendReq(10, "status", undefined, "after")],
  },
  {
    id: "launch-outcome-failed-with-message",
    renderer: { default: OK_LAUNCH, launchOutcome: { delayMs: 50, started: false, message: "Steam is not running." } },
    events: [sendReq(0, "launch", {}, "L"), sendReq(100, "status", undefined, "after")],
  },
  {
    id: "launch-outcome-failed-without-message",
    renderer: { default: OK_LAUNCH, launchOutcome: { delayMs: 0, started: false } },
    events: [sendReq(0, "launch", {}, "L")],
  },
  {
    id: "launch-outcome-failed-empty-message",
    renderer: { default: OK_LAUNCH, launchOutcome: { delayMs: 0, started: false, message: "" } },
    events: [sendReq(0, "launch", {}, "L")],
  },
  {
    id: "launch-timeout-seconds-values",
    note: "No outcome ever arrives (the renderer never begins a launch), so the wait timer decides. Math.round() formats the seconds.",
    renderer: { default: OK_LAUNCH, launchOutcome: "no-begin" },
    events: [
      sendReq(0, "launch", { timeoutSeconds: 1 }, "t1"),
      sendReq(2000, "launch", { timeoutSeconds: 0.4 }, "t04"),
      sendReq(3000, "launch", { timeoutSeconds: 1.5 }, "t15"),
      sendReq(5000, "launch", { timeoutSeconds: 2.5 }, "t25"),
      sendReq(9000, "launch", { timeoutSeconds: 0.0004 }, "tsmall"),
    ],
  },
  ...[
    ["launch-timeout-default-when-zero", 0],
    ["launch-timeout-default-when-negative", -4],
    ["launch-timeout-default-when-string", "5"],
    ["launch-timeout-default-when-null", null],
  ].map(([id, value]): FlowCase => ({
    id: id as string,
    renderer: { default: OK_LAUNCH, launchOutcome: "no-begin" },
    events: [sendReq(0, "launch", { timeoutSeconds: value }, "t")],
  })),
  {
    id: "launch-outcome-never-settles-leaves-launch-in-progress",
    note: "The renderer began a launch and never reports an outcome: the wait times out, but the flag stays set so later game requests CONFLICT.",
    renderer: { default: OK_LAUNCH, launchOutcome: "never" },
    events: [
      sendReq(0, "launch", { timeoutSeconds: 1 }, "L"),
      sendReq(2000, "launch", {}, "again"),
      sendReq(2001, "stopGame", {}, "stop"),
      sendReq(2002, "status", undefined, "st"),
    ],
  },
  {
    id: "launch-conflict-when-game-running-without-restart",
    state: { isGameRunning: true },
    renderer: { default: OK_LAUNCH },
    events: [
      sendReq(0, "launch", {}, "a"),
      sendReq(1, "launch", { restart: false }, "b"),
      sendReq(2, "launch", { restart: 0 }, "c"),
      sendReq(3, "launch", { restart: null }, "d"),
    ],
  },
  {
    id: "launch-restart-validates-stops-waits-then-launches",
    note: "validateOnly pair first, kill, process exit at 400 (seen at 500), notice at 700, after-exit work, then the 1500 ms relaunch delay.",
    state: { isGameRunning: true },
    process: { alive: true, terminate: "exits", exitDelayMs: 400, noticeDelayMs: 700, afterGameExitDelayMs: 100 },
    renderer: { default: OK_LAUNCH, launchOutcome: { delayMs: 10, started: true } },
    events: [sendReq(0, "launch", { restart: true, only: ["a"], options: { skipIntroMovies: true } }, "L")],
  },
  {
    id: "launch-restart-truthy-values",
    state: { isGameRunning: true },
    process: { alive: true, terminate: "exits", exitDelayMs: 0, noticeDelayMs: 0 },
    renderer: { default: OK_LAUNCH, launchOutcome: { delayMs: 0, started: true } },
    events: [sendReq(0, "launch", { restart: "yes" }, "a")],
  },
  {
    id: "launch-restart-validation-failure-leaves-game-running",
    state: { isGameRunning: true },
    process: { alive: true, terminate: "exits" },
    renderer: { default: ERR("VALIDATION", "Could not match every mod"), launchOutcome: "no-begin" },
    events: [sendReq(0, "launch", { restart: true, only: ["typo"] }, "L")],
  },
  {
    id: "launch-restart-stop-fails",
    state: { isGameRunning: true },
    process: { alive: true, terminate: "ignored" },
    renderer: { default: OK_LAUNCH, launchOutcome: "no-begin" },
    events: [sendReq(0, "launch", { restart: true, stopTimeoutSeconds: 1 }, "L")],
  },
  {
    id: "launch-restart-stop-timeout-values",
    state: { isGameRunning: true },
    process: { alive: true, terminate: "ignored" },
    renderer: { default: OK_LAUNCH, launchOutcome: "no-begin" },
    events: [
      sendReq(0, "launch", { restart: true, stopTimeoutSeconds: 0 }, "L0"),
      sendReq(40_000, "launch", { restart: true, stopTimeoutSeconds: "3" }, "Ls"),
    ],
  },
  {
    id: "launch-restart-ignored-when-flag-false-though-process-alive",
    state: { isGameRunning: false },
    process: { alive: true, terminate: "exits" },
    renderer: { default: OK_LAUNCH, launchOutcome: { delayMs: 0, started: true } },
    events: [sendReq(0, "launch", { restart: true }, "L")],
  },
  {
    id: "launch-restart-flag-true-process-gone-still-counts-as-restarted",
    note: "Flag true with no process: the kill path still runs, so wasRunning and restarted are true.",
    state: { isGameRunning: true },
    process: { alive: false, terminate: "exits", exitDelayMs: 0, noticeDelayMs: 0 },
    renderer: { default: OK_LAUNCH, launchOutcome: { delayMs: 0, started: true } },
    events: [sendReq(0, "launch", { restart: true }, "L")],
  },
  {
    id: "launch-restart-after-exit-rejects",
    state: { isGameRunning: true },
    process: { alive: true, terminate: "exits", noticeDelayMs: 0, afterGameExit: "throws" },
    renderer: { default: OK_LAUNCH, launchOutcome: "no-begin" },
    events: [sendReq(0, "launch", { restart: true }, "L"), sendReq(10, "status", undefined, "st")],
  },
  {
    id: "launch-conflicts-with-busy-request-on-other-connection",
    renderer: { default: OK_LAUNCH, launchOutcome: { delayMs: 500, started: true } },
    events: [
      sendReq(0, "launch", {}, "first", 0),
      sendReq(100, "launch", {}, "second", 1),
      sendReq(200, "stopGame", {}, "stop", 1),
      sendReq(700, "stopGame", {}, "stop-after", 1),
    ],
  },
  {
    id: "launch-conflicts-with-launch-in-progress-flag",
    renderer: { default: OK_LAUNCH },
    events: [{ atMs: 0, op: "beginLaunch" }, sendReq(1, "launch", {}, "L")],
  },
  {
    id: "launch-params-shapes",
    renderer: { default: OK_LAUNCH, launchOutcome: { delayMs: 0, started: true } },
    events: [
      sendReq(0, "launch", null, "n"),
      sendReq(10, "launch", 5, "num"),
      sendReq(20, "launch", [], "arr"),
      sendReq(30, "launch", undefined, "none"),
    ],
  },
  {
    id: "launch-validate-only-request-is-not-special-cased-on-the-pipe",
    note: "A client-sent validateOnly is forwarded as is and the server still waits for a launch outcome (none comes from the renderer).",
    renderer: { default: OK_LAUNCH, launchOutcome: "no-begin" },
    events: [sendReq(0, "launch", { validateOnly: true, timeoutSeconds: 1 }, "L")],
  },

  // ---- campaign load --------------------------------------------------------------------------------------------------
  {
    id: "campaign-measured",
    state: { gamePath: "C:/Games/Total War WARHAMMER III" },
    renderer: { default: OK_LAUNCH, launchOutcome: { delayMs: 100, started: true } },
    campaign: { delayMs: 400, result: { measured: true, seconds: 63.25, scriptLog: "script_log_141226_1200.txt" } },
    events: [sendReq(0, "launch", { options: { timeCampaignLoad: true } }, "L")],
  },
  {
    id: "campaign-not-measured-appends-warning",
    state: { gamePath: "C:/Games/wh3" },
    renderer: { default: OK_LAUNCH, launchOutcome: { delayMs: 0, started: true } },
    campaign: {
      result: { measured: false, reason: "Timed out waiting for the campaign load time in the script log." },
    },
    events: [sendReq(0, "launch", { options: { timeCampaignLoad: true } }, "L")],
  },
  {
    id: "campaign-not-measured-without-existing-warnings",
    state: { gamePath: "C:/Games/wh3" },
    renderer: {
      default: { response: { v: 1, ok: true, result: { game: "wh3" } } },
      launchOutcome: { delayMs: 0, started: true },
    },
    campaign: { result: { measured: false, reason: "The game exited before the campaign load time was logged." } },
    events: [sendReq(0, "launch", { options: { timeCampaignLoad: true } }, "L")],
  },
  {
    id: "campaign-game-folder-not-set",
    state: { gamePath: null },
    renderer: { default: OK_LAUNCH, launchOutcome: { delayMs: 0, started: true } },
    campaign: { result: { measured: true, seconds: 1, scriptLog: "never-called" } },
    events: [sendReq(0, "launch", { options: { timeCampaignLoad: true } }, "L")],
  },
  {
    id: "campaign-timeout-seconds-values",
    state: { gamePath: "C:/Games/wh3" },
    renderer: { default: OK_LAUNCH, launchOutcome: { delayMs: 0, started: true } },
    campaign: { result: { measured: true, seconds: 2, scriptLog: "s.txt" } },
    events: [
      sendReq(0, "launch", { options: { timeCampaignLoad: true }, campaignLoadTimeoutSeconds: 5 }, "a"),
      sendReq(10, "launch", { options: { timeCampaignLoad: true }, campaignLoadTimeoutSeconds: 0 }, "b"),
      sendReq(20, "launch", { options: { timeCampaignLoad: true }, campaignLoadTimeoutSeconds: -3 }, "c"),
      sendReq(30, "launch", { options: { timeCampaignLoad: true }, campaignLoadTimeoutSeconds: "9" }, "d"),
      sendReq(40, "launch", { options: { timeCampaignLoad: true }, campaignLoadTimeoutSeconds: 0.5 }, "e"),
      send(
        50,
        '{"v":1,"id":"f","method":"launch","params":{"options":{"timeCampaignLoad":true},"campaignLoadTimeoutSeconds":1e999}}\n',
      ),
    ],
    changes: [{ field: "expect.campaignWaits[5].timeoutMs", decision: "D-NUMERIC-EDGE" }],
  },
  {
    id: "campaign-option-truthiness",
    state: { gamePath: "C:/Games/wh3" },
    renderer: { default: OK_LAUNCH, launchOutcome: { delayMs: 0, started: true } },
    campaign: { result: { measured: true, seconds: 2, scriptLog: "s.txt" } },
    events: [
      sendReq(0, "launch", { options: { timeCampaignLoad: false } }, "false"),
      sendReq(10, "launch", { options: { timeCampaignLoad: 1 } }, "one"),
      sendReq(20, "launch", { options: {} }, "empty"),
      sendReq(30, "launch", { options: null }, "null"),
      sendReq(40, "launch", {}, "none"),
    ],
  },
  {
    id: "campaign-since-is-time-of-forward-after-restart",
    note: "sinceMs is Date.now() taken after any restart stop and the 1500 ms relaunch delay, just before the launch is forwarded.",
    state: { isGameRunning: true, gamePath: "C:/Games/wh3" },
    process: { alive: true, terminate: "exits", exitDelayMs: 0, noticeDelayMs: 0 },
    renderer: { default: OK_LAUNCH, launchOutcome: { delayMs: 0, started: true } },
    campaign: { delayMs: 10, result: { measured: true, seconds: 40, scriptLog: "s.txt" } },
    events: [sendReq(0, "launch", { restart: true, options: { timeCampaignLoad: true } }, "L")],
  },
  {
    id: "campaign-wait-runs-outside-the-busy-section",
    note: "While the campaign wait is pending the busy flag is released: status says not in progress and a stop request runs.",
    state: { gamePath: "C:/Games/wh3", isGameRunning: false },
    process: { alive: true, terminate: "exits", noticeDelayMs: 0 },
    renderer: { default: OK_LAUNCH, launchOutcome: { delayMs: 0, started: true } },
    campaign: {
      delayMs: 5000,
      result: { measured: false, reason: "The game exited before the campaign load time was logged." },
    },
    events: [
      sendReq(0, "launch", { options: { timeCampaignLoad: true } }, "L"),
      sendReq(1000, "status", undefined, "st"),
      sendReq(1100, "stopGame", {}, "stop"),
    ],
  },
  {
    id: "campaign-skipped-when-launch-fails",
    state: { gamePath: "C:/Games/wh3" },
    renderer: { default: OK_LAUNCH, launchOutcome: { delayMs: 0, started: false, message: "boom" } },
    campaign: { result: { measured: true, seconds: 1, scriptLog: "x" } },
    events: [sendReq(0, "launch", { options: { timeCampaignLoad: true } }, "L")],
  },
  {
    id: "campaign-skipped-when-renderer-rejects",
    state: { gamePath: "C:/Games/wh3" },
    renderer: { default: ERR("VALIDATION", "nope"), launchOutcome: "no-begin" },
    campaign: { result: { measured: true, seconds: 1, scriptLog: "x" } },
    events: [sendReq(0, "launch", { options: { timeCampaignLoad: true } }, "L")],
  },
  {
    id: "campaign-wait-throws-is-internal",
    state: { gamePath: "C:/Games/wh3" },
    renderer: { default: OK_LAUNCH, launchOutcome: { delayMs: 0, started: true } },
    campaign: { throws: "log folder vanished" },
    events: [
      sendReq(0, "launch", { options: { timeCampaignLoad: true } }, "L"),
      sendReq(10, "status", undefined, "st"),
    ],
  },
  {
    id: "campaign-is-game-running-callback-reads-the-flag",
    state: { gamePath: "C:/Games/wh3", isGameRunning: false },
    renderer: { default: OK_LAUNCH, launchOutcome: { delayMs: 0, started: true } },
    campaign: { delayMs: 300, result: { measured: true, seconds: 2, scriptLog: "s.txt" } },
    events: [
      sendReq(0, "launch", { options: { timeCampaignLoad: true } }, "L"),
      { atMs: 100, op: "state", patch: { isGameRunning: true } },
    ],
  },

  // ---- real-clock numeric edges (Node's setTimeout overflow) ------------------------------------------------------
  ...[
    ["launch-timeout-1e999-overflows-to-immediate-timeout", '"timeoutSeconds":1e999'],
    ["launch-timeout-1e12-overflows-to-immediate-timeout", '"timeoutSeconds":1000000000000'],
    ["launch-timeout-just-over-2-pow-31-ms-overflows", '"timeoutSeconds":2147484'],
  ].map(([id, params]): FlowCase => ({
    id: id as string,
    clock: "real",
    expectWrites: 1,
    note: "timeoutSeconds*1000 exceeds Node's 2^31-1 ms setTimeout limit, so the wait fires after about 1 ms instead of never.",
    renderer: { default: OK_LAUNCH, launchOutcome: "no-begin" },
    events: [send(0, `{"v":1,"id":"o","method":"launch","params":{${params}}}\n`)],
    changes: [{ field: "expect.writes", decision: "D-NUMERIC-EDGE" }],
  })),
];

// ---------------------------------------------------------------------------------------------------------------------
// Harness
// ---------------------------------------------------------------------------------------------------------------------

const userNameLower = () => os.userInfo().username.toLowerCase();
/** Replace the temp root, os.tmpdir() and the user name, then use forward slashes. */
const makeNormalizer = (root: string) => (value: string) => {
  let out = normalizeRoot(value, root);
  for (const tmp of new Set([os.tmpdir(), fs.realpathSync(os.tmpdir())]))
    out = out.split(tmp.replace(/\\/g, "/")).join("$TMPDIR");
  out = out.split(userNameLower()).join("<user>");
  return out.replace(/\\/g, "/");
};
const normalizeLogArg = (arg: unknown, normalize: (value: string) => string): unknown =>
  arg instanceof Error ? { error: normalize(arg.message) } : typeof arg === "string" ? normalize(arg) : arg;

const parseJson = (text: string) => {
  try {
    return JSON.parse(text.trim());
  } catch {
    return null;
  }
};

const sleepReal = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

const stubPlatform = (platform: string) => {
  const original = Object.getOwnPropertyDescriptor(process, "platform")!;
  Object.defineProperty(process, "platform", { value: platform, configurable: true });
  return () => Object.defineProperty(process, "platform", original);
};

const runFlowCase = async (c: FlowCase) => {
  const virtual = (c.clock ?? "virtual") === "virtual";
  const restorePlatform = stubPlatform("win32");
  const root = makeTempRoot("whmm-s24-appcontrol");
  const savedApp = {
    isAppControlEnabled: appData.isAppControlEnabled,
    isWH3Running: appData.isWH3Running,
    currentGame: appData.currentGame,
    enabledMods: appData.enabledMods,
    gamesToGameFolderPaths: appData.gamesToGameFolderPaths,
  };
  const normalize = makeNormalizer(root);
  const logs: unknown[][] = [];
  const logSpy = vi.spyOn(console, "log").mockImplementation((...args: unknown[]) => {
    logs.push(args.map((arg) => normalizeLogArg(arg, normalize)));
  });
  const outstandingSettles: Array<(outcome: { started: boolean }) => void> = [];

  const state = {
    ready: true,
    controlEnabled: true,
    game: "wh3",
    isGameRunning: false,
    enabledModCount: 0,
    gamePath: "C:/Games/wh3" as string | null,
    ...c.state,
  };
  const apply = (patch: typeof state) => {
    appData.isAppControlEnabled = patch.controlEnabled;
    appData.isWH3Running = patch.isGameRunning;
    appData.currentGame = patch.game as never;
    appData.enabledMods = Array.from({ length: patch.enabledModCount }, () => ({}) as never);
    appData.gamesToGameFolderPaths = {
      [patch.game]: { gamePath: patch.gamePath ?? undefined, contentFolder: undefined, dataFolder: undefined },
    };
  };
  apply(state);

  if (virtual) {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
    vi.setSystemTime(START_MS);
  }
  const stamp = () => (virtual ? Date.now() - START_MS : null);

  // --- fakes -----------------------------------------------------------------------------------------------------
  W.listenPlan = { mode: "ok" };
  W.onConnection = undefined;
  W.listens = [];
  W.closes = 0;
  W.probes = [];
  W.quitHandlers = [];
  W.ipcHandlers = new Map();
  W.userData = root;
  W.isPackaged = false;

  const proc = { goneAtMs: c.process?.alive ? Infinity : -Infinity };
  const processName = { value: "" };
  const calls = {
    findGameProcessIds: [] as Array<{ atMs: number | null; processName: string }>,
    terminateGameProcess: [] as Array<{ atMs: number | null; processName: string }>,
    afterGameExit: [] as Array<{ atMs: number | null }>,
    rendererRequests: [] as Array<{
      atMs: number | null;
      channel: string;
      method: string;
      idIsUuid: boolean;
      params: unknown;
    }>,
    campaignWaits: [] as unknown[],
  };
  const pt = c.process ?? {};
  W.hooks.findGameProcessIds = async (name) => {
    calls.findGameProcessIds.push({ atMs: stamp(), processName: name });
    processName.value = name;
    if (pt.findFails) throw new Error(pt.findFails);
    const now = virtual ? Date.now() - START_MS : 0;
    return now >= proc.goneAtMs ? [] : [4242];
  };
  W.hooks.terminateGameProcess = (name) => {
    calls.terminateGameProcess.push({ atMs: stamp(), processName: name });
    if (pt.terminate === "throws-sync") throw new Error("taskkill exploded");
    if (pt.terminate === "throws") return Promise.reject(new Error("taskkill failed"));
    if (pt.terminate === "exits") {
      const now = virtual ? Date.now() - START_MS : 0;
      proc.goneAtMs = now + (pt.exitDelayMs ?? 0);
      const notice = pt.noticeDelayMs === undefined ? 0 : pt.noticeDelayMs;
      if (notice !== null) setTimeout(() => (appData.isWH3Running = false), notice);
    }
    return Promise.resolve(undefined);
  };
  const afterGameExit = async () => {
    calls.afterGameExit.push({ atMs: stamp() });
    if (pt.afterGameExitDelayMs) await new Promise((resolve) => setTimeout(resolve, pt.afterGameExitDelayMs));
    if (pt.afterGameExit === "throws") throw new Error("staging cleanup failed");
    if (pt.afterGameExit === "throws-string") throw "plain string failure"; // eslint-disable-line no-throw-literal
  };
  W.hooks.waitForCampaignLoadTime = async (options) => {
    calls.campaignWaits.push({
      atMs: stamp(),
      gamePath: options["gamePath"],
      sinceMs: virtual ? (options["sinceMs"] as number) - START_MS : null,
      timeoutMs: Number.isFinite(options["timeoutMs"]) ? options["timeoutMs"] : String(options["timeoutMs"]),
      isGameRunning: (options["isGameRunning"] as () => boolean)(),
      optionKeys: Object.keys(options).sort(),
    });
    if (c.campaign?.delayMs) await new Promise((resolve) => setTimeout(resolve, c.campaign!.delayMs));
    if (c.campaign?.throws) throw new Error(c.campaign.throws);
    return c.campaign?.result ?? { measured: false, reason: "unset" };
  };

  const rendererSpec = c.renderer ?? {};
  W.hooks.send = (channel, request) => {
    const req = request as { id: string; method: string; params?: Record<string, unknown> };
    calls.rendererRequests.push({
      atMs: stamp(),
      channel,
      method: req.method,
      idIsUuid: UUID.test(req.id),
      params: JSON.parse(
        JSON.stringify(req.params ?? null, (_key, value) => (value === Infinity ? "Infinity" : value)),
      ),
    });
    const validateOnly = !!(
      req.params &&
      typeof req.params === "object" &&
      (req.params as { validateOnly?: boolean }).validateOnly
    );
    // The real startGame handler begins a launch (and later reports an outcome); a validateOnly forward never gets there.
    if (req.method === "launch" && !validateOnly) {
      const outcome = rendererSpec.launchOutcome ?? { delayMs: 10, started: true };
      if (outcome !== "no-begin") {
        const settle = beginGameLaunch();
        outstandingSettles.push(settle);
        if (outcome !== "never") {
          const report = {
            started: outcome.started,
            ...(outcome.message === undefined ? {} : { message: outcome.message }),
          };
          setTimeout(() => settle(report), outcome.delayMs);
        }
      }
    }
    const spec: ReplySpec =
      (validateOnly && rendererSpec.validateOnly) ||
      rendererSpec.byMethod?.[req.method] ||
      rendererSpec.default ||
      OK_LIST;
    if (spec.never) return;
    const respond = () => {
      const id = spec.idMode === "unknown" ? "not-the-forwarded-id" : req.id;
      const body =
        spec.response === null ? null : spec.idMode === "none" ? { ...spec.response } : { ...spec.response, id };
      const handler = W.ipcHandlers.get("appControlResponse")!;
      for (let i = 0; i <= (spec.duplicates ?? 0); i++) handler({}, body);
    };
    if (spec.delayMs) setTimeout(respond, spec.delayMs);
    else void Promise.resolve().then(respond);
  };

  // --- window and renderer ----------------------------------------------------------------------------------------
  let windowMode = c.window ?? "present";
  const getMainWindow = () =>
    windowMode === "missing"
      ? undefined
      : ({
          isDestroyed: () => windowMode === "destroyed",
          webContents: {
            id: windowMode === "otherId" ? 99 : 1,
            send: (channel: string, request: unknown) => W.hooks.send(channel, request),
          },
        } as never);

  startAppControlServer(getMainWindow, afterGameExit);
  const senders = new Map<number, Map<string, (details?: unknown) => void>>();
  const emitReady = (senderId: number) => {
    let listeners = senders.get(senderId);
    if (!listeners) {
      listeners = new Map();
      senders.set(senderId, listeners);
    }
    const target = listeners;
    const register = (event: string, listener: (details?: unknown) => void) => target.set(event, listener);
    W.ipcHandlers.get("appControlReady")!({ sender: { id: senderId, on: register, once: register } });
  };
  if (state.ready) emitReady(1);

  // --- connections ------------------------------------------------------------------------------------------------
  const connections = new Map<number, FakeSocket>();
  const writes: Array<{ conn: number; atMs: number | null; raw: string; response: unknown }> = [];
  const destroys: Array<{ conn: number; atMs: number | null }> = [];
  const connection = (index: number) => {
    let socket = connections.get(index);
    if (!socket) {
      socket = new FakeSocket();
      socket.onWrite = (text) => writes.push({ conn: index, atMs: stamp(), raw: text, response: parseJson(text) });
      socket.onDestroy = () => destroys.push({ conn: index, atMs: stamp() });
      connections.set(index, socket);
      W.onConnection!(socket);
    }
    return socket;
  };

  const advance = async (ms: number) => {
    if (virtual) await vi.advanceTimersByTimeAsync(ms);
    else await sleepReal(ms);
  };

  let now = 0;
  const sorted = c.events
    .map((event, index) => ({ event, index }))
    .sort((a, b) => a.event.atMs - b.event.atMs || a.index - b.index);
  for (const { event } of sorted) {
    if (event.atMs > now) {
      await advance(event.atMs - now);
      now = event.atMs;
    }
    switch (event.op) {
      case "send":
        connection(event.conn ?? 0).emit("data", materialize(event.chunk).toString("utf8"));
        break;
      case "destroy":
        connection(event.conn ?? 0).destroy();
        break;
      case "socketError":
        connection(event.conn ?? 0).emit("error", new Error("ECONNRESET"));
        break;
      case "ready":
        emitReady(event.senderId ?? 1);
        break;
      case "nav":
        senders.get(event.senderId ?? 1)?.get("did-start-navigation")?.(event.details);
        break;
      case "gone":
        senders.get(event.senderId ?? 1)?.get("render-process-gone")?.();
        break;
      case "senderDestroyed":
        senders.get(event.senderId ?? 1)?.get("destroyed")?.();
        break;
      case "window":
        windowMode = event.mode;
        break;
      case "state":
        Object.assign(state, event.patch);
        apply(state);
        break;
      case "alive":
        proc.goneAtMs = event.alive ? Infinity : -Infinity;
        break;
      case "beginLaunch":
        outstandingSettles.push(beginGameLaunch());
        break;
    }
    if (virtual) await vi.advanceTimersByTimeAsync(0);
    else await sleepReal(1);
  }

  // --- quiesce ----------------------------------------------------------------------------------------------------
  let pendingAtHorizon = false;
  if (virtual) {
    const horizon = c.horizonMs ?? 1_000_000;
    while (vi.getTimerCount() > 0 && Date.now() - START_MS < horizon) await vi.advanceTimersByTimeAsync(250);
    pendingAtHorizon = vi.getTimerCount() > 0;
  } else {
    const deadline = Date.now() + 3000;
    while (writes.length < (c.expectWrites ?? 0) && Date.now() < deadline) await sleepReal(5);
  }

  for (const settle of outstandingSettles) settle({ started: false });
  logSpy.mockRestore();
  if (virtual) vi.useRealTimers();
  Object.assign(appData, savedApp);
  restorePlatform();
  removeTempRoot(root);

  return {
    writes: writes.map((w) => (virtual ? w : { ...w, atMs: null })),
    destroyed: destroys,
    calls: {
      ...calls,
      rendererRequests: calls.rendererRequests,
    },
    logs,
    pendingAtHorizon,
  };
};

// ---------------------------------------------------------------------------------------------------------------------
// Startup / shutdown / info file
// ---------------------------------------------------------------------------------------------------------------------

interface StartupCase {
  id: string;
  note?: string;
  platform: "win32" | "linux";
  packaged: boolean;
  /** linux only: "set" uses a run dir, "unset" and "empty" fall back to os.tmpdir(). */
  runtimeDir?: "set" | "unset" | "empty";
  plan: ListenPlan;
  /** Create a socket file at the endpoint before starting. */
  staleFile?: boolean;
  /** userData folder is missing, so the info file write fails. */
  missingUserData?: boolean;
  changes?: Array<{ field: string; decision: string }>;
}

const STARTUP_CASES: StartupCase[] = [
  { id: "windows-pipe-not-packaged", platform: "win32", packaged: false, plan: { mode: "ok" } },
  { id: "windows-pipe-packaged-writes-info-file", platform: "win32", packaged: true, plan: { mode: "ok" } },
  {
    id: "windows-pipe-in-use-logs-unavailable-with-error-text",
    platform: "win32",
    packaged: true,
    plan: {
      mode: "eaddrinuse-live",
      message: "listen EADDRINUSE: address already in use \\\\.\\pipe\\wh3mm-control-user",
    },
    changes: [{ field: "expect.logs", decision: "D-LOG-TEXT" }],
  },
  {
    id: "unix-socket-runtime-dir-packaged",
    platform: "linux",
    packaged: true,
    runtimeDir: "set",
    plan: { mode: "ok" },
  },
  {
    id: "unix-socket-runtime-dir-not-packaged",
    platform: "linux",
    packaged: false,
    runtimeDir: "set",
    plan: { mode: "ok" },
  },
  {
    id: "unix-socket-falls-back-to-tmpdir-when-runtime-dir-unset",
    platform: "linux",
    packaged: false,
    runtimeDir: "unset",
    plan: { mode: "ok" },
  },
  {
    id: "unix-socket-falls-back-to-tmpdir-when-runtime-dir-empty",
    platform: "linux",
    packaged: false,
    runtimeDir: "empty",
    plan: { mode: "ok" },
  },
  {
    id: "unix-stale-socket-is-probed-removed-and-relistened",
    platform: "linux",
    packaged: false,
    runtimeDir: "set",
    plan: { mode: "eaddrinuse-stale" },
    staleFile: true,
  },
  {
    id: "unix-live-socket-owner-leaves-control-unavailable",
    platform: "linux",
    packaged: true,
    runtimeDir: "set",
    plan: { mode: "eaddrinuse-live" },
    staleFile: true,
    note: "The will-quit handler still deletes the endpoint file even though another instance owns it.",
  },
  {
    id: "unix-other-listen-error-logs-unavailable",
    platform: "linux",
    packaged: false,
    runtimeDir: "set",
    plan: { mode: "error", message: "listen EACCES: permission denied" },
    changes: [{ field: "expect.logs", decision: "D-LOG-TEXT" }],
  },
  {
    id: "info-file-write-failure-is-logged",
    platform: "win32",
    packaged: true,
    plan: { mode: "ok" },
    missingUserData: true,
  },
];

const waitFor = async (check: () => boolean, ms = 2000) => {
  const deadline = Date.now() + ms;
  while (!check() && Date.now() < deadline) await sleepReal(5);
};

const runStartupCase = async (c: StartupCase) => {
  const restorePlatform = stubPlatform(c.platform);
  const root = makeTempRoot("whmm-s24-startup");
  const savedRuntime = process.env["XDG_RUNTIME_DIR"];
  const runDir = nodePath.join(root, "run");
  fs.mkdirSync(runDir, { recursive: true });
  if (c.runtimeDir === "set") process.env["XDG_RUNTIME_DIR"] = runDir;
  else if (c.runtimeDir === "empty") process.env["XDG_RUNTIME_DIR"] = "";
  else delete process.env["XDG_RUNTIME_DIR"];

  const normalize = makeNormalizer(root);
  const logs: unknown[][] = [];
  const logSpy = vi.spyOn(console, "log").mockImplementation((...args: unknown[]) => {
    logs.push(args.map((arg) => normalizeLogArg(arg, normalize)));
  });

  W.listenPlan = c.plan;
  W.onConnection = undefined;
  W.listens = [];
  W.closes = 0;
  W.probes = [];
  W.quitHandlers = [];
  W.ipcHandlers = new Map();
  W.userData = c.missingUserData ? nodePath.join(root, "missing-user-data") : nodePath.join(root, "userData");
  if (!c.missingUserData) fs.mkdirSync(W.userData, { recursive: true });
  W.isPackaged = c.packaged;

  const endpoint = appControlEndpoint();
  if (c.staleFile && c.platform !== "win32") fs.writeFileSync(endpoint, "");
  try {
    startAppControlServer(
      () => undefined,
      async () => undefined,
    );
    const infoPath = nodePath.join(W.userData, APP_CONTROL_INFO_FILE_NAME);
    if (c.packaged)
      await waitFor(
        () =>
          (fs.existsSync(infoPath) && fs.statSync(infoPath).size > 0) ||
          logs.some((entry) => String(entry[0]).includes("Could not record")),
      );
    else await sleepReal(20);
    const socketExists = () => (c.platform === "win32" ? null : fs.existsSync(endpoint));
    const infoRaw = fs.existsSync(infoPath) ? fs.readFileSync(infoPath, "utf8") : null;
    const afterListen = {
      endpoint: normalize(endpoint),
      listens: W.listens.map(normalize),
      probes: W.probes.map(normalize),
      socketFileExists: socketExists(),
      infoFile:
        infoRaw === null
          ? null
          : normalize(
              infoRaw
                .split(process.execPath)
                .join("$EXEC")
                .split(process.execPath.replace(/\\/g, "\\\\"))
                .join("$EXEC"),
            ),
      infoFileExecIsProcessExec:
        infoRaw === null ? null : (JSON.parse(infoRaw) as { exePath: string }).exePath === process.execPath,
      willQuitHandlers: W.quitHandlers.length,
    };
    for (const handler of W.quitHandlers) handler();
    return { ...afterListen, afterQuit: { closes: W.closes, socketFileExists: socketExists() }, logs };
  } finally {
    logSpy.mockRestore();
    if (savedRuntime === undefined) delete process.env["XDG_RUNTIME_DIR"];
    else process.env["XDG_RUNTIME_DIR"] = savedRuntime;
    restorePlatform();
    removeTempRoot(root);
  }
};

const endpointNames = () => {
  const restore = stubPlatform("linux");
  const saved = process.env["XDG_RUNTIME_DIR"];
  process.env["XDG_RUNTIME_DIR"] = "/run/user/1000";
  const unix = appControlEndpoint().replace(/\\/g, "/").split(os.userInfo().username.toLowerCase()).join("<user>");
  restore();
  const restoreWin = stubPlatform("win32");
  const win = appControlEndpoint().split(os.userInfo().username.toLowerCase()).join("<user>");
  restoreWin();
  if (saved === undefined) delete process.env["XDG_RUNTIME_DIR"];
  else process.env["XDG_RUNTIME_DIR"] = saved;
  return {
    pipeNames: ["Alice", "BOB", "carol dave", "", "Ünïcode"].map((name) => ({
      userName: name,
      pipeName: appControlPipeName(name),
    })),
    unixEndpointWithRuntimeDir: unix,
    windowsEndpoint: win,
  };
};

export const buildAppControlFixture = async () => {
  const flows = [];
  for (const spec of flowCases()) {
    const { events, ...rest } = spec;
    flows.push({ ...rest, events, expect: await runFlowCase(spec) });
  }
  const startups = [];
  for (const spec of STARTUP_CASES) startups.push({ ...spec, expect: await runStartupCase(spec) });
  return {
    schema: "s24-app-control/1",
    notes: [
      "Each flow case drives server.ts through fake sockets (no real pipe) on a virtual clock; chunks are content specs, atMs is virtual ms.",
      "writes: every line the server wrote (raw text and parsed). destroyed: socket.destroy() calls. calls: process/renderer/campaign interactions with times.",
      "The renderer fake answers per renderer.* (default OK_LIST); a launch forwards through beginGameLaunch() and reports launchOutcome unless 'no-begin'/'never'.",
      "State defaults: ready, controlEnabled, game wh3, not running, 0 mods, gamePath C:/Games/wh3, process dead unless process.alive.",
      "clock 'real' cases only keep write order (atMs null): they exercise Node's setTimeout overflow.",
      "campaignWaits.timeoutMs is a number or the string 'Infinity'. appVersion in status comes from the fake app (9.9.9-test).",
      "Startup cases run with real files in a temp root; <user> is the lower-cased OS user name, $TMPDIR os.tmpdir(). Socket chmod 0600 and umask are not observable on Windows and are not asserted.",
      `Protocol version ${APP_CONTROL_PROTOCOL_VERSION}, info file name ${APP_CONTROL_INFO_FILE_NAME}.`,
    ],
    startMs: START_MS,
    maxLineBytes: MAX_LINE_BYTES,
    flows,
    startups,
    endpoints: endpointNames(),
  };
};
