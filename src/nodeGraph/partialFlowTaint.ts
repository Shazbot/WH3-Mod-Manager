/**
 * Provenance of partly read tables inside a flow run (main process only; uses node:async_hooks).
 *
 * A DB or LOC file whose parser stopped partway keeps its complete rows and carries a `parseError`.
 * Flows may read and use those rows, but nothing derived from them may be saved. This module tracks
 * the derivation next to the node results instead of inside the payloads:
 *
 * - every node runs inside an AsyncLocalStorage scope; each partial file it touches is recorded there;
 * - the finished NodeExecutionResult gets a ResultTaint in a WeakMap keyed by the result object;
 * - the graph executor feeds a node the taint of the live edges that built its input;
 * - a node that does nothing special outputs (input taint + taint it read), so unknown node types
 *   over-block. Only the nodes listed in docs/FLOWS.md narrow that, per table entry;
 * - sinks call one of the `clear*Sink` functions BEFORE they create or write anything, and only the
 *   guarded writers in src/flowGuardedWrites.ts accept the resulting clearance.
 *
 * Nothing here is part of the payloads sent to the renderer.
 */
import { AsyncLocalStorage } from "node:async_hooks";

export interface PartialSource {
  /** Packed file name of the partly read file. */
  file: string;
  /** Pack that carried it, when known. */
  pack?: string;
  reason: string;
  /** The input's provenance could not be established (single-node run, missing result record). */
  unverified?: boolean;
}

export type TaintSet = readonly PartialSource[];
export const CLEAN: TaintSet = Object.freeze([]);

/**
 * Taint of one payload. An entry's effective taint is `base` plus its own `tables[i]` (when `tables`
 * is aligned with the payload's table list). `ghost` is taint of entries that no longer exist but
 * whose absence may matter: an output that ends up with no entries at all is still derived from it.
 */
export interface DataTaint {
  base: TaintSet;
  tables?: readonly TaintSet[];
  ghost?: TaintSet;
}
export const CLEAN_DATA: DataTaint = Object.freeze({ base: CLEAN });

export interface ResultTaint {
  data: DataTaint;
  /** Multi-output nodes (Generate Rows, Multi-Filter): taint of `data[handle]`. */
  byHandle?: Record<string, DataTaint>;
  /** Taint of `elseData`. */
  else?: DataTaint;
}

/** Taint of what a node received, shaped like the input it was given. */
export interface InputTaint {
  /** The caller could not supply provenance (single-node IPC). Sinks refuse, everything else over-blocks. */
  untrusted?: boolean;
  single?: DataTaint;
  list?: readonly DataTaint[];
  handles?: Record<string, DataTaint>;
}

/** Hand-chained calls (tests, tools) that never claimed provenance. Graph runs never use this. */
export const DIRECT_CALL_INPUT: InputTaint = Object.freeze({});
/** Single-node IPC: the renderer chose the input and nothing can vouch for it. */
export const UNTRUSTED_INPUT: InputTaint = Object.freeze({ untrusted: true });

const UNVERIFIED_SOURCE: PartialSource = Object.freeze({
  file: "<unverified input>",
  reason: "the provenance of this data is unknown",
  unverified: true,
});
export const UNVERIFIED: TaintSet = Object.freeze([UNVERIFIED_SOURCE]);
const UNVERIFIED_RESULT: ResultTaint = Object.freeze({ data: Object.freeze({ base: UNVERIFIED }) });

const sameFile = (left: PartialSource, right: PartialSource) => left.file.toLowerCase() === right.file.toLowerCase();

/** Adds `source` to `list` unless an equal or more specific entry exists. Returns whether `list` changed. */
const addSource = (list: PartialSource[], source: PartialSource): boolean => {
  for (let index = 0; index < list.length; index++) {
    const existing = list[index];
    if (!sameFile(existing, source)) continue;
    if (existing.pack?.toLowerCase() === source.pack?.toLowerCase()) return false;
    if (!source.pack) return false;
    if (!existing.pack) {
      list[index] = source;
      return true;
    }
  }
  list.push(source);
  return true;
};

export const unionTaint = (...sets: ReadonlyArray<TaintSet | undefined>): TaintSet => {
  let only: TaintSet | undefined;
  let merged: PartialSource[] | undefined;
  for (const set of sets) {
    if (!set || set.length === 0) continue;
    if (!only && !merged) {
      only = set;
      continue;
    }
    if (!merged) {
      merged = [];
      for (const source of only!) addSource(merged, source);
      only = undefined;
    }
    for (const source of set) addSource(merged, source);
  }
  return merged ?? only ?? CLEAN;
};

