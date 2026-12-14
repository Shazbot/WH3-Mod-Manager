import * as fs from "node:fs";
import * as nodePath from "node:path";

import {
  findLatestScriptLog,
  isGameLogFileName,
  listGameLogs,
  parseGameLogEnvironment,
  parseScriptLogTimestamp,
} from "../../../src/utility/logPaths";
import {
  makeTempRoot,
  materialize,
  normalizeRoot,
  removeTempRoot,
  withTimeZone,
  writeTree,
  type ContentSpec,
  type TreeFile,
} from "./common";

const MARKER = (env: string) => `script libraries reloaded in ${env} configuration`;

const FILE_NAMES = [
  "lua_mod_log.txt",
  "Lua_mod_log.txt",
  "script_log_010125_1200.txt",
  "script_log_010125_1200.TXT",
  "script_log_foo.txt",
  "script_log_.txt",
  "script_log_",
  "script_log_x.bak",
  "Script_log_010125_1200.txt",
  "SCRIPT_LOG_010125_1200.txt",
  "script_log_010125_1200.txt.bak",
  "readme.txt",
  "",
  "lua_mod_log.txt.old",
];

// Name -> parse under each zone. DST rows: Europe/Berlin springs forward 2025-03-30 02:00 -> 03:00 and falls back
// 2025-10-26 03:00 -> 02:00; America/New_York springs forward 2025-03-09 02:00 -> 03:00.
const TIMESTAMP_NAMES = [
  "script_log_010125_1200.txt",
  "script_log_311224_2359.txt",
  "script_log_010100_0000.txt",
  "script_log_010199_2359.txt",
  "script_log_290224_1200.txt",
  "script_log_290225_1200.txt",
  "script_log_310225_1200.txt",
  "script_log_310425_1200.txt",
  "script_log_000125_1200.txt",
  "script_log_320125_1200.txt",
  "script_log_011325_1200.txt",
  "script_log_010025_1200.txt",
  "script_log_010125_2400.txt",
  "script_log_010125_2359.txt",
  "script_log_010125_1260.txt",
  "script_log_010125_1299.txt",
  "script_log_010125_2359.TXT",
  "SCRIPT_LOG_010125_1200.TXT",
  "script_log_010125_1200.txt.bak",
  "script_log_0101251200.txt",
  "script_log_01012025_1200.txt",
  "script_log_010125_120.txt",
  "script_log_foo.txt",
  "lua_mod_log.txt",
  "xscript_log_010125_1200.txt",
  // Berlin: gap 02:00-03:00 on 2025-03-30, ambiguous 02:00-03:00 on 2025-10-26.
  "script_log_300325_0159.txt",
  "script_log_300325_0200.txt",
  "script_log_300325_0230.txt",
  "script_log_300325_0300.txt",
  "script_log_261025_0130.txt",
  "script_log_261025_0230.txt",
  "script_log_261025_0330.txt",
  // New York: gap on 2025-03-09, ambiguous on 2025-11-02 (01:00-02:00).
  "script_log_090325_0230.txt",
  "script_log_090325_0130.txt",
  "script_log_021125_0130.txt",
];

const ZONES = ["UTC", "Europe/Berlin", "America/New_York", "Asia/Kolkata"];

const ENV_HEADS: Array<{ id: string; head: string }> = [
  { id: "marker-at-0-frontend", head: MARKER("frontend") },
  { id: "marker-at-0-campaign", head: MARKER("campaign") },
  { id: "marker-at-0-battle", head: MARKER("battle") },
  { id: "marker-mid-line", head: `line one\n<12.0s> ${MARKER("campaign")}\nline three` },
  { id: "unknown-configuration", head: MARKER("multiplayer") },
  { id: "uppercase", head: MARKER("campaign").toUpperCase() },
  { id: "wrong-spacing", head: "script libraries reloaded  in campaign configuration" },
  { id: "partial-marker", head: "script libraries reloaded in campaign" },
  { id: "empty", head: "" },
  { id: "two-markers-first-wins", head: `${MARKER("battle")}\n${MARKER("campaign")}` },
  { id: "embedded-in-word", head: `xscript libraries reloaded in campaign configurationx` },
  { id: "marker-without-leading-text", head: `${"a".repeat(100)}${MARKER("frontend")}` },
];

