import { materialize, type ContentSpec } from "./content";

// Virtual game folder for the campaign-load poll harness. Kept free of src imports: the test file's vi.mock
// factories import this module, and importing campaignLoadTiming here would deadlock on the mocked logPaths.

export const START_MS = 1_800_000_000_000;
export const VIRTUAL_GAME_PATH = "$VIRTUAL/game";

export interface FileEvent {
  atMs: number;
  content: ContentSpec;
  /** Defaults to START_MS + atMs (the write time). */
  mtimeMs?: number;
}
export interface VirtualFile {
  name: string;
  events: FileEvent[];
  /** Name read attempts throw for between [fromMs, toMs). */
  readFailsBetweenMs?: [number, number];
}
export interface Scenario {
  id: string;
  note?: string;
  /** Relative to START_MS. */
  sinceOffsetMs: number;
  /** A number, or "Infinity" for the non-finite JSON case. */
  timeoutMs: number | "Infinity";
  pollIntervalMs?: number;
  exitGraceMs?: number;
  files: VirtualFile[];
  /** Game running flag changes; running at 0 unless listed. */
  running?: Array<{ fromMs: number; running: boolean }>;
  listFailsBetweenMs?: [number, number];
  changes?: Array<{ field: string; decision: string }>;
}

export interface World {
  scenario: Scenario;
  now: () => number;
}
export let world: World | undefined;
export const setWorld = (next: World | undefined) => {
  world = next;
};
export const stats = { lists: [] as number[], reads: [] as Array<{ atMs: number; name: string; bytes: number }> };

export const elapsed = () => Date.now() - START_MS;
const between = (range: [number, number] | undefined, t: number) => !!range && t >= range[0] && t < range[1];

const stateOf = (file: VirtualFile, t: number) => {
  let latest: FileEvent | undefined;
  for (const event of file.events) if (event.atMs <= t) latest = event;
  if (!latest) return undefined;
  return { content: materialize(latest.content), mtimeMs: latest.mtimeMs ?? START_MS + latest.atMs };
};

/** Mock for logPaths.listGameLogs. */
export const virtualListGameLogs = async (gamePath: string) => {
  const t = elapsed();
  stats.lists.push(t);
  if (!world) throw new Error("no scenario");
  if (between(world.scenario.listFailsBetweenMs, t)) throw new Error("EBUSY: simulated listing failure");
  const out = [];
  for (const file of world.scenario.files) {
    const state = stateOf(file, t);
    if (!state) continue;
    out.push({
      name: file.name,
      path: `${gamePath}/${file.name}`,
      size: state.content.length,
      mtimeMs: state.mtimeMs,
      isScriptLog: file.name !== "lua_mod_log.txt",
    });
  }
  // listGameLogs sorts newest first; the waiter re-sorts by mtime itself.
  return out.sort((a, b) => b.mtimeMs - a.mtimeMs);
};

/** Mock for fs.promises.readFile; undefined means "not a virtual path". */
export const virtualReadFile = async (filePath: string, encoding?: string): Promise<string | undefined> => {
  if (!filePath.startsWith(`${VIRTUAL_GAME_PATH}/`) || !world) return undefined;
  const name = filePath.slice(VIRTUAL_GAME_PATH.length + 1);
  const t = elapsed();
  const file = world.scenario.files.find((candidate) => candidate.name === name);
  const state = file ? stateOf(file, t) : undefined;
  if (!file || !state) throw new Error(`ENOENT: ${name}`);
  if (between(file.readFailsBetweenMs, t)) throw new Error("EBUSY: simulated read failure");
  stats.reads.push({ atMs: t, name, bytes: state.content.length });
  return encoding === "utf8" ? state.content.toString("utf8") : (state.content as unknown as string);
};
