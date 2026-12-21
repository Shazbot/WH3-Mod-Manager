import { mkdirSync, mkdtempSync, realpathSync, rmSync, statSync, truncateSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";

import { writeRawPack } from "../../../src/packCore/packFile";
import { counterText, resolveBytes } from "./bytes";
import type { PackEntrySpec, PackSpec } from "./types";

export interface ExpandedEntry {
  name: string;
  bytes: Buffer;
  compressed: boolean;
  /** Position (in the expanded list) whose file region this entry reuses. */
  aliasOf?: number;
  index?: { file_size?: number; start_pos?: number };
}

/** Expands `repeat`, `{i}` and `alias`. Alias positions in the spec refer to spec entries; they are mapped here. */
export const expandEntries = (entries: PackEntrySpec[]): ExpandedEntry[] => {
  const result: ExpandedEntry[] = [];
  const firstExpanded: number[] = [];
  for (const entry of entries) {
    firstExpanded.push(result.length);
    if (entry.repeat) {
      const hasCounterData = "text" in entry.data && entry.data.text.includes("{i}");
      const first = result.length;
      for (let index = 0; index < entry.repeat.count; index++) {
        const counter = counterText(index);
        result.push({
          name: entry.name.replaceAll("{i}", counter),
          bytes: resolveBytes(entry.data, counter),
          compressed: entry.compressed ?? false,
          aliasOf: !hasCounterData && index > 0 ? first : undefined,
          index: entry.index,
        });
      }
    } else {
      result.push({
        name: entry.name,
        bytes: resolveBytes(entry.data),
        compressed: entry.compressed ?? false,
        aliasOf: entry.alias === undefined ? undefined : firstExpanded[entry.alias],
        index: entry.index,
      });
    }
  }
  return result;
};

export interface HandIndexEntry {
  name: string;
  file_size: number;
  start_pos: number;
  is_compressed: boolean;
}

/** The hand-made index and file bytes of a header-less pack. */
export const handLayout = (entries: PackEntrySpec[]): { file: Buffer; index: HandIndexEntry[] } => {
  const expanded = expandEntries(entries);
  const regions: Array<{ start: number; size: number }> = [];
  const chunks: Buffer[] = [];
  let offset = 0;
  for (const entry of expanded) {
    const aliased = entry.aliasOf === undefined ? undefined : regions[entry.aliasOf];
    if (aliased) regions.push(aliased);
    else {
      regions.push({ start: offset, size: entry.bytes.length });
      chunks.push(entry.bytes);
      offset += entry.bytes.length;
    }
  }
  const index = expanded.map((entry, position) => ({
    name: entry.name,
    file_size: entry.index?.file_size ?? regions[position].size,
    start_pos: entry.index?.start_pos ?? regions[position].start,
    is_compressed: entry.compressed,
  }));
  return { file: Buffer.concat(chunks), index };
};

export interface BuiltPack {
  spec: PackSpec;
  path: string;
  /** Hand packs: the index fed to the planner. */
  handIndex?: HandIndexEntry[];
}

export interface BuiltFolder {
  root: string;
  /** Every spelling of the root the OS or Node may report. */
  rootVariants: string[];
  packs: Map<string, BuiltPack>;
  targetPath: string;
  dispose: () => void;
}

export const createTempRoot = (): { root: string; variants: string[] } => {
  const created = mkdtempSync(path.join(tmpdir(), "whmm-np-parity-"));
  const real = realpathSync.native(created);
  return { root: real, variants: [...new Set([created, real])] };
};

const writeRealPack = async (target: string, entries: PackEntrySpec[]) => {
  const expanded = expandEntries(entries);
  await writeRawPack(
    target,
    expanded.map((entry) => ({ name: entry.name, is_compressed: entry.compressed, buffer: entry.bytes })),
    { game: "wh3", byteMask: 3, refFileCount: 0, headerBuffer: Buffer.alloc(4), dependencies: [], packType: "mod" },
  );
};

/** Writes the packs of a planner input into a fresh temp folder. */
export const buildPackFolder = async (
  packs: PackSpec[],
  root = createTempRoot(),
): Promise<{ folder: { root: string; variants: string[] }; built: Map<string, BuiltPack> }> => {
  mkdirSync(root.root, { recursive: true });
  const built = new Map<string, BuiltPack>();
  for (const spec of packs) {
    const target = path.join(root.root, spec.fileName);
    const item: BuiltPack = { spec, path: target };
    if (spec.sameFileAs) {
      built.set(spec.id, item);
      continue;
    }
    if (spec.missing) {
      built.set(spec.id, item);
      continue;
    }
    if (spec.rawFile) {
      writeFileSync(target, resolveBytes(spec.rawFile));
    } else if (spec.format === "hand") {
      const layout = handLayout(spec.entries);
      writeFileSync(target, layout.file);
      item.handIndex = layout.index;
    } else {
      await writeRealPack(target, spec.entries);
      if (spec.truncateBy) truncateSync(target, statSync(target).size - spec.truncateBy);
    }
    built.set(spec.id, item);
  }
  for (const spec of packs) {
    if (spec.sameFileAs) built.get(spec.id)!.handIndex = built.get(spec.sameFileAs)?.handIndex;
  }
  return { folder: root, built };
};

export const disposeRoot = (root: string) => rmSync(root, { recursive: true, force: true });