const FILENAME_FILTER = ["script_log_010125_1200.txt", ...FILE_NAMES, "script_log_é.txt", "script_log_a.txt"];

interface ListFile {
  name: string;
  content: ContentSpec;
  mtimeMs: number;
}
interface ListCase {
  id: string;
  tz: string;
  note?: string;
  files: ListFile[];
  dirs?: string[];
  /** Extra entries to leave out of the listing assertion: documents what is created. */
  steps: Array<
    | { op: "list" }
    | { op: "append"; name: string; content: ContentSpec; mtimeMs?: number }
    | { op: "rewrite"; name: string; content: ContentSpec; mtimeMs?: number }
    | { op: "remove"; name: string }
  >;
  changes?: Array<{ field: string; decision: string }>;
}

const T0 = 1_750_000_000_000;
const f = (name: string, content: ContentSpec, mtimeMs: number): ListFile => ({ name, content, mtimeMs });
const HEAD_BYTES = 8192;

const LIST_CASES: ListCase[] = [
  {
    id: "mixed-parsed-and-mtime-ordering",
    tz: "UTC",
    note: "parsedDate (local filename time) competes with mtimeMs of unparseable names and lua_mod_log.txt.",
    files: [
      f("script_log_010125_1200.txt", MARKER("campaign"), T0 - 90 * 86400_000),
      f("script_log_150625_0930.txt", MARKER("battle"), T0 - 100 * 86400_000),
      f("script_log_foo.txt", "", T0 - 50 * 86400_000),
      f("lua_mod_log.txt", MARKER("campaign"), T0 + 5_000),
      f("script_log_020125_1200.TXT", "uppercase ext: parses but is not a game log", T0),
      f("readme.txt", "ignored", T0),
      f("script_log_x.bak", "ignored", T0),
    ],
    dirs: ["script_log_dir.txt", "script_log_dir"],
    steps: [{ op: "list" }],
  },
  {
    id: "same-key-tie-break-by-name-desc",
    tz: "UTC",
    note: "Equal parsedDate/mtime keys fall back to name.localeCompare desc (en collation; ASCII-only here).",
    files: [
      f("script_log_a.txt", "", T0),
      f("script_log_B.txt", "", T0),
      f("script_log_c.txt", "", T0),
      f("script_log_9.txt", "", T0),
      f("script_log_10.txt", "", T0),
      f("script_log_Z1.txt", "", T0),
      f("script_log_z1.txt", "", T0),
      f("script_log__under.txt", "", T0),
      f("script_log_-dash.txt", "", T0),
    ],
    steps: [{ op: "list" }],
  },
  {
    id: "same-key-non-ascii-name",
    tz: "UTC",
    note: "Non-ASCII tie-break depends on the ICU collator; Rust uses whmm_core::collation (code point after letters).",
    files: [f("script_log_é.txt", "", T0), f("script_log_f.txt", "", T0), f("script_log_e.txt", "", T0)],
    steps: [{ op: "list" }],
    changes: [{ field: "steps[0].result order", decision: "D-COLLATION" }],
  },
  {
    id: "timezone-berlin-parsed-dates",
    tz: "Europe/Berlin",
    files: [
      f("script_log_300325_0230.txt", "dst gap: parsedDate undefined, falls back to mtime", T0),
      f("script_log_261025_0230.txt", "ambiguous hour", T0 - 1000),
      f("script_log_010725_1200.txt", "summer", T0 - 2000),
      f("script_log_010125_1200.txt", "winter", T0 - 3000),
    ],
    steps: [{ op: "list" }],
  },
  {
    id: "empty-folder",
    tz: "UTC",
    files: [],
    steps: [{ op: "list" }],
  },
  {
    id: "only-ignored-names",
    tz: "UTC",
    files: [f("readme.txt", "x", T0), f("Lua_mod_log.txt", "x", T0), f("script_log_020125_1200.TXT", "x", T0)],
    dirs: ["script_log_folder.txt"],
    steps: [{ op: "list" }],
  },
  {
    id: "environment-head-boundaries",
    tz: "UTC",
    note:
      "Head is the first 8192 bytes read as latin1. A marker ending exactly at byte 8192 is found; one crossing it is not " +
      "and, because the head was full, the missing result is cached for the path.",
    files: [
      f(
        "script_log_010125_0001.txt",
        { concat: [{ repeat: "a", count: HEAD_BYTES - MARKER("campaign").length }, MARKER("campaign")] },
        T0 + 1,
      ),
      f(
        "script_log_010125_0002.txt",
        { concat: [{ repeat: "a", count: HEAD_BYTES - MARKER("campaign").length + 1 }, MARKER("campaign")] },
        T0 + 2,
      ),
      f("script_log_010125_0003.txt", { concat: [{ repeat: "a", count: HEAD_BYTES }, MARKER("campaign")] }, T0 + 3),
      f("script_log_010125_0004.txt", { concat: [{ repeat: "b", count: 8191 }] }, T0 + 4),
      f("script_log_010125_0005.txt", MARKER("battle"), T0 + 5),
      f("script_log_010125_0006.txt", "", T0 + 6),
      f("script_log_010125_0007.txt", "no marker yet", T0 + 7),
      f("script_log_010125_0008.txt", { base64: Buffer.from([0xff, 0xfe, 0x80]).toString("base64") }, T0 + 8),
    ],
    steps: [{ op: "list" }],
  },
  {
    id: "environment-cache-settling",
    tz: "UTC",
    note:
      "An unsettled head (short, no marker) is re-read on every list; a found marker or a full head without one is " +
      "cached forever per path, even after the file changes (module-level cache, never evicted).",
    files: [
      f("script_log_010125_0010.txt", "starting", T0 + 10),
      f("script_log_010125_0011.txt", MARKER("frontend"), T0 + 11),
      f("script_log_010125_0012.txt", { repeat: "z", count: HEAD_BYTES + 10 }, T0 + 12),
      f("script_log_010125_0013.txt", "empty at first", T0 + 13),
    ],
    steps: [
      { op: "list" },
      { op: "append", name: "script_log_010125_0010.txt", content: ` ${MARKER("campaign")}`, mtimeMs: T0 + 100 },
      { op: "list" },
      { op: "rewrite", name: "script_log_010125_0010.txt", content: MARKER("battle"), mtimeMs: T0 + 200 },
      { op: "rewrite", name: "script_log_010125_0011.txt", content: MARKER("battle"), mtimeMs: T0 + 201 },
      { op: "rewrite", name: "script_log_010125_0012.txt", content: MARKER("battle"), mtimeMs: T0 + 202 },
      { op: "list" },
      { op: "remove", name: "script_log_010125_0013.txt" },
      { op: "list" },
    ],
  },
  {
    id: "findLatest-mtime-then-path-desc",
    tz: "UTC",
    note: "findLatestScriptLog takes any file starting with script_log_ (any extension) and orders by mtime then path desc.",
    files: [
      f("script_log_a.txt", "", T0),
      f("script_log_B.txt", "", T0),
      f("script_log_x.bak", "", T0 - 1),
      f("script_log_new.TXT", "", T0 + 50),
      f("script_log_new2.txt", "", T0 + 50),
      f("lua_mod_log.txt", "", T0 + 999),
      f("readme.txt", "", T0 + 999),
    ],
    dirs: ["script_log_dir"],
    steps: [{ op: "list" }],
  },
];