export const dataWhole = (data: DataTaint | undefined): TaintSet => {
  if (!data) return CLEAN;
  if (!data.tables && !data.ghost) return data.base;
  return unionTaint(data.base, ...(data.tables ?? []), data.ghost);
};

/** Effective taint of entry `index` of a payload with `count` entries. Misaligned data counts as the whole. */
export const entryTaint = (data: DataTaint | undefined, index: number, count: number): TaintSet => {
  if (!data) return CLEAN;
  if (!data.tables) return data.base;
  if (data.tables.length !== count) return dataWhole(data);
  return unionTaint(data.base, data.tables[index]);
};

export const inputWholeTaint = (input: InputTaint): TaintSet => {
  const parts: TaintSet[] = [];
  if (input.untrusted) parts.push(UNVERIFIED);
  if (input.single) parts.push(dataWhole(input.single));
  for (const item of input.list ?? []) parts.push(dataWhole(item));
  for (const item of Object.values(input.handles ?? {})) parts.push(dataWhole(item));
  return unionTaint(...parts);
};

/**
 * Taint of an output made of `sourceIndexes` of an input with `count` entries (one source per output
 * entry; an entry made from several inputs lists them in `groups`). Inputs not used move to `ghost`.
 */
export const selectEntries = (
  input: DataTaint | undefined,
  count: number,
  groups: ReadonlyArray<number | readonly number[]>,
  options: { keepDroppedAsGhost?: boolean } = {},
): DataTaint => {
  if (!input) return CLEAN_DATA;
  if (!input.tables || input.tables.length !== count) return { base: dataWhole(input) };
  const used = new Set<number>();
  const tables = groups.map((group) => {
    const indexes = typeof group === "number" ? [group] : group;
    for (const index of indexes) used.add(index);
    return unionTaint(...indexes.map((index) => input.tables![index]));
  });
  let ghost = input.ghost;
  if (options.keepDroppedAsGhost !== false) {
    const dropped: TaintSet[] = [];
    for (let index = 0; index < count; index++) if (!used.has(index)) dropped.push(input.tables[index]);
    ghost = unionTaint(ghost, ...dropped);
  }
  return { base: input.base, tables, ...(ghost && ghost.length > 0 ? { ghost } : {}) };
};

/** Taint of several payloads whose table lists were concatenated in order. */
export const concatEntries = (parts: ReadonlyArray<{ taint: DataTaint; count: number }>): DataTaint => {
  const tables: TaintSet[] = [];
  const ghosts: TaintSet[] = [];
  for (const { taint, count } of parts) {
    if (taint.ghost) ghosts.push(taint.ghost);
    if (count === 0) {
      ghosts.push(dataWhole(taint));
      continue;
    }
    for (let index = 0; index < count; index++) tables.push(entryTaint(taint, index, count));
  }
  const ghost = unionTaint(...ghosts);
  return { base: CLEAN, tables, ...(ghost.length > 0 ? { ghost } : {}) };
};

// ---------------------------------------------------------------------------------------------
// Per-node scope
// ---------------------------------------------------------------------------------------------

export interface NodeTaintScope {
  input: InputTaint;
  /** Partial files this node touched (cache hits included). */
  reads: PartialSource[];
  /** Set by nodes that narrow; undefined means the safe default (input + reads on every output). */
  output?: ResultTaint;
  /** The narrowing node already accounted for every read (Table Selection analyses them itself). */
  readsReviewed?: boolean;
}

const storage = new AsyncLocalStorage<NodeTaintScope>();

export const createTaintScope = (input: InputTaint | undefined): NodeTaintScope => ({
  input: input ?? DIRECT_CALL_INPUT,
  reads: [],
});

export const runInTaintScope = <T>(scope: NodeTaintScope, run: () => T): T => storage.run(scope, run);
export const getTaintScope = (): NodeTaintScope | undefined => storage.getStore();

const packOfFile = new WeakMap<object, string>();
/** Remembers which pack a PackedFile came from, so a later row read can name it. */
export const notePackedFilePack = (file: object, packPath: string | undefined) => {
  if (packPath) packOfFile.set(file, packPath);
};

export const isPartialFile = (file: { readOnly?: boolean; parseError?: string } | undefined): boolean =>
  !!file && (file.readOnly === true || !!file.parseError);

export const partialSourceOf = (
  file: { name: string; readOnly?: boolean; parseError?: string },
  packPath?: string,
): PartialSource => ({
  file: file.name,
  ...((packPath ?? packOfFile.get(file)) ? { pack: packPath ?? packOfFile.get(file) } : {}),
  reason: file.parseError || "table is read-only",
});

