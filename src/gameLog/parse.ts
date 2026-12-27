// Pure helpers for the Game Log tab. Renderer-side: no node: or fs imports.

export const OTHER_TAG = "(other)";

const PREFIX_PATTERN = /^\[([^\]]+)\] <([\d.]+)s> {1,5}/;
const ERROR_PATTERN = /script error|stack traceback|attempt to (index|call|perform|compare|concatenate)|\.lua:\d+:/i;

export type ParsedLine = { tag?: string; time?: string; body: string };
export type PrefixMode = "full" | "hideTimestamp" | "hideTagAndTimestamp";

/** `[tag] <150.8s>    <TABs>message` -> parts. Lines without that prefix have only a body. */
export const parseLine = (line: string): ParsedLine => {
  const match = PREFIX_PATTERN.exec(line);
  if (!match) return { body: line };
  return { tag: match[1], time: match[2], body: line.slice(match[0].length) };
};

/** Removes the prefix per mode. The scripts' own leading TABs are kept. */
export const stripPrefix = (line: string, mode: PrefixMode): string => {
  if (mode === "full") return line;
  const match = PREFIX_PATTERN.exec(line);
  if (!match) return line;
  if (mode === "hideTagAndTimestamp") return line.slice(match[0].length);
  // Hide timestamp only: keep the tag, drop "<150.8s>" and the spacing after it.
  const tag = /^\[[^\]]+\]/.exec(line)?.[0] ?? "";
  return `${tag} ${line.slice(match[0].length)}`;
};

export const isErrorLine = (line: string) => ERROR_PATTERN.test(line);

const ERROR_START_PATTERN = /script error/i;
/** A SCRIPT ERROR's "stack traceback:" follows about 4 lines later; matches this close belong to the same error. */
const ERROR_GROUP_LINES = 6;

/** Running error count while walking the lines of a log. */
type ErrorCountState = { errors: number; linesSinceMatch: number };
const initialErrorCountState = (): ErrorCountState => ({ errors: 0, linesSinceMatch: ERROR_GROUP_LINES + 1 });

/** Advances the state by one line; true when that line starts a new error. */
const stepErrorCount = (state: ErrorCountState, line: string): boolean => {
  state.linesSinceMatch++;
  if (!ERROR_PATTERN.test(line)) return false;
  const isStart = ERROR_START_PATTERN.test(line) || state.linesSinceMatch > ERROR_GROUP_LINES;
  if (isStart) state.errors++;
  state.linesSinceMatch = 0;
  return isStart;
};

/**
 * Indexes of the lines that start an error: a SCRIPT ERROR line, or an error line not just after another one.
 * `count_errors` (`game_logs.rs`) follows the same rule.
 */
export const errorStartLines = (lines: readonly string[]): number[] => {
  const state = initialErrorCountState();
  const starts: number[] = [];
  lines.forEach((line, index) => {
    if (stepErrorCount(state, line)) starts.push(index);
  });
  return starts;
};

const SCRIPT_ERROR_HEADER_PATTERN = /^\s*BIG FAT SCRIPT ERROR\s*$/;
/** `[string "script\campaign\mod\x.lua"]:123: message`, at the start of the line. */
const SCRIPT_MESSAGE_PATTERN = /^\s*\[string "(script[\\/][^"]+\.lua)"\]:\d+:/i;
const SCRIPT_MESSAGE_LINES = 3;

/**
 * For each pj_console "BIG FAT SCRIPT ERROR" header line: the script its error message names. The traceback's paths are
 * never used, and a header whose message has not arrived yet has no entry.
 */
export const findScriptErrors = (lines: readonly string[]): Map<number, string> => {
  const scripts = new Map<number, string>();
  lines.forEach((line, index) => {
    if (!line.includes("BIG FAT SCRIPT ERROR") || !SCRIPT_ERROR_HEADER_PATTERN.test(parseLine(line).body)) return;
    for (let next = index + 1; next <= index + SCRIPT_MESSAGE_LINES && next < lines.length; next++) {
      const { body } = parseLine(lines[next]);
      const script = SCRIPT_MESSAGE_PATTERN.exec(body)?.[1];
      if (script) {
        scripts.set(index, script);
        return;
      }
      if (/stack traceback:|script error/i.test(body)) return;
    }
  });
  return scripts;
};