const FIND_ONLY_CASES: Array<{ id: string; files: ListFile[]; dirs?: string[] }> = [
  { id: "no-script-logs", files: [f("readme.txt", "", T0), f("lua_mod_log.txt", "", T0)], dirs: ["script_log_dir"] },
  { id: "single", files: [f("script_log_only.txt", "", T0)] },
];

const record = (entry: Record<string, unknown>) => entry;

const runList = async (root: string, tz: string) =>
  withTimeZone(tz, async () => {
    const logs = await listGameLogs(root);
    return logs.map((log) =>
      record({
        name: log.name,
        path: normalizeRoot(log.path, root),
        size: log.size,
        mtimeMs: log.mtimeMs,
        parsedDate: log.parsedDate ?? null,
        isScriptLog: log.isScriptLog,
        environment: log.environment ?? null,
      }),
    );
  });

const settle = async <T>(run: () => Promise<T>, root: string) => {
  try {
    return { ok: true as const, value: await run() };
  } catch (error) {
    return { ok: false as const, error: normalizeRoot(error instanceof Error ? error.message : String(error), root) };
  }
};

const findLatestName = async (root: string) => {
  const result = await settle(() => findLatestScriptLog(root), root);
  if (!result.ok) return { error: result.error };
  return { path: result.value === undefined ? null : normalizeRoot(result.value, root) };
};