/** Records a partial file the running node used. Cheap when the file is complete or no node runs. */
export const recordPartialFile = (
  file: { name: string; readOnly?: boolean; parseError?: string },
  packPath?: string,
): void => {
  if (!isPartialFile(file)) return;
  const scope = storage.getStore();
  if (scope) addSource(scope.reads, partialSourceOf(file, packPath));
};

export const recordTaint = (taint: TaintSet): void => {
  const scope = storage.getStore();
  if (!scope) return;
  for (const source of taint) addSource(scope.reads, source);
};

/** What the running node has been exposed to so far: its inputs plus everything it read. */
export const currentExposure = (): TaintSet => {
  const scope = storage.getStore();
  return scope ? unionTaint(inputWholeTaint(scope.input), scope.reads) : CLEAN;
};

export const setNarrowedOutput = (output: ResultTaint, options: { readsReviewed?: boolean } = {}): void => {
  const scope = storage.getStore();
  if (!scope) return;
  scope.output = output;
  if (options.readsReviewed) scope.readsReviewed = true;
};

/** The taint of the running node's single input payload (`undefined` outside a node). */
export const currentSingleInput = (): DataTaint | undefined => storage.getStore()?.input.single;

// ---------------------------------------------------------------------------------------------
// Counters: globalCounterTracking spans flows, so its taint does too
// ---------------------------------------------------------------------------------------------

const counterTaintByColumn = new Map<string, TaintSet>();

/** Counter output depends on the numbers already used for `sourceColumn`, whichever flow used them. */
export const readAndMergeCounterTaint = (sourceColumn: string): void => {
  const prior = counterTaintByColumn.get(sourceColumn) ?? CLEAN;
  recordTaint(prior);
  const exposure = currentExposure();
  if (exposure.length > 0 || prior.length > 0) counterTaintByColumn.set(sourceColumn, unionTaint(prior, exposure));
};

export const resetCounterTaint = (): void => counterTaintByColumn.clear();

// ---------------------------------------------------------------------------------------------
// Result records
// ---------------------------------------------------------------------------------------------

const resultTaints = new WeakMap<object, ResultTaint>();
const partialSaveRefusals = new WeakSet<object>();

export const setResultTaint = (result: object, taint: ResultTaint): void => {
  resultTaints.set(result, taint);
};
/** Taint recorded for a node result; results with no record fail closed. */
export const getResultTaint = (result: object): ResultTaint => resultTaints.get(result) ?? UNVERIFIED_RESULT;

/** Main-process check: did this node result refuse a save because of partly read data? */
export const isPartialSaveRefusal = (result: object | undefined | null): boolean =>
  !!result && partialSaveRefusals.has(result);
export const markPartialSaveRefusal = <T extends object>(result: T): T => {
  partialSaveRefusals.add(result);
  return result;
};

export class PartialSaveRefusal extends Error {
  constructor(
    message: string,
    readonly sources: TaintSet,
  ) {
    super(message);
    this.name = "PartialSaveRefusal";
  }
}

/** Taint of all outputs when a node did nothing special, or the narrowed one with unreviewed reads folded in. */
export const finalizeResultTaint = (scope: NodeTaintScope): ResultTaint => {
  const exposure = unionTaint(inputWholeTaint(scope.input), scope.reads);
  const narrowed = scope.output;
  if (!narrowed) return { data: { base: exposure }, else: { base: exposure } };
  if (scope.readsReviewed || scope.reads.length === 0) return withUntrustedBase(narrowed, scope);

  const covered = unionTaint(
    dataWhole(narrowed.data),
    dataWhole(narrowed.else),
    ...Object.values(narrowed.byHandle ?? {}).map(dataWhole),
  );
  // Mods share table file names, so a read that knows its pack is only covered by the same pack.
  const missing = scope.reads.filter(
    (read) =>
      !covered.some(
        (source) =>
          sameFile(source, read) && (!read.pack || source.pack?.toLowerCase() === read.pack.toLowerCase()),
      ),
  );
  if (missing.length === 0) return withUntrustedBase(narrowed, scope);
  const extra = unionTaint(missing);
  const widen = (data: DataTaint): DataTaint => ({ ...data, base: unionTaint(data.base, extra) });
  return withUntrustedBase(
    {
      data: widen(narrowed.data),
      ...(narrowed.else ? { else: widen(narrowed.else) } : {}),
      ...(narrowed.byHandle
        ? { byHandle: Object.fromEntries(Object.entries(narrowed.byHandle).map(([key, value]) => [key, widen(value)])) }
        : {}),
    },
    scope,
  );
};

