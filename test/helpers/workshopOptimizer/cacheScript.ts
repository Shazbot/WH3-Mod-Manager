import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { vi } from "vitest";

import { makePathNormalizer, mapStrings } from "./goldenIo";
import type { OptimizerModules } from "./modules";

/**
 * Data-driven scripts for `WorkshopOptimizerCache`: each step sets the fixed clock, runs one operation on a
 * temp root and records its result. After every step, files written during it (their real mtime is far in
 * the future of the fixture clock) get the clock as mtime, then explicit `setMtime` steps apply the table.
 * The Rust harness does the same: `$ROOT` is the cache root, `$SRC` a second temp folder for source packs.
 */

export const DAY = 24 * 60 * 60 * 1000;
export const CLOCK_START = 1_700_000_000_000;
/** Real mtimes are above this, fixture clock values below it. */
const REAL_MTIME_FLOOR = 1_750_000_000_000;

export const cacheKeyHex = (n: number) => n.toString(16).padStart(32, "0");

export type CacheStep = { at?: number } & (
  | { op: "newCache"; budgetBytes?: number; maxEntriesPerSource?: number }
  /** Add an entry like the housekeeping tests: source file, tmp pack of `bytes` filled with `id`, commit, report, unpinAll. */
  | { op: "add"; id: number; name: string; bytes?: number; profile?: string; missing?: boolean }
  | {
      op: "commit";
      key: string;
      sourceName: string;
      sourcePath: string;
      profile: string;
      bytes: number;
      fill?: number;
      hostVersion?: string;
      outputVersion?: number;
      relevantConsumers?: string[];
      summary?: Record<string, number>;
      /** Report file (in `$SRC`) copied next to the entry. */
      report?: string;
      unpinAfter?: boolean;
    }
  | { op: "writeFile"; area: "root" | "src"; path: string; text?: string; fill?: { byte: number; size: number } }
  | { op: "removeFile"; area: "root" | "src"; path: string }
  | { op: "setMtime"; area: "root" | "src"; path: string; mtimeMs: number }
  | { op: "lookup"; key: string }
  | { op: "lookupFailure"; key: string }
  | { op: "recordFailure"; key: string; message: string; source?: { name: string; path: string } }
  | { op: "resolveAlias"; key: string }
  | { op: "writeAlias"; exact: string; narrow: string }
  | { op: "pin"; key: string }
  | { op: "unpinAll" }
  | { op: "evict" }
  | { op: "housekeep"; missing?: string[] }
  | { op: "cleanTemp"; olderThanMs?: number }
  | { op: "getInfo" }
  | { op: "clear" }
  | { op: "listEntries" }
  | { op: "listReportNames" }
  | { op: "files" }
  | { op: "reportPathFor"; name: string }
  | { op: "removeLegacy" }
  | { op: "failRmOnce"; suffix: string; code: string }
);

export interface CacheScenario {
  name: string;
  budgetBytes?: number;
  maxEntriesPerSource?: number;
  steps: CacheStep[];
}

export const walk = (directory: string): string[] => {
  const result: string[] = [];
  if (!fs.existsSync(directory)) return result;
  for (const entry of fs.readdirSync(directory, { withFileTypes: true })) {
    const full = path.join(directory, entry.name);
    if (entry.isDirectory()) result.push(...walk(full));
    else result.push(full);
  }
  return result;
};

export const stamp = (file: string, mtimeMs: number) => fs.utimesSync(file, mtimeMs / 1000, mtimeMs / 1000);

const readOnly = (file: string) => (fs.statSync(file).mode & 0o200) === 0;