export const buildLogPathsFixture = async () => {
  const timestamps = [] as unknown[];
  for (const tz of ZONES) {
    const rows = await withTimeZone(tz, () =>
      TIMESTAMP_NAMES.map((name) => ({ name, epochMs: parseScriptLogTimestamp(name) ?? null })),
    );
    timestamps.push({ tz, rows });
  }

  const listCases = [] as unknown[];
  for (const spec of LIST_CASES) {
    const root = makeTempRoot("whmm-s24-logs");
    try {
      const treeFiles: TreeFile[] = spec.files.map((file) => ({
        path: file.name,
        content: file.content,
        mtimeMs: file.mtimeMs,
      }));
      writeTree(root, { files: treeFiles, dirs: spec.dirs });
      const stepResults = [] as unknown[];
      for (const step of spec.steps) {
        if (step.op === "list") {
          stepResults.push({
            op: "list",
            result: await runList(root, spec.tz),
            findLatest: await withTimeZone(spec.tz, () => findLatestName(root)),
          });
          continue;
        }
        const target = nodePath.join(root, step.name);
        if (step.op === "remove") fs.rmSync(target);
        else {
          if (step.op === "append") fs.appendFileSync(target, materialize(step.content));
          else fs.writeFileSync(target, materialize(step.content));
          if (step.mtimeMs !== undefined) fs.utimesSync(target, new Date(step.mtimeMs), new Date(step.mtimeMs));
        }
        stepResults.push({ op: step.op });
      }
      listCases.push({
        id: spec.id,
        tz: spec.tz,
        note: spec.note,
        files: spec.files,
        dirs: spec.dirs ?? [],
        steps: spec.steps,
        results: stepResults,
        changes: spec.changes,
      });
    } finally {
      removeTempRoot(root);
    }
  }

  const findCases = [] as unknown[];
  for (const spec of FIND_ONLY_CASES) {
    const root = makeTempRoot("whmm-s24-logs");
    try {
      writeTree(root, {
        files: spec.files.map((file) => ({ path: file.name, content: file.content, mtimeMs: file.mtimeMs })),
        dirs: spec.dirs,
      });
      findCases.push({ ...spec, dirs: spec.dirs ?? [], result: await findLatestName(root) });
    } finally {
      removeTempRoot(root);
    }
  }

  const missing = makeTempRoot("whmm-s24-logs");
  removeTempRoot(missing);
  const errors = {
    findLatestMissingFolder: await settle(() => findLatestScriptLog(missing), missing),
    listMissingFolder: await settle(() => listGameLogs(missing), missing),
  };

  return {
    schema: "s24-log-paths/1",
    notes: [
      "Files carry content specs (string | {repeat,count} | {base64} | {concat}); mtimeMs is set with utimes. Paths are $ROOT-relative with forward slashes.",
      "timestamps: parseScriptLogTimestamp per time zone (process.env.TZ set before each batch). null means undefined.",
      "Error messages are Node's text (ENOENT scandir) with the folder replaced by $ROOT.",
    ],
    fileNameFilter: FILENAME_FILTER.map((name) => ({ name, isGameLogFileName: isGameLogFileName(name) })),
    timestamps,
    environmentHeads: ENV_HEADS.map(({ id, head }) => ({
      id,
      head,
      environment: parseGameLogEnvironment(head) ?? null,
    })),
    listCases,
    findLatestCases: findCases,
    errors,
  };
};