/** An untrusted input must stay visible on every output, narrowed or not. */
const withUntrustedBase = (output: ResultTaint, scope: NodeTaintScope): ResultTaint => {
  if (!scope.input.untrusted) return output;
  const widen = (data: DataTaint): DataTaint => ({ ...data, base: unionTaint(data.base, UNVERIFIED) });
  return {
    data: widen(output.data),
    ...(output.else ? { else: widen(output.else) } : {}),
    ...(output.byHandle
      ? { byHandle: Object.fromEntries(Object.entries(output.byHandle).map(([key, value]) => [key, widen(value)])) }
      : {}),
  };
};

// ---------------------------------------------------------------------------------------------
// Sinks
// ---------------------------------------------------------------------------------------------

declare const clearanceBrand: unique symbol;
/** Proof that a sink checked its data. Only the guarded writers accept one. */
export interface SinkClearance {
  readonly [clearanceBrand]: true;
  readonly label: string;
}
const issuedClearances = new WeakSet<object>();
const issueClearance = (label: string): SinkClearance => {
  const clearance = Object.freeze({ label }) as unknown as SinkClearance;
  issuedClearances.add(clearance);
  return clearance;
};
export const isIssuedClearance = (value: unknown): value is SinkClearance =>
  typeof value === "object" && value !== null && issuedClearances.has(value);

export const describePartialSources = (sources: TaintSet): string => {
  const first = sources[0];
  if (first.unverified) {
    return "the provenance of its input is unknown (a single node was run on its own); run the whole flow instead";
  }
  const more = sources.length > 1 ? ` (and ${sources.length - 1} more partial file${sources.length > 2 ? "s" : ""})` : "";
  return `it is derived from partial table '${first.file}'${first.pack ? ` from ${first.pack}` : ""}: ${first.reason}${more}`;
};

const refuse = (label: string, sources: TaintSet): never => {
  throw new PartialSaveRefusal(`Cannot save from ${label}: ${describePartialSources(sources)}`, sources);
};

export interface SinkTableEntry {
  name?: string;
  fileName?: string;
  outputFileName?: string;
  /** The entry is an explicit raw-byte copy (outputFileName with a buffer). */
  raw: boolean;
  sourcePack?: string;
  packedFileName?: string;
}

const isOwnMarker = (source: PartialSource, entry: SinkTableEntry): boolean => {
  const names = [entry.packedFileName, entry.name, entry.fileName, entry.outputFileName]
    .filter((value): value is string => !!value)
    .map((value) => value.toLowerCase());
  if (!names.includes(source.file.toLowerCase())) return false;
  if (source.pack && entry.sourcePack && source.pack.toLowerCase() !== entry.sourcePack.toLowerCase()) return false;
  return true;
};

/**
 * Save Changes with a TableSelection. Each entry is checked on its own; one tainted entry refuses the
 * whole node. A raw entry ignores only its own file's marker. A selection with no entries at all is
 * refused when it is derived from partial data, because the save would be empty because of it.
 */
export const clearTableSelectionSink = (label: string, entries: readonly SinkTableEntry[]): SinkClearance => {
  const scope = storage.getStore();
  if (scope) {
    const input = scope.input;
    if (input.untrusted) refuse(label, UNVERIFIED);
    const data = input.single;
    for (let index = 0; index < entries.length; index++) {
      let taint = entryTaint(data, index, entries.length);
      if (taint.length > 0 && entries[index].raw) taint = taint.filter((source) => !isOwnMarker(source, entries[index]));
      if (taint.length > 0) refuse(label, taint);
    }
    if (entries.length === 0) {
      const whole = unionTaint(dataWhole(data), scope.reads);
      if (whole.length > 0) refuse(label, whole);
    }
  }
  return issueClearance(label);
};

/** A save that found nothing to write although partial data was involved is refused, not reported as a no-op. */
export const assertEmptySaveIsNotPartial = (label: string): void => {
  const scope = storage.getStore();
  if (!scope) return;
  const whole = currentExposure();
  if (whole.length > 0) refuse(label, whole);
};

/** Sinks that take the whole payload: ChangedColumnSelection, Text, Dump to TSV, Native Patch. */
export const clearWholeSink = (label: string): SinkClearance => {
  const exposure = currentExposure();
  if (exposure.length > 0) refuse(label, exposure);
  return issueClearance(label);
};