export const tagOf = (line: string): string => parseLine(line).tag ?? OTHER_TAG;

export const compileQuery = (
  pattern: string,
  options: { isRegex: boolean; caseSensitive: boolean },
): RegExp | { error: string } | undefined => {
  if (!pattern) return undefined;
  try {
    return new RegExp(
      options.isRegex ? pattern : pattern.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"),
      options.caseSensitive ? "" : "i",
    );
  } catch (error) {
    return { error: error instanceof Error ? error.message : "Invalid regular expression" };
  }
};

export const isCompileError = (value: ReturnType<typeof compileQuery>): value is { error: string } =>
  value !== undefined && !(value instanceof RegExp);

export type VisibleRow = { kind: "line"; index: number } | { kind: "separator" };

/**
 * Which tags are shown. "hide" lists hidden tags, so a tag that appears later shows up; "only" lists the
 * shown tags, so after "show only" a new tag stays hidden.
 */
export type TagFilter = { mode: "hide" | "only"; tags: ReadonlySet<string> };

export const ALL_TAGS: TagFilter = { mode: "hide", tags: new Set() };

export const isTagShown = (filter: TagFilter, tag: string) =>
  filter.mode === "only" ? filter.tags.has(tag) : !filter.tags.has(tag);

export const isTagFilterActive = (filter: TagFilter) => filter.mode === "only" || filter.tags.size > 0;

/** Shows or hides one tag, leaving the others as they are. */
export const setTagShown = (filter: TagFilter, tag: string, isShown: boolean): TagFilter => {
  if (isTagShown(filter, tag) === isShown) return filter;
  const tags = new Set(filter.tags);
  if (tags.has(tag)) tags.delete(tag);
  else tags.add(tag);
  return { mode: filter.mode, tags };
};

export const toggleTag = (filter: TagFilter, tag: string) => setTagShown(filter, tag, !isTagShown(filter, tag));

/** Shows only this tag; doing it again on the only shown tag shows every tag. */
export const soloTag = (filter: TagFilter, tag: string): TagFilter =>
  filter.mode === "only" && filter.tags.size === 1 && filter.tags.has(tag)
    ? ALL_TAGS
    : { mode: "only", tags: new Set([tag]) };

export type FilterOptions = {
  include?: RegExp;
  exclude?: RegExp;
  tagFilter?: TagFilter;
  context?: number;
};

/** Counts per tag, with unprefixed lines under OTHER_TAG. */
export const countTags = (lines: readonly string[]): Map<string, number> => {
  const counts = new Map<string, number>();
  for (const line of lines) {
    const tag = tagOf(line);
    counts.set(tag, (counts.get(tag) ?? 0) + 1);
  }
  return counts;
};

/**
 * Hidden channels and the exclude pattern remove lines outright. The include pattern selects lines
 * to keep and, like `grep -C`, pulls in `context` surrounding visible lines (overlapping hunks
 * merge, a separator marks each gap). Context never resurrects a hidden or excluded line.
 */
export const filterLines = (lines: readonly string[], options: FilterOptions): VisibleRow[] => {
  const { include, exclude, tagFilter, context = 0 } = options;
  const filtersTags = !!tagFilter && isTagFilterActive(tagFilter);
  const visible: number[] = [];
  for (let index = 0; index < lines.length; index++) {
    const line = lines[index];
    if (filtersTags && !isTagShown(tagFilter, tagOf(line))) continue;
    if (exclude && exclude.test(line)) continue;
    visible.push(index);
  }

  if (!include) return visible.map((index) => ({ kind: "line", index }));

  const n = Math.max(0, Math.floor(context));
  const keep = new Uint8Array(visible.length);
  for (let position = 0; position < visible.length; position++) {
    if (!include.test(lines[visible[position]])) continue;
    const end = Math.min(visible.length - 1, position + n);
    for (let marked = Math.max(0, position - n); marked <= end; marked++) keep[marked] = 1;
  }

  const rows: VisibleRow[] = [];
  let lastPosition = -1;
  for (let position = 0; position < visible.length; position++) {
    if (!keep[position]) continue;
    if (lastPosition !== -1 && position > lastPosition + 1) rows.push({ kind: "separator" });
    rows.push({ kind: "line", index: visible[position] });
    lastPosition = position;
  }
  return rows;
};