/** Every file under `root`: path, size, read-only flag, first byte of packs, text and parsed json of the rest. */
export const dumpCacheRoot = (
  root: string,
  normalizeText: (text: string) => string,
  normalizeValue: (value: unknown) => unknown,
) => {
  const aliasCount = walk(path.join(root, "aliases")).length;
  return walk(root)
    .map((file) => path.relative(root, file).split(path.sep).join("/"))
    .sort()
    .map((relative) => {
      const full = path.join(root, ...relative.split("/"));
      const stats = fs.statSync(full);
      const entry: Record<string, unknown> = { path: relative, size: stats.size, readOnly: readOnly(full) };
      if (relative.endsWith(".pack")) {
        entry.firstByte = stats.size > 0 ? fs.readFileSync(full)[0] : null;
      } else if (!relative.startsWith("aliases/") || aliasCount <= 40) {
        const text = fs.readFileSync(full, "utf8");
        let parsed: unknown;
        try {
          parsed = relative.endsWith(".json") ? normalizeValue(JSON.parse(text)) : undefined;
        } catch {
          parsed = undefined;
        }
        if (parsed !== undefined) {
          entry.json = parsed;
          entry.text = normalizeText(JSON.stringify(parsed));
        } else entry.text = normalizeText(text);
      }
      return entry;
    });
};

/** Files written during a step (real mtime) get the fixture clock as mtime. */
export const stampClockFiles = (directories: string[], clock: number) => {
  for (const directory of directories) {
    for (const file of walk(directory)) {
      if (fs.statSync(file).mtimeMs > REAL_MTIME_FLOOR) stamp(file, clock);
    }
  }
};

export const runCacheScenario = async (modules: OptimizerModules, scenario: CacheScenario) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "whmm-s20-root-"));
  const src = fs.mkdtempSync(path.join(os.tmpdir(), "whmm-s20-src-"));
  const resolve = (area: "root" | "src", relative: string) => path.join(area === "root" ? root : src, ...relative.split("/"));
  const placeholders = (text: string) => text.replace(/^\$SRC\//, "").replace(/^\$ROOT\//, "");
  const toReal = (text: string) =>
    text.startsWith("$SRC/") ? resolve("src", placeholders(text)) : text.startsWith("$ROOT/") ? resolve("root", placeholders(text)) : text;
  const normalizeText = makePathNormalizer([
    [root, "$ROOT"],
    [src, "$SRC"],
  ]);
  const normalizeValue = (value: unknown) => mapStrings(value, normalizeText);

  let clock = CLOCK_START;
  let options = { budgetBytes: scenario.budgetBytes, maxEntriesPerSource: scenario.maxEntriesPerSource };
  const newCache = () => new modules.cache.WorkshopOptimizerCache({ root, now: () => clock, ...options });
  let cache = newCache();
  const results: unknown[] = [];
  const spies: { mockRestore: () => void }[] = [];

  const applyClockMtimes = () => {
    for (const area of [root, src]) {
      for (const file of walk(area)) {
        if (fs.statSync(file).mtimeMs > REAL_MTIME_FLOOR) stamp(file, clock);
      }
    }
  };

  try {
    for (const step of scenario.steps) {
      if (step.at !== undefined) clock = step.at;
      let result: unknown = null;
      switch (step.op) {
        case "newCache":
          options = { budgetBytes: step.budgetBytes, maxEntriesPerSource: step.maxEntriesPerSource };
          cache = newCache();
          break;
        case "add": {
          await cache.ensureDirectories();
          const sourcePath = resolve("src", step.name);
          if (!step.missing) fs.writeFileSync(sourcePath, "source");
          const temporary = cache.newTempPath(`${step.id}.pack`);
          fs.writeFileSync(temporary, Buffer.alloc(step.bytes ?? 10, step.id));
          await cache.commit(cacheKeyHex(step.id), temporary, {
            sourceName: step.name,
            sourcePath,
            profile: step.profile ?? "p",
          });
          fs.writeFileSync(cache.reportPathFor(step.name), "report");
          cache.unpinAll();
          break;
        }
        case "commit": {
          await cache.ensureDirectories();
          const temporary = cache.newTempPath(`${step.key}.pack`);
          fs.writeFileSync(temporary, Buffer.alloc(step.bytes, step.fill ?? 7));
          const meta: Record<string, unknown> = {
            sourceName: step.sourceName,
            sourcePath: toReal(step.sourcePath),
            profile: step.profile,
          };
          if (step.hostVersion !== undefined) meta.hostVersion = step.hostVersion;
          if (step.outputVersion !== undefined) meta.outputVersion = step.outputVersion;
          if (step.relevantConsumers !== undefined) meta.relevantConsumers = step.relevantConsumers;
          if (step.summary !== undefined) meta.summary = step.summary;
          const packPath = await cache.commit(
            step.key,
            temporary,
            meta as unknown as Parameters<typeof cache.commit>[2],
            step.report ? toReal(step.report) : undefined,
          );
          if (step.unpinAfter) cache.unpinAll();
          result = { packPath };
          break;
        }
        case "writeFile": {
          const file = resolve(step.area, step.path);
          fs.mkdirSync(path.dirname(file), { recursive: true });
          // Entries are read-only; the harness makes an existing file writable first (like chmod 0o666 in the old tests).
          if (fs.existsSync(file)) fs.chmodSync(file, 0o666);
          fs.writeFileSync(file, step.fill ? Buffer.alloc(step.fill.size, step.fill.byte) : (step.text ?? ""));
          break;
        }
        case "removeFile":
          fs.rmSync(resolve(step.area, step.path), { force: true, recursive: true });
          break;
        case "setMtime":
          stamp(resolve(step.area, step.path), step.mtimeMs);
          break;
        case "lookup":
          result = (await cache.lookup(step.key)) ?? null;
          break;
        case "lookupFailure":
          result = (await cache.lookupFailure(step.key)) ?? null;
          break;
        case "recordFailure":
          await cache.recordFailure(
            step.key,
            step.message,
            step.source ? { name: step.source.name, path: toReal(step.source.path) } : undefined,
          );
          break;
        case "resolveAlias":
          result = (await cache.resolveAlias(step.key)) ?? null;
          break;
        case "writeAlias":
          await cache.writeAlias(step.exact, step.narrow);
          break;
        case "pin":
          cache.pin(step.key);
          break;
        case "unpinAll":
          cache.unpinAll();
          break;
        case "evict":
          result = await cache.evict();
          break;
        case "housekeep": {
          const missing = step.missing?.map(toReal);
          result = await cache.housekeep(missing ? async (target) => !missing.includes(target) : undefined);
          break;
        }
        case "cleanTemp":
          await cache.cleanTemp(step.olderThanMs);
          break;
        case "getInfo":
          result = await cache.getInfo();
          break;
        case "clear":
          await cache.clear();
          break;
        case "listEntries":
          result = (await cache.listEntries()).sort((a, b) => (a.key < b.key ? -1 : 1));
          break;
        case "listReportNames":
          result = (await cache.listReportNames()).sort();
          break;
        case "files":
          result = dumpCacheRoot(root, normalizeText, normalizeValue);
          break;
        case "reportPathFor":
          result = cache.reportPathFor(step.name);
          break;
        case "removeLegacy":
          result = await modules.cache.removeLegacyUserDataCache(resolve("src", "userdata"));
          break;
        case "failRmOnce": {
          const real = fs.promises.rm;
          let pending = 1;
          const spy = vi.spyOn(fs.promises, "rm").mockImplementation(async (target, rmOptions) => {
            if (String(target).endsWith(step.suffix.replace(/\//g, path.sep)) && pending-- > 0) {
              throw Object.assign(new Error(step.code), { code: step.code });
            }
            return real(target, rmOptions);
          });
          spies.push(spy);
          break;
        }
      }
      applyClockMtimes();
      results.push({ op: step.op, result: normalizeValue(result) });
    }

    const files = dumpCacheRoot(root, normalizeText, normalizeValue);
    return { name: scenario.name, results, files };
  } finally {
    for (const spy of spies) spy.mockRestore();
    fs.rmSync(root, { recursive: true, force: true });
    fs.rmSync(src, { recursive: true, force: true });
  }
};
